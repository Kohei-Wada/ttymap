# Architecture

This is the system-level reference: module layout, threads, message flow,
render flow, focus model. For plugin authoring see
[lua-architecture.md](lua-architecture.md). For load-bearing design
decisions and trade-offs see [design.md](design.md).

## Source tree & layering

The canonical source-tree layout and layering rule live in
[../CLAUDE.md → Workspace layout / Source tree](../CLAUDE.md). In short:

- The workspace has seven crates in a dependency chain (#351):
  `ttymap-engine` (headless render pipeline, ratatui- and
  crossterm-free) → `ttymap-shared` (`UserCommand`, `EventBus`) and
  `ttymap-config` side by side → `ttymap-tui` (UI primitives) → `ttymap-lua`
  (plugin runtime) → `ttymap-cli` (`snap`, `ctl`, `engine-worker`) →
  `ttymap-app` (composition root; produces the `ttymap` executable).
- Layering is enforced at the **crate** level: Cargo rejects
  dependency cycles, so no crate can reach a crate above it, and the
  engine doesn't depend on ratatui, crossterm or mlua.
  Inside each crate, modules are flat peers named for what they do.
- The earlier `core/` / `front/` split (issue #212 Phase 4) was
  reverted — see CLAUDE.md for the rationale.

Per-crate and per-module roles are described once, in [../CLAUDE.md →
Workspace layout / Source tree](../CLAUDE.md). This document focuses on
cross-module mechanics (message flow, render flow, focus, threads).

## Message flow

```
raw event
  ↓ keyboard / mouse / Lua callback / tile arrival / frame timer
  ↓ produces 0..N UserCommand or AppEvent (FrameReady / Input / Wake / Bus)
  ↓
App::dispatch(intent)
  ↓
    UserCommand::Map(action)        → MapState::process_action(&action)
                                     (Map(MapAction::Jump(loc)) recenters,
                                      Map(MapAction::Pan…) scrolls, etc.)
    UserCommand::Quit               → break the event loop
    UserCommand::SetTheme(id)       → UI theme, Lua objects resent, engine set_theme
    UserCommand::CursorMoved(c,r)   → cursor overlay
    UserCommand::CycleFocus(fwd)    → Compositor::cycle
    UserCommand::Resize(cols,rows)  → App::handle_resize
    UserCommand::ToggleWindows      → Compositor::toggle_windows
    UserCommand::SetLabelsVisible / SetLayerVisible → engine, redraw
    UserCommand::RestartEngine      → App::restart_engine
```

Keyboard and mouse take different paths to `UserCommand` — keys go
through the Compositor; mouse events go through a pure adapter:

```
key event
  ↓ Compositor::handle_key(event, ctx):
    [reserved]  Tab / Shift-Tab   → UserCommand::CycleFocus(…)
    [focused]   focused component's handle_key(event, &mut win)
                  ↓ win.emit / win.open / win.close / win.ignore
    [fallback]  only if the focused component called win.ignore()
                and focus isn't already on BaseLayer
                → re-deliver to BaseLayer (keymap + activation table + `gg` sequence)
  ↓ Vec<UserCommand>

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
`MapFrame` from the current `Viewport`; the main thread consumes it.
Stale frames are fine — overlays reproject against the frame's own
center/zoom (`MapFrame` carries the view it was rendered at).

```
main thread (ratatui draw):
  ui::draw(f, &compositor, &theme, &ctx):
    1. latest MapFrame is painted into the map area
    2. LuaHandle::tick → TickRegistry::dispatch — every on_tick callback
       runs once with a scoped MapApi handle, drawing world-space
       primitives (aircraft / satellite / quake / wiki markers, scale
       bar, attribution, …) and queueing polyline overlays (and,
       over a 3D frame, points and labels, which the engine projects)
    3. compositor draws over the map area:
       - windows, unless hidden: each is measured, then
         compositor/layout.rs places them in the left or right column
         or the center. A column that does not fit folds every window
         but the one focused last to its title
       - the topmost Floating component (palette is the only one)
    4. text anchored with `front = true`, over the windows
    5. drained overlay sink → next RenderTask::Draw{viewport, overlays}
```

## Focus model

Focus is a `focused_idx` into the Compositor stack, **decoupled from
stack position**. Pushing a modal puts focus on it; `Tab` moves
focus back to the base layer without popping the modal (the old
`Focus::Background` behavior). Stack order never changes through
cycling — only which component receives keys first.

The compositor also remembers the order windows were last focused in,
which decides what is drawn when there is not room for all of them.
Focus on the map or the palette does not change that order, so going
back to the map moves nothing. Hiding the windows (`\`) sends keys to
the map.

**No framework-side dedup.** nvim-style: pressing an activation key
twice produces two instances of the plugin on the stack. Plugins
that want toggle behavior close themselves in their own
`handle_key` (typically: capture the `OpsCloseHandle` returned by
`api.window.open`, and on the activation key call `:close()` and nil
out the handle). This keeps the Rust core ignorant of plugin
identity — the concrete-type / `dedup_tag` schemes the compositor
used to enforce all came at the cost of plugins still having to
re-implement close-and-toggle on top, so we removed them.

## Concurrency

### Process model

`ttymap` is **one binary with two roles** — the default `ttymap`
invocation is the TUI parent; `ttymap engine-worker` is the
headless engine subprocess (a clap subcommand dispatched before the
Lua runtime path is resolved, so a missing runtime never blocks
the worker from booting). See #348.

```
$ ps aux | grep ttymap
... ttymap                  ← UI parent (default role)
... ttymap engine-worker    ← engine child (clap subcommand)
```

The TUI parent owns input, ratatui draw, Lua runtime, compositor,
palette, and the sole `MapState` (the camera). The engine child owns
the tile cache, fetch / decode pipeline, and render thread — but no
camera state; it renders whatever `Viewport` the parent hands it.
They talk over the child's stdin/stdout
with a postcard-framed `EngineCommand` / `EngineEvent` protocol
(`ttymap-engine/src/ipc.rs`). The parent end lives in
`ttymap-app/src/engine_handle.rs` (`EngineHandle::spawn`); the child
entry is `ttymap_engine::run_as_subprocess`.

The parent owns the only `MapState`. On a `MapAction` the parent
updates it and ships the resulting `Viewport` to the engine inside
`EngineCommand::Draw { viewport, overlays, objects }`; the engine renders
exactly that viewport and holds no camera state. Lua's same-tick
`ttymap.map:camera()` getter reads the parent's `MapState` directly,
never round-tripping IPC. The engine still owns the heavy async data
state (tile cache + fetch / decode pipeline) — the parent holds the
camera, the engine holds the tiles.

`snap` is the exception: that subcommand is short-lived and drives
the engine in-process (`tile::build` + `RenderPipeline`, no render
thread), skipping the spawn overhead.

### Threads (per process)

| Process | Thread | Responsibility |
|---------|--------|----------------|
| parent (UI) | main | event loop, compositor, Lua dispatch, UI state, terminal draw |
| parent (UI) | engine-writer | drain `EngineCommand` mpsc → child stdin |
| parent (UI) | engine-reader | child stdout → `AppEvent::FrameReady` etc. |
| parent (UI) | input | block on `crossterm::event::read()` |
| parent (UI) | frame-timer | per-iteration wake source |
| parent (UI) | Lua `ttymap.http:fetch` | one short-lived OS thread per request (Nominatim / Wikipedia / geoip / ADS-B / TLE / USGS), which also decodes the JSON for `json = true` — Lua side polls `job:try_take()` → `body, err` |
| parent (UI) | control accept / connection | `--listen` socket: accept, one thread per client |
| parent (UI) | Lua `ttymap.process` | one per spawned program |
| child (engine) | main | stdin → `EngineCommand` dispatch |
| child (engine) | writer | mpsc → child stdout (single-writer fan-in for engine events) |
| child (engine) | render | MapFrame generation (tile fetch + draw) |
| child (engine) | tile fetch | HTTP workers with priority queue |
| child (engine) | tile decoder | MVT decode off the render path |
| child (engine) | tile-disk | parallel disk read + decode for flat and near 3D tiles |
| child (engine) | terrain relay | DEM bytes → elevation grid |

crossbeam channels connect the in-process threads; the main thread
never blocks on I/O. The render thread parks on a `crossbeam::select!`
over its task channel and a wake channel pinged by the decoder thread
on each tile arrival — no timeout-based polling. Inter-process
delivery is a plain `std::sync::mpsc` between App and the engine-
writer / engine-reader thread peers.

### Known: earcut polygon hang leaks a thread per pathology

Pathological MVT polygons can hang inside earcut. The render path
guards against this with a 200 ms timeout that abandons the worker
on miss (`ttymap-engine/src/map/render/earcut_worker.rs`). Abandoned
threads cannot be cancelled in safe Rust, so each pathology leaks one
zombie OS thread (#305). The recovery is the `RestartEngine` command
(`:` palette → "Restart engine", or the `restart_engine` keymap
name): `EngineHandle::restart` recycles the engine subprocess, and
killing the child frees every thread it leaked — reclaiming the
accumulated zombies in one move. The App owns the camera `MapState`,
so the view survives the restart.
