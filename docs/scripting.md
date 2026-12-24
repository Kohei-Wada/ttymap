# Scripting

Draw a frame without a terminal with `ttymap snap`, make a film of a
session with `ttymap --record` and `ttymap replay`, or drive a running
ttymap from a script with `ttymap ctl`. `ttymap --headless` runs the
whole app without a terminal.

## Headless snapshot

```bash
ttymap snap --lat 35.68 --lon 139.76 --zoom 12               # → stdout
ttymap snap --lat 35.68 --lon 139.76 --zoom 12 -o tokyo.ans  # → file
```

| Flag | What it does |
| --- | --- |
| `--heading DEG` | Turn the flat map to face `DEG` degrees clockwise from north |
| `--3d HEADING,PITCH` | Draw in 3D |
| `--time 2026-12-16T16:40+09:00` | Draw the 3D view's [sky](configuration.md#sky) for that moment (`Z` for UTC), so a still can be drawn again the same |
| `--time 16:40` | That solar time at the map's center, today |
| `--time evening` | That look of the sky (or `morning`, `noon`, `night`) |
| `--timeout-ms MS` | How long to wait for the tiles in view (default 10000) |

`--time` draws the sky even where `ttymap.opt.render.sky = false`.
`snap` writes raw xterm-256 ANSI, 24-bit for `"#rrggbb"`
[colors](configuration.md#colors) where the terminal draws them; `cat`
the file or pipe it to `less -R`.

`snap` always writes the frame it drew, but exits 1 when that frame is
incomplete: a map tile in view, or with `--3d` and terrain an elevation
tile, did not load because its fetch failed twice or the timeout ran out.
stderr then lists the missing tiles and the last fetch error.

A tile the
source does not have (HTTP 404) is drawn empty and does not count. Tiles
in the disk cache need no network, so `snap` of a cached view works
offline.

## Record and replay

```bash
ttymap --record flight.jsonl                     # use ttymap as usual, then quit
ttymap replay flight.jsonl -o frames/            # frames/000000.png, 000001.png, …
ttymap replay flight.jsonl -o flight.mp4         # a video, with ffmpeg
```

`--record FILE` writes every command ttymap sends its map engine, with
its time, as JSON lines. Beside them it writes what ttymap draws over the
map: windows, captions, the flight's dials, the minimap, plugins' text
and marks. Each frame writes only the cells that changed.

A minute of flight with the dials, the minimap and a caption came to
about 3 MB. Of that, 2.2 MB were engine commands and 0.8 MB cells over
the map (400 KB gzipped in all). **A recording holds every place the camera went and
everything on screen**, so think before you share one. It does not hold
the tile cache's path.

`replay` draws the recording's map at a fixed rate of its time, as fast
as the engine draws, often faster than the session took. Over each frame
it lays what was drawn over the map at that time. Each frame waits
for every tile it can get. A frame is a PNG as `ctl screen --png` draws
it. With `--size` other than the recording's, the cells over the map
stay where they were drawn, cut at the frame's edge.

| Flag | What it does |
| --- | --- |
| `-o PATH` | A directory for numbered PNGs, or a `.mp4`, `.mkv`, `.mov` or `.webm` file made with ffmpeg |
| `--fps N` | Frames per second of the recording's time (default 30) |
| `--size COLSxROWS` | Frame size in cells (default: the recording's) |
| `--timeout-ms MS` | How long one frame waits for its tiles (default 30000) |

Like `snap`, `replay` exits 1 when a frame was drawn without a tile.
A recording is read only by a ttymap of the same engine protocol
version; another one is refused with both versions named. A recording
made before ttymap kept the cells over the map replays the map alone,
and `replay` says so.

## Headless

`ttymap --headless` runs the app without a terminal: Lua, plugins and
the windows as usual, but nothing is drawn to a terminal and no keys are
read. Drive it with `--listen` and `ttymap ctl`. `ctl screen` answers as
it would in a terminal of that size, and `--record` records it.

```bash
ttymap --headless --size 160x45 --listen --record tokyo.jsonl &
ttymap ctl goto 139.7671 35.6812 --zoom 15 --mode 3d --pitch 60
ttymap ctl screen --png -o view.png
ttymap ctl send '{"type":"Quit"}'
ttymap replay tokyo.jsonl -o tokyo.mp4
```

`--size COLSxROWS` sets the screen (default `80x24`). It runs on the
wall clock, as the app in a terminal does. Colors are 24-bit unless
`COLORTERM` is set: then they follow it as in a terminal
(`COLORTERM=256color` for 256 colors). `ttymap.opt.render.truecolor`
overrides both.

### A film in CI

`.github/workflows/film.yml` makes a film without a terminal and keeps
it as the run's artifact. Without a recording it flies `films/tokyo.sh`
headless and records that.

To film a flight of your own:

1. Fly it in your terminal with `ttymap --record flight.jsonl` and quit.
2. `gzip -9 flight.jsonl` and commit it as `films/NAME.jsonl.gz`.
   Gzipped, git treats it as a binary file and the checkout is a
   quarter of the size; git's own store is about the same size either
   way. A plain `.jsonl` works too.
3. Push it, then run
   `gh workflow run film.yml --ref BRANCH -f recording=films/NAME.jsonl.gz`.
4. `gh run watch`, then `gh run download RUN -n film-NAME` gives
   `NAME.mp4` (or the run's page under *Artifacts*).

The run replays the recording with the cells drawn over the map, at
the recording's size. It fails when the recording's engine protocol or
format is not the one this ttymap records: record the flight again.

## The control socket

Unix only, and off unless asked for: `ttymap --listen` takes requests on
a Unix socket (mode `0600`), and `ttymap ctl` sends them. A script or an
AI agent can drive the map this way and read back what is on screen.

```bash
ttymap --listen                     # $TTYMAP_LISTEN, else $XDG_RUNTIME_DIR/ttymap.sock (or --listen PATH)

ttymap ctl goto Tokyo Tower --zoom 15.5 --mode 3d --pitch 60
ttymap ctl turn 360                 # clockwise; any amount
ttymap ctl screen --png -o view.png
ttymap ctl screen --json            # text + place names with cell and lon/lat
ttymap ctl say "伊勢神宮 内宮" --for 6  # a caption, for a tour to narrate
```

`ttymap ctl` finds the socket as `--listen` does (`--socket PATH`, then
`TTYMAP_LISTEN`, then `$XDG_RUNTIME_DIR/ttymap.sock`). `TTYMAP_LISTEN`
only names the socket: ttymap listens only with `--listen`. Each command
prints one line of JSON on stdout (`screen` and `methods` print text
without `--json`, and `screen --png -o -` the PNG); an error goes to
stderr with exit status 1. `--timeout SECONDS` (default 120) bounds the
wait for each reply.

| Command | What it does |
| --- | --- |
| `state` | The camera (`lon`, `lat`, `zoom`, `heading`, `pitch`, `mode`), who drives it (`driver`: `user`, `flight`, or `follow` for a plugin following something, such as the `tps` chase camera), the size in cells, whether the view is still moving (`easing`: a flight, or heading and pitch easing), drawn from the current camera (`drawn`), and how many tiles its frame is missing (`missing`). |
| `stats` | Lua time per frame, in ms: `total` and each `on_tick` subscriber as in [`tick_stats()`](plugin-host.md#notifications-logs-and-costs), and `plugins`, each with its mean, p95 and max over its last 300 frames, the marks, lines and models it drew per frame and their bytes to the renderer, and its time by kind of callback (`parts`). `frames` is the map frames drawn in the last second (`fps`) and the engine's time to draw them (`render_avg_ms`, `render_max_ms`). |
| `goto LON LAT` / `goto NAME...` | Fly there. A name or an address is looked up with Nominatim, and with Photon too when no Nominatim hit has a name, in any language, containing it; Photon's hits so named, or at that house number on that street, come first. A Japanese address (kana or kanji and a digit; full-width digits count) is also looked up with GSI's address search (国土地理院), whose hits come next. A hit both services give is listed once. Among places named alike, those near the view come first, nearest first, unless one far away is much better known (Mount Fuji, not a New York restaurant of that name). Names come in the [label language](configuration.md); `found` in the output says which place it took, so check it. `--zoom`, `--heading`, `--pitch`, `--mode 2d\|3d` set the rest of the camera. |
| `view 2d\|3d` | Flat map or 3D view. |
| `turn DEG` | Turn clockwise by `DEG`, any amount (`turn 360` makes a full turn, `turn -90` a quarter turn left). |
| `pitch DEG` | Tilt the 3D camera (0 looks straight down). |
| `zoom Z` | Zoom to `Z`. |
| `wait` | Return once the camera rests (no flight or following plugin moves it) and its frame has every tile, or no new frame has come for `--quiet-ms` (default 2000; a tile that fails to load never comes). Gives up after `--timeout-ms` (default 30000). |
| `screen` | The screen as text, once the map has been drawn whole with every tile it can get in 30 s. `--json` adds `labels`: the place names the map drew that are still on screen, each with `text`, `col`, `row`, `lon`, `lat`. `--png -o PATH` writes a picture of the screen instead (16x32 pixels a cell; `-o -` for stdout) and prints the rest as JSON. |
| `say TEXT...` | Show `TEXT` as a caption centred near the bottom of the map, flat or 3D, in place of the caption before. Long text wraps to two lines and ends in `...` past that. `--for S` takes it away after `S` seconds; without it, it stays until the next `say`. `say --clear` takes it away now. |
| `send JSON` | Run a `UserCommand` (the `command` method below). |
| `methods` | The methods the running app answers, each with its params and what it does; `--json` prints the reply as is. |
| `lua CODE` | Run Lua in the app and print what it returns. Off unless ttymap was started with `--listen-lua`: it runs any code, `ttymap.process` included, for whoever can reach the socket. |
| `call METHOD [JSON]` | Send any request. |

The moves (`goto`, `view`, `turn`, `pitch`, `zoom`) return once the
flight ends and the view has settled, and print what `state` prints then
(plus `found` for a `goto` by name). `--no-wait` returns when the flight
ends, with the camera it reached.

`--duration S` sets how long it takes;
without it a `goto` takes longer the farther it goes, zooming out on the
way. Panning or zooming during a flight ends it with
`flight interrupted`, and so does turning or tilting when the flight
turns or tilts; turning a flight that only pans just turns it.

A tour is a script of moves and captions. `set -e` stops it when you
take the map back by hand:

```bash
#!/bin/sh
set -e
for stop in "Tokyo Tower" "Kiyomizu-dera" "Itsukushima Shrine"; do
    ttymap ctl goto "$stop" --zoom 15 --mode 3d --pitch 60
    ttymap ctl say "$stop" --for 5
    sleep 5
done
```

### Protocol

One JSON object per line, both ways. A request has a `method`, optional
`params`, and an `id` that comes back in its reply:

```text
→ {"id":1,"method":"state","params":{}}
← {"id":1,"result":{"cols":160,"driver":"user","drawn":true,"easing":false,"heading":0.0,"lat":35.68,"lon":139.76,"missing":0,"mode":"2d","pitch":0.0,"rows":48,"zoom":12.0}}
→ {"id":2,"method":"nope"}
← {"error":{"message":"unknown method \"nope\""},"id":2}
```

Requests on one connection are answered in order. A line that is not
JSON gets an error reply with `"id":null`; one without a string `method`
gets an error reply with its own `id`.

The `methods` method answers
`[{"name","doc","params"}]`, where each param maps to its type:
`number`, `integer`, `string`, `boolean`, `any`, or a choice of strings
such as `"2d"|"3d"`, optional when it ends in `?`. The app checks each
request against these before running it: an unknown method or param, a
param of the wrong type, or a missing one is an error.

| Method | Params |
| --- | --- |
| `state`, `stats`, `methods` | none |
| `wait` | `quiet_ms`, `timeout_ms` |
| `screen` | `format`: `"text"` or `"png"`; a PNG comes base64-encoded in `png`, with its `width` and `height` |
| `command` | a `UserCommand` (below) |
| `lua` | `code` |
| `camera` | `lon`, `lat`, `zoom`, `heading`, `turn`, `pitch`, `mode`, `duration` (from the bundled `ttymap.ctl` lib) |
| `goto` | the same as `camera`, or `query` (`ttymap.ctl`) |
| `say` | `text`, `seconds`; no or empty `text` clears the caption (`ttymap.ctl`) |

Plugins add methods with
[`ttymap.ctl.handle`](plugin-host.md#the-control-socket). The flight adds
`aircraft`, `aircraft_add`, `aircraft_remove`, `stick` and `wall`, to fly
more aircraft: [Flown from outside](flight-outside.md). A method that
takes `wait`, as `camera` and `goto` do, answers with `wait: true` only
once the view has settled, as `wait` would, adding the fields of its own
answer that `state` lacks (`goto`'s `found`).

`command` runs a `UserCommand`, shaped like the internal enum
(`ttymap-shared/src/command.rs`, `type` and `args`); that shape may
still change between releases:

```text
→ {"id":3,"method":"command","params":{"type":"Map","args":"PanLeft"}}
→ {"id":4,"method":"command","params":{"type":"Map","args":{"ZoomBy":1}}}
→ {"id":5,"method":"command","params":{"type":"SetTheme","args":"Bright"}}
```
