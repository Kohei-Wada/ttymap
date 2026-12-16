# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

## Project

ttymap is a terminal-based map viewer written in Rust. It renders Mapbox Vector Tiles (MVT/protobuf) as Unicode Braille characters in the terminal, as a flat map or a 3D view with buildings at their heights. Tiles come from OpenFreeMap (OpenMapTiles schema), the only tile source; `ttymap.opt.tile.source` / `--source` name it. The removed `mapscii` source falls back to OpenFreeMap with a notice.

## Build & Development

```bash
cargo build              # build (runs build.rs to compile proto/vector_tile.proto via protox)
cargo run                # run with defaults (Berlin, auto-zoom)
cargo run -- --lat 35.68 --lon 139.76 --zoom 10  # custom location
cargo run -- --style bright                        # alternate style
cargo run -- -c 'ttymap.map.set_camera{ mode = "3d" }'  # run Lua after init.lua
cargo run -- --log                                 # debug log to $XDG_STATE_HOME/ttymap/ttymap.log
cargo run -- --no-ui                               # map without readouts, scale bar, compass, attribution
cargo run -- --listen                              # control socket: JSON requests with replies (control.rs)
cargo run -- ctl state                             # drive a --listen ttymap (ttymap-cli/src/ctl.rs)
cargo run -- snap --lat 35.68 --lon 139.76 --zoom 15 --3d 0,55  # headless frame to ANSI; --3d HEADING,PITCH
cargo test               # run all tests
cargo test test_name     # run a single test
cargo clippy             # lint
```

The build step compiles `ttymap-engine/proto/vector_tile.proto` using protox (no system protoc required). The generated Rust code is included at runtime via `include!(concat!(env!("OUT_DIR"), "/vector_tile.rs"))` in `ttymap-engine/src/map/tile/decode/mod.rs`.

## Workspace layout

The repository is a seven-crate Cargo workspace, split per issue
#351 (yazi-style: engine + shared types + config + UI primitives +
plugin runtime + CLI + composition root):

- `ttymap-engine/` — headless rendering engine. Owns the map
  subsystem (tile fetch + decode + cache, render thread, styler),
  the `MapFrame` produced for display, the color-palette data, the
  `geo` projection module, and the User-Agent-tagged HTTP client.
  **No ratatui / crossterm / mlua dependency.** Depends on nothing
  internal.
- `ttymap-shared/` — cross-cutting vocabularies: `UserCommand` (the
  Command vocabulary) and `EventBus` / `Event` (Lua-agnostic
  pub/sub). The live `KeyMap` that resolves a keypress to a
  `UserCommand` lives in `ttymap-tui::input::keymap` (where the
  crossterm dependency that backs `KeyCode` belongs); the
  `KeybindingOverrides` settings map lives in `ttymap-config`
  (where the rest of the user-facing config shape lives).
  Depends only on `ttymap-engine`. ratatui / crossterm don't
  enter here.
- `ttymap-config/` — runtime `Config` / `RuntimeConfig` shape that
  wraps `ttymap_engine::Config` with binary-side knobs (poll
  cadence, window width, …), plus `KeybindingOverrides` — the
  `name → keys` override map `ttymap.keymap.set/del` populates.
  Mutated by Lua's `ttymap.opt.*` / `ttymap.keymap.*` at startup.
  Depends only on `ttymap-engine` (for engine `Config`).
- `ttymap-tui/` — UI primitives: `compositor` (focus stack + Op +
  Component trait + ActivationIndex / PaletteIndex traits),
  `palette` (`:`-triggered picker + providers), `theme` (ratatui
  adapter — `UiTheme` / `StyleKind`), `input` (KeyMap table + mouse
  adapter + input thread), `app_event` (`AppEvent` drained by
  `App::run`). Depends on `ttymap-engine` + `ttymap-shared` +
  `ttymap-config` (`KeyMap::with_overrides` consumes the
  `KeybindingOverrides` settings shape).
