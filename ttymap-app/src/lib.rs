//! ttymap — terminal map viewer.
//!
//! Renders Mapbox Vector Tiles as Unicode Braille characters in the
//! terminal. Inspired by [mapscii](https://github.com/rastapasta/mapscii).
//!
//! `ttymap-app` is the **composition root**: it owns `App` (the
//! state hub + event-loop driver), `main` (CLI parse → subsystem
//! bootstrap → loop run), `EngineHandle` (TUI-side handle to the
//! `ttymap engine-worker` IPC subprocess), and XDG state logging.
//! Every other concern lives in a peer crate of the workspace —
//! see `docs/architecture.md` for the crates.

/// Application — central state hub + event loop driver. Holds every
/// piece of mutable app-level state (map handle, lua handle,
/// compositor, theme, windows, …), drains the unified
/// [`app::AppEvent`] bus each iteration, and is the only place
/// `terminal.draw(...)` is called.
pub mod app;

/// `EngineHandle` — TUI-side handle to the `ttymap engine-worker`
/// subprocess. Wraps the parent end of the postcard-framed IPC
/// stream, so [`app::App`] stays oblivious to the subprocess
/// split.
pub mod engine_handle;

/// Opt-in Unix-socket control channel that feeds JSON requests into
/// the event loop (`--listen`).
#[cfg(unix)]
pub mod control;

/// Terminal backend that emits only the SGR colours that changed.
pub mod backend;

/// The terminal's events in, ttymap's `Input` out: the input thread.
pub mod input;

/// The ratatui terminal on a stdout writer that sends one write per
/// paint.
pub mod terminal;

/// How tall a terminal cell is against its width, and asking the
/// terminal for it.
pub mod cell_size;

/// File-based logging to XDG state directory.
pub mod logging;

/// `--record`: the engine commands of a session, with their times.
pub mod record;

/// `ttymap replay`: a recording's frames as PNGs or a video.
pub mod replay;

/// Restart ttymap: the view handed to the next start, and the `exec`.
pub mod restart;
