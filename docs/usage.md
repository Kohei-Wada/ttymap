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

To use other [colors](configuration.md#colors), set them in `~/.config/ttymap/init.lua`:

```lua
ttymap.opt.colors = { water = "#90daee", road_motorway = 67 }
```

For "jump to my current location" use the bundled `here` plugin from the `:` palette — it does an IP-geolocation lookup on demand and flies the camera over.

## Keys

Press `?` in interactive mode for the live keymap cheatsheet.

Map keys (rebind them in `init.lua`, see [configuration.md](configuration.md#keys)):

| Keys | What it does |
| --- | --- |
| `h` `j` `k` `l` / arrow keys | Pan |
| `b` / `w` | Pan ten steps left / right |
| `C-u` / `C-d` | Pan half a screen up / down |
| `a` `+` / `z` `-` | Zoom in / out |
| `gg` | Zoom out to the whole world |
| `0` | Back to the start position |
| `3` | Enter or leave the 3D view (buildings at their heights) |
| `<` / `>` | Turn the map, flat or 3D |
| `n` | Turn back to north up |
| `(` / `)` | Pitch the 3D camera up, toward the horizon / down, toward straight down |
| `\` | Hide or show the windows |
| `q` | Quit |
| mouse drag / scroll | Pan / zoom |
| right drag or Ctrl + left drag | Turn the map; in 3D also tilt it |

Keys from the bundled plugins (see [plugins.md](plugins.md)):

| Keys | What it does |
| --- | --- |
| `:` | Command palette |
| `/` | Location search (Nominatim) |
| `?` | Help: the keys of the focused window, then those of plugins and the map |
| `m` | Bookmarks |
| `c` | Crosshair at the map center |
| `i` | Wikipedia articles nearby (`wiki` ⬇) |
| `r` | Traceroute to a host (`traceroute` ⬇) |

## Headless snapshot

```bash
ttymap snap --lat 35.68 --lon 139.76 --zoom 12               # → stdout
ttymap snap --lat 35.68 --lon 139.76 --zoom 12 -o tokyo.ans  # → file
```

`--heading DEG` turns the flat map to face DEG degrees clockwise from north; `--3d HEADING,PITCH` draws in 3D. `snap` emits raw xterm-256 ANSI; `cat` the file in any compatible terminal or pipe to `less -R`.

`snap` waits until the tiles in view have loaded or `--timeout-ms` (default 10000) runs out. It always writes the frame it drew, but exits 1 when that frame is incomplete: a map tile in view, or with `--3d` and terrain on an elevation tile, had not loaded because its fetch failed after retries or the timeout ran out. stderr then lists the missing tiles and the last fetch error. A tile the source does not have (HTTP 404) is drawn empty and does not count. Tiles in the disk cache need no network, so `snap` of a cached view succeeds offline.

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

```bash
ttymap --listen                  # $XDG_RUNTIME_DIR/ttymap.sock (or --listen PATH / TTYMAP_LISTEN=PATH)
echo '{"type":"Map","args":"PanLeft"}'    | socat - UNIX-CONNECT:$XDG_RUNTIME_DIR/ttymap.sock
echo '{"type":"Map","args":{"ZoomBy":1}}' | socat - UNIX-CONNECT:$XDG_RUNTIME_DIR/ttymap.sock
echo '{"type":"SetTheme","args":"Bright"}' | socat - UNIX-CONNECT:$XDG_RUNTIME_DIR/ttymap.sock
```

The socket (mode `0600`) takes one JSON command per line, shaped like the internal `UserCommand` enum (`ttymap-shared/src/command.rs`); that shape may still change between releases. Malformed lines are logged and dropped.
