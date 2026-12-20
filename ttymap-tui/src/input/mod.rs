//! Input past the terminal: what ttymap's [`Input`](ttymap_shared::input::Input)s
//! mean. The terminal's events become those inputs in `ttymap-app`
//! (`ttymap_app::input`), the one place crossterm's events appear.
//!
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

pub mod keymap;
pub mod mouse;
pub mod release;

pub use keymap::KeyMap;
pub use mouse::MouseAdapter;
pub use ttymap_config::KeybindingOverrides;
