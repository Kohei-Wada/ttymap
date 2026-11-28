#!/usr/bin/env python3
"""Build the low-zoom maritime boundary overlay (`maritime.bin`).

OpenFreeMap tiles carry maritime boundaries (`boundary` layer,
`maritime=1`) only from z4. This script fetches every z4 tile of the
current OpenFreeMap build, keeps those lines, and re-tiles them for
z0-z3 as small MVT tiles that ttymap draws through its normal
OpenMapTiles style. The output is published as a GitHub release asset
(tag `data-maritime-N`) and fetched by ttymap on first use; see
`ttymap-engine/src/map/tile/maritime.rs` for the URL and pinned hash.

Data: OpenStreetMap contributors, ODbL 1.0 (via OpenFreeMap /
OpenMapTiles).

Container (gzip-compressed):
    b"TTMAR1" | u16 count | count x (u8 z, u16 x, u16 y, u32 len, MVT bytes)
little-endian, tiles sorted by (z, x, y).

Usage: scripts/gen-maritime.py OUT [--workers N]
Python 3.9+, stdlib only.
"""

import argparse
import concurrent.futures
import gzip
import hashlib
import json
import struct
import sys
import urllib.request

TILEJSON = "https://tiles.openfreemap.org/planet"
SOURCE_Z = 4
MAX_Z = 3
EXTENT = 4096
# Tile buffer and simplification tolerance, in EXTENT units. A tile is
# drawn at most ~512 sub-pixels wide, so 4 units is half a sub-pixel.
BUFFER = 64
TOLERANCE = 4.0
KEEP = ("admin_level", "maritime", "disputed")
UA = "ttymap-maritime-generator"


def get(url):
    req = urllib.request.Request(url, headers={"User-Agent": UA})
    with urllib.request.urlopen(req, timeout=60) as r:
        body = r.read()
    return gzip.decompress(body) if body[:2] == b"\x1f\x8b" else body


# ── protobuf reading ────────────────────────────────────────────────────


def varint(b, i):
    r = s = 0
    while True:
        c = b[i]
        i += 1
        r |= (c & 0x7F) << s
        s += 7
        if c < 0x80:
            return r, i


def fields(b):
    i = 0
    while i < len(b):
        k, i = varint(b, i)
        f, t = k >> 3, k & 7
        if t == 0:
            v, i = varint(b, i)
        elif t == 2:
            n, i = varint(b, i)
            v = b[i : i + n]
            i += n
        elif t == 1:
            v = b[i : i + 8]
            i += 8
        elif t == 5:
            v = b[i : i + 4]
            i += 4
        else:
            raise ValueError(f"wire type {t}")
        yield f, t, v


def packed(b):
    out, i = [], 0
    while i < len(b):
        v, i = varint(b, i)
        out.append(v)
    return out


def unzig(n):
    return (n >> 1) ^ -(n & 1)


def value(b):
    for f, t, v in fields(b):
        if f == 1:
            return v.decode()
        if f == 2:
            return struct.unpack("<f", v)[0]
        if f == 3:
            return struct.unpack("<d", v)[0]
        if f in (4, 5):
            return v
        if f == 6:
            return unzig(v)
        if f == 7:
            return bool(v)
    return None


def lines(geom):
    out, cur, x, y, i = [], [], 0, 0, 0
    while i < len(geom):
        cmd, cnt = geom[i] & 7, geom[i] >> 3
        i += 1
        if cmd == 7:
            continue
        for _ in range(cnt):
            x += unzig(geom[i])
            y += unzig(geom[i + 1])
            i += 2
            if cmd == 1:
                if len(cur) > 1:
                    out.append(cur)
                cur = []
            cur.append((x, y))
    if len(cur) > 1:
        out.append(cur)
    return out


