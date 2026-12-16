//! Input subsystem — raw-terminal-event ingest and translation.
//!
//! Three sibling modules:
//!
//! - [`thread`] is the producer: a dedicated OS thread that blocks
//!   on `crossterm::event::read()` and pushes each event onto the
//!   App's unified queue as
//!   [`AppEvent::Input`](crate::app_event::AppEvent::Input).
//! - [`keymap`] holds the static [`KeyMap`] table.
//!   [`KeybindingOverrides`](ttymap_config::KeybindingOverrides),
//!   the user-facing override shape that Lua's `keymap.set`
//!   populates, lives in `ttymap-config` (it's a setting);
//!   `KeyMap::with_overrides` folds the override map into a
//!   live binding table. [`key_event`] turns a crossterm key event
//!   into `ttymap_shared::key`'s, the only keys past this module;
//!   the binary resolves those against this table to produce a
//!   [`UserCommand`](ttymap_shared::UserCommand).
//! - [`mouse`] holds the [`MouseAdapter`] that translates raw
//!   `crossterm::event::MouseEvent`s — drag, scroll, click — into
//!   `UserCommand`s using the current viewport for screen → world
//!   projection.
//! - [`release`] tells which keys are held from the kitty keyboard
//!   protocol's press, repeat and release events.
//!
//! The subsystem doesn't own state across frames; it's a pure
//! translation layer that the binary pulls from. The data flow:
//!
//! ```text
//! crossterm  ─►  input::thread  ─►  AppEvent::Input
//!                                          │
//!                                          ▼
//!                                    App::handle_event
//!                                          │
//!                            ┌─────────────┴─────────────┐
//!                            ▼                           ▼
//!                       input::KeyMap                input::MouseAdapter
//!                            │                           │
//!                            └────────► UserCommand ◄─────────┘
//! ```

pub mod keymap;
pub mod mouse;
pub mod release;
pub mod thread;

pub use keymap::KeyMap;
pub use mouse::MouseAdapter;
pub use ttymap_config::KeybindingOverrides;

/// The terminal's key event in ttymap's own key types.
pub fn key_event(e: &crossterm::event::KeyEvent) -> ttymap_shared::key::KeyEvent {
    use crossterm::event::{KeyCode as T, KeyModifiers as M};
    use ttymap_shared::key::{KeyCode, KeyModifiers};
    let code = match e.code {
        T::Char(c) => KeyCode::Char(c),
        T::Enter => KeyCode::Enter,
        T::Esc => KeyCode::Esc,
        T::Tab => KeyCode::Tab,
        T::BackTab => KeyCode::BackTab,
        T::Backspace => KeyCode::Backspace,
        T::Up => KeyCode::Up,
        T::Down => KeyCode::Down,
        T::Left => KeyCode::Left,
        T::Right => KeyCode::Right,
        T::Home => KeyCode::Home,
        T::End => KeyCode::End,
        T::PageUp => KeyCode::PageUp,
        T::PageDown => KeyCode::PageDown,
        T::Delete => KeyCode::Delete,
        T::Insert => KeyCode::Insert,
        T::F(n) => KeyCode::F(n),
        _ => KeyCode::Other,
    };
    let mut modifiers = KeyModifiers::NONE;
    for (m, k) in [
        (M::SHIFT, KeyModifiers::SHIFT),
        (M::CONTROL, KeyModifiers::CONTROL),
        (M::ALT, KeyModifiers::ALT),
    ] {
        if e.modifiers.contains(m) {
            modifiers = modifiers | k;
        }
    }
    ttymap_shared::key::KeyEvent::new(code, modifiers)
}
