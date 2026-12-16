# Lua subsystem

How the Lua side works inside. What a plugin can call:
[plugin-api.md](plugin-api.md). What each bundled plugin does:
[plugins.md](plugins.md). The crate's place in the system:
[architecture.md](architecture.md).

The plugin system is Lua only (`mlua`, Lua 5.4 vendored). The Rust side
is the binding layer.

## Plugin model

nvim-style. **A `.lua` file (or `<name>/init.lua` directory) under a
`<runtime>/lua/plugin/` layer is a require-able plugin module**; there
is no `register_plugin` ceremony. Activation is explicit: every plugin
is `require`-d from an `init.lua` file or loaded by `ttymap.pack`.
Identity = the require name (also used for log tags).

A plugin joins the host's loops with `ttymap.on_event`, `ttymap.on_tick`,
`ttymap.register_palette_command` or `ttymap.register_keybind`. Windows
and palettes are opened from inside callbacks with `ttymap.window.open` /
`ttymap.palette.open`.

## Module layout (`ttymap-lua/src/`)

Split by intent, not by domain. Each file's `//!` header says more.

| File | Job |
|---|---|
| `lib.rs` | `build_subsystem(defaults, startup)`: creates the VM, installs the API, runs the bundled `init.lua`. The one entry point |
| `vm.rs` | the VM and its two `package.searchers` entries (below) |
| `runtimepath.rs` | the runtime layers ([configuration.md](configuration.md#runtime-path-resolution)) |
| `init_lua.rs` | `ttymap.opt` / `ttymap.keymap`, `run_system_init_lua` / `run_init_file`, reading `ttymap.opt` back; `read_init_lua_config_only` for `snap` |
| `handle.rs` | `LuaHandle`, what the App holds: drains ops, runs the tick, mirrors the camera |
| `host.rs` | `LuaHostShared` (attribution, built-in key rows, focused window, latest frame) and `LuaHostHandles` (the camera mirror) |
| `registrar.rs` | `LuaRegistry`, the live table of keys and palette rows `register_*` pushes into |
| `tick.rs` | `TickRegistry`, the `on_tick` subscribers, run once per frame with `(frame, dt)` |
| `map_api.rs` | `MapApi`, the per-frame draw surface (no mlua) |
| `objects.rs` | models and mark sets, sent to the engine as diffs |
| `plugin_stats.rs` | Lua time and draw counts per plugin |
| `api/` | the `ttymap` global, one file per namespace (`api/map.rs` is `ttymap.map`); `mod.rs` assembles it and adds `notify` / `on_event`; `register.rs` is `register_*` / `on_event`; `imperative.rs` is `window`, `palette`, `frame`, `ctl`, `on_tick`, `now` and the `ttymap.api` shim; `ns.rs` makes a namespace refuse a colon call |
| `bridge/` | Lua specs as Rust traits: `LuaCardComponent` (a window), `LuaPaletteProvider`, and the handles returned to Lua (`OpsCloseHandle`, `RegistryRemoveHandle`, `EventHandle`) |
| `*_tests.rs` | plugins and libs driven with stubs (`test_support.rs`) |

`ttymap.on_event` subscribers attach to `EventBus`
(`ttymap-shared/src/event/`), a main-thread bus shared with non-Lua
subscribers. An error in one callback is logged, shown once and
swallowed, so one broken plugin cannot stop the host. Per-frame
callbacks are not on the bus: `on_tick` subscribes to `TickRegistry`.

`runtime/lua/ttymap/_meta.lua` declares the global for editors;
`meta_tests.rs` checks it against the VM.

## Single shared Lua state

One VM for everything (Neovim-style). `init.lua` runs in it first, then
every bundled and user plugin loads in it, then every callback for the
program's life runs in it. So `init.lua`'s `require "ttymap.<name>"` and
a plugin's resolve to **the same cached table**: `init.lua` can change a
settings table before the plugin loads, and the plugin reads the changed
value.

## Drain pattern (host ↔ plugin)

Lua is fire-and-forget; the App drains once per loop iteration.
Plugin intent goes into one typed buffer, the `OpsBuffer` every `api/`
namespace shares, as `Op::Push`, `Op::Close`, `Op::Show`,
`Op::Command(UserCommand)` or `Op::Publish(Event)`
(`ttymap-tui/src/compositor/op.rs`):

- `ttymap.map.set_camera{...}` → `Op::Command(UserCommand::Map(MapAction::SetCamera))`
- `ttymap.window.open(spec)` / `ttymap.palette.open(spec)` → `Op::Push { id, component }`
- `ttymap.notify(msg, opts)` → `Op::Publish(Event::Notify { ... })`

`LuaHandle::drain_ops` hands the App the queued ops; `App::apply_ops`
applies them through the compositor and `App::dispatch`.

Per-frame overlays use another path. The overlay sink (`OverlayThrottle`
in `ttymap-tui/src/overlay.rs`) is lent to each frame's `MapApi`;
plugins push lines into it during `on_tick` (over a 3D frame, points and
labels too), and the App drains it right after `ui::draw` into the next
`EngineCommand::Draw`. The flat renderer paints them after the symbols,
OR-merged into the braille cells; the 3D view draws lines and marks last
(`view3d/marks.rs`). The render thread keeps the last overlays for
redraws that bring none (a tile arriving, a theme change).

Models (`ttymap.map.add_model`) and mark sets (`ttymap.map.add_marks`)
are not resent. The Lua host keeps them (`objects.rs`) and each `Draw`
carries only what changed (`objects`: put, pose, marks, remove). The
engine keeps them in `render/objects.rs` and draws them into each 3D
frame; on the flat map `LuaHandle::tick` draws the kept marks before
the plugins' ticks. An engine restart or a theme change sends all of
them again.

## Live host-state read-back

`ttymap.map.camera()` reads a shared `Arc<Mutex<ViewMirror>>` (the
viewport, and whether 3D is on and not easing out). The App refreshes
it through `LuaHandle::sync_view` in `App::request_map_redraw`, so every
view change is mirrored before the frame showing it is requested. The
values are right in every callback, not only inside a window's.

## Loading

The runtime layers are listed in
[configuration.md](configuration.md#runtime-path-resolution). Layer 2,
`<workspace-root>/runtime`, is a path baked in at compile time; on a
user's machine it does not exist and drops out.

`vm.rs` puts each layer's `lua/` on `package.path` and adds two
searchers: one replaces the standard file searcher so chunk names are
short (`runtime/lua/plugin/help.lua`, which `plugin_stats.rs` reads to
charge time to a plugin), and one at the end walks the layers for
`<layer>/lua/<dot/path>.lua`. Plugins resolve like any other module:
`require "plugin.<name>"` finds `<layer>/lua/plugin/<name>.lua` or
`<name>/init.lua`, and `package.loaded` makes a second `require` a no-op.
Rust loads no plugin by name.

`lua/plugin/<name>` is a plugin: its top level calls `register_*` and
the like. `lua/ttymap/<name>` is a lib that returns a table (`ttymap.fmt`,
`ttymap.user_config`) with no side effects. Both sit on the same
`package.path`; the split is only a convention.

## Config chain

Rust runs **only** the bundled `runtime/init.lua`, after
`build_subsystem` has installed `ttymap.opt`, `ttymap.keymap` and the
API. That file decides when to load the user's `init.lua`; Rust does not
even know its path (`runtime/lua/ttymap/user_config.lua` does). Its
section comments give the order:

1. seed `ttymap.opt.*` and the default keys (the documented schema);
2. set up the `ttymap.toast` and `ttymap.ctl` libs;
3. `require` the shipped plugins, each through `ttymap.user_config.try`,
   so one that fails is left out and the rest still load;
4. `require("ttymap.user_config").load()`: the user's `init.lua`;
5. `require("ttymap.pack").add_defaults()`: the fetched plugins of each
   default repository the user did not declare.

Then Rust runs the `ttymap -c <LUA>` chunk, if any, and only then reads
`ttymap.opt` back. Unlike the files above, an error in it ends ttymap.
Map moves queued by any of them apply when the event loop starts.

An error in any `init.lua` is logged and the host keeps booting. One in
the user's `init.lua`, or in a user file loaded in place of a bundled
one, also shows as a notification naming its file and line. Files are
named from their root (`init.lua`, `lua/plugin/help.lua` in the config
dir; `runtime/...` in another layer) so a long path cannot push the line
out of Lua's 60-byte chunk name. The log has the full path.

A shipped plugin cannot be disabled from the user's `init.lua`: it has
already registered. To replace the bundled set, point `$TTYMAP_RUNTIME`
at a runtime layer with its own `init.lua`.

## Bundled plugins

`runtime/lua/plugin/` holds the plugins needed offline or on every
start; `runtime/init.lua` requires them. `plugins/lua/plugin/` holds the
ones `ttymap.pack` fetches; `runtime/lua/ttymap/pack/defaults.lua` names
them. Those stay in this repository so that one change can cover the Lua
API and the plugins that use it. A directory plugin's entry is
`<plugin>/init.lua`; its other files load as `require
"plugin.<plugin>.<name>"`.

## Plugin manager (`ttymap.pack`)

Plugins can also live in their own git repositories. The user declares
them in `init.lua` (see [configuration.md](configuration.md#plugins-from-git-repositories))
and the manager fetches, pins and loads them. It is Lua only, built on
`ttymap.process` and `ttymap.data_dir`; the Rust side does not know it
exists.

| Module | Job |
|---|---|
| `ttymap.pack` | `setup(list)`, `add_defaults()`, loading, the two palette commands, `list()`, `run(kind)` |
| `ttymap.pack.defaults` | the default repositories and the plugins each offers |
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
- A package's plugins are required in order; then its `config(opts)` runs,
  or else each plugin module that returned a table with `setup` gets
  `setup(opts)`. An error in one fails that plugin, or with `config` the
  package, and the rest go on.
- A declaration of a default repository starts from its default entry:
  the fields it gives replace those, the rest stay.
- Nothing is updated behind the user's back, except ttymap's own plugins
  (below): a checkout that differs from
  the lockfile or the declaration loads as it is, with a notification.
- Files a user edited in a checkout are never overwritten; the operation
  fails for that package instead.
- `list()` tells what is installed: `{ packages, problems }`, a fresh copy
  each call. A package has `id`, `bundled` (true for a default repository),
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
  than plugins that appear a second late. If that fails, or takes more than
  10 seconds, the old code loads, with one info notice and the state
  `differs`; a fetch failure is then only logged. A fetch that lands after
  the old code loaded asks for a restart.
- In a checkout of ttymap (a runtime layer named `runtime` with the plugins
  in a sibling `plugins/lua/plugin/`) it loads from there: no fetch, no
  record, not touched by the palette commands. The sibling ranks right
  after that layer's `lua/` in `package.path`, above any installed copy.

A declaration with `dir` skips the checkout: its `lua/` is appended to
`package.path` like a checkout's, it is not in the lockfile, and the
palette commands leave it alone. Laying out a plugin repository:
[plugin-api.md](plugin-api.md#in-a-git-repository).
