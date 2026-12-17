//! Input as ttymap takes it: what the terminal (or any frontend) sends
//! the core, in ttymap's own types. The terminal's events become these
//! in `ttymap_tui::input`, which also decides when a key was let go.

use crate::key::{KeyEvent, KeyModifiers};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Input {
    Key(KeyEvent, KeyKind),
    /// The frontend has seen the terminal report a key let go, so
    /// releases will come. Sent once, before the first `Release`.
    ReportsReleases,
    Mouse(MouseEvent),
    Resize {
        cols: u16,
        rows: u16,
    },
    /// Keys held can no longer be told apart: count them all let go.
    FocusLost,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyKind {
    Press,
    Repeat,
    /// Let go, as `ttymap_tui::input::release::key_id` names the key.
    Release,
}

/// A mouse event at a screen cell.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MouseEvent {
    pub kind: MouseKind,
    pub column: u16,
    pub row: u16,
    pub modifiers: KeyModifiers,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MouseKind {
    Down(MouseButton),
    Up(MouseButton),
    Drag(MouseButton),
    Moved,
    ScrollUp,
    ScrollDown,
    ScrollLeft,
    ScrollRight,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MouseButton {
    Left,
    Right,
    Middle,
}
