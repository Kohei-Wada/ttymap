# Usage

## Interactive

```bash
ttymap                                       # default position
ttymap --lat 35.68 --lon 139.76 --zoom 10    # Tokyo
ttymap --style bright                        # bright theme
ttymap --no-ui                               # map without always-on UI chrome
ttymap -c 'require("plugin.bookmark").open("home")'   # at the bookmark "home"
```

`-c` runs Lua once `init.lua` is done ([Lua from the command line](configuration.md#lua-from-the-command-line)).
Colors, the 3D view's sky and every option are in [Configuration](configuration.md).
*Jump to here* in the `:` palette looks up where you are from your IP address and flies there.

## Keys

Press `?` for help. Each start says so until you have.

Map keys, rebound by action name in `init.lua` ([Keys](configuration.md#keys)):

| Keys | Action | What it does |
| --- | --- | --- |
| `h` `j` `k` `l` / arrow keys | `pan_left` `pan_down` `pan_up` `pan_right` | Pan |
| `b` / `w` | `pan_left_fast` / `pan_right_fast` | Pan ten steps left / right |
| `C-u` / `C-d` | `pan_up_half` / `pan_down_half` | Pan half a screen up / down |
| `a` `+` / `z` `-` | `zoom_in` / `zoom_out` | Zoom in / out |
| `gg` | `zoom_to_world` | Zoom out to the whole world (the action has no key; `gg` always works) |
| `0` | `reset_position` | Back to the start position |
| `3` | `toggle_3d` | Enter or leave the [3D view](3d-view.md) |
| `<` / `>` | `rotate_left` / `rotate_right` | Turn the map, flat or 3D |
| `n` | `north_up` | Turn back to north up |
| `(` / `)` | `pitch_up` / `pitch_down` | Tilt the 3D camera toward the horizon / toward straight down |
| `\` | `toggle_windows` | Hide or show the windows |
| `q` | `quit` | Quit |
| | `restart_engine` | Restart the map engine (`:` palette too) |
| | `restart_ttymap` | Start ttymap again, same arguments and view, to load changed plugins, `init.lua` or binary (`:` palette too; not on Windows, `--headless`, `--record`) |
| mouse drag / scroll | | Pan / zoom |
| right drag or Ctrl + left drag | | Turn the map; in 3D also tilt it |

Keys of the [bundled plugins](plugins.md), rebound by id the same way:

| Keys | Id | What it does |
| --- | --- | --- |
| `:` | | Command palette |
| `/` | `find` | Find a place among the names on screen, without the network |
| `s` | `search` | Search the world (Nominatim) |
| `?` | `help` | Help: the keys of the focused window, plugins and map, and a link here |
| `m` | `bookmark` | Bookmarks |
| `M` | `minimap` | Show or hide the 3D view's [minimap](3d-view.md#minimap) |
| `c` | `center` | Crosshair at the map center |
| `i` | `wiki` | Wikipedia articles nearby (⬇) |
| `f` | `tps` | Fly over the 3D map (⬇): the map keys fly it, `<` `>` `(` `)` and a mouse drag look around, `v` looks behind again, the wheel moves the camera; [Flight](flight.md) |
| | `sky` | *Sky* in the `:` palette: hold the 3D view's [sky](configuration.md#sky) at a time of day, or turn it off |

## Headless snapshot

`ttymap snap` writes one frame as ANSI text:
[Scripting](scripting.md#headless-snapshot).
`ttymap --record` and `ttymap replay` film a session:
[Record and replay](scripting.md#record-and-replay).
`ttymap --headless` runs without a terminal, for `ttymap ctl`:
[Headless](scripting.md#headless).

## Outside services

Every request carries the User-Agent `ttymap/<version> (https://github.com/Kohei-Wada/ttymap)` and no account or key, except your own OpenSky credentials if you set them.

| Service | When | What is sent | To stop it |
| --- | --- | --- | --- |
| OpenFreeMap (map tiles) | each view not in the disk cache, and *Save this area* | tile numbers | none; a cached view needs no network |
| GitHub release asset (sea borders for zooms 0–3) | once, the first time the world is in view | nothing else | none |
| AWS Terrain Tiles (elevation) | in the 3D view, and *Save this area* | tile numbers | `ttymap.opt.render.terrain = false` |
| GitHub (`git fetch` of the bundled plugins) | at start, after an install or update | what git sends | `plugins = {}` on ttymap's repository and `enabled = false` on each of the others ([Choosing plugins](plugins-from-git.md#choosing-plugins)) |
| ipapi.co (your place from your IP) | *Jump to here*, *Geohash today*, or at start with `locate = true` ([info](configuration.md#options-reference)); at most once a day | your IP address | don't use them (`require("ttymap.here").endpoint` points it elsewhere) |
| Nominatim, then Photon (search) | `s` and `ttymap ctl goto NAME` | your query, the area in view and the label language | don't search |
| GSI address search (国土地理院, search) | the same, when the query has kana or kanji and a digit | your query | don't search |
| Nominatim (bookmark name) | when you add a bookmark | its place | don't add one |
| OpenSky, USGS, CelesTrak, Wikipedia, geo.crox.net | only while that plugin's window is open or its command runs | the area in view (OpenSky, Wikipedia), satellite numbers (CelesTrak), a date (geo.crox.net, plain HTTP) | close it, or turn it off ([Choosing plugins](plugins-from-git.md#choosing-plugins)) |

Map tiles, elevation and sea borders are kept in the cache directory, within `ttymap.opt.cache.disk_mb` ([Configuration](configuration.md)).
Saved areas are kept apart, in the data directory, outside that limit.

OpenFreeMap publishes a new map build each week; ttymap looks for one at start and every hour. When one comes, each tile in view is fetched again behind the map, after any still missing, and redrawn as it comes; one that fails keeps its old copy.

Tiles of earlier builds stay on disk; one the new build lacks yet is drawn from the newest earlier one; `snap` and `ctl wait` draw it without waiting for the new one.
When the cache is full, replaced tiles go first, then those used longest ago.

Until a tile comes, the nearest coarser one in memory is drawn in its place, scaled up, without its buildings and names; terrain likewise. `ctl wait`, `snap` and films still wait for the real tiles.

## Proxy

ttymap's HTTP honors the standard proxy variables. Lowercase
names work too; the uppercase one wins when both are set.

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

If the proxy is down, requests fail; none goes direct. [Plugins from git](plugins-from-git.md) are fetched by
`git`, which has its own proxy settings (`http.proxy` in `git config`).

## External control (Unix only, opt-in)

`ttymap --listen` lets a script or an AI agent drive the map with
`ttymap ctl` and read the screen:
[The control socket](scripting.md#the-control-socket).
