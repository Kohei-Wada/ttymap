#!/usr/bin/env bash
# Takes the front page's pictures in site/img, and the docs' in docs/img, from a running
# ttymap: ./site/shots.sh [OUT_DIR [DOCS_DIR]]
# Needs tmux, and the network for tiles. Builds the release binary first.
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
out=${1:-$root/site/img}
docs=${2:-$root/docs/img}
work=$(mktemp -d)
trap 'tmux -L ttymap-shots kill-server 2>/dev/null || true; rm -rf "$work"' EXIT
# One cache for every run, so that a plugin's disk-cached data (the satellites' orbits from
# CelesTrak, which blocks an address that asks too often) is fetched once, not each run.
cache=${SHOTS_CACHE:-$root/target/shots-cache}
mkdir -p "$out" "$cache" "$work"/{config/ttymap,data,state,run,runtime/lua/plugin,bare/lua/plugin}

cargo build --release --manifest-path "$root/Cargo.toml" -q
bin=$root/target/release/ttymap
sock=$work/run/ttymap.sock

cat > "$work/config/ttymap/init.lua" <<'LUA'
ttymap.opt.render.language = "en"
ttymap.opt.render.sky = "evening"
-- Wide enough that no line of the satellite window wraps.
ttymap.opt.runtime.window_width = 46
-- Aircraft from a box about the size of the live picture's view, so that the list names
-- the ones in it.
require("ttymap.pack").setup({
    { "Kohei-Wada/ttymap", opts = { aircraft = { bbox_half_deg = 7 } } },
})
LUA
# The info window without the cursor, which is off the map, without the distance from the
# machine taking the pictures, and without the solar time of the moment they are taken,
# which would not match the evening sky held above.
sed -e '/-- "from here"/,/frame:text_anchored("top-right", 9, from_here_line, "body")/d' \
  -e '/local clon, clat = frame:cursor()/,/frame:text_anchored("top-right", 1, cursor_line, "body")/d' \
  -e '/frame:text_anchored("top-right", 6,/,/solar_time(lon)), "body")/d' \
  "$root/runtime/lua/plugin/info.lua" > "$work/runtime/lua/plugin/info.lua"
! grep -q 'from_here\|solar:\|cursor:' "$work/runtime/lua/plugin/info.lua" || { echo "shots.sh: info.lua changed; fix the sed" >&2; exit 1; }
# The front page's view goes on without a seam into the page's sky: no info window over it.
echo 'return' > "$work/bare/lua/plugin/info.lua"
runtime=$work/runtime

ctl() { "$bin" ctl --socket "$sock" "$@"; }

start() { # COLS ROWS ARGS...
  local cols=$1 rows=$2; shift 2
  if tmux -L ttymap-shots kill-server 2>/dev/null; then sleep 1; fi
  rm -f "$sock"
  tmux -L ttymap-shots -f /dev/null new-session -d -x "$cols" -y "$rows" \
    env XDG_CONFIG_HOME="$work/config" XDG_DATA_HOME="$work/data" XDG_CACHE_HOME="$cache" \
    XDG_STATE_HOME="$work/state" XDG_RUNTIME_DIR="$work/run" TTYMAP_RUNTIME="$runtime" \
    TERM=xterm-256color COLORTERM=truecolor "$bin" --listen "$sock" "$@"
  for _ in $(seq 60); do [ -S "$sock" ] && return; sleep 0.5; done
  echo "shots.sh: ttymap did not start" >&2; exit 1
}
keys() { tmux -L ttymap-shots send-keys "$@"; }
# A view in flight never settles: `shot NAME moving` takes it as it is.
shot() {
  [ "${2:-}" = moving ] || ctl wait --quiet-ms 3000 > /dev/null
  ctl screen --png -o "$out/$1.png" > /dev/null
  ctl screen --json | python3 -c '
import json, re, sys
names = [l["text"] for l in json.load(sys.stdin)["labels"] if re.search("[\u3000-\u9fff\uac00-\ud7af]", l["text"])]
if names: print("shots.sh: " + sys.argv[1] + " has names in no Latin script: " + ", ".join(names), file=sys.stderr)
' "$1"
  echo "$out/$1.png"
}
camera() { ctl call camera "$1" > /dev/null; }
palette() { keys :; sleep 0.5; keys -l "$1"; sleep 0.5; }
# 40 by 18 cells of a picture from X Y, magnified twice with the cell grid drawn over it.
magnify() { # IN OUT X Y
  python3 - "$@" <<'PY'
import sys
from PIL import Image, ImageDraw
x, y, cols, rows, k = int(sys.argv[3]), int(sys.argv[4]), 40, 18, 2
im = Image.open(sys.argv[1]).convert("RGB").crop((x, y, x + cols * 16, y + rows * 32))
im = im.resize((im.width * k, im.height * k), Image.NEAREST)
d = ImageDraw.Draw(im)
for c in range(1, cols):
    d.line([(c * 16 * k, 0), (c * 16 * k, im.height)], fill=(70, 82, 120))
for r in range(1, rows):
    d.line([(0, r * 32 * k), (im.width, r * 32 * k)], fill=(70, 82, 120))
im.save(sys.argv[2], optimize=True)
PY
}

