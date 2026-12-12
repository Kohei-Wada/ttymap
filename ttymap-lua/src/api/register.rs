//! Top-level `ttymap.X` registration functions a script calls during
//! its setup body to declare keybinds, palette rows, and event
//! subscriptions.
//!
//! `register_palette_command` / `register_keybind` push entries
//! **directly** into the [`LuaRegistry`] (no deferred capture, no
//! per-script slot). The host doesn't track which script registered
//! what; "plugin" is purely a Lua-side organisational unit (one .lua
//! file's worth of `register_*` calls). Each call returns a handle
//! whose `:remove()` drops the registration.
//!
//! `on_event` likewise subscribes directly against the
//! [`EventBus`](ttymap_shared::event::EventBus) and returns an
//! [`EventHandle`].

use std::rc::Rc;
use std::sync::Arc;

use crossterm::event::{KeyCode, KeyModifiers};
use mlua::{Lua, Table};

use crate::bridge::event_handle::EventHandle;
use crate::bridge::registrar_handle::{RegistryRemoveHandle, allocate_handle_id};
use crate::host::{HelpEntry, LuaHostShared};
use crate::registrar::LuaRegistryHandle;
use ttymap_shared::event::{Event, EventBus, Level};
use ttymap_tui::compositor::{Activation, PaletteEntry, SpawnComponent};

pub(super) fn install(
    lua: &Lua,
    ttymap: &Table,
    bus: Rc<EventBus>,
    registry: LuaRegistryHandle,
    shared: Arc<LuaHostShared>,
) -> mlua::Result<()> {
    install_register_palette_command(lua, ttymap, registry.clone(), shared)?;
    install_register_keybind(lua, ttymap, registry)?;
    install_on_event(lua, ttymap, bus)?;
    Ok(())
}

/// Build a [`SpawnComponent`] that re-fetches `key` from the Lua
/// registry on each activation and calls it. Errors are logged +
/// swallowed so a buggy callback doesn't take the host down; `tag`
/// names the registration kind in the log line.
fn lua_callback_factory(lua: &Lua, key: mlua::RegistryKey, tag: &'static str) -> SpawnComponent {
    let lua = lua.clone();
    Rc::new(move |_ctx| {
        let f: mlua::Function = match lua.registry_value(&key) {
            Ok(f) => f,
            Err(e) => {
                log::warn!("lua: {} callback registry lookup failed: {}", tag, e);
                return None;
            }
        };
        if let Err(e) = f.call::<mlua::Value>(()) {
            log::warn!("lua: {} callback failed: {}", tag, e);
        }
        None
    })
}

fn install_register_palette_command(
    lua: &Lua,
    ttymap: &Table,
    registry: LuaRegistryHandle,
    shared: Arc<LuaHostShared>,
) -> mlua::Result<()> {
    ttymap.set(
        "register_palette_command",
        lua.create_function(
            move |lua, spec: Table| -> mlua::Result<RegistryRemoveHandle> {
                let label: String = spec.get("label").map_err(|_| {
                    mlua::Error::external("ttymap.register_palette_command: spec.label is required")
                })?;
                let hint: String = spec.get("hint").unwrap_or_default();
                let invoke: mlua::Function = spec.get("invoke").map_err(|_| {
                    mlua::Error::external(
                        "ttymap.register_palette_command: spec.invoke (a function) is required",
                    )
                })?;
                let invoke_key = lua.create_registry_value(invoke)?;
                let id = allocate_handle_id();
                let factory = lua_callback_factory(lua, invoke_key, "palette");

                // Surface to help cheatsheet IFF the entry has a
                // hint (the keybind string). Palette-only entries
                // don't go on the cheatsheet.
                if !hint.is_empty() {
                    shared.push_help_entry(HelpEntry {
                        key: hint.clone(),
                        label: label.clone(),
                    });
                }

                registry.borrow_mut().add_palette_entry(
                    id,
                    PaletteEntry {
                        label,
                        hint,
                        spawn: factory,
                    },
                );
                Ok(RegistryRemoveHandle::new(id, registry.clone()))
            },
        )?,
    )
}

