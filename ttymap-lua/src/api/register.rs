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

use mlua::{Lua, Table};

use super::args::check_keys;
use crate::bridge::event_handle::EventHandle;
use crate::bridge::registrar_handle::{RegistryRemoveHandle, allocate_handle_id};
use crate::plugin_stats::{Charge, Part, PluginStats};
use crate::registrar::{KeyEntry, LuaRegistryHandle, ReleaseFn};
use ttymap_shared::UserCommand;
use ttymap_shared::event::{Event, EventBus, Level};
use ttymap_tui::compositor::{PaletteEntry, SpawnComponent};
use ttymap_tui::input::keymap::parse_key_binding;

pub(super) fn install(
    lua: &Lua,
    ttymap: &Table,
    bus: Rc<EventBus>,
    registry: LuaRegistryHandle,
    plugins: Rc<PluginStats>,
) -> mlua::Result<()> {
    install_register_palette_command(lua, ttymap, registry.clone(), plugins.clone())?;
    install_register_keybind(lua, ttymap, registry, plugins.clone())?;
    install_on_event(lua, ttymap, bus, plugins)?;
    Ok(())
}

/// A closure that re-fetches `key` from the Lua registry and calls it.
/// Errors are logged + swallowed so a buggy callback doesn't take the
/// host down; `tag` names the registration kind in the log line.
fn lua_callback(lua: &Lua, key: mlua::RegistryKey, tag: &'static str, charge: Charge) -> ReleaseFn {
    let lua = lua.clone();
    Rc::new(move || {
        let f: mlua::Function = match lua.registry_value(&key) {
            Ok(f) => f,
            Err(e) => {
                log::warn!("lua: {} callback registry lookup failed: {}", tag, e);
                return;
            }
        };
        if let Err(e) = charge.run(|| f.call::<mlua::Value>(())) {
            crate::fault::report(&lua, &f, &format!("{tag} callback"), &e);
        }
    })
}

/// Build a [`SpawnComponent`] that calls the Lua function at `key` on
/// each activation and opens nothing.
fn lua_callback_factory(
    lua: &Lua,
    key: mlua::RegistryKey,
    tag: &'static str,
    charge: Charge,
) -> SpawnComponent {
    let call = lua_callback(lua, key, tag, charge);
    Rc::new(move |_ctx| {
        call();
        None
    })
}

/// Read `spec.key` (a key string or a list of them) and check each
/// with the `ttymap.keymap` parser. `None` when the spec has no key.
fn spec_keys(spec: &Table, what: &str) -> mlua::Result<Option<Vec<String>>> {
    let keys: Vec<String> = match spec.get::<mlua::Value>("key")? {
        mlua::Value::Nil => return Ok(None),
        mlua::Value::String(s) => vec![s.to_str()?.to_string()],
        mlua::Value::Table(t) => t.sequence_values::<String>().collect::<mlua::Result<_>>()?,
        other => {
            return Err(mlua::Error::external(format!(
                "{what}: spec.key must be a key string or a list of them, got {}",
                other.type_name()
            )));
        }
    };
    if keys.is_empty() {
        return Err(mlua::Error::external(format!("{what}: spec.key is empty")));
    }
    for key in &keys {
        if parse_key_binding(key).is_none() {
            return Err(mlua::Error::external(format!(
                "{what}: can't parse key {key:?} (use \"x\", \"C-x\", \"Left\", …)"
            )));
        }
    }
    Ok(Some(keys))
}

/// Read `spec.id`, the name `ttymap.keymap.set` / `del` rebinds the
/// key by. It may not shadow a built-in action or another live key.
fn spec_id(spec: &Table, registry: &LuaRegistryHandle, what: &str) -> mlua::Result<Option<String>> {
    let Some(id) = spec.get::<Option<String>>("id")? else {
        return Ok(None);
    };
    if id.is_empty() {
        return Err(mlua::Error::external(format!("{what}: spec.id is empty")));
    }
    if UserCommand::from_config_name(&id).is_some() {
        return Err(mlua::Error::external(format!(
            "{what}: id {id:?} is a built-in action"
        )));
    }
    if registry.borrow().has_key_id(&id) {
        return Err(mlua::Error::external(format!(
            "{what}: id {id:?} is already registered"
        )));
    }
    Ok(Some(id))
}

fn install_register_palette_command(
    lua: &Lua,
    ttymap: &Table,
    registry: LuaRegistryHandle,
    plugins: Rc<PluginStats>,
) -> mlua::Result<()> {
    const WHAT: &str = "ttymap.register_palette_command";
    ttymap.set(
        "register_palette_command",
        lua.create_function(
            move |lua, spec: Table| -> mlua::Result<RegistryRemoveHandle> {
                check_keys(&spec, WHAT, &["label", "invoke", "id", "key"])?;
                let label: String = spec.get("label").map_err(|_| {
                    mlua::Error::external(format!("{WHAT}: spec.label is required"))
                })?;
                let invoke: mlua::Function = spec.get("invoke").map_err(|_| {
                    mlua::Error::external(format!("{WHAT}: spec.invoke (a function) is required"))
                })?;
                let keys = spec_keys(&spec, WHAT)?;
                let id = spec_id(&spec, &registry, WHAT)?;
                if keys.is_some() && id.is_none() {
                    return Err(mlua::Error::external(format!(
                        "{WHAT}: spec.key needs spec.id, the name ttymap.keymap.set rebinds it by"
                    )));
                }
                let invoke_key = lua.create_registry_value(invoke)?;
                let handle = allocate_handle_id();
                let factory = lua_callback_factory(
                    lua,
                    invoke_key,
                    "palette",
                    plugins.charge(lua, Part::Key),
                );

                let mut reg = registry.borrow_mut();
                if let Some(id) = id {
                    reg.add_key(
                        handle,
                        KeyEntry {
                            id,
                            label: label.clone(),
                            keys: keys.unwrap_or_default(),
                            spawn: factory.clone(),
                        },
                    );
                }
                reg.add_palette_entry(
                    handle,
                    PaletteEntry {
                        label,
                        hint: String::new(),
                        spawn: factory,
                    },
                );
                Ok(RegistryRemoveHandle::new(handle, registry.clone()))
            },
        )?,
    )
}

