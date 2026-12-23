//! [`Component`] trait — the user-facing extension point for any UI
//! entity that can be pushed onto the compositor stack.
//!
//! Plus the small support types — [`Context`] (read-only app-state
//! snapshot a component sees during a hook) and [`Placement`] (where
//! the component is drawn).

use ttymap_shared::key::KeyEvent;

use super::window::{self, Window};
use crate::theme::ThemeId;

/// Read-only snapshot of app-level context a component may need
/// during a hook. Reached by the component through
/// [`Window::ctx`](super::window::Window::ctx).
#[derive(Debug, Clone, Copy)]
pub struct Context {
    pub theme_id: ThemeId,
    /// Latest mouse cursor position in absolute terminal cells.
    /// `None` until the first mouse event arrives (or always, on
    /// terminals without mouse support). Project to a `LonLat` via
    /// [`MapApi::cursor_ll`](crate::lua::MapApi::cursor_ll)
    /// at paint time.
    pub cursor: Option<(u16, u16)>,
}

/// Where the component renders. Today only two slots:
///
/// - `Floating`: drawn over the map area, on top of everything.
///   Used for the command palette (the only floating component
///   in tree). Lua plugins are *not* allowed to be Floating —
///   the spec the bridge accepts always lands in `Window`.
/// - `Window`: a card, laid out with the other open cards.
///
/// Default is `Floating` because the only Rust-side `Component`
/// impl that doesn't override is the palette, and palette is the
/// canonical floating component.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Placement {
    Floating,
    Window,
}

/// Where a [`Placement::Window`] card sits over the map.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Place {
    #[default]
    Left,
    Right,
    Center,
}

/// The outer size a [`Placement::Window`] card asks for, borders
/// included. Each part left `None` takes what the layout gives.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Size {
    pub width: Option<u16>,
    /// How tall the window may grow; it stays as tall as its content.
    pub height: Option<u16>,
}

impl Place {
    /// What [`Self::parse`] reads.
    pub const NAMES: &'static [&'static str] = &["left", "right", "center"];

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "left" => Some(Self::Left),
            "right" => Some(Self::Right),
            "center" => Some(Self::Center),
            _ => None,
        }
    }
}

/// A focus-capable UI entity. Pushed on activation, popped on close.
/// No `is_visible` / `activate` / `deactivate` contract — existence on
/// the stack is the visibility lifecycle.
///
/// nvim-style: the compositor never deduplicates pushes. Pressing an
/// activation key twice produces two instances of the plugin on the
/// stack. Plugins that want toggle behavior implement self-close in
/// their own `handle_key` (return `win.close()` when the activation
/// key fires while focused).
///
/// The event-producing hooks ([`handle_key`](Self::handle_key)
/// and [`poll`](Self::poll)) receive a
/// [`&mut Window`](super::window::Window) and express intent through it
/// (`win.close()`, `win.open(c)`, `win.emit(msg)`, `win.ignore()`).
/// The framework applies those ops atomically after the hook
/// returns, so components cannot break stack / focus invariants
/// regardless of what order they call the methods.
pub trait Component {
    /// Handle a single key event. Call `win.close()` / `open(c)` /
    /// `emit(msg)` / `ignore()` to express what should happen next.
    /// Silence (no `win.*` call) is implicit consumption — the
    /// event is treated as handled but with no state change.
    ///
    /// Default impl is `win.ignore()` — the non-modal "I don't bind
    /// any keys, pass through to the base layer" behaviour. Plugins
    /// that consume keys override this.
    fn handle_key(&mut self, _event: KeyEvent, win: &mut Window) {
        win.ignore();
    }

    /// Paint this component into `win.area()`. Called once per
    /// frame while on the stack; compositor renders bottom-to-top.
    /// `win` carries the ratatui frame, the component's allowed
    /// area, and the current theme — plugins read all three through
    /// `win` so theme does not thread through helper signatures.
    ///
    /// Default impl is no-op — for components that exist only to
    /// hold focus / poll async work, with no UI of their own.
    fn render(&self, _win: &mut window::RenderWindow) {}

    /// Outer rows a [`Placement::Window`] component wants when its
    /// window is `width` columns wide, borders included; it gets at
    /// most `height`. `None` takes no room and is not drawn. Called
    /// before [`Self::render`], once per frame.
    fn measure(&self, _width: u16, _height: u16) -> Option<u16> {
        None
    }

    /// Where to draw this component. Defaults to
    /// [`Placement::Floating`] (free-floating panel over the
    /// map). Plugin cards override to [`Placement::Window`].
    fn placement(&self) -> Placement {
        Placement::Floating
    }

    /// Where over the map a [`Placement::Window`] component sits.
    fn place(&self) -> Place {
        Place::default()
    }

    /// The size a [`Placement::Window`] component asks for.
    fn size(&self) -> Size {
        Size::default()
    }

    /// Advance async work and surface new messages. Called every tick
    /// on every component on the stack. Use `win.emit(msg)` to
    /// dispatch app-level state changes when a future completes,
    /// and `win.close()` if the component should self-remove.
    fn poll(&mut self, _win: &mut Window) {}

    /// Keys of this component and what they do, for the help.
    fn keys(&self) -> Vec<(String, String)> {
        Vec::new()
    }

    /// Short user-facing label — e.g. `"wiki"`, `"aircraft"`: the
    /// title of its window and its heading in the help.
    fn name(&self) -> &'static str {
        ""
    }
}
