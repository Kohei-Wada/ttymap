#!/usr/bin/env bash
# Builds the site in target/site: the front page at its root, the book under docs/.
# FILM_DIR, if set, holds film.mp4 and film-small.mp4 to play on the front page.
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
out=$root/target/site
rm -rf "$out"
mdbook build "$root"
cp -r "$root"/site/{index.html,front.css,front.js,logo.svg,planet.svg,img} "$out/"
if [ -n "${FILM_DIR:-}" ]; then
  cp "$FILM_DIR/film.mp4" "$FILM_DIR/film-small.mp4" "$out/img/"
  sed -i 's|data-film=""|data-film="img/film"|' "$out/index.html"
fi