- `ttymap-lua/` — Lua plugin runtime (mlua VM, the `ttymap.*` Lua
  API surface, Component / PaletteProvider adapters, the per-frame
  TickRegistry). The bundled `runtime/` tree (`init.lua` +
  `lua/plugin/`) lives at the **workspace root**, not in this
  crate — it's product data shared with `ttymap-cli`'s snap path,
  resolved at startup by `runtimepath.rs`. Depends on `ttymap-tui`
  + `ttymap-config` + `ttymap-shared` + `ttymap-engine`.
- `ttymap-cli/` — CLI subcommands: `snap` (headless single-frame
  render to ANSI), `ctl` (client for a `--listen` socket) and
  `engine-worker` (the IPC subprocess entry).
  Depends on `ttymap-engine` + `ttymap-shared` + `ttymap-config` +
  `ttymap-lua` (snap reads `ttymap.opt.*` via the init.lua loader).
- `ttymap-app/` — composition root + binary. Owns App state hub +
  event loop, `main.rs`, `EngineHandle` (parent end of the IPC
  pipe), XDG logging. Depends on every other crate. The produced executable is still `ttymap` (set via
  `[[bin]] name = "ttymap"`), so `cargo install` and
  `~/.cargo/bin/ttymap` are unchanged.

Forward dependency edges only — Cargo enforces the DAG at compile
time:

```
ttymap-engine
  ↑
  ├── ttymap-shared
  └── ttymap-config
        ↑ (both)
        └── ttymap-tui
                    ↑
                    └── ttymap-lua
                          ↑
                          └── ttymap-cli
                                ↑
                                └── ttymap-app
```

A chain apart from `ttymap-shared` and `ttymap-config`, which sit side
by side — every crate from `ttymap-tui` up also depends transitively on all crates
below, but the strict downward edges are what Cargo enforces. Cli /
app reach into engine / shared / config directly (rather than only
through their immediate parent) where it makes sense.

## Design philosophy

See [docs/design.md](docs/design.md) for load-bearing design decisions:
- **When to emit a `UserCommand` vs a direct method call** — user intent goes through `App::dispatch`; internal data flow (frame arrival, widget polling) does not.
- **Controller split: by feature, not by domain** — if `App::dispatch` + cross-cutting helpers grow large.
- **Cleanup via `Drop`, not manual** — `RenderHandle`'s thread shutdown is handled by its Drop impl.
- **Frames are completed products** — main thread displays, does not compute.

For the full system architecture (src tree, layering, message + render flow, focus model, concurrency) see [docs/architecture.md](docs/architecture.md). The summary below is enough to navigate the code; details belong in that doc.

## Architecture

### Source tree

