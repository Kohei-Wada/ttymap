#!/usr/bin/env python3
"""Build the table of known bridges the 3D view stands at their real
height (`ttymap-engine/data/bridges.tsv`).

    scripts/gen-bridges.py ttymap-engine/data/bridges.tsv --cache /tmp/bridges

Run it again only to add a bridge or to follow OpenStreetMap there; once
a year is plenty. It takes some minutes, most of it Overpass.

For each bridge in BRIDGES it reads every highway and railway way around
it from OpenStreetMap (Overpass) and the ground from Terrarium z12, the
tiles the view reads. The bridge ways passing near the given middle of
the main span stand at the clearance within half the span of it, the
highest layer DECK_GAP over the rest on a bridge of two decks. A viaduct
over a valley runs straight between the ground at the ends of its ways
tagged with its Wikidata item. From there the bridge's ways come down
APPROACH a metre and never stand higher than RAMP a metre over the
ground where they reach other ways. Roads within JOIN metres of each
other, of one layer or meeting within MERGE metres, stand no more apart
than that slope allows, so a car going from one to another meets no
step; a lower layer stays LAYER_M under a higher one over it.

Data: OpenStreetMap contributors, ODbL 1.0; Terrarium (Mapzen, AWS Open
Data). The clearances are from the sources named in BRIDGES.

Output: for each bridge a line `=  name  clearance  source`, then its
ways, one a line, with its OpenMapTiles class and each vertex
lon,lat,metres above sea: `w  layer  class  lon,lat,alt ...`. Python 3.9+, stdlib only.
"""

import argparse
import heapq
import json
import math
import os
import struct
import sys
import time
import urllib.parse
import urllib.request
import zlib

OVERPASS = "https://overpass-api.de/api/interpreter"
TERRARIUM = "https://s3.amazonaws.com/elevation-tiles-prod/terrarium/12/{x}/{y}.png"
APPROACH, RAMP = 0.04, 0.06
DECK_GAP, LAYER_M = 7.0, 6.0
# Metres between the points ways are cut into; within which two roads
# stand alike (the view's reach from a tile's way), and how far along
# from where they meet roads of two layers still do.
STEP, JOIN, MERGE = 10.0, 15.0, 200.0
SPAN_NEAR = 300.0
# The ways a car drives from one to another on: they alone stand alike.
ROADS = ("motorway", "trunk", "primary", "secondary", "tertiary", "unclassified", "residential", "service")
# How far a thinned way may stray from the full one, across and in height.
THIN_XY, THIN_Z = 0.5, 0.2

