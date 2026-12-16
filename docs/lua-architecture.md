# Lua subsystem

ttymap's plugin system is Lua-only. The in-tree plugins live in
`runtime/lua/plugin/` (shipped) and `plugins/lua/plugin/` (fetched by
`ttymap.pack`); the Rust side is the binding layer. `mlua` with
Lua 5.4 vendored.

## Plugin model

nvim-style. **A `.lua` file (or `<name>/init.lua` directory) under a
`<runtime>/lua/plugin/` layer is a require-able plugin module** — there
is no `register_plugin` ceremony. Activation is explicit: every plugin
is `require`-d from an `init.lua` file or loaded by `ttymap.pack`. The
bundled `runtime/init.lua` requires the shipped set; the user's `~/.config/ttymap/init.lua` may
add or override. Identity = the require name (also used for log tags).

A script joins host loops by calling some combination of:

- `ttymap.on_event(name, fn)` — generic pub/sub subscription; the
  callback fires once per host event with event-specific args
  (see [Event bus](#event-bus) below)
- `ttymap.on_tick(fn)` — per-frame work, multiple calls per
  script stack
- `register_palette_command({ label, invoke [, id, key] })` — palette row,
  bound to `key` too when it has one
- `register_keybind({ id, key, invoke [, label] })` — top-level key with no
  palette row

At least one of those is required at script load. Everything dynamic
(panels, palettes) is *imperative*, opened from inside callbacks via
`ttymap.window.open` / `ttymap.palette.open`.

## Module layout (`ttymap-lua/src/`)

Split by intent, not by domain:

```
ttymap-lua/src/
  lib.rs           LuaSubsystem + build_subsystem(defaults, startup)
                   (creates the VM, installs API surface, runs the
                   init.lua chain — single entry point, no separate
                   walker)
  vm.rs            new_lua + install_builtin_searcher (any
                   `<layer>/lua/<dot.path>.lua`, including
                   `plugin.<name>`) — standard `package.path`,
                   no custom plugin searcher
  tick.rs          TickRegistry — the on_tick subscribers, called
                   once per frame with (frame, dt); separate from the
                   EventBus, which carries no mlua types
  runtimepath.rs   runtime path resolution (env > workspace runtime/ >
                   XDG config > XDG data > /usr/local > /usr)
  init_lua.rs      run_init_lua_chain (system → user init.lua in
                   the shared VM); read_init_lua_config_only is
                   the snap-only thin path
  handle.rs        LuaHandle — host plumbing held by App
                   (drain_ops, tick, sync_view, set_current_frame,
                   set_attribution). Event publishing is not on
                   this surface — App accumulates events into a
                   buffer and publishes through the single
                   bus.publish call site in App::run.
  registrar.rs     LuaRegistry — live registry of activations +
                   palette entries; `register_*` calls push directly
                   here, Lua handles `:remove()` drop entries by ID
  map_api.rs       host-side MapApi struct (per-frame draw surface,
                   ratatui buffer + projection + theme; no mlua)
  host.rs          host-side Lua-runtime state (LuaHostShared,
                   LuaHostHandles, NotifyEntry) — Rust
                   structs the api/ namespaces read/write
  objects.rs       kept models and mark sets (add_model /
                   add_marks), sent to the engine as diffs
  plugin_stats.rs  per-plugin Lua time and draw counts
                   (tick_stats{plugins=true}, ctl stats)
  api/             Rust→Lua API binding (the `ttymap` global).
                   File ↔ Lua-namespace 1:1 (file name = `ttymap.<X>`).
    mod.rs         install() — assembles the namespaces;
                   also installs top-level `ttymap.notify` /
                   `ttymap.on_event` on the global
    ns.rs          Namespace: a table of functions called with a dot;
                   a colon call is an error that names the dot
    args.rs        unknown keys / values and lat checks
    http.rs        ttymap.http   .fetch / .fetch_cached / .url_encode
    json.rs        ttymap.json   .parse / .stringify
                                  (lua_to_json shared with storage.rs)
    process.rs     ttymap.process .spawn (background programs, no shell)
    sgp4.rs        ttymap.sgp4   TLE parse / propagate
    map.rs         ttymap.map    HostMap (camera/set_camera,
                                 fly/follow, add_model/add_marks)
                                + make_map_table (per-frame on_tick `frame` arg)
    keymap.rs      ttymap.keymap .list (set / del come from init_lua.rs)
    log.rs         ttymap.log    .info / .warn / .error
    tile.rs        ttymap.tile   .attribution
    storage.rs     ttymap.storage .open(ns) -> Store userdata
                                  (:get(k, default) / :set(k, v) / :delete(k);
                                   JSON-on-disk under XDG data dir; atomic
                                   write; corrupt / missing → default)
    register.rs    `ttymap.register_*` / `on_event` — every call pushes
                   directly into the live LuaRegistry / EventBus and
                   returns a Lua-facing handle (no deferred capture)
    imperative.rs  `ttymap.{window,palette,frame,ctl}`, `on_tick`, `now`;
                   `ttymap.api`, which names where each moved
  bridge/          Lua→Rust trait adapters
    handle.rs           shared dispatch plumbing
    card_component.rs   LuaCardComponent: Component for a Lua spec
    palette_provider.rs LuaPaletteProvider: PaletteProvider for a spec
    card_parse.rs       Lua-table → CardSpec parsing helpers
    ops_close_handle.rs OpsCloseHandle returned by window.open /
                        palette.open — :close() enqueues Op::Close,
                        :show() Op::Show
    event_handle.rs     EventHandle returned by on_event / on_tick
    registrar_handle.rs RegistryRemoveHandle returned by
                        register_palette_command / register_keybind —
                        :remove() drops the matching entry from the
                        live LuaRegistry by ID
```

The host-side pub/sub registry that `ttymap.on_event` subscribers
attach to is **`EventBus`** (`ttymap-shared/src/event/`) — a plain
main-thread bus shared with non-Lua subscribers, not a Lua-only type;
`EventBus::publish(Event::*)` drives it. Per-frame callbacks are not
on the bus: `on_tick` subscribes to `TickRegistry` (`tick.rs`), which
`LuaHandle` runs once per frame against a live `MapApi`.

## Key Rust types

- **`LuaCardComponent`** (`bridge/card_component.rs`) — implements
  `Component` by dispatching to a Lua spec table. One per
  `ttymap.window.open(spec)` call.
- **`LuaPaletteProvider`** (`bridge/palette_provider.rs`) — same idea
  for `PaletteProvider`. Built by `from_spec`.
- **`OpsCloseHandle`** (`bridge/ops_close_handle.rs`) — userdata
  returned to Lua by `window.open` / `palette.open`. `:close()`
  enqueues `Op::Close(id)` on the shared `OpsBuffer`; the App pops
  the matching component on its next drain (idempotent). `:show()`
  enqueues `Op::Show(id)`, only while the windows are hidden.
- **`RegistryRemoveHandle`** (`bridge/registrar_handle.rs`) — userdata
  returned to Lua by `register_palette_command` / `register_keybind`.
  `:remove()` drops the entry from the live registry by ID.
- **`LuaBridgeHandle`** (`bridge/handle.rs`) — shared dispatch plumbing
  for both window and palette callback paths.
- **`LuaHandle`** (`handle.rs`) — what the App holds: drains ops, runs
  the per-frame tick, mirrors the camera into the Lua getters.
- **`EventBus`** (`ttymap-shared/src/event/`) — pub/sub registry keyed
  by event name. Every `ttymap.on_event(name, fn)` call lands as a
  subscriber under that name; `EventBus::publish(Event::*)` runs the
  bucket. Errors from one callback are logged, shown once and
  swallowed so a single broken plugin can't freeze the host. The bus is shared with non-Lua
  subscribers.
- **`TickRegistry`** (`tick.rs`) — the `on_tick` subscribers, run once
  per frame with `(frame, dt)`; it times each one for `tick_stats()`,
  and holds the `PluginStats` (`plugin_stats.rs`) every kind of
  callback charges its plugin's time to.
- **`LuaHostShared`** (`host.rs`) — runtime-data carrier
  (attribution, built-in key rows, focused window),
  Arc-cloned into each namespace.
- **`LuaRegistry`** (`registrar.rs`) — live `Rc<RefCell<...>>`
  registry of activations + palette entries that `ttymap.register_*`
  push directly into. `BaseLayer` borrows it on each keypress; the
  `:` palette-installer borrows it on each open; Lua-side
  `RegistryRemoveHandle:remove()` mutably borrow it to drop entries by ID.

## Plugin runtime API (`ttymap` global)

Built by `ttymap::install` (`ttymap-lua/src/api/mod.rs`). A namespace
is a table of functions, called with a dot: `ttymap.http.fetch(url)`.
Only things that hold state take a colon: a `Job`, a `Store`, a handle,
a follower, and the per-frame `frame`. `ttymap.http:fetch(url)` is an
error that says to use the dot.

| Namespace        | Methods                                                                                        |
|------------------|------------------------------------------------------------------------------------------------|
| `ttymap.http`    | `.fetch(url [, opts])` (opts: `method` / `headers` / `form` for POST + auth'd requests; `json = true` hands back the decoded body instead of the text: parsed on the worker thread, its tables built at most 2 ms per `try_take`, so a large feed never stalls a frame, and malformed JSON comes back as `err` `"json: …"`), `.fetch_cached(url, ttl_secs)`, `.url_encode(s)`. Both fetches return a `Job`: `local body, err = job:try_take()` is `nil, nil` while in flight, `body, nil` on success, `nil, err` on network error / non-2xx / non-UTF-8 body; each outcome is delivered once. When the request fails and `fetch_cached` has a disk copy, it serves that and says so with a third value: `body, nil, { stale = true, age = seconds, err = "…" }`. `job:cancel()` discards it |
| `ttymap.map`     | `.camera()` → `{lon, lat, zoom, heading, pitch, mode}` (see [Camera](#camera)), `.set_camera{...}` changes any of those fields at once, `.fly(target, opts?)` / `.follow{...}` (see [Who drives the camera](#who-drives-the-camera)), `.add_model{...}` places a 3D wireframe kept until removed (see [Models](#models)), `.add_marks{...}` keeps points and labels drawn every frame until removed (see [Marks](#marks)), `.set_labels_visible(bool)` (all map labels), `.set_layer_visible(name, bool)` (every feature of one tile layer the map draws, e.g. `"water"`, `"building"`; another name is an error) |
| `ttymap.json`    | `.parse(s)` → value, or `nil, err`; `.stringify(value)` → string                               |
| `ttymap.process` | `.spawn(argv [, opts])` runs a program in the background, without a shell or a terminal (`opts.cwd`; `opts.env = { NAME = "value" }`, where `false` removes a variable). Returns a `Job`: `local result, err = job:try_take()` is `nil, nil` while running, then once either `{ code, stdout, stderr }` or `nil, err`. A non-zero exit is a result; `err` means the program could not run. `job:cancel()` stops it (SIGTERM, then SIGKILL a second later; immediate on Windows) and discards the outcome |
| `ttymap.sgp4`    | `.parse_tle(text)` → handle, or `nil, err`; `.parse_tles(text)` → handles, and `err` when none parse; `.propagate(handle, t?)` → `{ lon, lat, alt, speed }` (metres above the ellipsoid, m/s), `.propagate_batch` |
| `ttymap.tile`    | `.attribution()`                                                                               |
| `ttymap.keymap`  | `.set(name, keys)`, `.del(name)`, `.list()` → `{ { id, keys, label, builtin }, … }`: every built-in action, then every plugin key (`keys` empty when unbound) |
| `ttymap.log`     | `.info(msg)`, `.warn(msg)`, `.error(msg)` — forward to host log at target `lua`                |
| `ttymap.storage` | `.open(namespace)` → `Store`; `Store:get(key, default)`, `.set(key, v)`, `.delete(key)`        |

Four plain values sit beside them: `ttymap.version`, `ttymap.data_dir`
(the per-user data directory), `ttymap.config_dir` (the per-user runtime
layer) and `ttymap.runtime_path` (the resolved runtime layers, highest
priority first). Both directories are `nil` when none could be resolved. On macOS
`config_dir` is not where `init.lua` is.

### Mistakes are errors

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

### Activation surfaces

Top-level functions the script's setup body calls. Each returns a
disposable handle whose `:remove()` (`:close()` for the
compositor-stack openers) drops that registration — one VS-Code-style
shape, so a plugin can keep its handles and drop them all the same way.

- `ttymap.on_event(name, fn) -> EventHandle` — subscribe to a host
  event by name. See the [Event bus](#event-bus) for the canonical
  event-name set. `:remove()` drops the subscriber from the bus.
- `ttymap.on_tick(fn [, opts]) -> EventHandle` — call `fn(frame, dt)` once
  per frame, `dt` being the seconds since the previous frame (0 on the
  first). `:remove()` drops the subscriber. With `opts.before_map` it
  also runs before the first map frame arrives, over a `frame` with no
  map: screen-space text draws, points and labels draw nothing (notify
  uses this so popups show while the map loads).
- `ttymap.register_palette_command({ label, invoke [, id, key] }) -> RegistryRemoveHandle`
  — adds a palette row whose `invoke` callback runs in the shared
  Lua state when selected. With `key` (a key string or a list of them)
  the command is bound to those keys on the map too, and the palette and
  the help show them; `key` needs an `id`. An `id` without a `key` adds an
  unbound key the user can bind. `:remove()` drops the row and the key;
  the next palette open won't list it.
- `ttymap.register_keybind({ id, key, invoke [, label] }) -> RegistryRemoveHandle`
  — a key on the map with no palette row. `:remove()` drops it; the next
  press of that key falls through to the keymap as if the plugin had
  never bound it.

Keys use the notation of `ttymap.keymap.set` (`"x"`, `"C-x"`, `"Left"`,
`"Enter"`, …); anything else is an error. The `id` is the name the user
rebinds the key by: `ttymap.keymap.set("help", "H")`, or
`ttymap.keymap.del("help")` to unbind it. It may not be a built-in action
or the `id` of another live key. A user's `init.lua` may rebind a plugin
that registers later.

Removal is idempotent — calling `:remove()` on an
already-dropped handle is a no-op. If the palette is open with an
entry visible at the moment a plugin removes it, selecting that
entry afterwards silently no-ops (the `CommandSeed`'s id-based
lookup against the registry returns `None`).

### Event bus

`ttymap.on_event(name, fn)` registers a callback against the host
`EventBus` (`ttymap-shared/src/event/`). Every bucket runs through
`EventBus::publish(Event::*)` with a typed `Event` payload; the name
an event is published under is `Event::name()`, and `Event::NAMES`
lists them all. `on_event` with any other name is an error, so a typo
fails at load instead of never firing. Per-frame work is not an event:
it subscribes with `ttymap.on_tick`.

| Name              | Fired                                                 | Payload              |
|-------------------|-------------------------------------------------------|----------------------|
| `notify`          | `ttymap.notify(...)` or any host notify call           | `{ message, level }` |

Subscribers under different names are independent. One broken
subscriber doesn't stop the others — errors are logged, shown once
and the dispatch loop continues.

### Imperative primitives

Called from inside callbacks (palette invoke, keybind, on_tick):

- **`ttymap.window.open(spec) -> OpsCloseHandle`** — push a focused
  `LuaCardComponent` onto the compositor stack: a window floating over
  the map. Spec carries `name`, `place`, `render`, `items`, `count`,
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
- **`ttymap.palette.open(spec) -> OpsCloseHandle`** — push a
  palette-mode component. Spec carries `prompt`, `submit_mode`,
  `filter`, `items`, `execute`, `cancel`, `is_loading`, `select`. (No `poll` —
  async drain belongs in `on_tick`.) `cancel` fires on Esc and
  Enter+empty (default closes); `select(idx)` fires when the row the
  user is on changes, with its index, or nil once no row is left (to
  mark the candidate on the map, say); `submit_mode` controls when `filter`
  fires — `"on_each_key"` (default), `{ kind = "debounced", ms = N }`,
  or `"on_enter"` (filter only on Enter+empty).
- **`ttymap.frame.to_ansi() -> string|nil`** — return the latest
  `MapFrame` rendered as an ANSI string, or `nil` if no frame has
  arrived yet. Producers (today: bundled `export.lua`) decide where +
  how to persist it.
- **`ttymap.on_tick(fn [, opts])`** — subscribe a per-frame callback
  receiving the `frame` (below) and `dt`, the seconds since the previous
  frame. Stacks across calls. Frames are paced to at most ~60 Hz
  (20 Hz when idle), so a callback that moves the camera every tick
  runs at that rate, not at the engine's render rate (#343). The rate
  varies, so anything timed scales by `dt` rather than counting calls.
- **`ttymap.now() -> number`** — a monotonic clock in
  seconds. Only differences mean anything. Use it for a deadline or
  for progress measured from a start time, so a timer started between
  frames still lasts its full length.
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

`ttymap.api.*`, where `window`, `palette`, `frame` and `ctl` lived
before, is kept for one release: every name under it is an error that
names the new place (`ttymap.api.frame.on_tick is now ttymap.on_tick`).

`ttymap.notify(msg [, opts])` is a top-level function on the
`ttymap` global — it enqueues a `notify`
event on the host bus. The bundled `ttymap.toast` lib
(`runtime/lua/ttymap/toast.lua`, wired up by
`runtime/init.lua`'s `require("ttymap.toast").setup()`) subscribes
via `ttymap.on_event("notify", ...)` and renders recent entries
bottom-right, over the windows. Pass `setup({ ttl_s = …, ring_cap = …,
max_text_width = … })` to override the renderer knobs; skipping
the call disables the toast renderer entirely (the bus event still
fires for any other subscriber).

### MapApi (per-frame drawing)

Bridged via a per-frame Lua table built inside `Lua::scope`
(`make_map_table` in `ttymap-lua/src/api/map.rs`) over the host-side
`MapApi` struct (`ttymap-lua/src/map_api.rs`). Methods: `point`, `label`, `text_anchored`,
`text_at(col, row, text, color, opts)` (text from an absolute cell of
the map, cut at its edge, e.g. over a name from `labels`; `{ reverse =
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
everything else is under them.

`frame:meters_per_cell()` is the metres of ground one terminal cell spans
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
`"accent_alt"`, `"muted"`, `"road"`, any window style (`"highlight"`, `"link"`, `"selected"`, `"muted_fg"`), any [`ttymap.opt.colors`](configuration.md#colors) name (`"water"`, `"label_city"`, …) or an xterm-256 index; window lines take the same names except the `ttymap.opt.colors` ones. An unknown name falls back to the default and logs a warning once. **All drawing for non-window plugins
happens here.**

Screen positions and the ground, flat or 3D, turned or not; cells are
absolute terminal cells, as the mouse reports them:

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
[3d-view.md](3d-view.md#screen-and-ground)).

The names the map wrote into the frame, flat or 3D:

```lua
for _, l in ipairs(frame:labels()) do  -- { text, lon, lat, col, row }
    -- l.text in ttymap.opt.render.language, l.lon / l.lat the place it names,
    -- l.col / l.row the absolute cell its first character is in
end
```

In the order the engine placed them. Names it left out because they
would overlap another are not in the list; names a window covers are.

The ground and the camera of a 3D frame:

```lua
local m = frame:elevation(lon, lat)  -- metres above sea level, or nil
local eye = frame:eye()              -- { lon, lat, alt, fov }, or nil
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
cells across. Nil on the flat map.

Like the rest of this table they read the frame on screen, synchronously,
so they lag the latest camera by the frames in flight; they cost
nothing until called.

### Camera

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
alt=, distance= }` changes any of these in one dispatch; omitted fields
keep their value, and an unknown field or a non-number is an error. Center and zoom apply
at once (zoom is clamped to the map's range). Heading applies at once
too, on the flat map as in 3D; pitch only in 3D (clamped to `10..78`),
and the flat map ignores it. A `mode` change eases in or out of 3D like
the `3` key, toward the given heading and pitch.

Two more fields place the 3D camera off the ground, for a camera that
chases or rides something in the air; the flat map ignores them:

- `alt`: metres above the ground at the center of the point the camera
  circles, as for models and marks; with `sea = true`, metres above the
  sea. `alt = false` goes back to the ground, and leaving 3D does too. It needs terrain on: without it the camera
  circles the ground. The ground is drawn as far, and in as much detail,
  as from a camera circling the ground with its eye as high.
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
`ttymap.map.camera()` shows where it stopped.

`ttymap.map.follow({ on_cancel = fn }) -> follower` is for a camera that
follows something, set each tick. It takes the camera at once, so a flight
started before its first `set` cancels it. `follower:set{ lon=, lat=, zoom=,
heading=, pitch=, mode=, alt=, sea=, distance= }` moves the camera at once, as
`set_camera` does, and takes those axes. Once it is cancelled, `on_cancel` runs and
`set` does nothing, so a plugin that keeps calling it does not fight the
user. `follow{ release = { ... } }`, a `set_camera` table, is where the
camera goes when something else ends the follower, before that move: a
move with its own zoom keeps it, `n` or `3` end at the release's (`tps`
comes back to zoom 16 this way). `follower:stop()` lets go without `on_cancel`; `follower:active()`
is false after either. Smoothing is the plugin's: it knows how its
target moves (`tps` swings its heading toward the plane's a little
each tick).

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
where it stands. Changes ride the next redraw, throttled like overlays
(`ttymap.opt.runtime.overlay_redraw_ms`); a camera move redraws at once
and carries every change made before it, so a model moved in the same
tick as the camera shows in the same frame.

## Single shared Lua state

ttymap runs **one** Lua VM for the whole subsystem (Neovim-style).
`init.lua` runs in it first; then every bundled and user plugin
loads in the same state; then every callback for the program's
lifetime fires in the same state:

- every `on_tick` callback runs there,
- every palette `invoke` / keybind `callback` runs there,
- any window / palette `spec` is built there,
- `init.lua`'s `require "ttymap.<name>"` and a plugin's
  `require "ttymap.<name>"` resolve to **the same cached table**, so
  init.lua can mutate a config holder before the plugin loads and
  the plugin reads the mutated value when it loads.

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

Component visibility / multi-instance / one-shot self-closing are all
**plugin-side policy decisions**. Rust just gives you `open` (returns
a handle), `:show()` and `:close()` (idempotent flip).

### Per-plugin config from `init.lua`

The single-VM design enables the Neovim-style override pattern: a
plugin exports a config holder under `<runtime>/lua/ttymap/<name>.lua`,
the plugin reads it via `require`, and `init.lua` mutates it via
`require`:

```lua
-- runtime/lua/ttymap/here.lua  (config holder)
return { endpoint = "https://ipapi.co/json/" }

-- runtime/lua/ttymap/location.lua  (read by the `here` plugin, info, …)
local here = require "ttymap.here"
-- … on every lookup:
_job = ttymap.http.fetch(here.endpoint)

-- ~/.config/ttymap/init.lua  (user override)
require("ttymap.here").endpoint = "https://my-geoip.example.com/json"
```

The user touches one line in `init.lua` instead of forking the whole
plugin (the old whole-file shadow pattern is still available but is
now reserved for the rare case of a totally different plugin
implementation).

## Drain pattern (host ↔ plugin)

Lua side is fire-and-forget; App drains per tick. Plugin-emitted
intent flows through a single typed buffer — the `OpsBuffer` shared
with each api/ namespace — carrying `Op::Push`, `Op::Close`,
`Op::Show`, `Op::Command(UserCommand)`, and `Op::Publish(Event)` variants
(`compositor/op.rs`). Examples:

- `ttymap.map.set_camera{...}` → `Op::Command(UserCommand::Map(MapAction::SetCamera))`
- `ttymap.window.open(spec)` / `ttymap.palette.open(spec)`
  → `Op::Push { id, component }`
- `ttymap.notify(msg, opts)` → `Op::Publish(Event::Notify { ... })`

`LuaHandle::drain_ops` (`ttymap-lua/src/handle.rs`) hands the App the queued
`Op`s once per loop iteration; `App::apply_ops` applies them
through the compositor and the dispatch entry point.

`frame:polyline` overlays use a separate sink: `App.overlay.sink:
Overlays` (`ttymap-tui/src/overlay.rs`) is borrowed by the per-frame
`MapApi`, plugins push during `on_tick`, App drains the sink
immediately after `ui::draw` into the next
`RenderTask::Draw { viewport, overlays, objects }`. Render thread paints
overlays in a third pass after symbols (subpixel granularity preserved
via OR-merge into existing braille cells). Over a 3D frame `point` and
`label` go into the same sink as marks, and the 3D view draws lines and
marks last (`view3d/marks.rs`). The render thread keeps the last
overlays for redraws that bring none (a tile arriving, a theme change).

Models from `ttymap.map.add_model` and mark sets from
`ttymap.map.add_marks` are not resent: the Lua host keeps them
(`ttymap-lua/src/objects.rs`) and every `Draw` carries only what changed
since the last (`objects`: put, pose, marks, remove). The engine keeps
them in `RenderPipeline` (`render/objects.rs`) and draws them into each
3D frame; over the flat map `LuaHandle::tick` draws the kept marks into
the buffer before the plugins' ticks. An engine restart or a theme
change sends all of them again.

## Live host-state read-back

`ttymap.map.camera()` reads a
shared `Arc<Mutex<ViewMirror>>` cell (the viewport, and whether 3D is
on and not easing out). The host refreshes it through
`LuaHandle::sync_view` in `App::request_map_redraw`, so every view
change (and every 3D camera step) is mirrored before the frame showing
it is requested. That means the values are correct in **every**
callback path — palette `invoke`, `register_keybind` callbacks,
`on_tick` — not just inside an active window's dispatch. The cell is
shared with `HostMap` userdata via the same Arc.

## Runtime path resolution

Neovim-style ordered list (`runtimepath.rs`). Every layer whose
directory exists counts:

1. `$TTYMAP_RUNTIME` (env override)
2. `<workspace-root>/runtime` (dev — wins over stale install)
3. `$XDG_CONFIG_HOME/ttymap` (user)
4. `$XDG_DATA_HOME/ttymap` (bundled — `~/.local/share/ttymap`)
5. `/usr/local/share/ttymap`, then `/usr/share/ttymap` (distro
   package — `make install-system`)

Layer 2 path is the maintainer's home dir baked at compile time; on a
user machine it doesn't exist and is filtered out, so user > bundled
in production. Layer 5 ranks last so a per-user `make install` always
shadows a packaged copy; on a machine with no distro package those
paths simply don't exist.

Plugins resolve as **plain Lua modules** under
`<layer>/lua/plugin/<name>.lua` (or
`<layer>/lua/plugin/<name>/init.lua`). They share the same
`package.path` mechanism as any other lib — bundled `runtime/init.lua`
activates the shipped ones by name with `require "plugin.<name>"`. There is no
custom searcher: the chunk runs
once, `register_*` calls inside push directly into the live
registry, and Lua's `package.loaded` cache makes a duplicate
`require` from user init.lua a no-op.

Rust loads no plugin by name and owns no searcher logic — it only
owns the `ttymap.runtime_path` primitive (used to extend
`package.path` for every layer), and reads `lua/plugin/<name>` out of
chunk names only to charge Lua time to a plugin (`plugin_stats.rs`).
`package.path` carries `<layer>/lua/` only.

A plugin may also return a table for other Lua to call. `plugin.bookmark`
returns `open(name)`: it goes to a bookmark at once, with its saved
camera (zoom and heading, and in 3D pitch), or notifies that there is
none with that name.

### `lua/plugin/` vs `lua/ttymap/`

- `<layer>/lua/plugin/<name>.lua` or
  `<layer>/lua/plugin/<name>/init.lua` — a plugin: a `.lua` file
  whose top level calls `register_palette_command` /
  `register_keybind` / `on_event` to add itself to the runtime.
  `require "plugin.<name>"` from init.lua activates it. Sub-modules
  resolve as `require "plugin.<name>.<sub>"`.
- `<layer>/lua/ttymap/<name>.lua` — a lib: a `.lua` file that
  returns a module table for callers to use (`ttymap.fmt`,
  `ttymap.notify`, `ttymap.user_config`). No `register_*` side
  effects.

Both are reachable from the same `package.path` — the convention
is purely organisational. A "plugin" can be moved under `ttymap/`
to be a lib (or vice versa) without any host-side changes.

### `make install`

Runs `cargo install --path .`, then copies `runtime/lua/` and
`runtime/init.lua` under `~/.local/share/ttymap/`. `cargo install`
alone fails fast with a "did you make install?" message.

## Config (`init.lua` chain) — also the plugin entry point

Rust runs **only** the bundled `<bundled-tier>/init.lua`. That file
is in charge of when (and whether) to load the user's init.lua
— Lua-side ordering policy, no Rust involvement. Rust does not
even name the user-config path: that's owned by a Lua lib,
`ttymap.user_config`, at `runtime/lua/ttymap/user_config.lua`.

By the time bundled init.lua runs, the API surface is fully
installed: `build_subsystem` does `ttymap.opt` / `ttymap.keymap`
pre-pass, then `api::install` adds `http` / `map` / `api` /
`register_*` / `notify` / `on_event`, then the plugin-aware
`package.searchers` entry is inserted. Then the bundled init.lua
runs and drives the rest.

The bundled init.lua's job (`runtime/init.lua` at the workspace root) — standard
layered order (system → bundled → user):

1. Seed `ttymap.opt.*` with bundled defaults (mostly redundant with
   Rust seeds; serves as the documented schema).
2. `require` the shipped plugins — they register before user
   config sees the registry.
3. `require("ttymap.user_config").load()` — resolves the user
   init.lua path (`$XDG_CONFIG_HOME/ttymap/init.lua` or
   `$HOME/.config/ttymap/init.lua`) and `dofile`s it.
4. `require("ttymap.pack").add_defaults()` — loads the fetched plugins,
   unless the user declared them.

User init.lua can then:

- mutate `ttymap.opt.*` (last-wins on the shared table)
- call `ttymap.keymap.set/del`
- `require "plugin.<name>"` to activate user plugins (their
  registrations stack on top of bundled in the registry)
- call `:remove()` on handles returned by their own
  `register_palette_command` / `register_keybind` / `on_event` to
  drop registrations later

After that Rust runs the `ttymap -c <LUA>` chunk, if there is one, and only
then reads `ttymap.opt` back. Unlike the files above, an error in it ends
ttymap. Map moves and other queued effects of all of them are applied when
the event loop starts.

The user chooses among the fetched plugins by declaring ttymap's
repository (see [configuration.md](configuration.md#choosing-plugins)).
Disabling a shipped one is intentionally not part of this flow (it has
already registered by the time user runs). To opt out of the bundled set
wholesale, point `$TTYMAP_RUNTIME` at a custom runtime layer with your own
`init.lua`.

`ttymap.opt.*` exposes:

- **`opt.*` leaves** — pre-populated table tree seeded from Rust
  defaults. User mutates leaves.
- **`keymap.set(...)`** / **`keymap.del(...)`** — backed by a shared
  `KeybindingOverrides` map. The built-in actions read it once
  `init.lua` has run; plugin keys read it on every press.

To replace the bundled defaults wholesale (e.g. fork the plugin set),
set `$TTYMAP_RUNTIME` to your own runtime layer with its own
`init.lua`.

Errors in any `init.lua` are logged + recovered; the host keeps booting.
An error in the user's `init.lua`, or in a user file that the bundled
`init.lua` loads in place of a bundled one, also shows as a
notification naming its file and line. Files are named from their
root, so a long config dir can't push the line out of Lua's 60-byte
name: `init.lua` and `lua/plugin/help.lua` in the config dir,
`runtime/init.lua` and `runtime/lua/plugin/help.lua` in another
runtime layer. The log names the full path. The bundled `init.lua` loads
each bundled lib and plugin through `ttymap.user_config.try`, so one
that fails is left out and the rest, the user's `init.lua` and the
fetched plugins still load.

## Bundled plugins

What each one does, for users: [plugins.md](plugins.md).

20 total. Each plugin is a reference implementation of one shape —
always-on chrome (`attribution`, `scalebar`, `compass`), one-shot
notification (`turn_hint`), toggleable overlay (`center`, `here`,
`terminator`), toggleable window (`info`, `aircraft`, `satellite`,
`wiki`, `bookmark`, `plugins`, `help`), palette one-shot (`export`,
`quake`), palette one-shot plus window (`geohash`), palette provider
(`search`), camera follower with a 3D model (`tps`: `ttymap.map.follow`,
`ttymap.map.add_model`), or quick game (`geo_quiz`).

`runtime/lua/plugin/` holds the thirteen needed offline or on every start,
all `require`-d from `runtime/init.lua`:

```
attribution.lua  bookmark.lua     center.lua         compass.lua
export.lua       help.lua         here.lua           info.lua
plugins.lua      scalebar.lua     search.lua         turn_hint.lua
```

`plugins/lua/plugin/` holds the 8 that `ttymap.pack` fetches. They stay
in this repository so that one change can cover the Lua API and the
plugins using it; `runtime/lua/ttymap/pack/defaults.lua` lists them:

```
aircraft/        geo_quiz.lua     geohash/         quake.lua
satellite/       terminator.lua   tps/             wiki/
```

The toast renderer for `ttymap.notify(...)` lives as a lib at
`runtime/lua/ttymap/toast.lua`, not as a plugin — it's
infrastructure for every plugin's notify calls, with knobs that
naturally belong on a `setup({...})` call. `runtime/init.lua`
wires it up via `require("ttymap.toast").setup()`.

Directory plugins (`aircraft/`, `geohash/`, `satellite/`, `tps/`,
`wiki/`) use `<plugin>/init.lua` as the entry; sibling files load via
`require "plugin.<plugin>.<name>"`.

`satellite` is a **single multi-sat tracker** — one palette entry,
one panel showing every configured satellite (ISS + Hubble bundled,
plus whatever the user appends to `satellite/init.lua`'s spec list).
Per-sat key chars (`i` / `h` …) inside the panel toggle individual
visibility. TLE fetch (CelesTrak) and SGP4 propagation
(`ttymap.sgp4`) run per visible sat from inside `on_tick`.

## Shared libraries (`runtime/lua/ttymap/`)

`require`-only Lua modules (no plugin discovery, no `register_*`
side effects). Each is independently useful from any plugin or
`init.lua`. Keep the Rust bridge primitive — composition lives
here.

| Module                  | Surface                                                        |
| ----------------------- | -------------------------------------------------------------- |
| `ttymap.fmt`            | `.distance(meters)` — short human-readable distance string; `.width(s)` / `.wrap(s, cols, max_lines)` — display width (CJK as two columns) and wrapping |
| `ttymap.geo`            | `.distance(a, b)` (metres) / `.bearing(a, b)` (degrees `0..360`, nil where the points coincide) / `.compass(deg)` (`"NE"`) — great-circle math over points `{ lon =, lat = }` |
| `ttymap.window`         | `.up_pressed` / `.down_pressed` / `.is_close_key` / `.cycle`, added to the host's `ttymap.window`: the lib returns that table |
| `ttymap.cities`         | array of `{lon, lat, name, country}` — ~170 worldwide cities  |
| `ttymap.pack`           | `.setup(list)` — [plugin manager](#plugin-manager-ttymappack) |
| `ttymap.location`       | `.get(cb)` / `.refresh(cb)` / `.cached()` — shared IP-geoip user-location cache |
| `ttymap.nominatim`      | `.url(query, view?)` (10 results, ranked toward `view`, a `camera()` table) / `.viewbox(view)` / `.reverse_url(lon, lat)` / `.parse(payload, query?)` (places whose name contains `query` first, unless one is named it exactly; second result: whether any hit has a name, in any language, containing `query`) — Nominatim geocoding client |
| `ttymap.place_search`   | `.start(query, view?)` → a job whose `try_take()` gives the candidates `{ name, lon, lat }`, or nil and an error: Nominatim, and Photon too when no Nominatim hit has a name containing `query`, its hits so named first; among hits named alike, those inside the view's box nearest first unless a far one is much better known (`.near_first`). `plugin.search` and `goto` use it |
| `ttymap.ctl`            | `.setup()` — the control socket's `camera`, `goto` and `say` methods, added to the host's `ttymap.ctl`; `runtime/init.lua` calls it |
| `ttymap.toast`          | `.setup(opts?)` — draws `notify` events; `runtime/init.lua` calls it |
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

## User plugins

Drop a `*.lua` file (or a `<plugin>/init.lua` directory) into
`~/.config/ttymap/lua/plugin/`, then add `require "plugin.<name>"` to
`~/.config/ttymap/init.lua` to activate it. Auto-discovery was
removed — the require makes activation explicit and gives you
control over load order. `~/.config/ttymap/lua/plugin/` files without
a corresponding require are silently ignored.

The directory layout lets a large plugin spread its source across
`<plugin>/init.lua` + sibling files (`<plugin>/state.lua`, etc.)
reachable via `require "plugin.<plugin>.state"`.

## Plugin manager (`ttymap.pack`)

Plugins can also live in their own git repositories. The user declares
them in `init.lua` (see [configuration.md](configuration.md#plugins-from-git-repositories))
and the manager fetches, pins and loads them. It is Lua only, built on
`ttymap.process` and `ttymap.data_dir`; the Rust side does not know it
exists.

| Module | Job |
|---|---|
| `ttymap.pack` | `setup(list)`, `add_defaults()`, loading, the two palette commands, `list()`, `run(kind)` |
| `ttymap.pack.defaults` | ttymap's own repository and the plugins it offers |
| `ttymap.pack.spec` | one declaration → a normalized package (pure) |
| `ttymap.pack.lock` | reads and writes `pack-lock.json` and `following.json` |
| `ttymap.pack.runner` | the git steps: a coroutine polled from `on_tick` |

- A checkout lives at `<ttymap.data_dir>/pack/<id>`, with `id` the source
  without scheme, credentials and `.git` (`github.com/owner/repo`). It is
  shallow and detached.
- `setup` loads what is installed, without starting a process. Only a
  package with no checkout is fetched, after the first frame.
- A package's `lua/` is **appended** to `package.path`, so it can never
  replace a bundled or user file. A plugin name that is already loaded is
  reported and skipped.
- `root` names the directory inside the repository that holds `lua/`.
- Nothing is updated behind the user's back, except ttymap's own plugins
  (below): a checkout that differs from
  the lockfile or the declaration loads as it is, with a notification.
- Files a user edited in a checkout are never overwritten; the operation
  fails for that package instead.
- `list()` tells what is installed: `{ packages, problems }`, a fresh copy
  each call. A package has `id`, `bundled` (true for ttymap's own),
  `source` (without credentials), `version`,
  `commit`, `checkout`, `plugins` (`name` and `state`: `loaded`, `failed`
  or `waiting`), and a `state`: `waiting`, `working`, `differs` (from the
  lockfile), `ok`, or `failed` with a `message`. `problems` are the `setup`
  entries that could not be read. `run("update")` and `run("restore")` do
  what the palette commands do.
- Notifications are one line each. git's own message goes to the log
  (`ttymap --log`).

### ttymap's own plugins

`add_defaults()`, which the bundled `init.lua` calls last, declares
`Kohei-Wada/ttymap` unless the user did. For that repository `spec` fills in
`root = "plugins"`, the names in `ttymap.pack.defaults`, and, when no
`version` is given, the tag of the running ttymap. Without a `version` the
package **follows** ttymap:

- Its commit is recorded in `<ttymap.data_dir>/pack/following.json`, never
  in the user's `pack-lock.json`.
- When the record does not match the running version, the new code is
  fetched *before* anything loads: old plugins against a new API are worse
  than plugins that appear a second late. If that fails, the old code loads.
- In a checkout of ttymap (a runtime layer named `runtime` with the plugins
  in a sibling `plugins/lua/plugin/`) it loads from there: no fetch, no
  record, not touched by the palette commands. The sibling ranks right
  after that layer's `lua/` in `package.path`, above any installed copy.

### Laying out a plugin repository

A repository mirrors the runtime layout and may hold several plugins:

```
my-plugins/
  lua/plugin/hello.lua      loaded as require "plugin.hello"
  lua/hello/config.lua      optional: config the user can set
```

`lua/plugin/<name>.lua` is the same file a user plugin would be: its top
level calls `register_*`. Settings belong in a lib under `lua/<name>/`,
which the user's `config` function changes before the plugin loads.
`ttymap.*` is the core's: a plugin's lib there could be hidden by one the
core adds later.

```lua
-- lua/hello/config.lua
return { greeting = "hello" }

-- lua/plugin/hello.lua
local settings = require "hello.config"

ttymap.register_palette_command({
    label = "Say hello",
    invoke = function() ttymap.notify(settings.greeting) end,
})
```

Plugin and lib names are shared by everything that is loaded, so pick ones
that are unlikely to collide. Tag releases, so users can pin them.

## Keys in the help

The help lists the keys of the window that had focus when it opened
(`ttymap.window.focused()`), then the bound plugin keys, then the map
keys (both from `ttymap.keymap.list()`). **The core names no
plugin.**

A window's keys live inline in the
`ttymap.window.open(spec)` spec via
`keys = { {key, label}, ... }`.
