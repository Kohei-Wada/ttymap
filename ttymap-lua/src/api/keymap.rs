//! `ttymap.keymap.list()` — every bound key and what it does, read
//! fresh on each call — and `releases()`, whether the terminal sends key
//! releases. `set` / `del` sit beside it in the same table
//! (installed by [`crate::init_lua`] before `init.lua` runs).

use std::sync::Arc;

use mlua::{Lua, Table};

use crate::host::LuaHostShared;
use crate::registrar::LuaRegistryHandle;

pub(super) fn install(
    lua: &Lua,
    ttymap: &Table,
    registry: LuaRegistryHandle,
    shared: Arc<LuaHostShared>,
) -> mlua::Result<()> {
    let keymap: Table = match ttymap.get::<Option<Table>>("keymap")? {
        Some(t) => t,
        None => {
            let t = lua.create_table()?;
            ttymap.set("keymap", t.clone())?;
            t
        }
    };
    let seen = registry.clone();
    keymap.set(
        "releases",
        lua.create_function(move |_, ()| Ok(seen.borrow().releases_seen()))?,
    )?;
    // `list() -> [{ id, keys = {…}, label, builtin }, …]`: built-in
    // actions first, then plugin keys in registration order. `keys`
    // is empty for an unbound entry.
    keymap.set(
        "list",
        lua.create_function(move |lua, ()| {
            let builtin = shared
                .builtin_keys
                .lock()
                .map(|g| g.clone())
                .unwrap_or_default();
            let plugin = registry.borrow().key_rows();
            let rows = lua.create_table()?;
            let all = builtin
                .into_iter()
                .map(|r| (r, true))
                .chain(plugin.into_iter().map(|r| (r, false)));
            for ((id, keys, label), is_builtin) in all {
                let row = lua.create_table()?;
                row.set("id", id)?;
                row.set("keys", keys)?;
                row.set("label", label)?;
                row.set("builtin", is_builtin)?;
                rows.push(row)?;
            }
            Ok(rows)
        })?,
    )
}
