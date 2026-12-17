# Writing plugins

A plugin is a Lua 5.4 file that calls the `ttymap` global. Every plugin,
`init.lua` and every callback run in one Lua state, so a plugin keeps its
state in local variables of its file. The standard libraries are there,
`io` and `os` included: a plugin runs with your permissions.

What changed in v0.10.0 and how to move a plugin: [migrating.md](migrating.md).
How the host side works: [lua-architecture.md](lua-architecture.md).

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
`~/.config/ttymap/init.lua` to activate it. Auto-discovery was
removed — the require makes activation explicit and gives you
control over load order. `~/.config/ttymap/lua/plugin/` files without
a corresponding require are silently ignored.

The directory layout lets a large plugin spread its source across
`<plugin>/init.lua` + sibling files (`<plugin>/state.lua`, etc.)
reachable via `require "plugin.<plugin>.state"`.

A plugin may also return a table for other Lua to call:
`require("plugin.bookmark").open(name)` goes to a saved place.

### In a git repository

A repository mirrors the runtime layout and may hold several plugins:

```text
my-plugins/
  lua/plugin/hello.lua      loaded as require "plugin.hello"
```

A plugin with options returns a table with `setup(opts)`, and does its
`register_*` calls there, not at the top of the file: `ttymap.pack` calls
`setup` once, with the user's
[`opts`](configuration.md#plugins-from-git-repositories) or `{}`, so the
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

While you work on one, point `ttymap.pack` at your copy instead of
fetching it: `dir` loads it in place, with no clone and no lockfile, and
your edits show on the next start.

```lua
require("ttymap.pack").setup({
    { "me/my-plugins", dir = "/home/me/src/my-plugins", plugins = { "hello" } },
})
```

`dir` does not go with `version`.

## The `ttymap` global

A namespace is a table of functions, called with a dot: `ttymap.http.fetch(url)`.
Only things that hold state take a colon: a `Job`, a `Store`, a handle,
a flight, a follower, and the per-frame `frame`. `ttymap.http:fetch(url)` is an
error that says to use the dot.

| Namespace        | Methods                                                                                        |
|------------------|------------------------------------------------------------------------------------------------|
| `ttymap.http`    | `.fetch(url [, opts])` (opts: `method` / `headers` / `form` for POST + auth'd requests; `json = true` hands back the decoded body instead of the text: parsed on the worker thread, its tables built at most 2 ms per `try_take`, so a large feed never stalls a frame, and malformed JSON comes back as `err` `"json: …"`), `.fetch_cached(url, ttl_secs)`, `.url_encode(s)`. Both fetches return a `Job`: `local body, err = job:try_take()` is `nil, nil` while in flight, `body, nil` on success, `nil, err` on network error / non-2xx / non-UTF-8 body; each outcome is delivered once. When the request fails and `fetch_cached` has a disk copy, it serves that and says so with a third value: `body, nil, { stale = true, age = seconds, err = "…" }`. `job:cancel()` discards it |
| `ttymap.map`     | `.camera()` → `{lon, lat, zoom, heading, pitch, mode}` (see [The camera](#the-camera)), `.set_camera{...}` changes any of those fields at once, `.fly(target, opts?)` → a flight / `.follow{...}` → a follower (see [Who drives the camera](#who-drives-the-camera)), `.add_model{...}` places a 3D wireframe kept until removed (see [Models](#models)), `.add_marks{...}` keeps points and labels drawn every frame until removed (see [Marks](#marks)), `.set_labels_visible(bool)` (all map labels), `.set_layer_visible(name, bool)` (every feature of one tile layer the map draws, e.g. `"water"`, `"building"`; another name is an error) |
| `ttymap.json`    | `.parse(s)` → value, or `nil, err`; `.stringify(value)` → string                               |
| `ttymap.process` | `.spawn(argv [, opts])` runs a program in the background, without a shell or a terminal (`opts.cwd`; `opts.env = { NAME = "value" }`, where `false` removes a variable). Returns a `Job`: `local result, err = job:try_take()` is `nil, nil` while running, then once either `{ code, stdout, stderr }` or `nil, err`. A non-zero exit is a result; `err` means the program could not run. `job:cancel()` stops it (SIGTERM, then SIGKILL a second later; immediate on Windows) and discards the outcome |
| `ttymap.sgp4`    | `.parse_tle(text)` → handle, or `nil, err`; `.parse_tles(text)` → handles, or an empty list and `err` when any TLE in the block is malformed; `.propagate(handle, t?)` → `{ lon, lat, alt, speed }` (metres above the ellipsoid, m/s), `.propagate_batch` |
| `ttymap.tile`    | `.attribution()`                                                                               |
| `ttymap.keymap`  | `.set(name, keys)`, `.del(name)`, `.list()` → `{ { id, keys, label, builtin }, … }`: every built-in action, then every plugin key (`keys` empty when unbound); `.releases()` → whether the terminal sends key releases (see [Holding a key](#holding-a-key)) |
| `ttymap.log`     | `.info(msg)`, `.warn(msg)`, `.error(msg)` — forward to host log at target `lua`                |
| `ttymap.storage` | `.open(namespace)` → `Store`; `Store:get(key, default)`, `Store:set(key, v)`, `Store:delete(key)` |

Four plain values sit beside them: `ttymap.version`, `ttymap.data_dir`
(the per-user data directory), `ttymap.config_dir` (the per-user runtime
layer) and `ttymap.runtime_path` (the resolved runtime layers, highest
priority first). Both directories are `nil` when none could be resolved; without a data directory `ttymap.storage` is `nil` too. On macOS
`config_dir` is not where `init.lua` is.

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
`:stop()`ped. Times are in seconds. A name that is not a time by itself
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
  per-frame `point`, `label`, `polyline`, `arc`, `project`,
  `elevation`). That catches most `lat, lon` pairs passed as `lon, lat`.
- An error raised in a callback (`on_tick`, a palette or key `invoke`,
  an `on_event` subscriber, a window or palette spec's functions, the
  `fly` / `follow` callbacks) goes to the log each time and shows once
  per callback as an error notification naming the file and line, e.g.
  `plugin/foo.lua:12: boom`.

## Joining the host's loops

Top-level functions the script's setup body calls. Each but `now` returns a
disposable handle whose `:remove()` (`:close()` for the
compositor-stack openers) drops that registration — one VS-Code-style
shape, so a plugin can keep its handles and drop them all the same way.

- `ttymap.on_event(name, fn) -> handle` — subscribe to a host
  event by name. See the [Event bus](#events) for the canonical
  event-name set. `:remove()` drops the subscriber from the bus.
- `ttymap.on_tick(fn [, opts]) -> handle` — call `fn(frame, dt)` once
  per frame (see [Drawing each frame](#drawing-each-frame)), `dt` being
  the seconds since the previous frame (0 on the first). Calls stack.
  Frames come at most ~60 Hz (20 Hz when idle), not at the engine's
  render rate, and the rate varies: scale anything timed by `dt`.
  `:remove()` drops the subscriber. With `opts.before_map` it also runs
  before the first map frame arrives, over a `frame` with no map:
  screen-space text draws, points and labels draw nothing (notify uses
  this so popups show while the map loads).
- `ttymap.register_palette_command({ label, invoke [, id, key] }) -> handle`
  — adds a palette row whose `invoke` callback runs in the shared
  Lua state when selected. With `key` (a key string or a list of them)
  the command is bound to those keys on the map too, and the palette and
  the help show them; `key` needs an `id`. An `id` without a `key` adds an
  unbound key the user can bind. `:remove()` drops the row and the key;
  the next palette open won't list it.
- `ttymap.register_keybind({ id, key, invoke [, label, on_release] }) -> handle`
  — a key on the map with no palette row. `invoke` runs on each press and
  each repeat while the key is held. `:remove()` drops it; the next
  press of that key falls through to the keymap as if the plugin had
  never bound it. See [Holding a key](#holding-a-key) for `on_release`.
- `ttymap.now() -> number` — a monotonic clock in seconds. Only
  differences mean anything. Use it for a deadline or for progress
  measured from a start time, so a timer started between frames still
  lasts its full length.

Keys use the notation of `ttymap.keymap.set` (`"x"`, `"C-x"`, `"Left"`,
`"Enter"`, …); anything else is an error. The `id` is the name the user
rebinds the key by: `ttymap.keymap.set("help", "H")`, or
`ttymap.keymap.del("help")` to unbind it. It may not be a built-in action
or the `id` of another live key. A user's `init.lua` may rebind a plugin
that registers later.

Removal is idempotent — calling `:remove()` on an
already-dropped handle is a no-op. If the palette is open with an
entry visible at the moment a plugin removes it, selecting that
entry afterwards does nothing.

### Holding a key

`on_release` runs once when a key that ran `invoke` is let go, so a
plugin can act for as long as the key is held:

```lua
local held = false
ttymap.register_keybind({
    id = "boost", key = "b",
    invoke = function() held = ttymap.keymap.releases() end,
    on_release = function() held = false end,
})
```

- Releases come only from terminals that speak the kitty keyboard
  protocol (kitty, ghostty, foot, WezTerm, …), not through tmux.
  `ttymap.keymap.releases()` is true once the terminal has sent one,
  which is when the first key is let go; ask it on each press, and
  where it is false fall back to the presses alone. `on_release` comes
  only for presses made while it is true.
- With two keys held, the terminal repeats only the last one pressed,
  but the first one's `on_release` still waits for it to be let go.
- A release counts once the same key has not come again within 30 ms,
  as some terminals send each repeat as a release and a press. A
  terminal that sends real repeats is trusted at once.
- `on_release` also comes when ttymap can no longer tell: the terminal
  loses focus, the keybind is removed (on the next frame), and for
  Enter, Tab and Backspace, which report no release, right after each
  press. A symbol typed with Shift (`(`, `>`) is reported let go under
  its unshifted key; a release ttymap saw no press for lets go of the
  symbols held. Opening a window or the palette does not end a hold;
  the release still arrives.

### Events

`ttymap.on_event(name, fn)` calls `fn(payload)` for each host event of
that name. `on_event` with a name not in the table is an error, so a
typo fails at load instead of never firing. Per-frame work is not an event:
it subscribes with `ttymap.on_tick`.

| Name              | Fired                                                 | Payload              |
|-------------------|-------------------------------------------------------|----------------------|
| `notify`          | `ttymap.notify(...)` or any host notify call           | `{ message, level }` |

Subscribers under different names are independent. One broken
subscriber doesn't stop the others — errors are logged, shown once
and the dispatch loop continues.

## Drawing each frame

`ttymap.on_tick(fn)` calls `fn(frame, dt)` with a table of the frame on
screen. Methods: `point`, `label`, `text_anchored`,
`text_at(col, row, text, color, opts)` (text from a map cell, cut at
the map's edge, e.g. over a name from `labels`; `{ reverse =
true }` swaps its colours),
`polyline`, `arc` (great-circle line between two coords), `camera`,
`area_width`, `area_height`, `cursor`, `cursor_cell`, `project`,
`unproject`, `elevation`, `eye` (below), `credits` (credit for data the frame
draws besides the map tiles, today the 3D terrain's elevation, or nil;
the bundled `attribution` plugin appends it), `anchored_width(anchor,
rows_in)` (the width of the widest text drawn so far this frame on that
row in from that corner, so other text there can yield to it),
`anchored_rows(anchor)` (the rows in from that corner down to the
farthest text there so far; windows on the right start below the
`top-right` rows) and
`meters_per_cell` (below). Each `on_tick`
callback receives this table; these docs and the bundled plugins call it
`frame`. It is the frame on screen, unlike `ttymap.map`, which is the
latest camera and the things kept on the map. `text_anchored`'s anchor is a corner
(`"top-left"`, `"top-right"`, `"bottom-left"`, `"bottom-right"`) or
`"bottom"`, centred on the bottom row. `text_anchored(anchor, rows_in,
text, color, { front = true })` draws its text after all windows;
everything else is under them. `{ width = cols }` fills the line with the
background up to `cols` columns, on the side away from the corner, so the
rows of a panel end in one straight edge instead of running into the map:

```lua
local lines = { "Balloon", "alt 2300 m", "wind 12 m/s" }
local w = 0
for _, l in ipairs(lines) do w = math.max(w, #l + 1) end
for i, l in ipairs(lines) do
    frame:text_anchored("bottom-left", i, l, "body", { width = w })
end
```

`frame:meters_per_cell()` is the metres of ground one cell spans
across the screen at the frame's center, for this frame: on the flat map
the scale everywhere at that latitude, in 3D the scale at the camera's
pivot (the ground farther away is smaller, nearer larger). The bundled
`scalebar` draws its bar from it in both modes; the policy of what to
show stays in Lua.

The world-space calls take an optional trailing `opts` table whose
`alt` is a height in meters above the ground; the flat map ignores it:

```lua
frame:point(lon, lat, glyph, color, { alt = 1000 })
frame:label(lon, lat, text, color, { alt = 1000 })
frame:polyline({ { lon, lat, alt }, { lon, lat } }, color, { alt = 50 })
frame:arc({ lon, lat, alt }, { lon, lat, alt }, color, { alt = 50 })
```

A polyline vertex or arc end without its own third element takes
`opts.alt`, else the ground; an arc climbs evenly from one end's height
to the other's. Over a 3D frame (`frame:camera().mode == "3d"`) the same
calls are drawn through the 3D camera: on the ground or at `alt`, in
front of buildings, and dropped behind the camera or off screen. The
engine draws them into the next frame, so points and labels there have
the one-frame delay polylines always have. On a turned flat map,
points, labels and lines go where the ground turned to; label text
stays upright. `text_anchored` draws as on the flat map, upright in
its corner, and `text_at` at its cell. Colors are `"body"`, `"accent"` (the default),
`"accent_alt"`, `"muted"`, `"road"`, any window style (`"highlight"`, `"link"`, `"selected"`, `"muted_fg"`), any [`ttymap.opt.colors`](configuration.md#colors) name (`"water"`, `"label_city"`, …) or an xterm-256 index; window lines take the same names except the `ttymap.opt.colors` ones. An unknown name is an error. **All drawing for non-window plugins
happens here.**

Screen positions and the ground, flat or 3D, turned or not. A cell is
one character of the text grid, counted from the map area's top left:
`0, 0` is its top-left cell, `area_width() - 1, area_height() - 1` its
bottom-right one. `text_at`, `labels` and `text_anchored` count the
same way:

```lua
local col, row = frame:project(lon, lat, { alt = 1000 })  -- where `point` draws it
local lon, lat = frame:unproject(col, row)                 -- the ground under a cell
local lon, lat = frame:cursor()                            -- the ground under the mouse
local col, row = frame:cursor_cell()                       -- the mouse's cell
```

Each returns two nils when it has no answer: off the map area; in 3D
also behind the camera and for the sky. `project` takes the same
`opts.alt` as `point`, ignored on the flat map, and goes where the 3D
view draws the mark, on the terrain; past where the near ground ends it
returns nils, as marks are not drawn there. Marks draw in front of
everything, so `project` answers for a point a ridge hides too; with
`{ occlude = true }` it returns nils where the terrain between the
camera and the point hides it (buildings left out). `unproject` and `cursor`
read the ground at the cell's center: the first terrain the line of
sight meets, buildings left out, out to the far mountains on the
horizon (with terrain off, only the near ground). So a far cell
`unproject` answers for projects back to nils. To hit-test marks
against the mouse, compare `frame:project(...)` with `frame:cursor_cell()`,
which also works over the
sky where a plane at altitude may be drawn. They read the frame on
screen, and cost a few microseconds a call in 3D, up to about 20 over
the far terrain (see
[3d-renderer.md](3d-renderer.md#screen-and-ground)).

The names the map wrote into the frame, flat or 3D:

```lua
for _, l in ipairs(frame:labels()) do  -- { text, lon, lat, col, row, kind, color }
    -- l.text in ttymap.opt.render.language, l.lon / l.lat the place it names,
    -- l.col / l.row the map cell its first character is in
end
```

`kind` says what the name is, in a word, as the tiles tell it: a
place's class (`"country"`, `"city"`, `"town"`, `"village"`,
`"hamlet"`, `"suburb"`, `"quarter"`, `"neighbourhood"`, `"island"`),
a body of water's (`"lake"`, `"sea"`, …, else `"water"`),
`"station"`, `"airport"`, a shop's or other point's class with `_`
as a space (`"fast food"`, `"park"`), `"road"`, `"railway"` or
`"address"`. `color` is the color it is drawn in, your
[`ttymap.opt.colors`](configuration.md#colors) included: an xterm-256
index, or `"#rrggbb"` for a 24-bit one. A palette row takes both.

In the order the engine placed them. Names it left out because they
would overlap another are not in the list; names a window covers are.

The ground and the camera of a 3D frame:

```lua
local m = frame:elevation(lon, lat)  -- metres above sea level, or nil
local eye = frame:eye()              -- { lon, lat, alt, fov, row, min_look_down }, or nil
```

`elevation` reads the terrain the frame was drawn on: the near tiles'
DEM, or past them the far terrain's, in whole metres. It returns nil
on the flat map, with terrain off, before that place's DEM tile has
loaded, and anywhere the frame has no terrain (far off screen). `eye`
is where the camera stands: `alt` in metres above sea level, including
the climb that keeps it over a ridge, so it can stand higher and
farther than `camera()`'s pitch alone puts it; `fov` is the degrees the
map area spans across, so something `size` metres wide `d` metres from
the eye is `size * frame:area_width() / (2 * d * math.tan(math.rad(eye.fov / 2)))`
cells across. `row` is how far down the map area the point the camera
circles lies, from 0 at the top to 1 at the bottom: it drops from the
middle toward three quarters as the camera tilts toward the horizon.
`min_look_down` is the least angle, in degrees, the 3D camera looks down,
so a camera set with `pitch = 90 - look` stays within reach. Nil on the
flat map. For a camera set with `eye = true`, `lon`, `lat` and `alt` are
where it was put, `row` is 0.5 and `min_look_down` is -60: it can look
up to 60° above level.

The buildings of a 3D frame, to fly round or stand on:

```lua
local top = frame:roof(lon, lat)  -- metres above sea, false, or nil
local d, top, facing = frame:wall(lon, lat, alt, heading, distance, { width = 30 })
```

Both read the buildings of the near tiles the frame was drawn with, each
solid from the ground up to its roof as drawn, standing on the same
ground; a courtyard is open. `roof` is the top of the highest building
drawn over the point, `false` over open ground, nil where the frame has
no buildings: the flat map, a tile not in yet, past the near tiles.
`wall` follows a level path from the point at `alt` metres above sea,
`distance` metres along `heading` (degrees clockwise from north), as a
disc `width` metres across (default 0): only buildings whose roof stands
above `alt` count. It returns the metres along the path to where the
disc first touches one (0 when it starts in it or on it), that
building's roof in metres above sea, and the bearing its wall faces,
outward; `false` when the path is clear as far as buildings are loaded,
nil where none are loaded at its start. A call over 2 km of Shinjuku
takes about 20 µs.

Like the rest of this table they read the frame on screen, synchronously,
so they lag the latest camera by the frames in flight; they cost
nothing until called.

## The camera

`ttymap.map.camera()` and the per-frame `frame:camera()` return a table
of the same shape:

| Field     | Meaning |
|-----------|---------|
| `lon`, `lat` | map center |
| `zoom`    | zoom level |
| `heading` | degrees clockwise from north the top of the map faces, `0..360`: the flat map turns like the 3D camera, and both share one heading |
| `pitch`   | degrees the 3D camera is tilted away from straight down: `0` looks straight down, larger looks toward the horizon (the web-map convention, as in MapLibre). In 3D it stays within `10..78`; `0` on the flat map |
| `mode`    | `"2d"` or `"3d"`. The latest camera turns `"2d"` as soon as 3D starts easing out (heading and pitch follow the easing until it lands); the per-frame one says whether that frame was drawn in 3D |

`ttymap.map.camera()` is the latest camera, mirrored before each redraw
is requested; the per-frame `frame:camera()` is the camera the frame on
screen was drawn from, which lags while frames are in flight. Read the
first to base a move on the camera as it is, and draw with the second.

`ttymap.map.set_camera{ lon=, lat=, zoom=, heading=, pitch=, mode=,
alt=, sea=, eye=, distance= }` changes any of these in one dispatch; omitted fields
keep their value, and an unknown field or a non-number is an error. Center and zoom apply
at once (zoom is clamped to the map's range). Heading applies at once
too, on the flat map as in 3D; pitch only in 3D (clamped to `10..78`),
and the flat map ignores it. A `mode` change eases in or out of 3D like
the `3` key, toward the given heading and pitch.

More fields place the 3D camera off the ground, for a camera that
chases or rides something in the air; the flat map ignores them:

- `alt`: metres above the ground at the center of the point the camera
  circles, as for models and marks; with `sea = true`, metres above the
  sea. `alt = false` goes back to the ground, and leaving 3D does too. It needs terrain on: without it the camera
  circles the ground. The ground is drawn as far, and in as much detail,
  as from a camera circling the ground with its eye as high.
- `eye = true` (with a number `alt`): `lon`, `lat` and `alt` place the
  camera itself instead of the point it circles, `alt` metres above the
  ground there (or above the sea with `sea = true`), down to half a
  metre. `heading` is where it looks and `pitch` how far from straight
  down: `0..150`, so `90` looks level and `150` 60° up. It does not
  climb. Walls closer than its near plane (10 cm) are cut there; from
  inside a building only its edges show, since walls face out and a
  roof is not drawn from below. `alt = false` goes back to the camera
  circling the ground, and leaving 3D does too.
- `distance`: metres from the camera to the point it circles. It sets
  the zoom, up to zoom 22 (about 15 m at 200 columns) even past
  `ttymap.opt.map.max_zoom`; a zoom key then comes back within the
  map's range. It counts as a zoom for who drives the camera.

The camera still climbs to keep over the ground around it and to see
that point over a ridge, so it may stand higher than `alt` and
`distance` put it. `camera()` does not report them.

To animate, use `ttymap.map.fly` (below).

### Who drives the camera

The host keeps one owner of the camera: the user (keys, mouse, and
one-off moves such as `set_camera`), a flight
(`ttymap.map.fly`), or a follower (`ttymap.map.follow`). One flight or
follower holds the camera at a time; a new one takes it over and the
old one is cancelled. A flight or follower is also cancelled when any
other move touches an axis it drives, the user's or Lua's:

| Axis    | Driven by a flight                     | Touched by                                                       |
| ------- | -------------------------------------- | ---------------------------------------------------------------- |
| center  | always                                 | pans (keys, drag), the wheel on the flat map, reset, `set_camera{lon/lat}` |
| zoom    | always                                 | zoom keys, the wheel, zoom to world, reset, `set_camera{zoom}`   |
| heading | when it turns (`heading` or `turn`)    | rotate keys, north up, the secondary drag, `set_camera{heading}` |
| pitch   | when it tilts (`pitch`, in 3D)         | pitch keys, the `3` key, the secondary drag, `set_camera{pitch/mode}` |

A follower drives the axes it has set. Moves on other axes leave it
alone: turning the map during a flight that only pans turns it.
`ttymap ctl state` says who drives (`driver`), and `wait` waits while a
flight or follower does.

`ttymap.map.fly{ lon=, lat=, zoom=, heading=, pitch=, mode= }`
flies the camera there over
`opts.duration` seconds; omitted fields keep their value, and an
unknown field or a non-number is an error. On the way it
zooms out and back in, the farther the higher (no higher than zoom 2),
as Mapbox GL's `flyTo` does, so a long flight crosses continents at a
low zoom while a short hop barely leaves its zoom. Without
`opts.duration` the flight takes longer the farther it goes, from 0.5 s
to 6 s.
Heading (the short way round) glides too when the target gives it, and
in 3D pitch. `turn=` instead turns by that many degrees clockwise, any
amount (`turn = 360` is a full turn, `-90` a quarter turn left). A
`mode` other than the current one switches at the start and eases
on its own. Optional `on_done` / `on_cancel`
callbacks run once it arrives / once it is cancelled, after
`ttymap.map.camera()` shows where it stopped. `fly` returns the flight:
`flight:stop()` stops it where the camera is, without `on_cancel`, and
`flight:active()` is false once it arrived, was stopped or was
cancelled. A plugin stops its own flight this way, not another's.

`ttymap.map.follow({ on_cancel = fn }) -> follower` is for a camera that
follows something, set each tick. It takes the camera at once, so a flight
started before its first `set` cancels it. `follower:set{ lon=, lat=, zoom=,
heading=, pitch=, mode=, alt=, sea=, eye=, distance= }` moves the camera at once, as
`set_camera` does, and takes those axes. Once it is cancelled, `on_cancel` runs and
`set` does nothing, so a plugin that keeps calling it does not fight the
user. `follow{ release = { ... } }`, a `set_camera` table, is where the
camera goes when something else ends the follower, before that move: a
move with its own zoom keeps it, `n` or `3` end at the release's (`tps`
comes back to zoom 16 this way). `follower:stop()` lets go without `on_cancel`; `follower:active()`
is false after either.

`follow{ on_mouse = fn }` takes the mouse while the follower holds the
camera: a drag (either button) and the wheel go to `fn` instead of moving
the map, so they do not end it. `fn` gets `{ wheel = 1 }` (toward the map)
or `{ wheel = -1 }` for each notch, and `{ turn =, tilt = }` for each step
of a drag, in degrees as a right drag turns the 3D map: add `turn` to the
heading and `tilt` to the pitch to follow the hand. A trackpad sends many
notches in one swipe. Moving and clicking still only move the cursor
(`frame:cursor()`). Without `on_mouse` a drag or the wheel ends the
follower as above. Smoothing is the plugin's: it knows how its
target moves (`tps` swings its heading toward the plane's a little
each tick).

## Things kept on the map

`ttymap.map.set_labels_visible(bool)` shows or hides every map label, and
`ttymap.map.set_layer_visible(name, bool)` every feature of one tile layer.
`ttymap.map.set_sky(value)` sets the 3D view's sky for the session and
takes what [`ttymap.opt.render.sky`](configuration.md#sky) takes: `true`
(follow the time), `false` (none), `"HH:MM"` (that solar time) or
`"morning"`, `"noon"`, `"evening"`, `"night"` (that look, the same at any
place and season); another value is an error. `ttymap.map.sky()` gives
back the sky now in the same form, the option's until `set_sky` is called.

### Marks

`ttymap.map.add_marks{...}` keeps a set of points and labels that the
host draws in every frame, flat and 3D, with no Lua work per frame. It
returns a handle: `handle:set{...}` replaces the whole set,
`handle:remove()` drops it (idempotent; `set` on a removed handle does
nothing). A plugin whose data changes now and then (aircraft refreshes
every few seconds) builds the set when it changes instead of calling
`frame:point` every frame; in 3D the set crosses to the engine only when
it changes.

```lua
local planes = ttymap.map.add_marks{
  { lon = 8.57, lat = 50.03, glyph = "↗", color = "accent", alt = 3000 },
  { lon = 8.68, lat = 50.11, glyph = "●", label = "Frankfurt" },
}
planes:set{ { lon = 8.60, lat = 50.05, glyph = "→" } }
planes:remove()
```

| Field | Meaning |
|-------|---------|
| `lon`, `lat` | required; where the point stands |
| `glyph` | drawn as `frame:point` draws it: the first character, on the point |
| `label` | drawn as `frame:label` draws it: the cell right of the point onward |
| `color` | a color as `frame:point` takes it, default `"accent"`; names follow the theme |
| `alt` | metres above the ground, used by the 3D view; default 0 |

Each mark needs a `glyph`, a `label` or both. An unknown field or a
non-number is an error.

Sets draw under whatever `frame:point` and `frame:label` draw in that frame,
and in the order they were added, so a plugin can keep every marker in a
set and draw a highlighted one on top per frame. One set is one handle
because the data it suits arrives in batches: 10000 planes cost one
call and one message per refresh, where a handle per mark would cost
10000 of each.

### Models

`ttymap.map.add_model{...}` places a wireframe in the world once; the
3D view draws it in every frame until it is removed, with nothing sent
again per frame. It returns a handle: `handle:set{...}` moves it,
`handle:remove()` drops it (idempotent; `set` on a removed handle does
nothing).

```lua
local plane = ttymap.map.add_model{
  segments = { { 0, -20, 2, 0, 19, 2 }, { -17, -7, 2, 17, -7, 2 } },
  scale = 1, color = "accent",
  lon = 138.73, lat = 35.36, alt = 4500, sea = true,
  heading = 90, pitch = 0, roll = 0,
}
plane:set{ lon = 138.74, heading = 95 }
plane:remove()
```

| Field | Meaning |
|-------|---------|
| `segments` | required; `{ x1, y1, z1, x2, y2, z2 }` lines in the model's own frame: x right, y ahead, z up, origin where it stands |
| `scale` | metres per model unit, default 1 |
| `color` | a color as `frame:point` takes it, default `"accent"`; names follow the theme |
| `lon`, `lat` | required on `add_model`; where the origin stands |
| `alt` | metres above the ground, or above the sea with `sea = true`; default 0 |
| `heading`, `pitch`, `roll` | degrees: clockwise from north, nose up, right wing down; default 0 |

`set` takes the pose fields (`lon`, `lat`, `alt`, `sea`, `heading`,
`pitch`, `roll`); omitted ones keep their value. Segments, scale and
color are fixed: remove the model and add another to change them. An
unknown field or a non-number is an error.

Models draw only in 3D, hidden behind nearer terrain and buildings and
under plugin lines and marks. One a few dots across draws as one dot
where it stands. The map's labels keep clear of the cells a model shows
on, as of each other: one in the way is left out, and comes back once it
has been clear for a few seconds, so a rocking wing does not make it
blink. A model hidden behind a building or ridge holds no labels back.
Plugin marks and per-frame labels are drawn over models as before. Changes ride the next redraw, throttled like overlays
(`ttymap.opt.runtime.overlay_redraw_ms`); a camera move redraws at once
and carries every change made before it, so a model moved in the same
tick as the camera shows in the same frame.

## Windows and palettes

- **`ttymap.window.open(spec) -> window`** — open a focused window
  floating over the map; `window:close()` closes it. Spec carries `name`, `place`, `render`, `items`, `count`,
  `selected`, `handle_key`, `keys`. `place` asks for `"left"` (the default),
  `"right"` or `"center"`; the user's `ttymap.opt.windows[<name>]` wins.
  The window is as tall as what `items` / `render` return, each called at
  most once per frame; `render` is shown while the list is empty. A spec
  with neither draws nothing. Both are passed the width inside the
  window, in columns: longer lines wrap. `selected` returns the index of
  the selected item, which stays in view, and optionally that of the
  last item to show along with it. A long list also gives `count()`, its
  number of items; `items` is then called as `items(width, first, n)` and
  returns only items `first` to `first + n - 1`, about as many as the
  window can show around the selection, so a list of thousands costs a
  window's worth of rows a frame. Without `count`, `items(width)`
  returns the whole list.
- **`ttymap.window.focused() -> { name, keys }`** — the window that
  has focus, with its spec's `keys`; `name` is `""` on the map. While
  the palette has focus, the window that had it before.
- **`ttymap.palette.open(spec) -> window`** — open a palette of your
  own. Spec carries `prompt`, `submit_mode`,
  `filter`, `items`, `execute`, `cancel`, `is_loading`, `select`. (No `poll` —
  async drain belongs in `on_tick`.) `cancel` fires on Esc and
  Enter+empty (default closes); `select(idx)` fires when the row the
  user is on changes, with its index, or nil once no row is left (to
  mark the candidate on the map, say); `submit_mode` controls when `filter`
  fires — `"on_each_key"` (default), `"debounced"` or `{ kind = "debounced", ms = N }`
  (400 ms by default),
  or `"on_enter"` (filter only on Enter+empty). `items()` returns the
  rows, `{ label, hint, color, kind }` each: `hint` is shown in brackets
  on the right; `color` colors the label, a name map drawing takes, an
  xterm-256 index or `"#rrggbb"` (what `frame:labels()` gives), made
  lighter or darker in its own hue where it is too close to the
  palette's background (WCAG 4.5:1) or, a gray, to the grey `kind`;
  `kind`, a short word for what the row is, is shown in grey beside the
  label when the row has room for it after the label and the hint.

A window's `handle_key(key)` gets `key.name`, the key in the notation of
`ttymap.keymap.set` (`"j"`, `"C-n"`, `"Down"`, `"F5"`; nil for other keys
and with Alt), besides `code`, `char`, `ctrl`, `shift` and `alt`.
`code` is one of `"Char"` (the letter is in `char`), `"Enter"`, `"Esc"`,
`"Tab"`, `"BackTab"`, `"Backspace"`, `"Up"`, `"Down"`, `"Left"`,
`"Right"`, `"Home"`, `"End"`, `"PageUp"`, `"PageDown"`, `"Delete"`,
`"Insert"`, `"F1"` to `"F12"`, or `"Other"` for any other key:

```lua
local spec = {
    handle_key = function(key)
        if key.name == "C-n" or key.name == "Down" then select(1) end
        if key.name == "q" or key.name == "Esc" then return { close = true } end
    end,
}
```

It returns nothing to keep the key, `{ close = true }` to close the
window, or `{ ignore = true }` to pass the key on.

Because every plugin shares one Lua state, **plugin-local upvalues**
(a `state` table, a `w` window-handle reference) are visible across
the plugin's own `register_*` callbacks. The toggle pattern works
exactly because the closures share the same module-level locals:

```lua
local w = nil
ttymap.register_keybind({ id = "mine", key = "i", invoke = function()
  if not w then w = ttymap.window.open(spec)
  elseif not w:show() then w:close(); w = nil
  end
end })
```

`\` hides all windows, and then the user cannot see what a toggle closes.
`w:show()` brings the windows back with that one focused and returns true,
or returns false when they were not hidden.

Whether a window toggles, opens twice or closes itself is the plugin's
choice: the host gives `open`, `:show()` and `:close()` (idempotent).

The help lists the keys of the window that had focus when it opened
(`ttymap.window.focused()`), then the bound plugin keys, then the map
keys (both from `ttymap.keymap.list()`). **The core names no
plugin.**

A window's keys live inline in the
`ttymap.window.open(spec)` spec via
`keys = { {key, label}, ... }`.

## Notifications, logs and costs

`ttymap.notify(msg [, opts])` is a top-level function on the
`ttymap` global — it enqueues a `notify`
event on the host bus. The bundled `ttymap.toast` lib
(`runtime/lua/ttymap/toast.lua`, wired up by
`runtime/init.lua`'s `require("ttymap.toast").setup()`) subscribes
via `ttymap.on_event("notify", ...)` and renders recent entries
bottom-right, over the windows. Pass `setup({ ttl_secs = …, ring_cap = …,
max_text_width = … })` to override the renderer knobs; skipping
the call disables the toast renderer entirely (the bus event still
fires for any other subscriber).

- **`ttymap.frame.tick_stats([opts]) -> table`** — per-frame Lua cost.
  `{ budget_ms, total = stat, subscribers = { stat + label, ... } }`, and
  `plugins = { plugin, ... }` with `opts.plugins = true`
  where `stat` is `{ last_ms, avg_ms, max_ms, calls, over_budget }`
  (`avg_ms` is a moving average) and `label` is where the callback
  was defined (`plugin/info.lua:138`). `total` covers the whole
  tick fan-out. A subscriber or fan-out over the 16 ms budget logs a
  warning at most once per 10 s with the overrun count; nothing is
  killed or disabled. The bundled `info` plugin shows `total.avg_ms`
  and, over budget, the slowest subscriber.
  `plugins` (built only when asked for)
  charges every callback a plugin registered — `on_tick`,
  `on_event`, keys and palette commands, window and palette specs,
  `ctl.handle`, a flight's or follower's `on_done` / `on_cancel` — to
  that plugin: the innermost `lua/plugin/<name>`
  file on the stack when it was registered, else the innermost Lua
  file (`ttymap.notify`, `init.lua`). A callback that runs another's
  (a `ttymap.notify` publishing to the toast lib) is charged only
  its own time. Each `plugin` is `{ name, frames, mean_ms, p95_ms,
  max_ms, marks, lines, models, bytes, parts }`, the costliest first:
  over its last 300 frames (a frame runs from one map tick to the
  next), Lua time per frame, and per frame the points and labels,
  polylines and models placed or moved, and the bytes those add to
  what the renderer is sent. `parts` is the time and calls since
  start by kind of callback (`tick`, `window`, `palette`, `key`,
  `event`, `ctl`, `camera`). The `Plugins` window shows each plugin's
  `mean_ms`; `ttymap ctl stats` prints the whole table.
- **`ttymap.frame.to_ansi() -> string|nil`** — terminal only: return
  the latest `MapFrame` rendered as an ANSI string, or `nil` if no frame has
  arrived yet. Producers (today: bundled `export.lua`) decide where +
  how to persist it.

### Data credits

A plugin that draws someone's data credits them on the attribution line,
after the map's own:

```lua
local attribution = require("ttymap.attribution")
local credit = attribution.add("Earthquakes: USGS")
-- when the layer is hidden:
credit:remove()
```

The same text added twice shows once.

## The control socket

- **`ttymap.ctl.handle(method, { doc = "...", params = { lon = "number?", ... } }, fn(params, reply))`**
  — answer the control socket's requests for `method` ([external
  control](usage.md#external-control-unix-only-opt-in)). `doc` and
  `params` are what the `methods` method lists. A param's type is
  `number`, `integer`, `string`, `boolean`, `any`, or a choice of
  strings (`'"2d"|"3d"'`); a trailing `?` makes it optional. The host
  holds each request to them, so `fn` sees only declared params of
  the declared types (an absent `params` is `{}`); a param named
  `wait` makes the host answer a request with `wait = true` only once
  the view has settled. A name already registered, the built-ins
  (`state`, `stats`, `command`, `wait`, `screen`, `lua`, `methods`) included,
  is an error, as is a bad spec. `params` is the request's JSON as a
  Lua table. Call `reply(result)` with a JSON-encodable value, or
  `reply(nil, message)` for an error, exactly once, now or from a
  later callback; a handler that raises answers with the error. The
  bundled `ttymap.ctl` lib adds `setup()` to this table, which
  registers `camera`, `goto` and `say`.

## Settings

The single-VM design enables the Neovim-style override pattern: a
plugin exports a config holder under `<runtime>/lua/ttymap/<name>.lua`,
the plugin reads it via `require`, and `init.lua` mutates it via
`require`:

```lua
-- runtime/lua/ttymap/here.lua  (config holder)
return { endpoint = "https://ipapi.co/json/" }
```

```lua
-- runtime/lua/ttymap/location.lua  (read by the `here` plugin, info, …)
local here = require "ttymap.here"
-- … on every lookup:
_job = ttymap.http.fetch(here.endpoint)
```

```lua
-- ~/.config/ttymap/init.lua  (user override)
require("ttymap.here").endpoint = "https://my-geoip.example.com/json"
```

The user touches one line in `init.lua` instead of forking the whole
plugin (the old whole-file shadow pattern is still available but is
now reserved for the rare case of a totally different plugin
implementation).

## Libraries

`require`-only Lua modules in `runtime/lua/ttymap/`, each useful from
any plugin or `init.lua`. Their files carry their own comments.

| Module                  | Surface                                                        |
| ----------------------- | -------------------------------------------------------------- |
| `ttymap.fmt`            | `.distance(meters)` — short human-readable distance string; `.width(s)` / `.wrap(s, cols, max_lines)` — display width (CJK as two columns) and wrapping |
| `ttymap.geo`            | `.distance(a, b)` (metres) / `.bearing(a, b)` (degrees `0..360`, nil where the points coincide) / `.compass(deg)` (`"NE"`) / `.destination(p, bearing, metres)` (the point that far along the great circle, `{ lon =, lat = }`) / `.wrap_lon(lon)` (into `-180..180`) — great-circle math over points `{ lon =, lat = }` |
| `ttymap.window`         | `.up_pressed` / `.down_pressed` / `.is_close_key` / `.cycle`, added to the host's `ttymap.window`: the lib returns that table |
| `ttymap.options`        | `.merge(defaults, opts)` → a new table: `opts` over `defaults`; a name `defaults` lacks is an error that lists the names it has (give an option without a default value `false`). A table option replaces the default whole |
| `ttymap.pack`           | `.setup(list)` — the plugin manager ([configuration.md](configuration.md#plugins-from-git-repositories)) |
| `ttymap.location`       | `.get(cb)` / `.refresh(cb)` / `.cached()` — shared IP-geoip user-location cache |
| `ttymap.nominatim`      | `.url(query, view?)` (10 results, ranked toward `view`, a `camera()` table) / `.viewbox(view)` / `.reverse_url(lon, lat)` / `.parse(payload, query?)` (places whose name contains `query` first, unless one is named it exactly; second result: whether any hit has a name, in any language, containing `query`) — Nominatim geocoding client |
| `ttymap.place_search`   | `.start(query, view?)` → a job whose `try_take()` gives the candidates `{ name, lon, lat }`, or nil and an error: Nominatim, and Photon too when no Nominatim hit has a name containing `query`, its hits so named first; among hits named alike, those inside the view's box nearest first unless a far one is much better known (`.near_first`). `plugin.search` and `goto` use it |
| `ttymap.ctl`            | `.setup()` — the control socket's `camera`, `goto` and `say` methods, added to the host's `ttymap.ctl`; `runtime/init.lua` calls it |
| `ttymap.toast`          | `.setup(opts?)` — draws `notify` events; `runtime/init.lua` calls it |
| `ttymap.attribution`    | `.add(text)` → a credit shown on the attribution line after the map's own until `credit:remove()`; `.list()` — see [Data credits](#data-credits) |
| `ttymap.caption`        | `.show(text, seconds?)` / `.clear()` — the caption box behind `ttymap ctl say` |

`ttymap.location` resolves "where is the user, in lon/lat" once
via IP geoip and serves the answer to every plugin that asks.
Three layers: in-memory (this session), `ttymap.storage` (across
sessions, TTL-bounded — default 24h), and an HTTP fetch against
`require("ttymap.here").endpoint` (the canonical source, shared
with the `here` plugin). Concurrent `loc.get` calls coalesce onto
a single in-flight job; the cb fires sync on cache hit or once the
shared response lands, with `{ lon =, lat =, source = }` (`source` is
`"memory"`, `"storage"` or `"network"`). A failed fetch (network error,
non-2xx status, or a response without lat/lon) fires `cb(nil)`
plus a `ttymap.notify` warning, and the next `loc.get` retries. `loc.refresh(cb)` skips the TTL
and always re-fetches; `loc.cached()` is a sync read that returns
`{ lon =, lat = }`, or nil on miss / stale, and never starts a fetch.

## Good to know

- `ttymap.json.parse` and `fetch(url, { json = true })` turn JSON `null`
  into `nil`, so a `null` in an array leaves a hole: walk it with a
  numeric `for` up to the length you expect, not `ipairs`.
- `os.time()` and `os.date()` work; for a deadline or an animation use
  `ttymap.now()`, which does not jump when the wall clock does.
- A plugin key takes precedence over a built-in action on the same key:
  `key = "f"` hides the map's own `f` until the plugin's handle is
  removed.
- `ttymap.opt.*` is read once `init.lua` has run; a plugin reads it, it
  does not set it.

## Editor support

`runtime/lua/ttymap/_meta.lua` declares the `ttymap` global for
[lua-language-server](https://luals.github.io/): every namespace, the
per-frame `frame`, the handles, and their types. Add `runtime/lua` of
your ttymap (or `~/.local/share/ttymap/lua` after `make install`) to
`Lua.workspace.library`, and declare `ttymap` a global. A test keeps the
file in step with what the host gives.