The binary is **flat by feature**, Neovim-inspired. We tried a strict
`core/front` split (issue #212 Phase 4) and reverted it — it forced
too many exceptional placements (sidebar policy was "UI" but lived in
core because dispatcher owned it; theme_id leaked into core because
every command tracked it; etc.). The engine/binary boundary is a
genuine layering boundary so it lives at the **crate** level instead.

```
ttymap-engine/                (ratatui-free; produces MapFrame)
  src/
    config.rs                 cache / map / render settings
    geo.rs                    Web Mercator projection math
    ipc.rs                    EngineCommand / EngineEvent + postcard codec
                              + run_as_subprocess (engine-worker entry)
    map/                      tile + render + styler + viewport state;
                              camera.rs eases the 3D camera, flight.rs flies
                              it (state.rs says who drives), render/view3d/
                              is the 3D renderer (see docs/3d-view.md)
    shared/http/              User-Agent-tagged ureq wrapper + env proxy rules
    theme/                    palette data (ColorPalette + DARK/BRIGHT + ThemeId
                              + ColorOverrides)
  proto/vector_tile.proto
  build.rs                    compiles MVT proto via protox
  benches/                    decode_tile / render_frame / tile_disk_hit

ttymap-shared/                  (above-engine vocabulary; ratatui / crossterm-free)
  src/
    command.rs                UserCommand vocabulary
    event/                    EventBus + Event payload (Notify)

ttymap-config/                (wraps engine Config with binary-side knobs)
  src/lib.rs                  Config / RuntimeConfig /
                              KeybindingOverrides override-map type alias
  src/dirs.rs                 AppDirs (XDG config / data / cache / state)

ttymap-tui/                   (UI primitives; depends on engine + shared + config)
  src/
    app_event.rs              AppEvent (Command / FrameReady / Input / Wake / Bus)
    compositor/               focus stack + Component trait + Op + window
                              layout + render
    frame_widget.rs           ratatui Widget newtype for engine MapFrame
                              (orphan-rule wrapper)
    input/                    KeyMap table + mouse adapter + input thread
    overlay.rs                per-frame overlay sink + redraw throttle
                              (drained into RenderTask::Draw)
    palette/                  `:`-triggered picker UI
    theme/                    ratatui adapter — UiTheme + StyleKind
                              (re-exports ColorPalette/ThemeId/DARK/BRIGHT from engine)

ttymap-lua/                   (Lua plugin runtime; mlua + Lua 5.4 vendored)
  src/
    api/                      Rust→Lua API binding (http/json/process/sgp4/
                              map/keymap/log/tile/storage/ctl + register/imperative)
    bridge/                   Lua spec → Rust trait adapters (Component, PaletteProvider)
    vm.rs                     mlua VM + builtin searcher
    registrar.rs              LuaRegistry behind Rc<RefCell<…>>
    runtimepath.rs            layered runtime resolution (env > workspace >
                              XDG config > XDG data > system)
    init_lua.rs               bundled init.lua loader
    host.rs / handle.rs       host-side shared state + channel plumbing
    map_api.rs                per-frame draw surface handed to plugins
    tick.rs                   on_tick registry, run once per frame with (frame, dt)
    objects.rs                kept models / mark sets, sent to the engine as diffs
    plugin_stats.rs           per-plugin Lua time and draw counts
                              (separate from the EventBus)
    *_tests.rs                plugin / pack tests driving Lua with stubs

ttymap-cli/                   (CLI subcommands; reused by ttymap-app)
  src/
    lib.rs                    clap entry — Command::{Snap, EngineWorker, Ctl}
    snap.rs                   headless single-frame render to ANSI
    ctl.rs                    `ttymap ctl`: one request per subcommand to a `--listen` socket

ttymap-app/                   (composition root + binary; ratatui + crossterm shell)
  src/
    main.rs                   entry (clap flags) — early-dispatches `engine-worker`
    lib.rs                    crate root: exposes app / engine_handle / control / logging
    app/                      App state hub + event loop
      mod.rs / frame_timer.rs / ui.rs
      control.rs / screen.rs  answers to control requests; the screen as text or PNG
    engine_handle.rs          parent end of the IPC pipe (pure transport; App owns the MapState)
    logging.rs                XDG state log (`--log`)
    control.rs                `--listen` socket: one JSON request per line, one reply each (#201)
  tests/ipc_handshake.rs      spawn `ttymap engine-worker` child + drive
                              Init → Ready → Shutdown round-trip
  tests/startup_lua.rs        `-c <LUA>` startup chunk end to end

runtime/                      bundled Lua libs + init.lua + the 13 shipped plugins
                              (workspace root, shared by ttymap-lua and
                              ttymap-cli's snap path)

plugins/                      the 8 plugins `ttymap.pack` fetches from this
                              repository at the running version's tag; a
                              checkout loads them in place

packaging/                    PKGBUILD for the AUR; .github/workflows/aur.yml
                              publishes it to aur.archlinux.org/ttymap.git
                              on each release
```

The single layering rule: **the engine crate does not depend on
ratatui or crossterm**. The binary owns the event loop and all UI
adapters; the engine produces `MapFrame`s and is driven by a
frame-sink callback (`FnMut(MapFrame) -> bool`). Inside the binary, modules are flat peers
named for what they do.

### Two-process model

`ttymap` is one binary with two roles. The default `ttymap`
invocation is the TUI parent; `ttymap engine-worker` (a clap
subcommand, early-dispatched before the Lua runtime path is
resolved) is the headless engine subprocess. The TUI parent
spawns a child of itself via `EngineHandle::spawn`
(`ttymap-app/src/engine_handle.rs`). They talk over the child's
stdin/stdout with a postcard-framed `EngineCommand` / `EngineEvent`
protocol (`ttymap-engine/src/ipc.rs`). The parent owns the only
`MapState` (the camera): on a `MapAction` it updates its `MapState`
and ships the resulting `Viewport` to the engine inside
`EngineCommand::Draw { viewport, overlays, objects }`. The engine holds no
camera state — it renders exactly the viewport it is handed. Lua's
synchronous getter (`ttymap.map.camera()`) reads the parent's
`MapState` directly, never round-tripping IPC. The engine still owns
the heavy async data state (tile cache + fetch/decode pipeline).
See #348 for
the full design; `docs/architecture.md` for the threads-per-process
breakdown. `snap` is the exception — that short-lived subcommand
drives the engine in-process (`tile::build` + `RenderPipeline`, no
render thread).

1. **Parent main thread** (`ttymap-app/src/app/`): Runs the event loop — drains completed frames from the engine-reader thread (which reads them from the child's stdout), polls plugins for async work, processes keyboard/mouse/resize events via crossterm, and asks ratatui to paint. State changes flow through `App::dispatch` (the single state-mutation entry point), which speaks the `UserCommand` vocabulary defined at the crate root in `ttymap-shared/src/command.rs` (placed there so every emission site reaches it via `crate::UserCommand` without depending upward on `app/`).

2. **Engine-writer / engine-reader threads** (`ttymap-app/src/engine_handle.rs`): Per-`EngineHandle` thread pair bridging the App's `EngineCommand` mpsc to child stdin and the child's `EngineEvent` stdout stream to `AppEvent::FrameReady` etc. The reader thread is the only place that translates `EngineEvent` into App-bus events.

3. **Child render thread** (`ttymap-engine/src/map/render/thread.rs`): Owns a `RenderPipeline` (tile cache + renderer). Receives `RenderTask` messages (`Draw { viewport, overlays, objects }` / `Resize` / `SetStyler` / `Shutdown`) via crossbeam-channel from the child's command-loop, and sends completed `MapFrame`s back. `Draw` carries a `Vec<UserPolyline>` overlay batch drained from the App after each `ui::draw` so Lua-plugin polylines render in the same pass as tile features, and the changes to the objects Lua placed with `ttymap.map.add_model` and `ttymap.map.add_marks`, which the pipeline keeps between draws (`render/objects.rs`). The loop is **purely event-driven**: a `crossbeam::select!` parks on the task channel and on a wake channel pinged by the decoder thread on each tile arrival — no timeout-based polling.

4. **Child tile fetch + decode pipeline** (`ttymap-engine/src/map/tile/`): Three-layer flow `FetchLane → decoder → TileCache`. The fetch lane runs a fixed worker pool over a priority queue (`fetch/lane.rs`) and delegates per-tile bytes acquisition to a `TileFetcher` impl. Disk cache is a decorator (`fetch/disk_cached.rs`) that wraps the slow inner (today `HttpFetcher`) with read-through / write-through. A dedicated decoder thread (`decoder.rs`) parses MVT bytes off the render thread and forwards `DecodedTile`s to the cache via `mpsc`. The cache also keeps a **disk fast path** (`tile::disk` + `cache::DiskFastPath`) that bypasses the worker queue for already-on-disk tiles, which is the hot case during fast pan / zoom: prefetch hands them to a small pool of disk loader threads (`TileCache::request_tile`), the flat view loads its visible tiles on that pool in parallel and waits for them (`TileCache::load_tiles`), and the 3D view hands its near tiles to the same pool at once (`load_tiles`) before reading them with `get_tile`.

### Rendering pipeline

`Viewport` → `RenderPipeline::render()` → visible tiles → spatial query (R-tree) → collect features by layer order (fills/lines first, then symbols sorted by priority) into a `Picture` (shapes in paint order) → `Canvas` packs it into braille → `MapFrame` (grid of `MapCell { ch, fg, bg }`) → main thread paints via ratatui.

**3D**: when `Viewport.view3d` is `Some(View3d { heading, pitch })`, `RenderPipeline` hands the frame to `render/view3d/` instead: per-tile scenes (`scene.rs`) projected through a perspective camera (`view3d/camera.rs`) into depth-tested dot layers (`layers.rs`) that `pack.rs` packs into braille cells, styled by `look.rs`, labels by `labels.rs`, with a sky by the sun's height behind the ground, each style's own (`sky.rs`, `ttymap.opt.render.sky`). The camera state and easing live in `ttymap-engine/src/map/camera.rs` inside `MapState`; mouse drags arrive as neutral gestures and `MapState` decides pan or turn. The engine's pitch is 90 = straight down; Lua, keys and `snap --3d` use 0 = straight down and convert at the boundary. `MapFrame` carries the `View3d` it was drawn with; over a 3D frame per-frame Lua drawing (`point`, `label`, `polyline`, `arc`) goes to the engine, which projects it onto the ground or terrain (`view3d/marks.rs`, optional `alt` in meters). A 3D frame carries a `Relief` (its near and far terrain grids and depth), so `MapApi`'s `project` / `cursor` / `unproject` map screen cells to the ground and back through `view3d/lens.rs` with the camera and terrain the frame was drawn with. Terrain (`ttymap.opt.render.terrain`, on by default): `ttymap-engine/src/map/terrain/` fetches AWS Terrain Tiles into `{cache_dir}/terrarium/` (inside the disk budget) and `view3d/terrain.rs` raises each tile's ground on a grid, shades slopes and quiets them in flat or close views; the frame's `credits` carries the terrain credit to the `attribution` plugin. Design and rationale: [docs/3d-view.md](docs/3d-view.md).

Key modules:
- **`ttymap-engine/src/map/render/renderer.rs`**: Orchestrates tile fetching, spatial queries, and drawing. Determines visible tiles from center/zoom, queries each tile layer's R-tree for on-screen features, draws non-symbol features first then symbols sorted by `sort` key.
- **`ttymap-engine/src/map/tile/decode/`**: Decodes protobuf MVT tiles into `DecodedTile` with per-layer R-trees (`rstar`) for spatial indexing. `mod.rs` owns the public types and the top-level `decode()` entry; `geometry.rs` is the zigzag + command-stream decoder; `tags.rs` decodes per-feature tag pairs; `decompress.rs` sniffs and unwraps gzip.
- **`ttymap-engine/src/map/render/picture.rs`**: the flat map as shapes in paint order (lines, plugin lines, fills with holes, text) with their colors, all points in one flat buffer reused across frames. `renderer.rs` fills it (styling, projection, clipping, label placement); nothing in it knows about braille.
- **`ttymap-engine/src/map/render/canvas.rs` / `braille.rs`**: 2×4 pixel Braille rendering of a `Picture`. Each terminal cell maps to 8 sub-pixels. Draws polylines (Bresenham), polygon fills (via `earcut` triangulation) and text. Colors use the xterm-256 palette, or 24-bit for `#rrggbb` colors where the terminal draws them.
- **`ttymap-engine/src/map/render/frame.rs`**: `MapFrame` — the completed grid of `MapCell { ch, fg, bg }` plus the view (center, zoom, 3D camera) it was rendered at, so overlays can project coordinates against the same frame regardless of staleness.
- **`ttymap-engine/src/map/styler/`**: Defines map styles as Rust data structures. One rule table + layer draw order for the OpenMapTiles schema (`schema/openmaptiles.rs`: filter expressions, style_type, min/max zoom); themes vary only by `ColorPalette` swap. `Styler::new(theme, schema)` takes the schema from the active `TileSource`, never on its own (#46).
- **`ttymap-engine/src/theme/`**: Engine-side color data — `palette.rs` (`ColorPalette` + `DARK` / `BRIGHT` consts, xterm-256 indices), `overrides.rs` (`ColorOverrides`, the user's `ttymap.opt.colors` laid over either palette); `ColorPalette::in_3d` gives the 3D view its ground, faces, edges and haze, picked by hand without 24-bit colors and `mod.rs` (`ThemeId`). No ratatui dependency. The renderer's styler reads `ColorPalette`; the binary's UI adapter consumes the same data through `crate::theme::*` re-exports.
- **`ttymap-tui/src/theme/`**: TUI-side ratatui adapter — `ui.rs` (`UiTheme`) and `style.rs` (`StyleKind` semantic tags). `mod.rs` re-exports `ColorPalette` / `ThemeId` / `DARK` / `BRIGHT` from `ttymap_engine::theme` so the rest of the TUI keeps using `crate::theme::*` without caring that the data half lives in the engine crate.
- **`ttymap-engine/src/map/tile/cache.rs`**: Orchestrator — LRU memory cache (`lru` crate), view state (center / zoom), prefetch ring, and the channel drain (`poll_completed`). On a memory miss it consults the optional `DiskFastPath` (disk read + decode on the loader threads, or synchronously in `get_tile`, bypassing the worker queue) before enqueueing for the slow lane.
- **`ttymap-engine/src/map/tile/disk.rs`**: Free-function disk read/write helpers used by both `fetch::DiskCachedFetcher` (worker-side, read+write through) and `cache::TileCache` (disk fast path, read-only). Layout: `{cache_dir}/{source}/{build}/{z}/{x}-{y}.pbf` — one directory per tile source so schemas never mix, and one per build of its TileJSON (OpenFreeMap versions tile URLs per build), with the cached TileJSON beside the build dirs; the active dir is a shared `disk::TileDir` that `HttpFetcher` moves when a new build resolves (older build dirs are deleted, and `TileCache` drops its memory tiles). Writes are temp-file + rename; a cached file that doesn't decode is deleted and treated as a miss. `disk::DiskBudget` caps all sources' tiles at `ttymap.opt.cache.disk_mb` (LRU by mtime, background pass at startup and every 256 writes) and removes the pre-#443 `{z}/` dirs and removed sources' dirs (`mapscii/`) under the cache root.
- **`ttymap-engine/src/map/tile/fetch/`**: `TileFetcher` (per-backend trait — "key → bytes"), the generic `FetchLane<F>` (queue / workers / dedup / priority), and the `DiskCachedFetcher<F>` decorator that adds a disk read-through / write-through layer to any inner fetcher. `http.rs` is the vector-tile backend (URL template from `tile/source.rs`'s `TileSource`, resolved through TileJSON for OpenFreeMap); the DEM path (`map/terrain/source.rs`) reuses `FetchLane` with its own `TileFetcher`.
- **`ttymap-engine/src/map/tile/maritime.rs`**: Low-zoom maritime boundaries for OpenFreeMap, whose tiles have them only from z4. `scripts/gen-maritime.py` re-tiles the z4 OSM lines for z0–z3 into one file published as the `data-maritime-N` GitHub release asset; `Maritime` fetches it on the first z0–z3 draw, checks the pinned SHA-256, caches it as `{cache_dir}/openfreemap/maritime.bin`, and wakes the render loop. `RenderPipeline::collect_tile_data` adds its features as a second `boundary` layer, so the OpenMapTiles style and the layer-visibility toggle apply. Failures are logged once and retried after 5 min.
- **`ttymap-engine/src/map/tile/decoder.rs`**: Single-thread relay that reads bytes from the fetch lane, calls `decode::decode`, and forwards `DecodedTile`s to the cache. Empty bytes (a tile the source doesn't have, e.g. HTTP 404) bypass `decode()` and surface as `DecodedTile::empty()`; failed fetches never reach it — `FetchLane` retries them with backoff.
- **`ttymap-engine/src/ipc.rs`**: IPC scaffolding for the `ttymap engine-worker` subprocess role. Defines `EngineCommand` (parent → child: Init / Resize / SetTheme / SetLabelsVisible / SetLayerVisible / Draw { viewport, overlays, objects } / Shutdown), `EngineEvent` (child → parent: Ready { attribution } / FrameReady / Error), and the postcard codec (u32-LE length prefix + payload, capped at 16 MB). `run_as_subprocess` is the child entry point — reached via `ttymap engine-worker` (clap `cli::Command::EngineWorker`), early-dispatched in `ttymap-app/src/main.rs` before the Lua runtime path is resolved. Three threads inside the child: command loop on stdin, single-writer fan-in mpsc → stdout, render thread (same as in-process).
- **`ttymap-app/src/engine_handle.rs`**: Parent end of the IPC pipe. `EngineHandle::spawn` does `Command::new(current_exe).args(logging::worker_args(log::max_level()))` (`engine-worker`, preceded by `--log LEVEL` when the app logs, so the worker appends its `worker`-tagged lines to the same `ttymap.log`), runs the Init → Ready handshake (synchronously, so spawn returns with `attribution` populated), then spins up `engine-writer` (drains an `mpsc::Sender<EngineCommand>` → child stdin) and `engine-reader` (child stdout → `AppEvent::FrameReady` etc.). Pure transport — it holds **no** `MapState`. The App owns the sole `MapState` (the camera); on a `MapAction` the App mutates it and ships the resulting `Viewport` inside `EngineCommand::Draw`, so Lua's same-tick getters read the camera without blocking and the engine keeps no camera state of its own. `Drop` is the cooperative shutdown: send `Shutdown`, drop the command tx (writer exits → child stdin EOF → child exits), join the two threads, reap the child with a 1 s deadline.
- **`ttymap-app/src/app/mod.rs`**: `App` — central state hub + event loop driver. Owns every piece of mutable app-level state (engine handle, lua handle, compositor, theme, cursor, overlay sink, mouse adapter, latest `MapFrame`, `Rc<EventBus>`) and the four entry points that mutate it: `dispatch` (`UserCommand`), `accept_frame` (`FrameReady`), `handle_input` (raw crossterm), `forward_external_event` (cross-thread bus). Handlers never call `bus.publish` themselves — they `push` into `pending_events`, and `App::publish_pending` drains that buffer onto the bus in one place per loop iteration (the single fan-out site for the program). `App::run` is the loop. `ttymap-tui/src/app_event.rs` holds `AppEvent` (`Command` / `FrameReady` / `Input` / `Wake` / `Bus`); `ttymap-app/src/app/ui.rs` is the ratatui draw entry (still in `ttymap-app` because it `use`s `ttymap_lua::{LuaHandle, MapApi}` for the per-frame Lua tick — and tui can't depend on lua); `ttymap-app/src/app/frame_timer.rs` is the per-iteration wake source. The supporting UI primitives — `ttymap-tui/src/frame_widget.rs` (Widget newtype for engine `MapFrame`, orphan-rule wrapper), `ttymap-tui/src/overlay.rs` (overlay sink + redraw throttle) — live in `ttymap-tui` since none of them need anything App-specific; App just owns one instance of each as a field. See [docs/design.md](docs/design.md) for the UserCommand-vs-direct-API judgment rules.
- **`ttymap-tui/src/compositor/`**: Stack-based focus/modal system (helix-inspired). One primitive: a stack of `Component`s, where the top owns key focus. Components draw their window through `Component::render` and can emit ops via `Window` (`close` / `open` / `emit` / `ignore`); the compositor drains the queue after each hook and applies them via the single `Op` enum (`Push` / `Close` / `Show` / `Command` / `Publish` — see `compositor/op.rs`). World-space overlays (markers etc.) are *not* a Component concern — every Lua plugin's per-frame map paint runs through `LuaHandle::tick` → `TickRegistry::dispatch` (called from `ui::draw`) which hands the plugin a `MapApi` it draws into directly. Render orchestration lives in `compositor/render.rs` (a free function `paint(...)`); the focus stack itself is ratatui-free. `Placement` has two variants: `Floating` (palette-only) and `Window` (a card floating over the map at its `Place`: left, right or center; `compositor/layout.rs` turns the open cards into rectangles). Lua plugins always land in `Window`. **No framework-side dedup**: re-pressing an activation key stacks a fresh instance — toggle behavior is plugin-side policy.
- **`ttymap-tui/src/palette/`**: `:`-triggered command palette as an ephemeral `Component` (state per-open, discarded on pop). Provider sub-modes (theme picker, forward-geocode search) swap in place via `PaletteAction::SwitchProvider` or are pushed pre-loaded by their key activation. Providers can be sync (`OnEachKey` filter — command, theme) or async (`Debounced` filter, `poll()` to drain results, `is_loading()` for the spinner — search).
- **`ttymap-cli/src/`**: CLI subcommands (`snap`, `ctl`). Each subcommand is one file with a `run()` entry point. Named `cli/` (not `commands/`) so the GoF Command pattern's `Command` role — represented in this codebase by `UserCommand` (top-level `ttymap-shared/src/command.rs`) — doesn't share a name with the CLI subcommand bucket.
- **`ttymap-tui/src/input/`**: Input subsystem. `thread.rs` is the producer that blocks on `crossterm::event::read()` and pushes `AppEvent::Input` onto the App bus; `keymap.rs` holds the `KeyMap` table itself, plus `KeyMap::with_overrides` which folds the user-facing `KeybindingOverrides` settings map (defined in `ttymap-config` and populated from Lua `keymap.set/del`) into a live binding table; `mouse.rs` holds the `MouseAdapter` that translates raw mouse events to `UserCommand`. Multi-key sequences are owned by `BaseLayer` (today: `gg` for world view); the keymap itself is stateless. `:` opens the command palette, `/` opens the palette pre-loaded with the search provider. Lives in `ttymap-tui` because crossterm input is a UI-side concern; the engine itself stays IO-free.
- **`ttymap-engine/src/geo.rs`**: Foundation: Web Mercator projection math — lon/lat ↔ tile coordinates, distance calculations.
- **`ttymap-engine/src/map/render/label.rs`**: Collision-free label placement buffer.
- **`ttymap-lua/src/`**: Lua plugin runtime (mlua + Lua 5.4 vendored). **"Plugin" is purely a Lua-side concept** — a `.lua` file's worth of `register_palette_command` / `register_keybind` / `on_event` / `on_tick` calls; the Rust host has no notion of plugin identity and loads no plugin by name (it only reads `lua/plugin/<name>` out of chunk names to charge Lua time to a plugin, `plugin_stats.rs`). Shipped plugins live in `runtime/lua/plugin/`, fetched ones in `plugins/lua/plugin/` (loaded by `ttymap.pack`). One shared Lua VM: `build_subsystem(defaults, startup)` in `lib.rs` installs `ttymap.opt` / `ttymap.keymap` and the API, then runs only the bundled `runtime/init.lua`, which requires each shipped plugin, loads the user's init.lua through the `ttymap.user_config` lib and the fetched plugins through `ttymap.pack` — Rust knows neither the `lua/plugin/` convention nor the user-config path. `api/` is the `ttymap` global (file ↔ namespace 1:1; `register.rs` for `register_*` / `on_event`, `imperative.rs` for `ttymap.{window,palette,frame,ctl}`; namespaces are tables called with a dot, `ns.rs`); `bridge/` adapts Lua specs to `Component` / `PaletteProvider`; `vm.rs` resolves `require` over the runtime layers; `registrar.rs` is the live `LuaRegistry` that `BaseLayer` and the palette read; `tick.rs` runs `on_tick`; `map_api.rs` is the per-frame draw surface; `host.rs` / `handle.rs` hold host-side state and what the App calls. Every `register_*` / `on_event` / `on_tick` / `window.open` / `palette.open` returns a handle whose `:remove()` (`:close()`) drops it. What a plugin can call is in **[docs/plugin-api.md](docs/plugin-api.md)**, mirrored for editors by `runtime/lua/ttymap/_meta.lua` (a test keeps the two in step); how it works inside — binding layer, runtime path, config chain, plugin manager — in **[docs/lua-architecture.md](docs/lua-architecture.md)**. Read both before changing the Lua API.
- **`ttymap-engine/src/shared/http/`**: User-Agent-tagged `ureq` wrapper (`proxy.rs` picks the proxy per URL from the environment, as `docs/usage.md` documents). The engine's tile fetcher (`map/tile/fetch/http.rs`) consumes it directly; the Lua `ttymap.http` bridge (`ttymap-lua/src/api/http.rs`) re-borrows it from `ttymap_engine::shared::http` so there's a single source of truth.

## Rust Edition

Uses Rust **2024 edition** — supports `let chains` in `if let` and `while let` natively (no feature flag needed).