fn install_register_keybind(
    lua: &Lua,
    ttymap: &Table,
    registry: LuaRegistryHandle,
) -> mlua::Result<()> {
    ttymap.set(
        "register_keybind",
        lua.create_function(
            move |lua,
                  (key, callback): (String, mlua::Function)|
                  -> mlua::Result<RegistryRemoveHandle> {
                let Some(c) = key.chars().next() else {
                    return Err(mlua::Error::external(
                        "ttymap.register_keybind: key must be a non-empty string",
                    ));
                };
                let callback_key = lua.create_registry_value(callback)?;
                let id = allocate_handle_id();
                let factory = lua_callback_factory(lua, callback_key, "keybind");

                registry.borrow_mut().add_activation(
                    id,
                    Activation {
                        code: KeyCode::Char(c),
                        modifiers: KeyModifiers::NONE,
                        spawn: factory,
                    },
                );
                Ok(RegistryRemoveHandle::new(id, registry.clone()))
            },
        )?,
    )
}

/// `ttymap.on_event(name, fn) -> EventHandle` — generic pub/sub
/// subscription against the [`EventBus`]. `name` must be one of
/// [`Event::NAMES`]; anything else (a typo, or `"tick"`, which is
/// `ttymap.api.frame.on_tick`) is an error. The Lua callback is
/// wrapped in a Rust closure that captures the `mlua::Lua` +
/// `RegistryKey` and converts the [`Event`] payload to the typed Lua
/// arg the plugin expects (today: `notify` → `{ message, level }`).
///
/// Returns a handle whose `:remove()` drops the exact subscriber
/// from the registry it landed in.
fn install_on_event(lua: &Lua, ttymap: &Table, bus: Rc<EventBus>) -> mlua::Result<()> {
    ttymap.set(
        "on_event",
        lua.create_function(
            move |lua,
                  (event_name, callback): (String, mlua::Function)|
                  -> mlua::Result<EventHandle> {
                let Some(&interned) = Event::NAMES.iter().find(|n| **n == event_name) else {
                    let hint = if event_name == "tick" {
                        "; per-frame callbacks use ttymap.api.frame.on_tick"
                    } else {
                        ""
                    };
                    return Err(mlua::Error::external(format!(
                        "ttymap.on_event: unknown event {event_name:?} (known: {}){hint}",
                        Event::NAMES.join(", ")
                    )));
                };
                let key = Rc::new(lua.create_registry_value(callback)?);
                let lua_for_closure = lua.clone();
                let key_for_closure = Rc::clone(&key);
                let id = bus.subscribe(interned, move |event| {
                    let f: mlua::Function =
                        match lua_for_closure.registry_value::<mlua::Function>(&key_for_closure) {
                            Ok(f) => f,
                            Err(e) => {
                                log::warn!(
                                    "lua: {} subscriber registry lookup failed: {}",
                                    interned,
                                    e,
                                );
                                return;
                            }
                        };
                    if let Err(e) = call_lua_with_event(&f, &lua_for_closure, event) {
                        log::warn!("lua: {} subscriber failed: {}", interned, e);
                    }
                });

                let bus_for_remove = Rc::clone(&bus);
                Ok(EventHandle::new(Rc::new(move || {
                    bus_for_remove.remove(interned, id);
                })))
            },
        )?,
    )
}

/// Build the Lua arg tuple for `event` and call `f`. The bus
/// currently carries one variant (`Notify`); future structured
/// events get their own arm here when a subscriber needs them.
fn call_lua_with_event(f: &mlua::Function, lua: &Lua, event: &Event) -> mlua::Result<()> {
    match event {
        Event::Notify { message, level } => {
            let t = lua.create_table()?;
            t.set("message", message.as_str())?;
            t.set(
                "level",
                match level {
                    Level::Info => "info",
                    Level::Warn => "warn",
                    Level::Error => "error",
                },
            )?;
            f.call::<()>(t)
        }
    }
}