# name; clearance below the main span in metres over the sea, or None
# for a viaduct over a valley; the main span's length in metres
# (Wikidata P2787), or for a valley the Wikidata item its OSM ways
# carry; the middle of the main span (lon, lat); the clearance's sources.
WD, JA, EN, CP = "Wikidata P2793", "ja.wikipedia.org", "en.wikipedia.org", "NOAA U.S. Coast Pilot"
JB = "jb-honshi.co.jp"
BRIDGES = [
    ("Akashi Kaikyo Bridge", 65.0, 1991, (135.0203, 34.6164), f"{JA} 明石海峡大橋; {WD} 65.72"),
    ("Rainbow Bridge", 51.3, 570, (139.7636, 35.6364), f"{JA} レインボーブリッジ (TP 51.266); {EN} 52"),
    ("Yokohama Bay Bridge", 55.0, 460, (139.6739, 35.4544), f"{JA} 横浜ベイブリッジ; {WD}"),
    ("Tokyo Gate Bridge", 54.6, 440, (139.8272, 35.6114), f"{JA} 東京ゲートブリッジ; {EN}"),
    ("Kita Bisan-Seto Bridge", 65.0, 990, (133.8213, 34.3763), f"{JB}/seto-ohashi/shoukai/6kyou5.html; {WD}"),
    ("Third Kurushima-Kaikyo Bridge", 65.0, 1030, (132.9846, 34.1153), f"{JB}/shimanami/about/shimanami/p07.html; {WD}"),
    ("Tatara Bridge", 26.0, 890, (133.0650, 34.2597), f"{WD}; {EN}"),
    ("Kanmon Bridge", 61.0, 712, (130.9584, 33.9619), f"{JA} 関門橋 (text); crossroadfukuoka.jp; {WD}"),
    ("Onaruto Bridge", 41.0, 876, (134.6503, 34.2383), f"{WD}; {EN}"),
    ("Golden Gate Bridge", 67.0, 1280, (-122.4786, 37.8197), f"goldengate.org (MHHW); {WD}"),
    ("San Francisco-Oakland Bay Bridge", 67.0, 2800, (-122.3790, 37.7990), f"mtc.ca.gov 220 ft; {CP} 7; {EN}"),
    ("Great Belt East Bridge", 65.0, 1624, (11.0357, 55.3419), f"sundogbaelt.dk; {EN}"),
    ("Pont de Normandie", 52.0, 856, (0.2739, 49.4322), f"{EN}; iahrmedialibrary.net"),
    ("Sunshine Skyway Bridge", 55.0, 366, (-82.6586, 27.6250), f"{CP} 5, 180 ft; fdot.gov 181 ft; {EN}"),
    ("Bosphorus Bridge", 64.0, 1074, (29.0340, 41.0456), f"kgm.gov.tr; {EN}"),
    ("Lions Gate Bridge", 61.0, 472, (-123.1383, 49.3153), f"gov.bc.ca 2018 risk assessment; {EN}"),
    ("Tsing Ma Bridge", 60.3, 1377, (114.0742, 22.3514), f"legco.gov.hk 2020ln236 (60.3 mPD); {WD} 62"),
    ("Verrazzano-Narrows Bridge", 65.5, 1298, (-74.0456, 40.6064), f"{CP} 2, 215 ft; {WD} 66"),
    ("Øresund Bridge", 57.0, 490, (12.8216, 55.5764), f"{WD}; {EN}"),
    ("Severn Bridge", 47.0, 988, (-2.6403, 51.6099), f"{WD}; {EN}"),
    ("25 de Abril Bridge", 70.0, 1013, (-9.1781, 38.6942), f"{WD}; {EN}"),
    ("Russky Bridge", 70.0, 1104, (131.9081, 43.0636), f"{WD}; {EN}"),
    ("Sutong Yangtze River Bridge", 62.0, 1088, (120.9950, 31.7772), f"{WD}; {EN}"),
    ("Vasco da Gama Bridge", 47.0, 420, (-9.0433, 38.7622), f"{WD}; {EN} 45"),
    ("Millau Viaduct", None, "Q99236", (3.0225, 44.0803), "its ends' ground"),
]


def get(url, data=None, cache=None, name=None):
    path = cache and os.path.join(cache, name)
    if path and os.path.exists(path):
        with open(path, "rb") as f:
            return f.read()
    req = urllib.request.Request(url, data=data, headers={"User-Agent": "ttymap-gen-bridges"})
    for attempt in range(5):
        try:
            with urllib.request.urlopen(req, timeout=300) as r:
                body = r.read()
            break
        except OSError as e:
            if attempt == 4:
                raise
            print(f"retry {url}: {e}", file=sys.stderr)
            time.sleep(60)
    if path:
        os.makedirs(os.path.dirname(path), exist_ok=True)
        with open(path, "wb") as f:
            f.write(body)
    return body


