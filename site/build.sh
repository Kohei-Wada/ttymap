#!/usr/bin/env bash
# Builds the site in target/site: the front page at its root, the book under docs/.
# FILM_DIR, if set, holds what site/film.sh makes, to play on the front page and the plugin page:
# each film-NAME a page names in a data-name, as .mp4, -small.mp4, .jpg and .txt.
# ORG_DIR, if set, holds what `site/org.py fetch` makes: the organization's other plugins. A data-name
# org-REPO plays that repository's film over the page's own picture.
# The header's sky runs from #09193c into the most common color of the top row of the picture shown
# below it, read here; set SKY_EVENING to choose that color instead.
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
out=$root/target/site
rm -rf "$out"
mdbook build "$root"
cp -r "$root"/site/{index.html,plugins.html,front.css,front.js,logo.svg,planet.svg,img} "$out/"
if [ -n "${FILM_DIR:-}" ]; then
  cp "$FILM_DIR"/film* "$out/img/"
fi
if [ -n "${ORG_DIR:-}" ]; then
  python3 "$root/site/org.py" page "$ORG_DIR" "$out"
fi
python3 - "$out" "${SKY_EVENING:-}" <<'PY'
import html, os, re, sys
from PIL import Image
out, evening = sys.argv[1], sys.argv[2]
def film(m):
    fig, name, img = m[1], m[2], m[3]
    if not os.path.exists(f"{out}/img/{name}.mp4"):
        return m[0]
    if name.startswith("org-"):
        return fig.replace('data-film=""', f'data-film="img/{name}"') + img
    alt = open(f"{out}/img/{name}.txt", encoding="utf-8").read().strip()
    w, h = Image.open(f"{out}/img/{name}.jpg").size
    img = re.sub(r'src="[^"]*" width="\d+" height="\d+" alt="[^"]*"',
                 lambda _: f'src="img/{name}.jpg" width="{w}" height="{h}" alt="{html.escape(alt)}"', img)
    return fig.replace('data-film=""', f'data-film="img/{name}"') + img
for name in ["plugins.html", "index.html"]:
    page = open(f"{out}/{name}", encoding="utf-8").read()
    page = re.sub(r'(<figure [^>]*data-film="" data-name="([^"]+)"[^>]*>\s*)(<img class="still"[^>]*>)', film, page)
    open(f"{out}/{name}", "w", encoding="utf-8").write(page)
for txt in [f for f in os.listdir(f"{out}/img") if f.startswith("film") and f.endswith(".txt")]:
    os.remove(f"{out}/img/{txt}")
still = re.search(r'<figure class="view[^>]*>\s*<img class="still" src="([^"]+)"', open(f"{out}/index.html", encoding="utf-8").read())[1]
im = Image.open(f"{out}/{still}").convert("RGB")
row = [im.getpixel((x, 0)) for x in range(im.width)]
evening = evening or "#%02x%02x%02x" % max(set(row), key=row.count)
css = open(f"{out}/front.css", encoding="utf-8").read()
css, n = re.subn(r"--evening:#[0-9a-f]{6};", f"--evening:{evening};", css)
assert n == 1, "front.css: no --evening to set"
open(f"{out}/front.css", "w", encoding="utf-8").write(css)
PY
