#!/usr/bin/env bash
# Makes one of the pages' films from a recording: NAME.mp4, NAME-small.mp4 for
# phones, NAME.jpg (the still: the frame at POSTER_AT seconds, the first by
# default) and NAME.txt (the still's alt text). NAME is a page's data-name, such
# as film-iss. Upload the four as assets of the release site-media; CI puts them
# in the site. Needs ffmpeg.
#   site/film.sh iss.mp4 film-iss "The shuttle beside the space station" [OUT_DIR [POSTER_AT]]
set -euo pipefail
in=$1 name=$2 alt=$3 out=${4:-target/film} at=${5:-0}
mkdir -p "$out"
ffmpeg -v error -y -i "$in" -an -c:v copy -movflags +faststart "$out/$name.mp4"
ffmpeg -v error -y -i "$in" -an -vf scale=640:-2 -c:v libx264 -crf 32 -preset slow -pix_fmt yuv420p -movflags +faststart "$out/$name-small.mp4"
ffmpeg -v error -y -ss "$at" -i "$in" -frames:v 1 -q:v 6 "$out/$name.jpg"
printf '%s\n' "$alt" > "$out/$name.txt"
ls -l "$out"/"$name"*
