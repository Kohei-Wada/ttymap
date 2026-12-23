#!/usr/bin/env python3
"""Build the star list the 3D view draws (`stars.tsv`).

Asks Wikidata for every star with a Bright Star Catalogue number (HR),
its right ascension and declination (P6257, P6258; J2000, degrees) and
its apparent magnitude (P1215) in the V band (qualifier P1227 = Q4892529).
The query goes in nine parts, by the HR number's first digit, well
apart, or with --whole at once; a part the query service turns away
(HTTP 429) is asked again after the wait it names, at least 2 minutes.
A second query names the novae, supernovae, star clusters and galaxies
the catalogue also numbers, of any kind, which are left out. Stars brighter than LIMIT
are kept, brightest first, a fainter star within SAME degrees of a
brighter one left out.

Data: Wikidata, CC0 (https://www.wikidata.org/wiki/Wikidata:Licensing).

Output: a header line, then one star a line:
    ra<TAB>dec<TAB>mag
ra and dec in degrees (J2000) to 3 decimals, mag to 2.

Usage: scripts/gen-stars.py OUT [--raw RAW.json] [--parts DIR] [--endpoint URL] [--whole]
Python 3.9+, stdlib only.
"""

import argparse
import json
import math
import os
import sys
import time
import urllib.error
import urllib.parse
import urllib.request

ENDPOINT = "https://query.wikidata.org/sparql"
UA = "ttymap-stars-generator"
V_BAND = "Q4892529"
BRIGHT_STAR_CATALOGUE = "Q499138"
LIMIT = 5.0
# Novae, supernovae, star clusters and galaxies, and their kinds: the
# catalogue numbers some.
NOT_STARS = ("Q6458", "Q3937", "Q168845", "Q318")
# Stars closer than this, in degrees, are one point of light: a double
# and its components, or one star on two items.
SAME = 0.02
PAUSE = 300
TRIES = 8

QUERY = """
PREFIX wd: <http://www.wikidata.org/entity/>
PREFIX wdt: <http://www.wikidata.org/prop/direct/>
PREFIX p: <http://www.wikidata.org/prop/>
PREFIX ps: <http://www.wikidata.org/prop/statement/>
PREFIX pq: <http://www.wikidata.org/prop/qualifier/>
SELECT ?s ?hr ?ra ?dec (GROUP_CONCAT(DISTINCT STR(?mag)) AS ?mags) WHERE {
  ?st pq:P972 wd:%s; ps:P528 ?hr.
  ?s p:P528 ?st.
  FILTER(STRSTARTS(?hr, "HR %s"))
  OPTIONAL { ?s wdt:P6257 ?ra; wdt:P6258 ?dec. }
  OPTIONAL { ?s p:P1215 ?m. ?m ps:P1215 ?mag; pq:P1227 wd:%s. }
} GROUP BY ?s ?hr ?ra ?dec
"""

NOT_STARS_QUERY = """
PREFIX wd: <http://www.wikidata.org/entity/>
PREFIX wdt: <http://www.wikidata.org/prop/direct/>
PREFIX p: <http://www.wikidata.org/prop/>
PREFIX pq: <http://www.wikidata.org/prop/qualifier/>
SELECT DISTINCT ?s WHERE {
  VALUES ?kind { %s }
  ?s wdt:P31/wdt:P279* ?kind; p:P528 ?st.
  ?st pq:P972 wd:%s.
}
"""


def query(endpoint, q, prefix=""):
    url = endpoint + "?" + urllib.parse.urlencode({"query": q})
    req = urllib.request.Request(
        url,
        headers={"User-Agent": UA, "Accept": "application/sparql-results+json"},
    )
    for _ in range(TRIES - 1):
        try:
            with urllib.request.urlopen(req, timeout=120) as r:
                return json.load(r)["results"]["bindings"]
        except urllib.error.HTTPError as e:
            if e.code != 429:
                raise
            wait = max(int(e.headers.get("Retry-After") or 0), 120)
            print(f"HR {prefix}…: asked to wait {wait} s", file=sys.stderr)
            time.sleep(wait)
    with urllib.request.urlopen(req, timeout=120) as r:
        return json.load(r)["results"]["bindings"]


