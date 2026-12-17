//! Input subsystem — the terminal's events in, ttymap's [`Input`] out.
//!
//! - [`thread`] is the producer: a dedicated OS thread that blocks
//!   on `crossterm::event::read()`, turns each event into [`Input`]s
//!   with a [`Translator`] and pushes them onto the App's unified queue
//!   as [`AppEvent::Input`](crate::app_event::AppEvent::Input). It is
//!   the only place crossterm's events appear.
//! - [`release`] tells which keys are held from the kitty keyboard
//!   protocol's press, repeat and release events; the translator sends
//!   a release once it counts.
//! - [`keymap`] holds the static [`KeyMap`] table.
//!   [`KeybindingOverrides`](ttymap_config::KeybindingOverrides),
//!   the user-facing override shape that Lua's `keymap.set`
//!   populates, lives in `ttymap-config` (it's a setting);
//!   `KeyMap::with_overrides` folds the override map into a
//!   live binding table.
//! - [`mouse`] holds the [`MouseAdapter`] that translates
//!   [`MouseEvent`](ttymap_shared::input::MouseEvent)s — drag, scroll,
//!   click — into `UserCommand`s.
//!
//! ```text
//! crossterm  ─►  input::thread (Translator)  ─►  AppEvent::Input(Input)
//!                                                       │
//!                                                       ▼
//!                                                 App::handle_input
//!                                                       │
//!                                         ┌─────────────┴─────────────┐
//!                                         ▼                           ▼
//!                                compositor / KeyMap         input::MouseAdapter
//!                                         │                           │
//!                                         └────────► UserCommand ◄────┘
//! ```

pub mod keymap;
pub mod mouse;
pub mod release;
pub mod thread;

use std::time::Instant;

use ttymap_shared::input::{Input, KeyKind, MouseButton, MouseEvent, MouseKind};

pub use keymap::KeyMap;
pub use mouse::MouseAdapter;
pub use ttymap_config::KeybindingOverrides;

/// Turns the terminal's events into [`Input`]s, deciding when a key
/// counts as let go ([`release::KeyRelease`]).
#[derive(Default)]
pub struct Translator {
    keys: release::KeyRelease,
}

impl Translator {
    /// The inputs `event`, read at `now`, makes.
    pub fn event(&mut self, event: crossterm::event::Event, now: Instant) -> Vec<Input> {
        use crossterm::event::{Event as E, KeyEventKind};
        match event {
            E::Key(raw) if raw.kind == KeyEventKind::Release => {
                let first = !self.keys.seen_release();
                self.keys.release(key_event(&raw).code, now);
                let mut out = Vec::new();
                if first {
                    out.push(Input::ReportsReleases);
                }
                out.extend(self.settle(now));
                out
            }
            E::Key(raw) => {
                let key = key_event(&raw);
                let kind = if raw.kind == KeyEventKind::Repeat {
                    KeyKind::Repeat
                } else {
                    KeyKind::Press
                };
                self.keys.press(key.code, kind);
                vec![Input::Key(key, kind)]
            }
            E::FocusLost => {
                self.keys.clear();
                vec![Input::FocusLost]
            }
            E::Resize(cols, rows) => vec![Input::Resize { cols, rows }],
            E::Mouse(m) => vec![Input::Mouse(mouse_event(&m))],
            _ => Vec::new(),
        }
    }

    /// When a waiting release next counts.
    pub fn deadline(&self) -> Option<Instant> {
        self.keys.deadline()
    }

    /// The releases that count by `now`.
    pub fn settle(&mut self, now: Instant) -> Vec<Input> {
        self.keys
            .take_released(now)
            .into_iter()
            .map(|code| {
                let key =
                    ttymap_shared::key::KeyEvent::new(code, ttymap_shared::key::KeyModifiers::NONE);
                Input::Key(key, KeyKind::Release)
            })
            .collect()
    }
}

fn mouse_event(e: &crossterm::event::MouseEvent) -> MouseEvent {
    use crossterm::event::{MouseButton as B, MouseEventKind as K};
    let button = |b: B| match b {
        B::Left => MouseButton::Left,
        B::Right => MouseButton::Right,
        B::Middle => MouseButton::Middle,
    };
    let kind = match e.kind {
        K::Down(b) => MouseKind::Down(button(b)),
        K::Up(b) => MouseKind::Up(button(b)),
        K::Drag(b) => MouseKind::Drag(button(b)),
        K::Moved => MouseKind::Moved,
        K::ScrollUp => MouseKind::ScrollUp,
        K::ScrollDown => MouseKind::ScrollDown,
        K::ScrollLeft => MouseKind::ScrollLeft,
        K::ScrollRight => MouseKind::ScrollRight,
    };
    MouseEvent {
        kind,
        column: e.column,
        row: e.row,
        modifiers: modifiers(e.modifiers),
    }
}

