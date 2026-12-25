# Writing plugins

A plugin is a Lua 5.4 file that calls the `ttymap` global. Every plugin,
`init.lua` and every callback run in one Lua state, so a plugin keeps its
state in local variables of its file. The standard libraries are there,
`io` and `os` included: a plugin runs with your permissions.

The reference, by part:

| Part | What is there |
| --- | --- |
| [Keys, events and ticks](plugin-loops.md) | `on_tick`, `on_event`, palette commands, keybinds, holding a key, `now` |
| [Drawing each frame](plugin-drawing.md) | the per-frame `frame`: points, labels, lines, text, screen and ground, labels on the map |
| [Asking about the world](plugin-world.md) | `ttymap.world`: the ground, buildings and place names loaded, at any time |
| [The camera](plugin-camera.md) | `camera`, `set_camera`, `fly`, `follow`, who drives the camera |
| [Marks and models](plugin-marks.md) | things kept on the map: marks, wireframe models, labels, layers and the sky |
| [Windows and palettes](plugin-windows.md) | `ttymap.window`, `ttymap.palette`, window keys |
| [Notifications, costs and the control socket](plugin-host.md) | `notify`, `tick_stats`, `to_ansi`, data credits, `ttymap.ctl.handle` |
| [Libraries and settings](plugin-libraries.md) | the `require`-only libraries and settings a user can change |
| [Testing a plugin](plugin-testing.md) | `ttymap test` and `ttymap.test`: keys, frames, the screen, saved HTTP answers |

What changed in v0.10.0 and how to move a plugin: [Migrating plugins](migrating.md).
How the host side works: [Lua subsystem](lua-architecture.md).

## A first plugin

Save this as `~/.config/ttymap/lua/plugin/pin.lua`:

```lua
local pins = {}
local marks = ttymap.map.add_marks({})

ttymap.register_palette_command({
    id = "pin", key = "P", label = "Pin the map center",
    invoke = function()
        local cam = ttymap.map.camera()
        pins[#pins + 1] = { lon = cam.lon, lat = cam.lat, glyph = "●", label = "pin " .. #pins + 1 }
        marks:set(pins)
        ttymap.notify(("pinned %.4f, %.4f"):format(cam.lon, cam.lat))
    end,
})

ttymap.on_tick(function(frame)
    if #pins > 0 then
        frame:text_anchored("top-left", 0, #pins .. " pins", "muted")
    end
end)
```

and add a line to `~/.config/ttymap/init.lua`:

```lua
require "plugin.pin"
```

Start ttymap and press `P`, or run *Pin the map center* from the `:`
palette: a dot marks the center, in 3D too, and the count shows top
left. `ttymap.keymap.set("pin", "C-p")` in `init.lua` moves the key.

## Where a plugin lives

Drop a `*.lua` file (or a `<plugin>/init.lua` directory) into
`~/.config/ttymap/lua/plugin/`, then add `require "plugin.<name>"` to
`~/.config/ttymap/init.lua` to activate it; a file there without a
require is not loaded. A large plugin spreads its source across
`<plugin>/init.lua` and sibling files, reached as
`require "plugin.<plugin>.state"`.

A plugin may also return a table for other Lua to call:
`require("plugin.bookmark").open(name)` goes to a saved place.

### In a git repository

