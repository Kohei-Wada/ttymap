# Usage

## Interactive

```bash
ttymap                                       # default position
ttymap --lat 35.68 --lon 139.76 --zoom 10    # Tokyo
ttymap --style bright                        # bright theme
ttymap --no-ui                               # map without always-on UI chrome
ttymap -c 'require("plugin.bookmark").open("home")'   # at the bookmark "home"
```

`-c` runs Lua once `init.lua` is done. See [configuration.md](configuration.md#lua-from-the-command-line).

Colors, the 3D view's sky and every option: [configuration.md](configuration.md).
For "jump to my current location", run *Jump to here* from the `:` palette: it looks up where you are from your IP address and flies there.

## Keys

Press `?` for the keys of the focused window, the plugins and the map.

Map keys. Rebind them by action name in `init.lua` (see [configuration.md](configuration.md#keys)):

| Keys | Action | What it does |
| --- | --- | --- |
| `h` `j` `k` `l` / arrow keys | `pan_left` `pan_down` `pan_up` `pan_right` | Pan |
| `b` / `w` | `pan_left_fast` / `pan_right_fast` | Pan ten steps left / right |
| `C-u` / `C-d` | `pan_up_half` / `pan_down_half` | Pan half a screen up / down |
| `a` `+` / `z` `-` | `zoom_in` / `zoom_out` | Zoom in / out |
| `gg` | `zoom_to_world` | Zoom out to the whole world (the action has no key of its own; `gg` always works) |
| `0` | `reset_position` | Back to the start position |
| `3` | `toggle_3d` | Enter or leave the 3D view (buildings at their heights) |
| `<` / `>` | `rotate_left` / `rotate_right` | Turn the map, flat or 3D |
| `n` | `north_up` | Turn back to north up |
| `(` / `)` | `pitch_up` / `pitch_down` | Pitch the 3D camera up, toward the horizon / down, toward straight down |
| `\` | `toggle_windows` | Hide or show the windows |
| `q` | `quit` | Quit |
| | `restart_engine` | Restart the map engine (also in the `:` palette) |
| mouse drag / scroll | | Pan / zoom |
| right drag or Ctrl + left drag | | Turn the map; in 3D also tilt it |

Keys from the bundled plugins ([plugins.md](plugins.md)), rebound by their id the same way:

| Keys | Id | What it does |
| --- | --- | --- |
| `:` | | Command palette |
| `/` | `find` | Find a place among the names on screen, without the network; each listed in its map color with what it is |
| `s` | `search` | Search the world (Nominatim); each hit with what it is, in its map color |
| `?` | `help` | Help: the keys of the focused window, then those of plugins and the map |
| `m` | `bookmark` | Bookmarks |
| `c` | `center` | Crosshair at the map center |
| `i` | `wiki` | Wikipedia articles nearby (⬇) |
| `f` | `tps` | Fly over the 3D map (⬇): the airliner, the fighter or the drone, chosen with *Fly* in the `:` palette. In flight the map keys fly it, `<` `>` `(` `)` and a mouse drag look around, the wheel moves the camera. See [Flight](plugins.md#flight-tps) |
| | `sky` | *Sky* in the `:` palette: hold the 3D view's [sky](configuration.md#sky) at a time of day, or turn it off |

## Headless snapshot

```bash
ttymap snap --lat 35.68 --lon 139.76 --zoom 12               # → stdout
ttymap snap --lat 35.68 --lon 139.76 --zoom 12 -o tokyo.ans  # → file
```

`--heading DEG` turns the flat map to face DEG degrees clockwise from north; `--3d HEADING,PITCH` draws in 3D. `--time 2026-12-16T16:40+09:00` (or `Z` for UTC) draws the 3D view's [sky](configuration.md#sky) for that moment, so a still can be drawn again the same; `--time 16:40` takes that solar time at the map's center, today, and `--time evening` (or `morning`, `noon`, `night`) that look of the sky. `--time` draws the sky even where `ttymap.opt.render.sky = false`. `snap` emits raw xterm-256 ANSI (24-bit for `"#rrggbb"` [colors](configuration.md#colors) where the terminal draws them); `cat` the file in any compatible terminal or pipe to `less -R`.

`snap` waits until the tiles in view have loaded or `--timeout-ms` (default 10000) runs out. It always writes the frame it drew, but exits 1 when that frame is incomplete: a map tile in view, or with `--3d` and terrain on an elevation tile, had not loaded because its fetch failed after retries or the timeout ran out. stderr then lists the missing tiles and the last fetch error. A tile the source does not have (HTTP 404) is drawn empty and does not count. Tiles in the disk cache need no network, so `snap` of a cached view succeeds offline.

## Outside services

Every request carries the User-Agent `ttymap/<version> (https://github.com/Kohei-Wada/ttymap)` and no account or key, except your own OpenSky credentials if you set them.

| Service | When | What is sent | To stop it |
| --- | --- | --- | --- |
| OpenFreeMap (map tiles) | each view not in the disk cache | tile numbers | none; a cached view needs no network |
| GitHub release asset (sea borders for zooms 0–3) | once, the first time the world is in view | nothing else | none |
| AWS Terrain Tiles (elevation) | in the 3D view | tile numbers | `ttymap.opt.render.terrain = false` |
| GitHub (`git fetch` of the bundled plugins) | at start, after an install or update | what git sends | `plugins = {}` ([configuration.md](configuration.md#choosing-plugins)) |
| ipapi.co (your place from your IP) | at start, then at most once a day; *Jump to here* | your IP address | none (`require("ttymap.here").endpoint` points it elsewhere after the first start) |
| Nominatim (place name for the info window) | while the map moves, at most every 5 s | the map's center | `ttymap --no-ui` |
| Nominatim, then Photon (search) | `s` and `ttymap ctl goto NAME` | your query and the area in view | don't search |
| Nominatim (bookmark name) | when you add a bookmark | its place | don't add one |
| OpenSky, USGS, CelesTrak, Wikipedia, geo.crox.net | only while that plugin's window is open or its command runs | the area in view (OpenSky, Wikipedia), satellite numbers (CelesTrak), a date (geo.crox.net, plain HTTP) | close it, or leave it out of `plugins` |

Map and elevation tiles are kept in the cache directory, within `ttymap.opt.cache.disk_mb` ([configuration.md](configuration.md)).

## Proxy

All of ttymap's HTTP (map tiles, terrain, and plugin requests such as search, Wikipedia and `here`) honors the standard proxy environment variables:

```bash
ALL_PROXY=socks5h://127.0.0.1:1080 ttymap      # SOCKS5, host names resolved by the proxy
ALL_PROXY=socks5://127.0.0.1:1080 ttymap       # SOCKS5, host names resolved locally
HTTPS_PROXY=http://proxy.example:3128 ttymap   # HTTP proxy for https:// URLs
```

| Variable | Used for |
| --- | --- |
| `HTTPS_PROXY` | `https://` URLs (every built-in source) |
| `HTTP_PROXY` | `http://` URLs |
| `ALL_PROXY` | both, when the specific one is unset |
| `NO_PROXY` | comma-separated hosts, domains or IP ranges reached directly |

Lowercase names work too; the uppercase one wins when both are set. Use `socks5h://` so DNS lookups also go through the proxy. If the proxy is down, requests fail; they don't fall back to a direct connection.

[Plugins from git repositories](configuration.md#plugins-from-git-repositories) are fetched by `git`, which has its own proxy settings (`http.proxy` in `git config`).

## External control (Unix only, opt-in)

`ttymap --listen` takes requests on a Unix socket (mode `0600`), and `ttymap ctl` sends them. A script or an AI agent can drive the map this way and read back what is on screen.

```bash
ttymap --listen                     # $TTYMAP_LISTEN, else $XDG_RUNTIME_DIR/ttymap.sock (or --listen PATH)

ttymap ctl goto Tokyo Tower --zoom 15.5 --mode 3d --pitch 60
ttymap ctl turn 360                 # clockwise; any amount
ttymap ctl screen --png -o view.png
ttymap ctl screen --json            # text + place names with cell and lon/lat
ttymap ctl say "伊勢神宮 内宮" --for 6  # a caption, for a tour to narrate
```

`ttymap ctl` finds the socket the way `--listen` does (`--socket PATH`, then `TTYMAP_LISTEN`, then `$XDG_RUNTIME_DIR/ttymap.sock`). `TTYMAP_LISTEN` only names the socket: ttymap listens only with `--listen`. Each command prints one line of JSON on stdout (`screen` and `methods` print text without `--json`, and `screen --png -o -` the PNG); an error goes to stderr with exit status 1. `--timeout SECONDS` (default 120) bounds the wait for each reply.

| Command | What it does |
| --- | --- |
| `state` | The camera (`lon`, `lat`, `zoom`, `heading`, `pitch`, `mode`), who drives it (`driver`: `user`, `flight`, or `follow` for a plugin following something, such as the `tps` chase camera), the size in cells, and whether the view is still moving (`easing`: a flight, or heading and pitch easing), drawn from the current camera (`drawn`), and how many tiles its frame is missing (`missing`). |
| `stats` | Lua time per frame, in ms: `total` and each `on_tick` subscriber as in [`tick_stats()`](plugin-api.md#notifications-logs-and-costs), and `plugins`, each with its mean, p95 and max over its last 300 frames, the marks, lines and models it drew per frame and their bytes to the renderer, and its time by kind of callback (`parts`). `frames` is the map frames drawn in the last second (`fps`) and the engine's time to draw them (`render_avg_ms`, `render_max_ms`). |
| `goto LON LAT` / `goto NAME...` | Fly there. A name is looked up with Nominatim, and with Photon too when no Nominatim hit has a name, in any language, containing it. Among places named alike, those near the view come first, nearest first, unless one far away is much better known (Mount Fuji, not a New York restaurant of that name); `found` in the output says which place it took, so check it. `--zoom`, `--heading`, `--pitch`, `--mode 2d\|3d` set the rest of the camera. |
| `view 2d\|3d` | Flat map or 3D view. |
| `turn DEG` | Turn clockwise by `DEG`, any amount (`turn 360` makes a full turn, `turn -90` a quarter turn left). |
| `pitch DEG` | Tilt the 3D camera (0 looks straight down). |
| `zoom Z` | Zoom to `Z`. |
| `wait` | Return once the camera rests (no flight or following plugin moves it) and its frame has every tile, or no new frame has come for `--quiet-ms` (default 2000; a tile that fails to load never comes). Gives up after `--timeout-ms` (default 30000). |
| `screen` | The screen as text. `--json` adds `labels`: the place names the map drew that are still on screen, each with `text`, `col`, `row`, `lon`, `lat`. `--png -o PATH` writes a picture of the screen instead (8x16 pixels a cell; `-o -` for stdout) and prints the rest as JSON. |
| `say TEXT...` | Show `TEXT` as a caption centred near the bottom of the map, flat or 3D, in place of the caption before. Long text wraps to two lines and ends in `...` past that. `--for S` takes it away after `S` seconds; without it, it stays until the next `say`. `say --clear` takes it away now. |
| `send JSON` | Run a `UserCommand` (the `command` method below). |
| `methods` | The methods the running app answers, each with its params and what it does; `--json` prints the reply as is. |
| `lua CODE` | Run Lua in the app and print what it returns. Off unless ttymap was started with `--listen-lua`: it runs any code, `ttymap.process` included, for whoever can reach the socket. |
| `call METHOD [JSON]` | Send any request. |

The moves (`goto`, `view`, `turn`, `pitch`, `zoom`) return once the flight ends and the view has settled, and print what `state` prints then (plus `found` for a `goto` by name); `--no-wait` returns when the flight ends, with the camera it reached, `--duration S` sets how long it takes (a `goto` without it takes longer the farther it goes, zooming out on the way). Panning or zooming during a flight ends it with `flight interrupted`, and so does turning or tilting when the flight turns or tilts; turning a flight that only pans just turns it.

A tour is a script of moves and captions. `set -e` stops it when you take the map back by hand:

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

One JSON object per line, both ways. A request has a `method`, optional `params`, and an `id` that comes back in its reply:

```text
→ {"id":1,"method":"state","params":{}}
← {"id":1,"result":{"cols":160,"driver":"user","drawn":true,"easing":false,"heading":0.0,"lat":35.68,"lon":139.76,"missing":0,"mode":"2d","pitch":0.0,"rows":48,"zoom":12.0}}
→ {"id":2,"method":"nope"}
← {"error":{"message":"unknown method \"nope\""},"id":2}
```

Requests on one connection are answered in order. A line that is not JSON gets an error reply with `"id":null`; one without a string `method` gets an error reply with its own `id`. `ttymap ctl methods` lists every method; the `methods` method answers the same as `[{"name","doc","params"}]`, where each param maps to its type: `number`, `integer`, `string`, `boolean`, `any`, or a choice of strings such as `"2d"|"3d"`, optional when it ends in `?`. The app checks each request against these before running it: an unknown method or param, a param of the wrong type, or a missing one is an error.

The built-in methods are `state`, `stats`, `wait` (`quiet_ms`, `timeout_ms`), `screen` (`format`: `"text"` or `"png"`; a PNG comes base64-encoded in `png`, with its `width` and `height`), `command` (a `UserCommand`, below), `lua` (`code`) and `methods`. The others come from Lua handlers registered with [`ttymap.ctl.handle`](plugin-api.md#the-control-socket); the bundled `ttymap.ctl` lib adds `camera` (`lon`, `lat`, `zoom`, `heading`, `turn`, `pitch`, `mode`, `duration`), `goto` (the same, or `query`) and `say` (`text`, `seconds`; no or empty `text` clears the caption). A method that takes `wait`, as `camera` and `goto` do, answers with `wait: true` only once the view has settled, as `wait` would, adding the fields of its own answer that `state` lacks (`goto`'s `found`).

`command` runs a `UserCommand`, shaped like the internal enum (`ttymap-shared/src/command.rs`, `type` and `args`); that shape may still change between releases:

```text
→ {"id":3,"method":"command","params":{"type":"Map","args":"PanLeft"}}
→ {"id":4,"method":"command","params":{"type":"Map","args":{"ZoomBy":1}}}
→ {"id":5,"method":"command","params":{"type":"SetTheme","args":"Bright"}}
```
