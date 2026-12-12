//! Lua plugin → Rust trait adapters.
//!
//! Each submodule wraps a Lua module table behind one of the host's
//! Rust traits so the compositor / palette can drive it without
//! caring that the implementation is scripted:
//!
//! - [`card_component::LuaCardComponent`] — `Component` impl,
//!   pushed by `ttymap.api.window.open`
//! - [`palette_provider::LuaPaletteProvider`] — `PaletteProvider` impl
//! - [`handle::LuaBridgeHandle`] — shared dispatch plumbing reused by both
//! - [`event_handle::EventHandle`] — disposable for one bus subscription
//!   (`ttymap.on_event` / `ttymap.api.frame.on_tick`)
//! - [`ops_close_handle::OpsCloseHandle`] — `:close()` for one
//!   compositor stack entry (`ttymap.api.window.open` /
//!   `ttymap.api.palette.open`)
//! - [`registrar_handle::RegistryRemoveHandle`] — `:remove()` for one
//!   registrar entry (`register_palette_command` / `register_keybind`)

pub mod card_component;
pub mod card_parse;
pub mod event_handle;
pub mod handle;
pub mod ops_close_handle;
pub mod palette_provider;
pub mod registrar_handle;