# The front page's view: an airliner from behind over Tokyo, flying north-west from Shibaura,
# the camera one step closer so that the airliner fills the middle.
runtime=$work/bare
start 240 68 --lat 35.625 --lon 139.765 --zoom 14
camera '{"lon":139.765,"lat":35.625,"zoom":14,"mode":"3d","heading":330,"pitch":70,"wait":true}'
keys f; sleep 12
keys a; sleep 2
shot view moving
# The close-up: 40 by 18 cells of it, the wingtip, two names and the dials.
magnify "$out/view.png" "$out/closeup.png" 3184 1536

# The 2D close-up: the flat map of Kanda, Tokyo, without the info window; 40 by 18 cells east
# of the station, three names, streets and blocks.
start 240 68 --lat 35.6925 --lon 139.7690 --zoom 15.5
shot map
magnify "$out/map.png" "$out/closeup-map.png" 2576 1040
rm "$out/map.png"
runtime=$work/runtime

# 3: Mt. Fuji from Fujikawaguchiko.
start 192 54 --lat 35.50 --lon 138.765 --zoom 13.6
camera '{"lon":138.765,"lat":35.50,"zoom":13.6,"mode":"3d","heading":200,"pitch":78,"wait":true}'
sleep 6
shot tilt

# f: the fighter over Tokyo Bay, close behind and banking left toward the city, so that its
# shape reads at the 640 px the page shows it at.
start 192 54 --lat 35.56 --lon 139.83 --zoom 13
camera '{"lon":139.83,"lat":35.56,"zoom":13,"mode":"3d","heading":340,"pitch":70,"wait":true}'
palette Fly; keys Enter; sleep 0.5; keys Down; sleep 0.3; keys Enter; sleep 10
keys a; sleep 1; keys h; sleep 1
shot fly moving

# Live aircraft over Korea and western Japan on the flat map, at a zoom that draws no roads
# yet, so that the arrows read as traffic. A smaller terminal, so that they and the list read
# at the 640 px the page shows it at. The traffic is what OpenSky has at the time: the busiest
# in the daytime there.
start 120 34 --lat 36.2 --lon 129.8 --zoom 4.6 -c 'ttymap.opt.runtime.window_width = 34'
palette "Toggle aircraft"; keys Enter; sleep 25
shot live

# :: the palette over Kyoto, with the Wikipedia articles around it on: one query, no satellites.
start 120 34 --lat 35.0116 --lon 135.768 --zoom 14 -c 'ttymap.opt.runtime.window_width = 34'
palette "Toggle wiki"; keys Enter; sleep 12
palette toggle; sleep 1
shot palette

# The docs show two of them at the top of the 3D view's page and the flight's.
mkdir -p "$docs"
cp "$out/tilt.png" "$docs/3d-view.png"
cp "$out/fly.png" "$docs/flight.png"