def apart(a, b):
    """Degrees between two (ra, dec, mag) on the sky."""
    ra1, d1, ra2, d2 = map(math.radians, (a[0], a[1], b[0], b[1]))
    c = math.sin(d1) * math.sin(d2) + math.cos(d1) * math.cos(d2) * math.cos(ra1 - ra2)
    return math.degrees(math.acos(max(-1.0, min(1.0, c))))


def main():
    ap = argparse.ArgumentParser(description="Build stars.tsv from Wikidata.")
    ap.add_argument("out")
    ap.add_argument("--raw", help="also write the rows Wikidata answered, as JSON")
    ap.add_argument(
        "--whole",
        action="store_true",
        help="ask for all stars at once, for an endpoint fast enough to answer",
    )
    ap.add_argument(
        "--parts",
        help="keep each part's answer in this directory and reuse it on a later run",
    )
    ap.add_argument(
        "--endpoint",
        default=ENDPOINT,
        help="a SPARQL endpoint over Wikidata, such as https://qlever.dev/api/wikidata",
    )
    args = ap.parse_args()
    rows = []
    asked = False
    for prefix in [""] if args.whole else [str(d) for d in range(1, 10)]:
        kept_part = args.parts and os.path.join(args.parts, f"hr{prefix or 'all'}.json")
        if kept_part and os.path.exists(kept_part):
            with open(kept_part) as f:
                part = json.load(f)
        else:
            if asked:
                time.sleep(PAUSE)
            part = query(args.endpoint, QUERY % (BRIGHT_STAR_CATALOGUE, prefix, V_BAND), prefix)
            asked = True
            if kept_part:
                with open(kept_part, "w") as f:
                    json.dump(part, f)
        print(f"HR {prefix}…: {len(part)} rows", file=sys.stderr)
        rows += part
    kept_part = args.parts and os.path.join(args.parts, "not-stars.json")
    if kept_part and os.path.exists(kept_part):
        with open(kept_part) as f:
            part = json.load(f)
    else:
        if asked:
            time.sleep(PAUSE)
        kinds = " ".join("wd:" + k for k in NOT_STARS)
        part = query(args.endpoint, NOT_STARS_QUERY % (kinds, BRIGHT_STAR_CATALOGUE))
        if kept_part:
            with open(kept_part, "w") as f:
                json.dump(part, f)
    not_stars = {b["s"]["value"].rsplit("/", 1)[-1] for b in part}
    print(f"not stars: {len(not_stars)} items", file=sys.stderr)
    if args.raw:
        with open(args.raw, "w") as f:
            json.dump(rows, f)
    stars, skipped = {}, {"position": 0, "magnitude": 0, "not a star": 0}
    for b in rows:
        item = b["s"]["value"].rsplit("/", 1)[-1]
        if item in not_stars:
            skipped["not a star"] += 1
            continue
        if "ra" not in b:
            skipped["position"] += 1
            continue
        mags = [float(m) for m in b.get("mags", {}).get("value", "").split()]
        if not mags:
            skipped["magnitude"] += 1
            continue
        # One item can carry two HR numbers, or two V magnitudes, the
        # fainter a companion's; it is one star, as bright as the brightest.
        stars[item] = (
            float(b["ra"]["value"]) % 360.0,
            float(b["dec"]["value"]),
            min(mags),
        )
    kept = []
    for star in sorted((s for s in stars.values() if s[2] < LIMIT), key=lambda s: s[2]):
        if not any(apart(star, k) < SAME for k in kept):
            kept.append(star)
    print(
        f"{len(stars)} stars, {len(kept)} brighter than {LIMIT}; "
        f"skipped without a position {skipped['position']}, "
        f"without a V magnitude {skipped['magnitude']}, "
        f"not a star {skipped['not a star']}",
        file=sys.stderr,
    )
    with open(args.out, "w") as f:
        f.write("# Stars brighter than %.1f: Wikidata, CC0. Made by scripts/gen-stars.py.\n" % LIMIT)
        for ra, dec, mag in kept:
            f.write(f"{ra:.3f}\t{dec:.3f}\t{mag:.2f}\n")


if __name__ == "__main__":
    main()
