# Lua subsystem

How the Lua side works inside. What a plugin can call:
[Writing plugins](plugin-api.md). What each bundled plugin does:
[Bundled plugins](plugins.md). The crate's place in the system:
[Architecture](architecture.md).

Plugins are Lua only (`mlua`, Lua 5.4); Rust is the binding
layer.

## Plugin model

Neovim-style. **A `.lua` file (or `<name>/init.lua` directory) under a
`<runtime>/lua/plugin/` layer is a require-able plugin module**; there
is no `register_plugin` ceremony. Activation is explicit: every plugin
is `require`-d from an `init.lua` file or loaded by `ttymap.pack`.
Identity = the require name (also used for log tags).

A plugin joins the host's loops with `ttymap.on_event`, `ttymap.on_tick`,
`ttymap.register_palette_command` or `ttymap.register_keybind`. Windows
and palettes are opened from inside callbacks with `ttymap.window.open` /
`ttymap.palette.open`.

## Module layout (`ttymap-lua/src/`)

Split by intent, not by domain; each file's `//!` header says what it
does. `lib.rs`'s `build_subsystem(defaults, startup)` is the one entry
point: it creates the VM, installs the API and runs the bundled
`init.lua`. `LuaHandle` (`handle.rs`) is what the App holds. The
`ttymap` global is `api/`, one module per namespace (`api/map/` is
`ttymap.map`); `bridge/` turns Lua specs into Rust traits
(`LuaCardComponent`, `LuaPaletteProvider`). `map_api.rs` (under
`api/draw.rs`, the `on_tick` `frame`) uses no mlua. The `*_tests.rs`
files drive plugins and libs with stubs (`test_support.rs`).

`ttymap.on_event` subscribers sit on `EventBus`
(`ttymap-shared/src/event/`), shared with non-Lua subscribers; `on_tick`
is not on it. An error in a callback is logged, shown once and
swallowed, so one broken plugin cannot stop the host.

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

`ttymap.map.set_camera{...}` becomes an `Op::Command`,
`ttymap.window.open(spec)` an `Op::Push`, `ttymap.notify` an
`Op::Publish`. `LuaHandle::drain_ops` hands them to the App, which
applies them through the compositor and `App::dispatch`.

Per-frame overlays take another path: the overlay sink
(`ttymap-tui/src/overlay.rs`) is lent to each frame's `MapApi`, plugins
push into it during `on_tick`, and the App drains it after `ui::compose`
into the next `EngineCommand::Draw`. The flat map OR-merges the lines
into the braille cells after the symbols and writes the points and
labels over all; the 3D view draws them last. The
render thread keeps the last overlays for redraws that bring none (a
tile arriving, a theme change).

Models and mark sets are not resent: the Lua host keeps them
(`objects.rs`) and each `Draw` carries only what changed; the engine
keeps them (`render/objects.rs`) and draws them in every frame, the
marks under those of the frame's plugins. An engine
restart or a theme change sends them all again.

## Live host-state read-back

`ttymap.map.camera()` reads a shared `ViewMirror`, refreshed by
`LuaHandle::sync_view` in `App::request_map_redraw`, so a view change is
mirrored before its frame is requested and is right in every callback.

## Loading

The runtime layers are listed in
[Configuration](configuration.md#runtime-path-resolution). Layer 2,
`<workspace-root>/runtime`, is a path baked in at compile time; on a
user's machine it does not exist and drops out.

`vm.rs` puts each layer's `lua/` on `package.path` and adds two
searchers: one replaces the file searcher so chunk names are short
(`plugin_stats.rs` reads them to charge time to a plugin), one walks
the layers for `<layer>/lua/<dot/path>.lua`. Plugins resolve like any other module:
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

An error in any `init.lua` is logged and the host keeps booting; one in
the user's files also shows as a notification naming file and line.
Chunk names start at the layer's root (`lua/plugin/help.lua`) so a long
path cannot push the line out of Lua's 60-byte chunk name; the log has
the full path.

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
them in `init.lua` (see [Configuration](plugins-from-git.md#plugins-from-git-repositories))
and the manager fetches, pins and loads them. It is Lua only, built on
`ttymap.process` and `ttymap.data_dir`; the Rust side does not know it
exists. `ttymap.pack` holds `setup`, `add_defaults`, loading and the
palette commands; `pack.defaults` the default repositories; `pack.spec`
turns a declaration into a package (pure); `pack.lock` the lockfiles;
`pack.runner` the git steps, a coroutine polled from `on_tick`.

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
  (below): a checkout that differs from the lockfile or the declaration
  loads as it is, with a notification.
- Files a user edited in a checkout are never overwritten; the operation
  fails for that package instead.
- `list()` returns `{ packages, problems }`, a fresh copy each call. A
  package has `id`, `bundled`, `source` (without credentials), `version`,
  `commit`, `checkout`, `plugins` (`name`, `state`: `loaded`, `failed`,
  `waiting`) and a `state` (`waiting`, `working`, `differs` from the
  lockfile, `ok`, or `failed` with a `message`); `problems` are `setup`
  entries that could not be read. `run("update")` and `run("restore")`
  do what the palette commands do.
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
[Writing plugins](plugin-api.md#in-a-git-repository).
