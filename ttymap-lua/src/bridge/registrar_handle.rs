//! `ttymap.register_palette_command(spec)` /
//! `ttymap.register_keybind(key, fn)` -> `RegistryRemoveHandle` —
//! the Lua-facing handle for the two registrar-backed registration
//! surfaces.
//!
//! The handle exposes a single `:remove()` method that drops the
//! matching entry from the live
//! [`LuaRegistry`](crate::registrar::LuaRegistry). The
//! verb matches [`super::event_handle::EventHandle::remove`] so a
//! plugin author can dispose any registration uniformly. Idempotent
//! — `:remove()` on an already-removed handle is a no-op.
//!
//! The handle carries an `id: u64` allocated at registration call
//! site (the same id stored alongside the entry in the registry),
//! plus a clone of the `Rc<RefCell<LuaRegistry>>` so `:remove()`
//! can mutably borrow and find the entry by ID.

use std::sync::atomic::{AtomicU64, Ordering};

use mlua::UserData;

use crate::registrar::LuaRegistryHandle;

/// Process-global counter for registrar handle IDs. Bumped once per
/// `register_palette_command` or `register_keybind` call. Unique
/// per-process so the registry's id-based lookup never aliases
/// across plugins or restarts within the same run.
static NEXT_HANDLE_ID: AtomicU64 = AtomicU64::new(0);

/// Allocate the next registrar handle ID. Used by the
/// `register_palette_command` and `register_keybind` capturers in
/// [`crate::api::register`].
pub fn allocate_handle_id() -> u64 {
    NEXT_HANDLE_ID.fetch_add(1, Ordering::Relaxed)
}

/// Lua-facing handle returned by `ttymap.register_palette_command(...)`
/// and `ttymap.register_keybind(...)`.
///
/// `:remove()` calls
/// [`LuaRegistry::remove`](crate::registrar::LuaRegistry::remove).
/// A removed palette entry is gone from the next palette open (if
/// the palette is already on screen, selecting it silently no-ops);
/// a removed keybind falls through to the keymap on the next
/// keypress as if the plugin had never bound it.
pub struct RegistryRemoveHandle {
    id: u64,
    registry: LuaRegistryHandle,
}

impl RegistryRemoveHandle {
    pub fn new(id: u64, registry: LuaRegistryHandle) -> Self {
        Self { id, registry }
    }
}

impl UserData for RegistryRemoveHandle {
    fn add_methods<M: mlua::UserDataMethods<Self>>(methods: &mut M) {
        methods.add_method("remove", |_, this, _: ()| {
            this.registry.borrow_mut().remove(this.id);
            Ok(())
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::registrar::new_lua_registry;
    use crossterm::event::{KeyCode, KeyModifiers};
    use ttymap_tui::compositor::{Activation, Component, PaletteEntry};

    fn fake_palette_entry() -> PaletteEntry {
        PaletteEntry {
            label: "Test".to_string(),
            hint: String::new(),
            spawn: std::rc::Rc::new(|_| -> Option<Box<dyn Component>> { None }),
        }
    }

    fn fake_activation() -> Activation {
        Activation {
            code: KeyCode::Char('z'),
            modifiers: KeyModifiers::NONE,
            spawn: std::rc::Rc::new(|_| -> Option<Box<dyn Component>> { None }),
        }
    }

    #[test]
    fn palette_command_handle_remove_drops_entry_from_registry() {
        let registry = new_lua_registry();
        let id = 42;
        registry
            .borrow_mut()
            .add_palette_entry(id, fake_palette_entry());
        assert_eq!(registry.borrow().palette_entry_count(), 1);

        let lua = mlua::Lua::new();
        let ud = lua
            .create_userdata(RegistryRemoveHandle::new(id, registry.clone()))
            .unwrap();
        // Two calls in a row must not error (idempotent).
        lua.load("local h = ...; h:remove(); h:remove()")
            .call::<()>(ud)
            .expect("remove");
        assert_eq!(
            registry.borrow().palette_entry_count(),
            0,
            "handle:remove() must drop the entry from the registry"
        );
    }

    #[test]
    fn keybind_handle_remove_drops_activation_from_registry() {
        let registry = new_lua_registry();
        let id = 7;
        registry.borrow_mut().add_activation(id, fake_activation());
        assert_eq!(registry.borrow().activation_count(), 1);

        let lua = mlua::Lua::new();
        let ud = lua
            .create_userdata(RegistryRemoveHandle::new(id, registry.clone()))
            .unwrap();
        lua.load("local h = ...; h:remove(); h:remove()")
            .call::<()>(ud)
            .expect("remove");
        assert_eq!(registry.borrow().activation_count(), 0);
    }
}
