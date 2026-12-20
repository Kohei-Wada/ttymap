//! ttymap-tui — UI primitives that sit between `ttymap-engine` (the
//! rendering engine) and `ttymap-app` (the composition root / main
//! binary).
//!
//! Owns:
//!
//! - [`compositor`] — stack-based focus / modal system: `BaseLayer`,
//!   `Component`, `Window`, `Op`, focus stack render.
//! - [`palette`] — `:`-triggered universal picker, palette providers
//!   (theme / command / debounced async).
//! - [`theme`] — ratatui-side adapter (`UiTheme`, `StyleKind`)
//!   wrapping the engine's `ColorPalette` data.
//! - [`input`] — what inputs mean: keymap table, mouse adapter, key
//!   release.
//! - [`app_event`] — `AppEvent` enum drained by the App main loop.
//!
//! Depends on `ttymap-engine` (renderer / theme palette / geo types),
//! `ttymap-shared` (UserCommand vocabulary, EventBus), and
//! `ttymap-config` (KeybindingOverrides — the user-facing keymap
//! settings shape `KeyMap::with_overrides` folds in) — not on
//! `ttymap-lua` or `ttymap-app`, and not on the terminal: the
//! crossterm backend and input thread live in `ttymap-app`. The plugin
//! runtime reaches the UI primitives through the trait surfaces exposed
//! here (`ActivationIndex`, `PaletteIndex`, `Component`, …).

pub mod app_event;
pub mod compositor;
pub mod frame_widget;
pub mod grid;
pub mod input;
pub mod overlay;
pub mod palette;
pub mod screen;
pub mod theme;

pub use app_event::AppEvent;