def maritime_lines(tile):
    """(props, [(x, y), ...], extent) for each maritime LineString part."""
    for f, _, layer in fields(tile):
        if f != 3:
            continue
        name, keys, vals, feats, extent = None, [], [], [], 4096
        for lf, _, lv in fields(layer):
            if lf == 1:
                name = lv.decode()
            elif lf == 2:
                feats.append(lv)
            elif lf == 3:
                keys.append(lv.decode())
            elif lf == 4:
                vals.append(value(lv))
            elif lf == 5:
                extent = lv
        if name != "boundary":
            continue
        for fb in feats:
            tags, gtype, geom = [], 0, []
            for ff, _, fv in fields(fb):
                if ff == 2:
                    tags = packed(fv)
                elif ff == 3:
                    gtype = fv
                elif ff == 4:
                    geom = packed(fv)
            props = {keys[tags[j]]: vals[tags[j + 1]] for j in range(0, len(tags), 2)}
            if gtype != 2 or props.get("maritime") != 1:
                continue
            kept = tuple((k, int(props[k])) for k in KEEP if props.get(k))
            for part in lines(geom):
                yield kept, part, extent


# ── geometry ────────────────────────────────────────────────────────────


def clip(pts, x0, y0, x1, y1):
    """Liang-Barsky clip of a polyline to a box; returns the inside runs."""
    runs, cur = [], []
    for (ax, ay), (bx, by) in zip(pts, pts[1:]):
        dx, dy = bx - ax, by - ay
        t0, t1 = 0.0, 1.0
        ok = True
        for p, q in ((-dx, ax - x0), (dx, x1 - ax), (-dy, ay - y0), (dy, y1 - ay)):
            if p == 0:
                if q < 0:
                    ok = False
                    break
            else:
                t = q / p
                if p < 0:
                    t0 = max(t0, t)
                else:
                    t1 = min(t1, t)
        if not ok or t0 > t1:
            if len(cur) > 1:
                runs.append(cur)
            cur = []
            continue
        a = (ax + t0 * dx, ay + t0 * dy)
        b = (ax + t1 * dx, ay + t1 * dy)
        if not cur or cur[-1] != a:
            if len(cur) > 1:
                runs.append(cur)
            cur = [a]
        cur.append(b)
        if t1 < 1.0:
            runs.append(cur)
            cur = []
    if len(cur) > 1:
        runs.append(cur)
    return runs


def simplify(pts, tol):
    """Iterative Douglas-Peucker."""
    if len(pts) < 3:
        return pts
    keep = [False] * len(pts)
    keep[0] = keep[-1] = True
    stack = [(0, len(pts) - 1)]
    tol2 = tol * tol
    while stack:
        s, e = stack.pop()
        (ax, ay), (bx, by) = pts[s], pts[e]
        dx, dy = bx - ax, by - ay
        den = dx * dx + dy * dy
        best, idx = -1.0, -1
        for i in range(s + 1, e):
            px, py = pts[i]
            if den == 0:
                d = (px - ax) ** 2 + (py - ay) ** 2
            else:
                t = max(0.0, min(1.0, ((px - ax) * dx + (py - ay) * dy) / den))
                d = (px - ax - t * dx) ** 2 + (py - ay - t * dy) ** 2
            if d > best:
                best, idx = d, i
        if best > tol2:
            keep[idx] = True
            stack.append((s, idx))
            stack.append((idx, e))
    return [p for p, k in zip(pts, keep) if k]


# ── MVT writing ─────────────────────────────────────────────────────────


def put_varint(n):
    out = bytearray()
    while True:
        b = n & 0x7F
        n >>= 7
        if n:
            out.append(b | 0x80)
        else:
            out.append(b)
            return bytes(out)


def zig(n):
    return (n << 1) ^ (n >> 63)


def key(f, t):
    return put_varint((f << 3) | t)


def ld(f, payload):
    return key(f, 2) + put_varint(len(payload)) + payload