def png_rows(b):
    """The rows of an 8-bit RGB(A) PNG, and the bytes a pixel."""
    i, data = 8, b""
    while i < len(b):
        n, kind = struct.unpack(">I4s", b[i : i + 8])
        if kind == b"IHDR":
            w, h, _, ctype = struct.unpack(">IIBB", b[i + 8 : i + 18])
            ch = 4 if ctype == 6 else 3
        elif kind == b"IDAT":
            data += b[i + 8 : i + 8 + n]
        i += 12 + n
    raw, stride, rows = zlib.decompress(data), w * ch, []
    prev = bytearray(stride)
    for y in range(h):
        f, line = raw[y * (stride + 1)], bytearray(raw[y * (stride + 1) + 1 : (y + 1) * (stride + 1)])
        for x in range(stride):
            a, up = line[x - ch] if x >= ch else 0, prev[x]
            c = prev[x - ch] if x >= ch else 0
            pa, pb, pc = abs(up - c), abs(a - c), abs(a + up - 2 * c)
            pr = (0, a, up, (a + up) // 2, a if pa <= pb and pa <= pc else up if pb <= pc else c)[f]
            line[x] = (line[x] + pr) & 255
        rows.append(line)
        prev = line
    return rows, ch


class Ground:
    def __init__(self, cache):
        self.cache, self.tiles = cache, {}

    def at(self, lon, lat):
        n = 2**12
        fx = (lon + 180) / 360 * n
        fy = (1 - math.asinh(math.tan(math.radians(lat))) / math.pi) / 2 * n
        key = (int(fx), int(fy))
        if key not in self.tiles:
            url = TERRARIUM.format(x=key[0], y=key[1])
            self.tiles[key] = png_rows(get(url, cache=self.cache, name=f"dem/{key[0]}-{key[1]}.png"))
        rows, ch = self.tiles[key]
        px, py = int((fx - key[0]) * 256), int((fy - key[1]) * 256)
        r, g, b = rows[py][px * ch : px * ch + 3]
        return r * 256 + g + b / 256 - 32768


def kind(t):
    """The class OpenMapTiles gives a way of these tags."""
    h = t.get("highway", "").removesuffix("_link")
    if not h:
        return "rail"
    if h in ("motorway", "trunk", "primary", "secondary", "tertiary", "service", "track"):
        return h
    return "minor" if h in ("unclassified", "residential", "living_street", "road") else "path"


def ways(lon, lat, radius, cache, name):
    dlat = radius / 111320
    dlon = dlat / math.cos(math.radians(lat))
    box = f"{lat - dlat},{lon - dlon},{lat + dlat},{lon + dlon}"
    q = f'[out:json][timeout:240];(way["highway"]({box});way["railway"]({box}););out body geom;'
    b = get(OVERPASS, urllib.parse.urlencode({"data": q}).encode(), cache, f"osm/{name}.json")
    return [e for e in json.loads(b)["elements"] if e["type"] == "way"]


def near(pts, r):
    """Pairs of points within r metres of each other."""
    cells = {}
    for k, p in enumerate(pts):
        cells.setdefault((int(p[0] // r), int(p[1] // r)), []).append(k)
    for k, p in enumerate(pts):
        cx, cy = int(p[0] // r), int(p[1] // r)
        for dx in (-1, 0, 1):
            for dy in (-1, 0, 1):
                for q in cells.get((cx + dx, cy + dy), ()):
                    if q > k and math.dist(p, pts[q]) <= r:
                        yield k, q


def along(adj, k, r):
    """The points within r metres of k along the ways."""
    seen, heap = {k: 0.0}, [(0.0, k)]
    while heap:
        d, k = heapq.heappop(heap)
        for n, e in adj[k]:
            if d + e <= r and d + e < seen.get(n, math.inf):
                seen[n] = d + e
                heapq.heappush(heap, (d + e, n))
    return seen


def lower(best, adj, seeds):
    """Brings `best` down to each seed's height, and from there up no more
    than RAMP a metre."""
    heap = [(v, k) for k, v in seeds.items()]
    heapq.heapify(heap)
    while heap:
        v, k = heapq.heappop(heap)
        if v >= best[k]:
            continue
        best[k] = v
        for n, d in adj[k]:
            if v + RAMP * d < best[n]:
                heapq.heappush(heap, (v + RAMP * d, n))


def build(name, h, span, at, cache, ground):
    radius = 2000 + (span if isinstance(span, (int, float)) else 1000)
    k0 = math.cos(math.radians(at[1]))

    def to(lon, lat):
        return ((lon - at[0]) * k0 * 111320, (lat - at[1]) * 111320)

    def back(x, y):
        return (at[0] + x / (k0 * 111320), at[1] + y / 111320)

    # Every bridge way cut into points no more than STEP apart, ways
    # meeting at an OSM node sharing its point.
    pts, lay, way, nodes, on_ground, ways_out = [], [], [], {}, set(), []
    for e in ways(*at, radius, cache, name.replace(" ", "_")):
        t = e.get("tags", {})
        if t.get("bridge", "no") == "no" or t.get("highway") in ("construction", "proposed"):
            on_ground.update(e["nodes"])
            continue
        try:
            layer = max(1, int(float(t.get("layer", "1"))))
        except ValueError:
            layer = 1
        road = t.get("highway", "").split("_")[0] in ROADS
        idx = []
        for i, (g, node) in enumerate(zip(e["geometry"], e["nodes"])):
            p = to(g["lon"], g["lat"])
            if i:
                a, n = pts[idx[-1]], max(1, math.ceil(math.dist(pts[idx[-1]], p) / STEP))
                for j in range(1, n):
                    pts.append((a[0] + (p[0] - a[0]) * j / n, a[1] + (p[1] - a[1]) * j / n))
                    lay.append(layer)
                    way.append(e["id"] if road else None)
                    idx.append(len(pts) - 1)
            if node not in nodes:
                nodes[node] = len(pts)
                pts.append(p)
                lay.append(layer)
                way.append(e["id"] if road else None)
            idx.append(nodes[node])
        ways_out.append((e, layer, idx))
    adj = [[] for _ in pts]
    for _, _, idx in ways_out:
        for a, b in zip(idx, idx[1:]):
            adj[a].append((b, math.dist(pts[a], pts[b])))
            adj[b].append((a, math.dist(pts[a], pts[b])))
    joins = {(a, b) for a, b in near(pts, JOIN) if None != way[a] != way[b] is not None}
    joins = {(a, b) for a, b in joins if lay[a] == lay[b] or b in along(adj, a, MERGE)}
    for a, b in joins:
        adj[a].append((b, math.dist(pts[a], pts[b])))
        adj[b].append((a, math.dist(pts[a], pts[b])))
    # The main span.
    alt = {}
    if h is not None:
        main = [(e["tags"], layer, idx) for e, layer, idx in ways_out if min(math.dist(pts[k], (0, 0)) for k in idx) < SPAN_NEAR]
        # Decks are of roads and railways; a path beside them is no deck.
        decks = {layer for t, layer, _ in main if t.get("highway", "").split("_")[0] in ROADS or "railway" in t}
        for _, layer, idx in main:
            for k in idx:
                if math.dist(pts[k], (0, 0)) <= span / 2:
                    alt[k] = h + (DECK_GAP if len(decks) > 1 and layer == max(decks) else 0.0)
    else:
        on = {k for e, _, idx in ways_out if e["tags"].get("wikidata") == span for k in idx}
        ends = [k for e, _, idx in ways_out if e["tags"].get("wikidata") == span for k in (idx[0], idx[-1])]
        a, b = max(((p, q) for p in ends for q in ends), key=lambda pq: math.dist(pts[pq[0]], pts[pq[1]]))
        ga, gb = ground.at(*back(*pts[a])), ground.at(*back(*pts[b]))
        ax = (pts[b][0] - pts[a][0], pts[b][1] - pts[a][1])
        for k in on:
            t = ((pts[k][0] - pts[a][0]) * ax[0] + (pts[k][1] - pts[a][1]) * ax[1]) / (ax[0] ** 2 + ax[1] ** 2)
            alt[k] = ga + (gb - ga) * min(1.0, max(0.0, t))
    if not alt:
        raise SystemExit(f"{name}: no main span found")
    reach = math.dist(pts[min(alt, key=lambda k: pts[k])], pts[max(alt, key=lambda k: pts[k])])
    # Down from it along the bridge's ways.
    best = [-math.inf] * len(pts)
    heap = [(-v, k) for k, v in alt.items()]
    heapq.heapify(heap)
    while heap:
        v, k = heapq.heappop(heap)
        if -v <= best[k]:
            continue
        best[k] = -v
        for n, d in adj[k]:
            if -v - APPROACH * d > max(best[n], 0):
                heapq.heappush(heap, (v + APPROACH * d, n))
    # No higher than RAMP over the ground where they land or end.
    land = {k for n, k in nodes.items() if n in on_ground} | {k for k, a in enumerate(adj) if len(a) == 1}
    seeds = {k: ground.at(*back(*pts[k])) for k in land if best[k] > 0}
    lower(best, adj, {k: v for k, v in seeds.items() if v > 0})
    # A lower layer LAYER_M under a higher one over it, by the height the
    # view stands that at.
    over = [(a, b) if lay[a] < lay[b] else (b, a) for a, b in near(pts, 8.0) if lay[a] != lay[b] and (a, b) not in joins]
    for _ in range(4):
        seeds = {}
        for lo, hi in over:
            top = max(best[hi], ground.at(*back(*pts[hi])) + LAYER_M * lay[hi]) - LAYER_M * (lay[hi] - lay[lo])
            if best[lo] > top:
                seeds[lo] = min(seeds.get(lo, math.inf), top)
        if not seeds:
            break
        lower(best, adj, seeds)
    # The stretches standing over the sea.
    out = []
    for e, layer, idx in ways_out:
        run = []
        for k in idx + [None]:
            if k is not None and best[k] > 0:
                run.append((back(*pts[k]), pts[k], best[k]))
            elif run:
                out.append((layer, kind(e["tags"]), thin(run)))
                run = []
    return out, reach


def thin(run):
    """Douglas-Peucker on the line and its height together."""
    keep, stack = {0, len(run) - 1}, [(0, len(run) - 1)]
    while stack:
        a, b = stack.pop()
        (_, pa, za), (_, pb, zb) = run[a], run[b]
        ll = math.dist(pa, pb) ** 2 or 1e-9
        worst, wi = 1.0, None
        for i in range(a + 1, b):
            _, p, z = run[i]
            t = ((p[0] - pa[0]) * (pb[0] - pa[0]) + (p[1] - pa[1]) * (pb[1] - pa[1])) / ll
            q = (pa[0] + (pb[0] - pa[0]) * t, pa[1] + (pb[1] - pa[1]) * t)
            e = max(math.dist(p, q) / THIN_XY, abs(z - za - (zb - za) * t) / THIN_Z)
            if e > worst:
                worst, wi = e, i
        if wi is not None:
            keep.add(wi)
            stack += [(a, wi), (wi, b)]
    return [(lonlat, z) for i, (lonlat, _, z) in enumerate(run) if i in keep]


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("out")
    ap.add_argument("--cache", help="keep what is fetched here and read it again from there")
    args = ap.parse_args()
    ground = Ground(args.cache)
    lines = ["# = name clearance source; w layer class lon,lat,metres-above-sea ... (scripts/gen-bridges.py)"]
    for name, h, span, at, src in BRIDGES:
        out, reach = build(name, h, span, at, args.cache, ground)
        lines.append(f"=\t{name}\t{'-' if h is None else f'{h:g}'}\t{src}")
        for layer, cls, run in out:
            lines.append(f"w\t{layer}\t{cls}\t" + " ".join(f"{lon:.6f},{lat:.6f},{z:.1f}" for (lon, lat), z in run))
        top = max(z for _, _, run in out for _, z in run)
        print(f"{name}: {len(out)} ways, top {top:.1f} m, main span {reach:.0f} m", file=sys.stderr)
    with open(args.out, "w") as f:
        f.write("\n".join(lines) + "\n")


if __name__ == "__main__":
    main()
