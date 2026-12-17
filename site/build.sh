#!/usr/bin/env bash
# Builds the site in target/site: the front page at its root, the book under docs/.
# FILM_DIR, if set, holds what site/film.sh makes, to play on the front page.
# The header's sky runs from #09193c into the top row of the picture shown
# below it, read here; set SKY_EVENING to choose that color instead.
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
out=$root/target/site
rm -rf "$out"
mdbook build "$root"
cp -r "$root"/site/{index.html,front.css,front.js,logo.svg,planet.svg,img} "$out/"
if [ -n "${FILM_DIR:-}" ]; then
  cp "$FILM_DIR"/{film.mp4,film-small.mp4,film.jpg,film.txt} "$out/img/"
fi
python3 - "$out" "${SKY_EVENING:-}" <<'PY'
import html, os, re, sys
from PIL import Image
out, evening = sys.argv[1], sys.argv[2]
page = open(f"{out}/index.html", encoding="utf-8").read()
still = "img/view.png"
if os.path.exists(f"{out}/img/film.mp4"):
    still = "img/film.jpg"
    alt = open(f"{out}/img/film.txt", encoding="utf-8").read().strip()
    os.remove(f"{out}/img/film.txt")
    page = page.replace('data-film=""', 'data-film="img/film"')
    page = re.sub(r'(<img id="still" src=")[^"]*(".*? alt=")[^"]*"',
                  lambda m: m[1] + still + m[2] + html.escape(alt) + '"', page)
im = Image.open(f"{out}/{still}").convert("RGB")
row = [im.getpixel((x, 0)) for x in range(im.width)]
evening = evening or "#" + "".join("%02x" % round(sum(p[i] for p in row) / len(row)) for i in range(3))
page = re.sub(r'(<img id="still"[^>]*?)width="\d+" height="\d+"', rf'\g<1>width="{im.width}" height="{im.height}"', page)
open(f"{out}/index.html", "w", encoding="utf-8").write(page)
css = open(f"{out}/front.css", encoding="utf-8").read()
css, n = re.subn(r"--evening:#[0-9a-f]{6};", f"--evening:{evening};", css)
assert n == 1, "front.css: no --evening to set"
open(f"{out}/front.css", "w", encoding="utf-8").write(css)
PY
