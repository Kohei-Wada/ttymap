//! `ttymap.help` userdata — snapshot data the help plugin renders.

use std::sync::Arc;

use mlua::UserData;

use crate::host::LuaHostShared;

pub(super) struct HostHelp {
    shared: Arc<LuaHostShared>,
}

impl HostHelp {
    pub(super) fn new(shared: Arc<LuaHostShared>) -> Self {
        Self { shared }
    }
}

impl UserData for HostHelp {
    fn add_methods<M: mlua::UserDataMethods<Self>>(methods: &mut M) {
        // `ttymap.help:keymap_entries() -> [{key, label}, …]` —
        // keybindings for built-in map actions, formatted for
        // help-style display. Read at every call so post-init.lua
        // population is visible.
        methods.add_method("keymap_entries", |lua, this, _: ()| {
            let table = lua.create_table()?;
            let entries = this.shared.keymap_entries.lock();
            let entries = match &entries {
                Ok(g) => g.as_slice(),
                Err(_) => &[],
            };
            for (i, (key, label)) in entries.iter().enumerate() {
                let row = lua.create_table()?;
                row.set("key", key.as_str())?;
                row.set("label", label.as_str())?;
                table.set(i + 1, row)?;
            }
            Ok(table)
        });

        // `ttymap.help:focused() -> { name, keys = {{key, label}, …} }` —
        // the focused window; empty on the map. While the palette has
        // focus, what had it before.
        methods.add_method("focused", |lua, this, _: ()| {
            let (name, hints) = this
                .shared
                .focused_window
                .lock()
                .map(|f| f.clone())
                .unwrap_or_default();
            let keys = lua.create_table()?;
            for (key, label) in hints {
                let row = lua.create_table()?;
                row.set("key", key)?;
                row.set("label", label)?;
                keys.push(row)?;
            }
            let table = lua.create_table()?;
            table.set("name", name)?;
            table.set("keys", keys)?;
            Ok(table)
        });

        // `ttymap.help:palette_entries() -> [{key, label}, …]` —
        // help-cheatsheet rows, appended by `register_palette_command`
        // calls that supplied a non-empty `hint`. Read lazily so help
        // can be loaded mid-registration and still see every sibling
        // at render time. Returns an empty list when the snapshot
        // hasn't been populated yet.
        methods.add_method("palette_entries", |lua, this, _: ()| {
            let table = lua.create_table()?;
            let entries = this.shared.help_entries.lock();
            let entries = match &entries {
                Ok(g) => g.as_slice(),
                Err(_) => &[],
            };
            for (i, entry) in entries.iter().enumerate() {
                let row = lua.create_table()?;
                row.set("key", entry.key.as_str())?;
                row.set("label", entry.label.as_str())?;
                table.set(i + 1, row)?;
            }
            Ok(table)
        });
    }
}
