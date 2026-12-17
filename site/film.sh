#!/usr/bin/env bash
# Makes the front page's film from a recording: film.mp4, film-small.mp4 for
# phones, film.jpg (its first frame, the still) and film.txt (the still's alt
# text). Upload the four as assets of the release site-media; CI puts them in
# the site. Needs ffmpeg.
#   site/film.sh tokyo.mp4 "Three aircraft drawn in text characters over Tokyo at dusk" [OUT_DIR]
set -euo pipefail
in=$1 alt=$2 out=${3:-target/film}
mkdir -p "$out"
ffmpeg -v error -y -i "$in" -an -c:v copy -movflags +faststart "$out/film.mp4"
ffmpeg -v error -y -i "$in" -an -vf scale=640:-2 -c:v libx264 -crf 32 -preset slow -pix_fmt yuv420p -movflags +faststart "$out/film-small.mp4"
ffmpeg -v error -y -i "$in" -frames:v 1 -q:v 6 "$out/film.jpg"
printf '%s\n' "$alt" > "$out/film.txt"
ls -l "$out"
