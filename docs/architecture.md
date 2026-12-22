# Architecture

The system-level reference: crates, processes, threads, message and
render flow, focus. The Lua side: [Lua subsystem](lua-architecture.md).
The reasons behind the rules: [Design philosophy](design.md). The 3D renderer:
[3D renderer](3d-renderer.md).

## Crates

Seven crates (#351). Each depends only on crates above it in this list;
Cargo rejects anything else.

| Crate | What it holds | Depends on |
|---|---|---|
| `ttymap-engine` | Tiles (fetch, decode, cache), styler, flat and 3D renderer, `MapState` and the camera, `MapFrame`, color data, IPC types, HTTP client. **No ratatui, crossterm or mlua.** | nothing |
| `ttymap-shared` | `UserCommand`, `EventBus` / `Event`, keys (`key`) and `Input` (`input`) | engine |
| `ttymap-config` | `Config` / `RuntimeConfig` (engine config plus app knobs), `KeybindingOverrides`, XDG dirs | engine |
| `ttymap-tui` | compositor, palette, ratatui theme adapter, input (keymap, mouse, release), `AppEvent`, overlay sink | engine, shared, config |
| `ttymap-lua` | the Lua VM and the `ttymap` global; see [Lua subsystem](lua-architecture.md) | engine, shared, config, tui |
| `ttymap-cli` | `snap`, `ctl` and the `engine-worker` subcommand | engine, shared, config, lua |
| `ttymap-app` | `App` (state hub and event loop), `main.rs`, terminal I/O, `EngineHandle`, control socket, logging, `--record` and `replay` (it draws PNGs as `ctl screen` does). Builds the `ttymap` binary. | all |

`runtime/` (bundled `init.lua`, libs and plugins) and `plugins/` (the
plugins `ttymap.pack` fetches) sit at the workspace root, not in a crate.

Inside a crate, modules are flat peers named for what they do. A strict
`core/` / `front/` split (#212 Phase 4) was tried and reverted: it forced
too many exceptions (sidebar policy was "UI" but lived in core because
the dispatcher owned it; `theme_id` leaked into core because every
command tracked it). The real layering boundary is between crates.

## Layers

Only `ttymap-cli` and `ttymap-app` use crossterm; ratatui
only `ttymap-tui`, `ttymap-app` and, for now, `ttymap-lua`; mlua only `ttymap-lua`. The bans
in `deny.toml` fail CI otherwise.

Input is `ttymap_shared::input::Input` (keys pressed, repeated and let
go, mouse, resize, focus lost), with keys in `ttymap_shared::key`,
ttymap's own names for them. The input thread turns terminal
events into them (`ttymap_app::input::Translator`), the one place
crossterm's events appear, and decides there when a key counts as let
go. The App, the compositor, the keymap and the Lua host see only
those.

## Processes

`ttymap` is one binary with two roles (#348):

```text
ttymap                  ← UI parent (default role)
ttymap engine-worker    ← engine child (clap subcommand)
```

The parent owns input, drawing, the Lua runtime, the compositor, and
the only `MapState` (the camera). The child owns the tile cache, the
fetch and decode pipeline and the render thread, and no camera: it draws
the `Viewport` it is sent. On a `MapAction` the parent updates
`MapState` and sends `EngineCommand::Draw { id, time, mode, viewport,
overlays }`. Lua's `ttymap.map.camera()` reads the parent's copy, never
crossing the pipe.

The engine keeps the objects Lua places between draws. Before a `Draw`,
the parent sends a `Put`, `Move` or `Remove` for each one that changed.

They talk over the child's stdin and stdout, postcard-framed
(`ttymap-engine/src/ipc.rs`). The first command, `Init`, carries the
protocol version; an engine of another version answers with an error
and exits. The start location stays in the parent. The parent end is
`ttymap-app/src/engine_handle.rs`. `engine-worker` is dispatched before
the Lua runtime path is resolved, so a missing runtime never stops the
worker.

`snap` and `replay` drive the engine in their own process
(`tile::build` + `RenderPipeline`, no render thread). `--record` writes
each command the writer thread sends and each `Screen`'s changed cells.

## Message flow

```text
raw event
  ↓ keyboard / mouse / Lua callback / tile arrival / frame timer / control socket
  ↓ 0..N AppEvent (Command / FrameReady / Input / Wake / Bus / EngineDied / EngineError / Control)
  ↓
App::dispatch(UserCommand)        one match arm per variant (ttymap-app/src/app/mod.rs)
    UserCommand::Map(action)    → MapState::process_action
    everything else             → UI state, the engine, or the compositor
```

`App::dispatch` is the only place state changes. Handlers do not call
`bus.publish`: they push into `pending_events`, and
`App::publish_pending` publishes them once per loop iteration.

Keys and the mouse take different paths to `UserCommand`:

```text
key event
  ↓ Compositor::handle_key(event, ctx) -> Vec<Op>:
    [reserved]  Tab / Shift-Tab   → UserCommand::CycleFocus(…)
    [focused]   focused component's handle_key(event, &mut win)
                  ↓ win.emit / win.open / win.close / win.ignore
    [fallback]  only if the focused component called win.ignore()
                and focus isn't already on BaseLayer
                → re-deliver to BaseLayer (keymap + activation table + `gg` sequence)

mouse event
  ↓ MouseAdapter::translate(event) → Vec<UserCommand>:
    every event   → UserCommand::CursorMoved(col, row)
    drag          → UserCommand::Map(MapAction::Drag { dx, dy, secondary })
                    (secondary = right or Ctrl + left; MapState turns
                    the 3D camera with it, else pans)
    scroll        → UserCommand::Map(MapAction::ZoomAt { anchor_*, zoom_in })
```

## Render flow

Rendering is decoupled from fetching. The render thread builds a
`MapFrame` from the current `Viewport`; the main thread shows it. A
`Draw` hurries (draws with the tiles at hand, again as more arrive
once `Draw`s pause, a later `Draw` replacing one not drawn yet) or
waits for every tile and then draws whole, for `ctl screen`, `snap` and
`replay`. A frame carries its view, so overlays line up with a stale
frame too.

Flat map: `Viewport` → visible tiles → R-tree query per layer → a
`Picture` (shapes in paint order) → `Canvas` packs it into braille →
`MapFrame` (cells of `ch`, `fg`, `bg`). In 3D, `render/view3d/` draws it
instead ([3D renderer](3d-renderer.md)).

```text
main thread: ui::compose(&mut Screen, DrawInputs { .. }), then
Screen::present into the terminal's buffer. Screen (screen.rs) is the
latest MapFrame and a Grid (grid.rs) of the cells over it:
  1. LuaHandle::tick → TickRegistry::dispatch: every on_tick callback
     runs once with a MapApi, drawing into the Grid and queueing
     overlays (lines; over a 3D frame also points and labels, which the
     engine projects); text they anchor without `front` goes on after
     the last of them, over their marks
  2. the compositor draws the windows, unless hidden
     (compositor/layout.rs places them; a column that does not fit
     folds all but the one focused last to its title), then the
     palette, into a buffer whose drawn cells join the Grid
  3. text anchored with `front = true`, over the windows
  4. the drained overlay sink goes out with the next EngineCommand::Draw
```

## Focus

Focus is an index into the compositor stack, separate from stack
order. Pushing a modal focuses it; `Tab` moves focus back to the base
layer without popping the modal. Cycling never reorders the stack.

The compositor also remembers the order windows were last focused in,
which decides what is drawn when there is not room for all of them.
Focus on the map or the palette does not change that order. Hiding the
windows (`\`) sends keys to the map.

There is no framework-side dedup: pressing an activation key twice
pushes two instances, and toggling is the plugin's job. Why:
[Design philosophy](design.md#why-no-framework-side-dedup).

## Threads

| Process | Thread | Job |
|---|---|---|
| parent | main | event loop, compositor, Lua, UI state, draw |
| parent | `ttymap-engine-writer` | `EngineCommand` mpsc → child stdin |
| parent | `ttymap-engine-reader` | child stdout → `AppEvent::FrameReady` etc. |
| parent | `terminal-write` | writes each painted frame to the terminal in one write |
| parent | input | polls `crossterm::event` with a timeout, then reads; sends `Input`, and a key's release once it counts |
| parent | frame timer | wakes the loop |
| parent | control | `--listen`: accept, one thread per client |
| parent | `ttymap.http` | one per request; also decodes JSON for `json = true` |
| parent | `ttymap.process` | per program started, and per pipe to it |
| child | main | stdin → `EngineCommand` |
| child | `ttymap-engine-writer` | events → stdout (single writer) |
| child | render | builds each `MapFrame` |
| child | tile fetch | worker pool over a priority queue (map and DEM tiles) |
| child | tile decoder | MVT decode off the render thread |
| child | `ttymap-tile-disk` | parallel disk read and decode of cached tiles |
| child | terrain relay | DEM bytes → elevation grid |
| child | `draw-3d-{k}` | pool the 3D view draws each frame on |
| child | `cut-ways` | cuts a near tile's roads at its terrain grid, off the frame |
| child | earcut | polygon triangulation; replaced when it hangs (below) |

The main thread never blocks on I/O. The render thread waits in a
`crossbeam::select!` on its task channel, a wake channel the decoder
pings for each tile, and a timer while tiles wait for a `Draw`.
It reads no clock for what it draws: each `Draw` carries the time it is drawn for.

### Known: earcut polygon hang leaks a thread

Pathological MVT polygons can hang inside earcut. The render path
gives up after 200 ms and starts a new worker
(`ttymap-engine/src/map/render/earcut_worker.rs`). Safe Rust cannot
cancel a thread, so each hung one leaks (#305). `RestartEngine` (`:` palette
→ "Restart engine", or the `restart_engine` key) starts a new engine
process, which frees every leaked thread. The parent owns the camera, so
the view survives.
