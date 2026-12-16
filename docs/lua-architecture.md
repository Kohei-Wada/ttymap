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
  (see [plugin-api.md](plugin-api.md#events))
- `ttymap.on_tick(fn)` — per-frame work, multiple calls per
  script stack
- `register_palette_command({ label, invoke [, id, key] })` — palette row,
  bound to `key` too when it has one
- `register_keybind({ id, key, invoke [, label, on_release] })` — top-level key with no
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

What a plugin can call, for plugin authors: [plugin-api.md](plugin-api.md).
`api::install` (`ttymap-lua/src/api/mod.rs`) builds it. A namespace is a
table of functions (`api/ns.rs`); each refuses a colon call by checking
whether its first argument is the namespace itself. The per-frame `frame`
is a table built inside `Lua::scope` (`make_map_table` in
`ttymap-lua/src/api/map.rs`) over the host-side `MapApi`
(`ttymap-lua/src/map_api.rs`). `runtime/lua/ttymap/_meta.lua` declares
the global for editors; `meta_tests.rs` checks it against the VM.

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

`runtime/lua/plugin/` holds the fourteen needed offline or on every start,
all `require`-d from `runtime/init.lua`:

```
attribution.lua  bookmark.lua     center.lua         compass.lua
export.lua       find.lua         help.lua           here.lua
info.lua         plugins.lua      scalebar.lua       search.lua
sky.lua          turn_hint.lua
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

## Shared libraries and user plugins

The `require`-only libraries under `runtime/lua/ttymap/` and where a
user's plugins go are described for authors in
[plugin-api.md](plugin-api.md#libraries).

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

See [plugin-api.md](plugin-api.md#in-a-git-repository). A declaration
with `dir` skips the checkout: its `lua/` is appended to `package.path`
like a checkout's, it is not in the lockfile, and the palette commands
leave it alone.

## Keys in the help

The help lists the keys of the window that had focus when it opened
(`ttymap.window.focused()`), then the bound plugin keys, then the map
keys (both from `ttymap.keymap.list()`). **The core names no
plugin.**

A window's keys live inline in the
`ttymap.window.open(spec)` spec via
`keys = { {key, label}, ... }`.
