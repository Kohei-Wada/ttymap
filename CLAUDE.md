# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

## Project

ttymap is a terminal map viewer in Rust. It draws Mapbox Vector Tiles from
OpenFreeMap (OpenMapTiles schema) as Unicode braille, as a flat map or a 3D
view with buildings and terrain. Almost every feature is a Lua plugin.

## Build and run

Build, test and lint as CI does: [CONTRIBUTING.md](CONTRIBUTING.md#dev-workflow).

```bash
cargo run -- --lat 35.68 --lon 139.76 --zoom 10
cargo run -- -c 'ttymap.map.set_camera{ mode = "3d" }'   # run Lua after init.lua
cargo run -- --log                                       # log to $XDG_STATE_HOME/ttymap/ttymap.log
cargo run -- --listen                                    # control socket; drive it with `cargo run -- ctl state`
cargo run -- snap --lat 35.68 --lon 139.76 --zoom 15 --3d 0,55   # one frame as ANSI; --3d HEADING,PITCH
```

Keys and flags: [docs/usage.md](docs/usage.md); `snap` and every `ctl` command: [docs/scripting.md](docs/scripting.md).

## Where to read

| Before you change | Read |
|---|---|
| anything | [docs/architecture.md](docs/architecture.md): crates, processes, threads, message and render flow |
| how state changes, what goes through `UserCommand` | [docs/design.md](docs/design.md) |
| the 3D view or terrain | [docs/3d-renderer.md](docs/3d-renderer.md) and [docs/3d-globe.md](docs/3d-globe.md) (how it is drawn) and [docs/3d-view.md](docs/3d-view.md) (what users see) |
| the Lua API | [docs/plugin-api.md](docs/plugin-api.md) and its parts `docs/plugin-*.md` (what a plugin can call) and [docs/lua-architecture.md](docs/lua-architecture.md) (how it works inside) |
| options, keys, colors | [docs/configuration.md](docs/configuration.md) |
| a plugin's behavior | [docs/plugins.md](docs/plugins.md), the flight [docs/flight.md](docs/flight.md) |
| loading plugins, `ttymap.pack` | [docs/plugins-from-git.md](docs/plugins-from-git.md) |

Each fact has one home among these. Change it there and link to it;
do not copy it into another file.

## Writing docs

Follow [CONTRIBUTING.md](CONTRIBUTING.md#docs): no history or measurements in the docs,
and a page over its word limit is cut or split, never given a higher limit.

## Rules the code does not show

- `ttymap-engine` does not depend on ratatui, crossterm or mlua. Which
  crates may use them is in `deny.toml`; keys past the terminal are
  `ttymap_shared::key` ([docs/architecture.md](docs/architecture.md#layers)).
- The parent process owns the only camera (`MapState`); the engine child
  draws the viewport it is sent. `App::dispatch` is the one place state
  changes.
- The engine's pitch is 90 = straight down. Lua, keys and `snap --3d` use
  0 = straight down and convert at the boundary.
- Scene code in `render/view3d/` hands what it draws to `record::Out` and
  never names `Layers`, `Dots`, `MapCell` or `pack`; `view3d/seam_tests.rs`
  fails if it does (`labels.rs` and `marks.rs` excepted).
- "Plugin" is a Lua idea only. Rust loads no plugin by name; it reads
  `lua/plugin/<name>` out of chunk names only to charge Lua time to it.
- A change to the `ttymap` global updates its part of the plugin API docs
  (`docs/plugin-api.md` or `docs/plugin-*.md`) and
  `runtime/lua/ttymap/_meta.lua`; `meta_tests.rs` checks `_meta.lua`
  against the VM.
- The flight's specs in `plugins/test/` run the ```lua blocks in
  `docs/flight.md` and `docs/flight-api.md` (the glider, its settings, the
  shadow and the kites). Edit them with the specs in mind.