fn install_register_keybind(
    lua: &Lua,
    ttymap: &Table,
    registry: LuaRegistryHandle,
    plugins: Rc<PluginStats>,
) -> mlua::Result<()> {
    const WHAT: &str = "ttymap.register_keybind";
    ttymap.set(
        "register_keybind",
        lua.create_function(
            move |lua, spec: mlua::Value| -> mlua::Result<RegistryRemoveHandle> {
                let mlua::Value::Table(spec) = spec else {
                    return Err(mlua::Error::external(format!(
                        "{WHAT} takes a spec {{ id, key, invoke }}, not (key, fn)"
                    )));
                };
                check_keys(&spec, WHAT, &["id", "key", "invoke", "on_release", "label"])?;
                let Some(id) = spec_id(&spec, &registry, WHAT)? else {
                    return Err(mlua::Error::external(format!(
                        "{WHAT}: spec.id is required"
                    )));
                };
                let Some(keys) = spec_keys(&spec, WHAT)? else {
                    return Err(mlua::Error::external(format!(
                        "{WHAT}: spec.key is required"
                    )));
                };
                let invoke: mlua::Function = spec.get("invoke").map_err(|_| {
                    mlua::Error::external(format!("{WHAT}: spec.invoke (a function) is required"))
                })?;
                let on_release: Option<mlua::Function> = spec.get("on_release").map_err(|_| {
                    mlua::Error::external(format!("{WHAT}: spec.on_release must be a function"))
                })?;
                let label: String = spec.get::<Option<String>>("label")?.unwrap_or_default();
                let invoke_key = lua.create_registry_value(invoke)?;
                let handle = allocate_handle_id();
                let mut factory = lua_callback_factory(
                    lua,
                    invoke_key,
                    "keybind",
                    plugins.charge(lua, Part::Key),
                );
                if let Some(f) = on_release {
                    let release = lua_callback(
                        lua,
                        lua.create_registry_value(f)?,
                        "keybind on_release",
                        plugins.charge(lua, Part::Key),
                    );
                    let registry = Rc::downgrade(&registry);
                    let invoke = factory;
                    factory = Rc::new(move |ctx| {
                        let out = invoke(ctx);
                        if let Some(r) = registry.upgrade() {
                            r.borrow_mut().hold(handle, &release);
                        }
                        out
                    });
                }

                registry.borrow_mut().add_key(
                    handle,
                    KeyEntry {
                        id,
                        label,
                        keys,
                        spawn: factory,
                    },
                );
                Ok(RegistryRemoveHandle::new(handle, registry.clone()))
            },
        )?,
    )
}

/// `ttymap.on_event(name, fn) -> EventHandle` — generic pub/sub
/// subscription against the [`EventBus`]. `name` must be one of
/// [`Event::NAMES`]; anything else (a typo, or `"tick"`, which is
/// `ttymap.on_tick`) is an error. The Lua callback is
/// wrapped in a Rust closure that captures the `mlua::Lua` +
/// `RegistryKey` and converts the [`Event`] payload to the typed Lua
/// arg the plugin expects (today: `notify` → `{ message, level }`).
///
/// Returns a handle whose `:remove()` drops the exact subscriber
/// from the registry it landed in.
fn install_on_event(
    lua: &Lua,
    ttymap: &Table,
    bus: Rc<EventBus>,
    plugins: Rc<PluginStats>,
) -> mlua::Result<()> {
    ttymap.set(
        "on_event",
        lua.create_function(
            move |lua,
                  (event_name, callback): (String, mlua::Function)|
                  -> mlua::Result<EventHandle> {
                let Some(&interned) = Event::NAMES.iter().find(|n| **n == event_name) else {
                    let hint = if event_name == "tick" {
                        "; per-frame callbacks use ttymap.on_tick"
                    } else {
                        ""
                    };
                    return Err(mlua::Error::external(format!(
                        "ttymap.on_event: unknown event {event_name:?} (known: {}){hint}",
                        Event::NAMES.join(", ")
                    )));
                };
                let charge = plugins.charge(lua, Part::Event);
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
                    if let Err(e) = charge.run(|| call_lua_with_event(&f, &lua_for_closure, event))
                    {
                        crate::fault::report(
                            &lua_for_closure,
                            &f,
                            &format!("{interned} subscriber"),
                            &e,
                        );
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
