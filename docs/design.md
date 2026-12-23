# Design philosophy

The reasons behind a few load-bearing decisions, and the questions to
ask when a similar one comes up.

## Command pipeline vs direct API

### The rule

**User / system intent goes through `App::dispatch`. Internal data
flow does not.**

"We want X to happen in response to an event" becomes a `UserCommand`
variant and flows through `App::dispatch(msg)`. "A worker finished and
handed us the result" stays a direct method call.

### Why a pipeline at all

`App::dispatch` is the **single side-effect boundary** for app-level
state. `App` is the Receiver (GoF): every invoker (keymap, palette,
plugins, mouse) returns `Vec<UserCommand>` and executes nothing itself.
Each arm delegates to the type that owns the state (`MapState`) or, for
cross-cutting transitions, to a method on `App` (`handle_resize`,
`restart_engine`). Arms that changed the map frame call
`self.request_map_redraw()` inline.

A command's `Draw` goes at once. While an `animate` tick runs, camera
steps and ticks share one after the paint.

This gives one place to audit what can happen to app state, one place
for the redraw-after-map-change rule, and one vocabulary that keymap,
palette, plugin callbacks and mouse all emit.

"Command" is kept for user-facing ideas: the CLI subcommands
(`ttymap-cli/src/`) and the palette entries (`ttymap-tui/src/palette/`).
The internal intent type is `UserCommand` so the three stay apart.

### When to emit a `UserCommand`

When **all** of these hold:

1. It is an **intent** (a user action, an OS event, a plugin wanting
   something), not a completion notification.
2. Its effect is meaningful at app level, not just a worker's state.
3. It is rare enough that dispatch costs nothing that matters.

So map actions from keys, the mouse and plugins; `Quit` from `q`, `:q`
and Ctrl-C; and cross-cutting changes such as `Resize` (map state and
render canvas) and `SetTheme` (UI theme and render styler).

Opening a surface (palette, plugin window) is deliberately *not* a
`UserCommand`: it is a `Component` pushed onto the compositor's stack,
queued through `Window::open` (or `api.window.open` /
`api.palette.open` from Lua) and applied after the hook returns. Routed
through `UserCommand`, the dispatch table would have to know every
surface; this way a new plugin adds no variant.

### When to call a method instead

When **any** of these holds:

1. It is a **completion notification** from a worker (a frame rendered,
   a tile fetched): `App::accept_frame`.
2. It is **periodic maintenance**: `Component::poll`,
   `LuaHandle::drain_ops` on every paint.
3. It is **frequent** enough that dispatch would dominate.
4. Dispatch would be **wrong**: it would loop.

### The infinite-loop trap

Wrapping "frame arrived" as `UserCommand::FrameArrived(frame)` loops:

```text
frame arrives → UserCommand::FrameArrived
             → dispatch → map_frame = Some(f)
             → request_map_redraw → render thread renders a frame
             → frame arrives → …
```

Breaking it would take a special no-redraw arm, which undoes the
uniformity the pipeline buys. `App::accept_frame(…)` has no loop.

### The decision question

> "If this happens, should **other state also change** in response?"

- **Yes**: probably a `UserCommand`, so the related changes fire
  together.
- **No**: a direct method; a `UserCommand` adds ceremony and nothing
  else.

## Controller split: by feature, not by domain

When `App::dispatch` and the cross-cutting helpers it calls grow past
about 200 lines, split them into per-feature modules of `impl App { … }`
blocks (names illustrative):

```text
app/
  mod.rs          # App struct + top-level run/dispatch
  msg.rs          # UserCommand enum definition
  map_msg.rs      # impl App for Map / Jump
  theme.rs        # impl App for SetTheme
  resize.rs       # impl App for handle_resize
```

Do **not** split by state domain (`map.rs` / `ui.rs` / `render.rs`).
Many messages are cross-cutting (`SetTheme`, `Resize`), and a domain
split forces them into arbitrary owners. A feature split lets each
module touch the state its feature needs, and `App` stays the single
Receiver. Not yet needed.

## Compositor: object lifetime is the visibility lifecycle

Focus surfaces (palette, wiki, help, …) are `Component`s on a stack
owned by the `Compositor`: pushed when opened, popped when the
component calls `win.close()`. Focus is a separate index into the
stack, so `Tab` can focus the base layer without popping the panel
above it.

`Placement` is `Floating` (the palette, over everything) or `Window` (a
card over the map). Lua plugins get only `Window`, in the left column,
the right column or the center: windows at nine anchors cover each
other on small terminals.

### Why a stack instead of `is_visible` / `activate` / `deactivate`

Flags make every surface keep "am I on screen?" and "do I have focus?"
in step, and every plugin re-implement the activation lifecycle; the
two drift. With a stack, a component **exists** while it is visible
and is **dropped** when it closes. There is no second flag to forget.