/// The terminal's key event in ttymap's own key types.
fn key_event(e: &crossterm::event::KeyEvent) -> ttymap_shared::key::KeyEvent {
    use crossterm::event::KeyCode as T;
    use ttymap_shared::key::KeyCode;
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
    ttymap_shared::key::KeyEvent::new(code, modifiers(e.modifiers))
}

fn modifiers(m: crossterm::event::KeyModifiers) -> ttymap_shared::key::KeyModifiers {
    use crossterm::event::KeyModifiers as M;
    use ttymap_shared::key::KeyModifiers;
    let mut out = KeyModifiers::NONE;
    for (from, to) in [
        (M::SHIFT, KeyModifiers::SHIFT),
        (M::CONTROL, KeyModifiers::CONTROL),
        (M::ALT, KeyModifiers::ALT),
    ] {
        if m.contains(from) {
            out = out | to;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::{
        Event as E, KeyCode as C, KeyEvent as K, KeyEventKind as Kind, KeyModifiers as M,
    };
    use std::time::Duration;
    use ttymap_shared::key::{KeyCode, KeyEvent, KeyModifiers};

    fn key(c: char, kind: Kind) -> E {
        E::Key(K::new_with_kind(C::Char(c), M::NONE, kind))
    }

    fn k(c: char, kind: KeyKind) -> Input {
        Input::Key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE), kind)
    }

    #[test]
    fn a_release_is_sent_once_the_key_has_not_come_again() {
        let t = Instant::now();
        let mut tr = Translator::default();
        assert_eq!(tr.event(key('k', Kind::Press), t), [k('k', KeyKind::Press)]);
        assert_eq!(
            tr.event(key('k', Kind::Release), t),
            [Input::ReportsReleases]
        );
        assert_eq!(tr.deadline(), Some(t + release::SETTLE));
        assert!(tr.settle(t + Duration::from_millis(29)).is_empty());
        assert_eq!(tr.settle(t + release::SETTLE), [k('k', KeyKind::Release)]);
        tr.event(key('k', Kind::Press), t + Duration::from_secs(1));
        assert!(
            tr.event(key('k', Kind::Release), t + Duration::from_secs(2))
                .is_empty(),
            "ReportsReleases comes once"
        );
    }

    #[test]
    fn a_repeat_sent_as_release_and_press_is_no_release() {
        let t = Instant::now();
        let mut tr = Translator::default();
        tr.event(key('k', Kind::Press), t);
        tr.event(key('k', Kind::Release), t);
        let again = tr.event(key('k', Kind::Press), t + Duration::from_millis(20));
        assert_eq!(again, [k('k', KeyKind::Press)]);
        assert!(tr.settle(t + Duration::from_secs(1)).is_empty());
        assert_eq!(tr.deadline(), None);
    }

    #[test]
    fn a_terminal_that_repeats_has_its_releases_sent_at_once() {
        let t = Instant::now();
        let mut tr = Translator::default();
        tr.event(key('k', Kind::Press), t);
        assert_eq!(
            tr.event(key('k', Kind::Repeat), t),
            [k('k', KeyKind::Repeat)]
        );
        assert_eq!(
            tr.event(key('k', Kind::Release), t),
            [Input::ReportsReleases, k('k', KeyKind::Release)]
        );
    }

    #[test]
    fn focus_lost_forgets_the_keys_down() {
        let t = Instant::now();
        let mut tr = Translator::default();
        tr.event(key('k', Kind::Press), t);
        tr.event(key('k', Kind::Release), t);
        assert_eq!(tr.event(E::FocusLost, t), [Input::FocusLost]);
        assert!(tr.settle(t + Duration::from_secs(1)).is_empty());
    }

    #[test]
    fn resize_and_mouse_become_inputs() {
        let t = Instant::now();
        let mut tr = Translator::default();
        assert_eq!(
            tr.event(E::Resize(100, 30), t),
            [Input::Resize {
                cols: 100,
                rows: 30
            }]
        );
        let wheel = crossterm::event::MouseEvent {
            kind: crossterm::event::MouseEventKind::ScrollDown,
            column: 3,
            row: 4,
            modifiers: M::CONTROL,
        };
        assert_eq!(
            tr.event(E::Mouse(wheel), t),
            [Input::Mouse(MouseEvent {
                kind: MouseKind::ScrollDown,
                column: 3,
                row: 4,
                modifiers: KeyModifiers::CONTROL,
            })]
        );
        assert!(tr.event(E::FocusGained, t).is_empty());
    }

    #[test]
    fn a_symbol_repeated_under_its_unshifted_name_is_let_go() {
        let t = Instant::now();
        let mut tr = Translator::default();
        let shifted = |kind| E::Key(K::new_with_kind(C::Char('.'), M::SHIFT, kind));
        tr.event(key('>', Kind::Press), t);
        tr.event(shifted(Kind::Repeat), t);
        assert_eq!(
            tr.event(shifted(Kind::Release), t),
            [
                Input::ReportsReleases,
                k('>', KeyKind::Release),
                k('.', KeyKind::Release)
            ]
        );
    }
}