A repository mirrors the runtime layout and holds one plugin, named like
the repository ([how it is found](plugins-from-git.md#plugins-from-git-repositories)):

```text
ttymap-hello/
  lua/plugin/hello.lua      loaded as require "plugin.hello"
```

A plugin with options returns a table with `setup(opts)`, and does its
`register_*` calls there, not at the top of the file: `ttymap.pack` calls
`setup` once, with the user's
[`opts`](plugins-from-git.md#plugins-from-git-repositories) or `{}`, so the
plugin starts with them. Requiring the file starts nothing. `ttymap.options`
checks the names:

```lua
-- lua/plugin/hello.lua
local options = require "ttymap.options"

local M = {}

function M.setup(opts)
    local settings = options.merge({ greeting = "hello" }, opts)
    ttymap.register_palette_command({
        label = "Say hello",
        invoke = function() ttymap.notify(settings.greeting) end,
    })
end

return M
```

A plugin without options may stay a file whose top level registers;
ttymap loads it as before. Loaded from `~/.config/ttymap/lua/plugin/`
instead, a plugin with `setup` is started by the user:
`require("plugin.hello").setup({ greeting = "hi" })`. A plugin's other
modules go in `lua/plugin/<name>/` beside its `init.lua`. `ttymap.*` is
the core's: a plugin's lib there could be hidden by one the core adds
later.

Plugin and lib names are shared by everything that is loaded, so pick ones
that are unlikely to collide. Tag releases, so users can pin them.

A public repository of the [ttymap organization](https://github.com/ttymap)
with the topic `ttymap-plugin` gets a card on the
[plugin page](https://kohei-wada.github.io/ttymap/plugins.html), rebuilt
daily. The card shows the repository's description, its
`assets/cover.png` as the picture, and `cover.mp4` from its release named
`site-media` as the film.

A `ttymap-version` file beside `lua/` holds the oldest ttymap the plugin
runs on, such as `0.14.0`. On an older one `ttymap.pack` does not load it
and shows one notification with both versions.

While you work on one, point `ttymap.pack` at your copy instead of
fetching it: `dir` loads it in place, with no clone and no lockfile, and
your edits show on the next start.

```lua
require("ttymap.pack").setup({
    { "me/ttymap-hello", dir = "/home/me/src/ttymap-hello" },
})
```

`dir` does not go with `version`.

## The `ttymap` global

A namespace is a table of functions, called with a dot: `ttymap.http.fetch(url)`.
Only things that hold state take a colon: a `Job`, a connection, a `Store`, a handle,
a flight, a follower, and the per-frame `frame`. `ttymap.http:fetch(url)` is an
error that says to use the dot.

| Namespace        | Methods                                                                                        |
|------------------|------------------------------------------------------------------------------------------------|
| `ttymap.http`    | `.fetch(url [, opts])` (opts: `method` / `headers` / `form` for POST + auth'd requests; `json = true` hands back the decoded body instead of the text: parsed on the worker thread, its tables built at most 2 ms per `try_take`, so a large feed never stalls a frame, and malformed JSON comes back as `err` `"json: …"`), `.fetch_cached(url, ttl_secs [, { cache_only = true }])` (`cache_only`: answer from a copy on disk younger than `ttl_secs`, else fail with `"not cached"`, never asking the network), `.url_encode(s)`. Both fetches return a `Job`: `local body, err = job:try_take()` is `nil, nil` while in flight, `body, nil` on success, `nil, err` on network error / non-2xx / non-UTF-8 body; each outcome is delivered once. When the request fails and `fetch_cached` has a disk copy, it serves that and says so with a third value: `body, nil, { stale = true, age = seconds, err = "…" }`. `job:cancel()` discards it |
| `ttymap.map`     | `.camera()` → `{lon, lat, zoom, heading, pitch, mode, ...}` (see [The camera](plugin-camera.md)), `.set_camera{...}` changes any of those fields at once, `.fly(target, opts?)` → a flight / `.follow{...}` → a follower (see [Who drives the camera](plugin-camera.md#who-drives-the-camera)), `.add_model{...}` places a 3D wireframe kept until removed (see [Models](plugin-marks.md#models)), `.add_marks{...}` keeps points and labels drawn every frame until removed (see [Marks](plugin-marks.md#marks)), `.set_labels_visible(bool)` (all map labels), `.set_layer_visible(name, bool)` (every feature of one tile layer the map draws, e.g. `"water"`, `"building"`; another name is an error) |
| `ttymap.json`    | `.parse(s)` → value, or `nil, err`; `.stringify(value)` → string. An empty table is `{}` unless `.array(t)` marked it a list; `.array` returns `t`. A list with string keys is an error, and so is marking a table that has a metatable |
| `ttymap.process` | `.spawn(argv [, opts])` runs a program in the background, without a shell or a terminal (`opts.cwd`; `opts.env = { NAME = "value" }`, where `false` removes a variable). Returns a `Job`: `local result, err = job:try_take()` is `nil, nil` while running, then once either `{ code, stdout, stderr }` or `nil, err`. A non-zero exit is a result; `err` means the program could not run. `job:cancel()` stops it (SIGTERM, then SIGKILL a second later; immediate on Windows) and discards the outcome. `.open(argv [, opts])` starts a program the same way and keeps it as a connection. `local line, err = conn:try_take()` is the next line of its stdout, or `nil, nil` when none waits. Once the program has ended and its lines are taken, it is `nil, err` from then on: `"closed"` after a clean exit, else the exit code and the last line of stderr. A line over 1 MiB comes in pieces. `conn:send(line)` queues a line for its stdin and returns `true`, or `nil, "full"` while the program is not reading, or `nil, "closed"`. `conn:close()` stops it as `job:cancel()` does; so do dropping the connection and quitting ttymap. Opening it again after it ends is the plugin's job |
| `ttymap.sgp4`    | `.parse_tle(text)` → handle, or `nil, err`; `.parse_tles(text)` → handles, or an empty list and `err` when any TLE in the block is malformed; `.propagate(handle, t?)` → `{ lon, lat, alt, speed }` (metres above the ellipsoid, m/s; `t` is `ttymap.clock()` when nil), `.propagate_batch` |
| `ttymap.tile`    | `.attribution()`                                                                               |
| `ttymap.world`   | `.elevation(lon, lat)`, `.roof(lon, lat)`, `.wall(lon, lat, alt, heading, distance, opts?)`, `.place(lon, lat)` (see [Asking about the world](plugin-world.md)) |
| `ttymap.keymap`  | `.set(name, keys)`, `.del(name)`, `.list()` → `{ { id, keys, label, builtin }, … }`: every built-in action, then every plugin key (`keys` empty when unbound); `.releases()` → whether the terminal sends key releases (see [Holding a key](plugin-loops.md#holding-a-key)) |
| `ttymap.log`     | `.info(msg)`, `.warn(msg)`, `.error(msg)` — forward to host log at target `lua`                |
| `ttymap.storage` | `.open(namespace)` → `Store`; `Store:get(key, default)`, `Store:set(key, v)`, `Store:delete(key)` |
| `ttymap.areas`   | Saved areas, kept outside the cache and read after it. `.plan(bounds [, id [, refresh]])` → `{ tiles, too_large, max_area_tiles, mb, fetch, fetch_mb, parts, by_bytes, max_tiles, max_mb }` for `bounds = { west, south, east, north }`, kept to the map and round the earth when west ≥ east: `mb` the whole area's estimated size, `fetch` the tiles still to download, `parts` the downloads they take; past `max_area_tiles` only `tiles` and `too_large`, and `.save` refuses it; `.save{ name, bounds, id?, refresh? }` → a `Download` and the area's id, refused while another download fills it; `dl:progress()` → `{ state, total, done, copied, fetched, mb, failed, message }`, `state` one of `"running"`, `"done"`, `"part_done"` (a limit reached: save again for the rest), `"cancelled"`, `"failed"`; `dl:cancel()`; `.list()` → `{ { id, name, bounds, created, updated, complete, busy, files, mb }, … }`; `.rename(id, name)` and `.delete(id)` → `nil` or an error string |

Four plain values sit beside them: `ttymap.version`, `ttymap.data_dir`
(the per-user data directory), `ttymap.config_dir` (the per-user runtime
layer) and `ttymap.runtime_path` (the resolved runtime layers, highest
priority first). Both directories are `nil` when none could be resolved; without a data directory `ttymap.storage` and `ttymap.areas` are `nil` too. On macOS
`config_dir` is not where `init.lua` is.

`ttymap.sun(t?)` gives the point the sun stands straight over at unix
time `t`, [`ttymap.clock()`](plugin-loops.md#the-worlds-clock) when nil:
`{ lon, lat }` in degrees, to about 0.5°, the sun the
[3D view](3d-view.md) lights the earth by.

`ttymap.read_dir(path)` gives the names in a directory, sorted, or
`nil, err`.

`ttymap.scripted()` is `true` when this run was started with `-c`,
`--no-ui`, `--headless`, `--record` or `--listen`, and in `ttymap test`:
a hint meant for a person at the keyboard stays out of it. It is set
after `init.lua` has run, so while plugins load it is always `false`:
ask it from a tick or later.

`ttymap.api.*`, where `window`, `palette`, `frame` and `ctl` lived
before, is kept for one release: every name under it is an error that
names the new place (`ttymap.api.frame.on_tick is now ttymap.on_tick`).

Two things only mean something in a terminal: `ttymap.frame.to_ansi()`
and colors given as xterm-256 numbers. Everything else is in degrees,
metres, seconds and text cells.

Each kind of handle ends with its own verb, for what it ends: a
registration (`register_*`, `on_tick`, `on_event`, marks, a model) is
`:remove()`d, a window `:close()`d, a job (`fetch`, `spawn`)
`:cancel()`ed, and a flight or a follower, which moves the camera,
`:stop()`ped.

Times are in seconds. A name that is not a time by itself
ends in `_secs` (`ttl_secs`, aircraft's `interval_secs`); `duration` and
`seconds` need no ending. Two older settings count milliseconds and say
so, `ttymap.opt.runtime.overlay_redraw_ms` and `poll_timeout_ms`, as do
the costs `tick_stats` measures (`avg_ms`).

## Mistakes are errors

- A spec or opts table with a field the function does not read is an
  error that names the fields it reads, so `hint = "H"` or
  `{ durations = 1 }` fails where it is written instead of doing nothing.
  So is a value outside a fixed set: a palette `submit_mode`, a
  `text_anchored` anchor, a `notify` level, a window `place`, a
  `set_layer_visible` layer, a color name, and what a palette's
  `execute` / `cancel` returns (`{ close = true }` or `{ switch = spec }`).
- A latitude outside -90..90 is an error wherever a point goes in
  (`set_camera`, `fly`, `follower:set`, models, marks, and the
  per-frame `point`, `label`, `polyline`, `arc`, `project`, and
  `ttymap.world`). That catches most `lat, lon` pairs passed as `lon, lat`.
- An error raised in a callback (`on_tick`, a palette or key `invoke`,
  an `on_event` subscriber, a window or palette spec's functions, the
  `fly` / `follow` callbacks) goes to the log each time and shows once
  per callback as an error notification naming the file and line, e.g.
  `plugin/foo.lua:12: boom`.

## Good to know

- `ttymap.json.parse` and `fetch(url, { json = true })` turn JSON `null`
  into `nil`, so a `null` in an array leaves a hole: walk it with a
  numeric `for` up to the length you expect, not `ipairs`.
- `os.time()` and `os.date()` work and give real time; for a deadline or
  an animation use `ttymap.now()`, ttymap's own
  [clock](plugin-loops.md#the-clock), and for where the sun is,
  `ttymap.clock()`, which a plugin may speed up.
- A plugin key takes precedence over a built-in action on the same key:
  `key = "f"` hides the map's own `f` until the plugin's handle is
  removed.
- `ttymap.opt.*` is read once `init.lua` has run; a plugin reads it, it
  does not set it. `ttymap.opt.render.style` is the style the map is
  drawn in, as `--style` or a later change of theme leaves it.

## Editor support

`runtime/lua/ttymap/_meta.lua` declares the `ttymap` global for
[lua-language-server](https://luals.github.io/): every namespace, the
per-frame `frame`, the handles, and their types. Add `runtime/lua` of
your ttymap (or `~/.local/share/ttymap/lua` after `make install`) to
`Lua.workspace.library`, and declare `ttymap` a global. A test keeps the
file in step with what the host gives.