A Lua plugin paints the map from `ttymap.on_tick(fn)`, gated on the
same window handle it sets to nil in its `close()`, so painting stops
when the window goes.

### Why a `&mut Window` queue instead of a result enum

Hooks (`handle_key`, `poll`) get a `&mut Window` and record intent
through it (`win.close()`, `win.open(c)`, `win.emit(msg)`,
`win.ignore()`). The compositor applies the queued `Op`s (`Push`,
`Close`, `Show`, `Command`, `Publish`) in order after the hook returns,
with no dedup or toggle stage.

A return value (`EventResult::CloseAndPush(...)`) needs a new variant
for every compound; a queue composes. The handle never grants
`&mut Compositor`, so the stack and focus rules hold whatever a plugin
does.

### Why no framework-side dedup

Don't bring back "one component per type". Plugins that wanted "open or
focus" still had to write the close branch for a second press, and
plugins that wanted several instances fought it. Toggling is the
plugin's policy: keep the `OpsCloseHandle` that `open` returns and
`:close()` it on the same key. The focus model:
[Architecture](architecture.md).

## Cleanup via `Drop`, not manual

A subsystem that owns a thread or channel cleans up in its handle's
`Drop`; callers never need to remember a `shutdown()` or `close()`.
`EngineHandle`'s `Drop` tears the engine child down, so when `main()`
returns and `App` drops, the engine goes with it.

Call a cleanup method explicitly only when it must happen **before**
the normal drop point, such as releasing a resource before the terminal
is restored.

## Frames are "completed products", not signals

`MapFrame` (`ttymap-engine/src/map/render/frame.rs`) is a finished grid
of `MapCell { ch, fg, bg }`. Fetching, indexing, styling, fill, lines,
labels, braille packing and colors all happen on the render thread.

The main thread only **displays** frames: it doesn't look inside
`cells` or recompute anything, so the render thread can be CPU-heavy
without blocking input. It keeps the latest frame in an `Arc` it shares
with Lua's `ttymap.frame.to_ansi()`, and paces paints apart from frame
arrivals.

The one exception is each plugin's `on_tick`, run from `ui::compose`: a few
`MapApi` calls that place points, labels and polylines, which go to the
render thread with the next `EngineCommand::Draw`. If one plugin's
`on_tick` became the bottleneck, move that plugin's work to a worker
thread; don't redesign the boundary.

## Error boundary policy

**Anything other crates reach through `pub` items in `ttymap-engine`
returns `Result<_, EngineError>` instead of panicking.** Inside, hot
paths keep `unwrap` / `expect`.

- **Public boundary**: `map::Engine::new`, `map::tile::build` and any future
  public spawn or construction helper. Their callers (the engine
  child's entry and `snap`) send errors to `log::error!` or stderr.
  `EngineError` (`ttymap-engine/src/error.rs`) takes
  `shared::http::FetchError` as a `#[from]` variant, so narrow callers
  such as the Lua `ttymap.http` bridge keep the tighter type.
- **Hot paths** keep their `unwrap`s: the decoder's zigzag stream,
  coordinate and clipping math, braille packing, earcut, the
  antimeridian split. They are per-frame or per-tile invariants; a
  `Result` would add an error path to every draw with nothing for the
  caller to recover.
- **`catch_unwind` islands** (`render::thread`,
  `tile::decoder::spawn_decoder`): a render thread panic is reported
  through `on_panic` and ends that thread; a panic in one tile decode
  is logged and the decoder goes on. They don't replace the `Result`
  rule: they keep one bad tile from tearing down the pipeline.
- **Mutex poisoning** ends the process:
  [below](#mutex-poison--process-death).

A new public engine API returns `Result<_, EngineError>` (adding a
variant if needed) when the caller might recover (config, disk,
network, spawn). For an internal invariant, `unwrap` / `expect` is
fine, but ask whether that call belongs on the public boundary at all.

## Mutex poison = process death

If an *internal worker* mutex is poisoned, crash
(`.expect("… mutex poisoned")`) instead of recovering. Another thread
panicked while holding the lock, so the state may be half-updated;
going on risks serving it silently (wrong tiles queued, real work
deduped away, frames from torn view state). A crash is loud,
reproducible and cheap to restart.

It covers the tile fetch lane's queue and in-flight set
(`ttymap-engine/src/map/tile/fetch/lane.rs`, `lock_work` /
`lock_in_flight`) and the Lua view mirrors
(`ttymap-lua/src/api/map/mod.rs`). It doesn't cover data that is better
lost than dying for: `ttymap-lua/src/host.rs` skips poisoned
`attribution` / `builtin_keys` mutexes, since dropping such a line is
harmless. Such an exception says at its site why the loss is
harmless.

Keep the message `"<tag> mutex poisoned"` so the sites stay greppable
(`rg "mutex poisoned"`), and prefer a small `lock_*` helper per mutex
over `.lock().expect` at every call.