def encode_tile(feats):
    """feats: [(props, [(x, y), ...])] in tile-local integer coords."""
    keys, vals, body = [], [], bytearray()
    for props, pts in feats:
        tags = []
        for k, v in props:
            if k not in keys:
                keys.append(k)
            if v not in vals:
                vals.append(v)
            tags += [keys.index(k), vals.index(v)]
        geom, cx, cy = [], 0, 0
        geom.append((1 << 3) | 1)
        for i, (x, y) in enumerate(pts):
            if i == 1:
                geom.append(((len(pts) - 1) << 3) | 2)
            geom += [zig(x - cx), zig(y - cy)]
            cx, cy = x, y
        feat = (
            ld(2, b"".join(map(put_varint, tags)))
            + key(3, 0)
            + put_varint(2)
            + ld(4, b"".join(map(put_varint, geom)))
        )
        body += ld(2, feat)
    layer = (
        key(15, 0)
        + put_varint(2)
        + ld(1, b"boundary")
        + bytes(body)
        + b"".join(ld(3, k.encode()) for k in keys)
        + b"".join(ld(4, key(5, 0) + put_varint(v)) for v in vals)
        + key(5, 0)
        + put_varint(EXTENT)
    )
    return ld(3, layer)


# ── main ────────────────────────────────────────────────────────────────


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("out")
    ap.add_argument("--workers", type=int, default=8)
    args = ap.parse_args()

    template = json.loads(get(TILEJSON))["tiles"][0]
    print(f"source: {template}", file=sys.stderr)
    n = 1 << SOURCE_Z
    keys = [(x, y) for x in range(n) for y in range(n)]

    def fetch(xy):
        x, y = xy
        url = template.replace("{z}", str(SOURCE_Z)).replace("{x}", str(x)).replace("{y}", str(y))
        return xy, get(url)

    # World coordinates at SOURCE_Z in units of the target EXTENT.
    world = []
    with concurrent.futures.ThreadPoolExecutor(args.workers) as pool:
        for (x, y), body in pool.map(fetch, keys):
            for props, part, ext in maritime_lines(body):
                # Drop the source tile's buffer so lines aren't doubled.
                for run in clip(part, 0, 0, ext, ext):
                    s = EXTENT / ext
                    world.append(
                        (props, [((x * ext + px) * s, (y * ext + py) * s) for px, py in run])
                    )
    print(f"z{SOURCE_Z} maritime parts: {len(world)}", file=sys.stderr)

    tiles = {}
    for z in range(MAX_Z + 1):
        f = 2.0 ** (z - SOURCE_Z)
        dim = 1 << z
        per_tile = {}
        for props, pts in world:
            pts = simplify([(px * f, py * f) for px, py in pts], TOLERANCE)
            xs = [p[0] for p in pts]
            ys = [p[1] for p in pts]
            for tx in range(max(0, int((min(xs) - BUFFER) // EXTENT)), min(dim, int((max(xs) + BUFFER) // EXTENT) + 1)):
                for ty in range(max(0, int((min(ys) - BUFFER) // EXTENT)), min(dim, int((max(ys) + BUFFER) // EXTENT) + 1)):
                    ox, oy = tx * EXTENT, ty * EXTENT
                    local = [(px - ox, py - oy) for px, py in pts]
                    for run in clip(local, -BUFFER, -BUFFER, EXTENT + BUFFER, EXTENT + BUFFER):
                        q = []
                        for px, py in run:
                            p = (round(px), round(py))
                            if not q or q[-1] != p:
                                q.append(p)
                        if len(q) > 1:
                            per_tile.setdefault((tx, ty), []).append((props, q))
        for (tx, ty), feats in per_tile.items():
            tiles[(z, tx, ty)] = encode_tile(feats)
        npts = sum(len(q) for fs in per_tile.values() for _, q in fs)
        print(f"z{z}: {len(per_tile)} tiles, {sum(len(v) for v in per_tile.values())} lines, {npts} points", file=sys.stderr)

    raw = bytearray(b"TTMAR1" + struct.pack("<H", len(tiles)))
    for (z, x, y), mvt in sorted(tiles.items()):
        raw += struct.pack("<BHHI", z, x, y, len(mvt)) + mvt
    out = gzip.compress(bytes(raw), compresslevel=9, mtime=0)
    with open(args.out, "wb") as fh:
        fh.write(out)
    print(f"{args.out}: {len(out)} bytes ({len(raw)} raw), sha256 {hashlib.sha256(out).hexdigest()}")


if __name__ == "__main__":
    main()
