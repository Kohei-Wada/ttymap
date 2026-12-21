//! Lua runtime scaffold for scripted plugins.
//!
//! Owns the shared [`mlua::Lua`] state. The bridge surface (Component
//! adapter, MapApi, widget descriptors, etc.) lives in the submodules
//! below — see `docs/lua-architecture.md` for how it works and
//! `docs/plugin-api.md` for what a plugin can call.
//!
//! Defaults that are deliberate and not provisional:
//! - **Lua 5.4** via the `vendored` mlua feature: portable, no
//!   system Lua dep, ~1 MB binary growth.
//! - **No sandbox**: ttymap is single-user; trust the plugin author
//!   (the maintainer themself for now).
//! - **Errors are logged, not propagated**: a buggy plugin must not
//!   crash the host. Helpers in this module wrap mlua results with
//!   `log::warn!` + recovery default.

pub mod api;
pub mod bridge;
pub(crate) mod fault;
pub mod handle;
pub mod host;
pub mod init_lua;
pub mod map_api;
pub mod objects;
pub mod plugin_stats;
pub mod registrar;
pub mod runtimepath;
pub mod tick;
pub mod vm;

#[cfg(test)]
mod pack_tests;

pub use bridge::palette_provider::LuaPaletteProvider;
pub use handle::LuaHandle;
pub use host::{LuaHostShared, ViewMirror};
pub use init_lua::read_init_lua_config_only;
pub use map_api::MapApi;
pub use registrar::{
    HeldKeys, LuaActivationIndex, LuaRegistry, LuaRegistryHandle, new_lua_registry,
};
pub use runtimepath::{resolve_runtime_path, runtime_path, set_runtime_path};
pub use vm::new_lua;

use std::sync::Arc;

use ttymap_config::{Config, KeybindingOverrides};
use ttymap_shared::UserCommand;
use ttymap_shared::event::{Event, Level};
use ttymap_tui::compositor::op;
use ttymap_tui::input::KeyMap;

/// Result of [`build_subsystem`].
///
/// The runtime-held [`LuaHandle`] is **already constructed** by
/// `build_subsystem` itself — the App just stores it. The
/// `registry` handle is shared with `BaseLayer` and the palette
/// installer so plugin `:remove()` can mutate it at runtime.
pub struct LuaSubsystem {
    /// Runtime handle to the Lua subsystem — semantic surface
    /// App uses to observe state changes and tick plugins.
    pub handle: LuaHandle,
    /// Lua-agnostic pub/sub primitive. Shared with the `on_event`
    /// install site (which subscribes Rust closures wrapping Lua
    /// callbacks) and with [`crate::app::App`], which drains its
    /// accumulated event buffer once per loop iteration onto this
    /// bus (#334, #336).
    pub bus: std::rc::Rc<ttymap_shared::event::EventBus>,
    /// Per-frame `tick` subscriber registry. Distinct from `bus`
    /// because the tick payload is a borrowed `MapApi` (live
    /// ratatui buffer + cursor + frame) that can't fit `&Event`;
    /// see [`crate::tick`]. Shared with `on_tick` / `on_event
    /// "tick"` install sites for [`Self::handle`]'s
    /// [`crate::LuaHandle::tick`] to walk per draw.
    pub ticks: std::rc::Rc<crate::tick::TickRegistry>,
    /// Live registry of Lua-registered activations + palette
    /// entries. Cloned into `BaseLayer` (for keypress dispatch) and
    /// the palette installer (for the `:` activation's per-open
    /// `CommandSeed` snapshot). Lua-side `RegistryRemoveHandle:remove()`
    /// mutably borrow it to drop entries.
    pub registry: LuaRegistryHandle,
}

/// Degraded-mode result for the two early returns in
/// [`build_subsystem`] where Lua bootstrap fails before init.lua runs
/// (`install_ttymap_global` / `api::install`): a live subsystem with
/// no plugins and an empty keymap (default bindings come from
/// init.lua, which never ran). Consumes the pieces built so far.
fn degraded_subsystem(
    ticks: std::rc::Rc<crate::tick::TickRegistry>,
    ops: op::OpsBuffer,
    shared: Arc<LuaHostShared>,
    bus: std::rc::Rc<ttymap_shared::event::EventBus>,
    registry: LuaRegistryHandle,
    defaults: Config,
) -> (LuaSubsystem, Config, KeyMap) {
    let keymap = KeyMap::with_overrides(&KeybindingOverrides::new());
    (
        LuaSubsystem {
            handle: LuaHandle::new(ticks.clone(), None, ops, shared),
            bus,
            ticks,
            registry,
        },
        defaults,
        keymap,
    )
}

/// Build the Lua plugin subsystem: create the shared VM, install
/// the API surface, run the init.lua chain (which loads every
/// bundled plugin as `plugin.<name>` via standard `package.path`,
/// and lets the user's `~/.config/ttymap/init.lua` add or override),
/// then return the populated subsystem alongside the parsed
/// [`Config`] and the live [`KeyMap`].
///
/// nvim-style: a single Lua state hosts init.lua, every bundled
/// plugin, and every user plugin. The whole bootstrap is one
/// function — there is no separate plugin-discovery walker.
///
/// Bootstrap order:
///
/// 1. Build registry / shared / ops / bus.
/// 2. `vm::new_lua()` — fresh VM with the lib searcher + extended
///    `package.path` for runtime layers (covers both libs and
///    `plugin.<name>` modules under `<layer>/lua/`).
/// 3. Install the `ttymap` global's pre-pass surface (`opt`,
///    `keymap`) so init.lua can mutate config defaults.
/// 4. `api::install` — extends `ttymap` with the runtime API
///    (`register_*`, `on_event`, `http`, `map`, …). Plugins need
///    these *during* their require, so this MUST run before init.lua.
/// 5. Run the init.lua chain (system → user). All `require
///    "plugin.<name>"` calls fire here; each `register_*` call
///    inside a plugin chunk pushes directly into the live registry
///    / bus.
///    Then the `startup` chunk, if any.
/// 6. `read_back` parses `ttymap.opt.*` into `Config`; clone
///    `KeybindingOverrides` from the keymap-state cell.
/// 7. Build the live `KeyMap` from overrides, fold its rows into
///    `shared.builtin_keys` so `ttymap.keymap.list()` sees them.
///    The brief register-time emptiness is invisible — help.lua
///    queries lazily. Warn about `keymap.set` names that bind nothing.
/// 8. Assemble [`LuaHandle`].
///
/// Fails only when a `startup` chunk could not run; without one, a
/// broken Lua leaves a ttymap without plugins.
///
/// **Does not install the palette** — that step runs from the
/// composition root after this returns, draining `palette_entries`
/// into a default `:`-palette provider.
pub fn build_subsystem(
    defaults: Config,
    startup: Option<&str>,
) -> mlua::Result<(LuaSubsystem, Config, KeyMap)> {
    let registry = new_lua_registry();
    let shared = Arc::new(LuaHostShared::new());
    let bus = std::rc::Rc::new(ttymap_shared::event::EventBus::default());
    let ticks = std::rc::Rc::new(crate::tick::TickRegistry::default());
    let ops = op::new_ops_buffer();

    let lua = vm::new_lua();

    // init.lua's `ttymap` pre-pass (`opt` + `keymap`) — must run
    // before `api::install` so `api::install` extends the existing
    // table rather than clobbering it.
    let keymap_state = match init_lua::install_ttymap_global(&lua, &defaults) {
        Ok(state) => {
            registry.borrow_mut().set_overrides(state.clone());
            state
        }
        Err(e) => {
            if startup.is_some() {
                return Err(e);
            }
            log::warn!("lua: install_ttymap_global failed: {} — using defaults", e);
            return Ok(degraded_subsystem(
                ticks, ops, shared, bus, registry, defaults,
            ));
        }
    };

    // API surface. Every plugin sees `ttymap.register_*` /
    // `ttymap.on_event` / `ttymap.http` / `ttymap.map` / … the
    // moment its require fires.
    let host_handles = match api::install(
        &lua,
        shared.clone(),
        ops.clone(),
        bus.clone(),
        ticks.clone(),
        registry.clone(),
        defaults.dirs.as_ref(),
    ) {
        Ok(h) => h,
        Err(e) => {
            if startup.is_some() {
                return Err(e);
            }
            log::warn!("lua: api::install failed: {} — plugins disabled", e);
            return Ok(degraded_subsystem(
                ticks, ops, shared, bus, registry, defaults,
            ));
        }
    };

    // Run the bundled init.lua. It `require`s every bundled
    // plugin as `plugin.<name>` (resolves via the prepended
    // `package.path`), then pulls in user config via
    // `require("ttymap.user_config").load()`. The user-config
    // path lives entirely on the Lua side — Rust never names it.
    // Errors are logged + recovered. `defaults.dirs.config` is
    // skipped when walking the runtime path (#362).
    init_lua::run_system_init_lua(&lua, defaults.dirs.as_ref());

    if let Some(chunk) = startup {
        lua.load(chunk).set_name("=-c").exec()?;
    }

    // Read `ttymap.opt.*` mutations back into `Config`. Type errors
    // silently fall back to the seeded value — a typo doesn't crash
    // the host.
    let mut config = init_lua::read_back(&lua, &defaults).unwrap_or_else(|e| {
        log::warn!("lua: read_back failed: {} — falling back to defaults", e);
        defaults
    });
    let problems = init_lua::read_problems(&lua, &mut config.engine.render);
    for message in problems {
        log::warn!("init.lua: {message}");
        ops.borrow_mut().push(op::Op::Publish(Event::Notify {
            message,
            level: Level::Warn,
        }));
    }

    let keymap_overrides = keymap_state.borrow().clone();
    let keymap = KeyMap::with_overrides(&keymap_overrides);

    shared.set_builtin_keys(
        keymap
            .rows()
            .into_iter()
            .map(|(id, keys, label)| (id.to_string(), keys, label.to_string()))
            .collect(),
    );
    let mut unknown: Vec<&String> = keymap_overrides
        .keys()
        .filter(|name| {
            UserCommand::from_config_name(name).is_none() && !registry.borrow().has_key_id(name)
        })
        .collect();
    unknown.sort();
    // Log only: a pack plugin installed on first run registers its
    // keys after this point.
    for name in unknown {
        log::warn!("ttymap.keymap.set: no action or plugin key is named {name:?} yet");
    }

    let handle = LuaHandle::new(ticks.clone(), Some(host_handles), ops, shared);

    Ok((
        LuaSubsystem {
            handle,
            bus,
            ticks,
            registry,
        },
        config,
        keymap,
    ))
}

#[cfg(test)]
mod aircraft_tests;

#[cfg(test)]
mod bookmark_tests;

#[cfg(test)]
mod caption_tests;

#[cfg(test)]
mod chrome_tests;

#[cfg(test)]
mod ctl_tests;

#[cfg(test)]
mod docs_tests;

#[cfg(test)]
mod find_tests;

#[cfg(test)]
mod geohash_tests;

#[cfg(test)]
mod help_tests;

#[cfg(test)]
mod hidden_window_tests;

#[cfg(test)]
mod info_tests;

#[cfg(test)]
mod meta_tests;

#[cfg(test)]
mod quake_tests;

#[cfg(test)]
mod require_tests;

#[cfg(test)]
mod retry_tests;

#[cfg(test)]
mod satellite_tests;

#[cfg(test)]
mod search_tests;

#[cfg(test)]
mod shipped_tests;

#[cfg(test)]
mod sky_tests;

#[cfg(test)]
mod test_support;

#[cfg(test)]
mod toast_tests;

#[cfg(test)]
mod tps_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use mlua::Result;

    /// The default keybindings live in the bundled `runtime/init.lua`
    /// (`ttymap.keymap.set`), not in Rust. Boot the real subsystem and
    /// confirm a representative map binding (`h` → pan_left) and the
    /// non-map `quit` (`q`) land in the harvested `KeyMap`.
    #[test]
    fn bundled_init_lua_seeds_default_keymap() {
        use ttymap_engine::map::MapAction;
        use ttymap_shared::UserCommand;
        runtimepath::ensure_runtime_path_for_tests();
        let (_sub, _cfg, keymap) = build_subsystem(Config::default(), None).expect("build");
        assert!(
            keymap
                .keys_for(&UserCommand::Map(MapAction::PanLeft))
                .contains(&"h".to_string()),
            "bundled init.lua should bind h → pan_left"
        );
        assert!(
            keymap
                .keys_for(&UserCommand::Quit)
                .contains(&"q".to_string()),
            "bundled init.lua should bind q → quit"
        );
    }

    fn build_with(chunk: &str) -> Result<(LuaSubsystem, Config, KeyMap)> {
        runtimepath::ensure_runtime_path_for_tests();
        build_subsystem(Config::default(), Some(chunk))
    }

    #[test]
    fn startup_chunk_runs_after_the_plugins_and_before_options_are_read() {
        use ttymap_shared::UserCommand;
        let (_, config, keymap) = build_with(
            r#"
            assert(package.loaded["plugin.bookmark"], "shipped plugins come first")
            assert(package.loaded["plugin.wiki"], "packages come first")
            ttymap.opt.map.zoom = 7
            ttymap.keymap.set("quit", { "Q" })
            "#,
        )
        .expect("build");
        assert_eq!(config.map.zoom, Some(7.0));
        assert_eq!(keymap.keys_for(&UserCommand::Quit), ["Q"]);
    }

    #[test]
    fn startup_chunk_moves_are_queued() {
        use ttymap_engine::map::MapAction;
        use ttymap_shared::UserCommand;
        use ttymap_tui::compositor::op::Op;
        let (subsystem, ..) =
            build_with("ttymap.map.set_camera{ lon = 134.5, lat = 34.75 }").expect("build");
        let ops = subsystem.handle.drain_ops();
        assert!(
            matches!(
                &ops[..],
                [Op::Command(UserCommand::Map(MapAction::SetCamera(c)))]
                    if c.lon == Some(134.5) && c.lat == Some(34.75)
            ),
            "{ops:?}"
        );
    }

    #[test]
    fn startup_chunk_errors_are_returned() {
        for (chunk, message) in [("x =", "-c:1: "), ("\nerror('no')", "-c:2: no")] {
            let Err(e) = build_with(chunk) else {
                panic!("{chunk:?} did not fail");
            };
            assert!(e.to_string().contains(message), "{e}");
        }
    }

    #[test]
    fn keymap_set_and_del_rebind_plugin_keys() {
        use ttymap_shared::key::{KeyCode, KeyModifiers};
        runtimepath::ensure_runtime_path_for_tests();
        // `-c` runs after the bundled init.lua and its plugins, like a
        // user's init.lua before pack plugins register.
        let (sub, ..) = build_subsystem(
            Config::default(),
            Some(
                r#"
                ttymap.keymap.set("help", { "H", "C-h" })
                ttymap.keymap.del("search")
                ttymap.keymap.set("later", "L")
                ttymap.register_keybind({ id = "later", key = "l", label = "Later", invoke = function() end })
                "#,
            ),
        )
        .expect("build");
        let r = sub.registry.borrow();
        let none = KeyModifiers::NONE;
        assert!(r.find_key(KeyCode::Char('?'), none).is_none());
        assert!(r.find_key(KeyCode::Char('H'), none).is_some());
        assert!(
            r.find_key(KeyCode::Char('h'), KeyModifiers::CONTROL)
                .is_some()
        );
        assert!(r.find_key(KeyCode::Char('s'), none).is_none());
        assert!(r.find_key(KeyCode::Char('/'), none).is_some());
        assert!(r.find_key(KeyCode::Char('L'), none).is_some());
        assert!(r.find_key(KeyCode::Char('l'), none).is_none());
        let palette: Vec<String> = r
            .palette_entries()
            .into_iter()
            .map(|(_, e)| format!("{}|{}", e.label, e.hint))
            .collect();
        assert!(
            palette.contains(&"Toggle help|H, C-h".to_string()),
            "{palette:?}"
        );
        assert!(
            palette.contains(&"Search the world|".to_string()),
            "{palette:?}"
        );
    }

    /// Run every `on_tick` subscriber once over a blank 120x80 map and
    /// return its rows, trimmed.
    fn tick_once(handle: &LuaHandle) -> Vec<String> {
        let (mut buf, area, frame, theme) = test_support::fixture(120, 80);
        let mut sink = ttymap_engine::map::render::overlay::Overlays::default();
        handle.tick(&mut MapApi::new(
            &mut buf.grid,
            area,
            &frame,
            &theme,
            None,
            &mut sink,
        ));
        (0..area.height)
            .map(|y| {
                buf.show();
                let row: String = (0..area.width).map(|x| buf[(x, y)].symbol()).collect();
                row.trim().to_string()
            })
            .collect()
    }

    #[test]
    fn keymap_list_reports_builtin_and_plugin_keys() {
        runtimepath::ensure_runtime_path_for_tests();
        // The built-in rows fill in once the live keymap is built, so
        // read the list from a tick and draw it on the map.
        let (sub, ..) = build_subsystem(
            Config::default(),
            Some(
                r#"
                ttymap.on_tick(function(map)
                    -- Below the bundled chrome's top-right rows.
                    for i, row in ipairs(ttymap.keymap.list()) do
                        map:text_anchored("top-left", 12 + i, row.id .. "=" .. table.concat(row.keys, ",")
                            .. "|" .. row.label .. (row.builtin and " builtin" or ""))
                    end
                end)
                "#,
            ),
        )
        .expect("build");
        let rows = tick_once(&sub.handle);
        let rows: Vec<&str> = rows[13..60]
            .iter()
            .map(String::as_str)
            .filter(|r| !r.is_empty())
            .collect();
        assert!(
            rows.contains(&"pan_left=h,Left|Pan left builtin"),
            "{rows:?}"
        );
        assert!(rows.contains(&"quit=q|Quit builtin"), "{rows:?}");
        assert!(rows.contains(&"help=?|Toggle help"), "{rows:?}");
        let first_plugin = rows.iter().position(|r| !r.ends_with(" builtin")).unwrap();
        assert!(first_plugin > 0);
        assert!(
            rows[first_plugin..]
                .iter()
                .all(|r| !r.ends_with(" builtin"))
        );
    }

    /// End-to-end: run the merged bootstrap against the in-repo
    /// `runtime/init.lua` (which `require`s every bundled plugin)
    /// and assert each plugin lands in the registry. Set-membership
    /// rather than counts so adding a builtin doesn't require
    /// updating magic numbers.
    #[test]
    fn every_bundled_script_registers_via_init_lua_chain() {
        runtimepath::ensure_runtime_path_for_tests();
        let (subsystem, _config, _keymap) =
            build_subsystem(Config::default(), None).expect("build");

        let palette: std::collections::HashSet<String> = subsystem
            .registry
            .borrow()
            .palette_entries()
            .iter()
            .map(|(_, e)| e.label.to_lowercase())
            .collect();

        // Toggles + spawns: each leaves a palette entry whose label
        // contains the plugin's stem (lowercased). `satellite` is the
        // single multi-sat tracker — ISS / Hubble live as in-panel
        // entries inside it, not as separate palette toggles.
        for stem in [
            "aircraft",
            "satellite",
            "quake",
            "wiki",
            "here",
            "export",
            "help",
            "search",
            "find",
            "terminator",
            "geo quiz",
            "geohash",
        ] {
            assert!(
                palette.iter().any(|l| l.contains(stem)),
                "expected `{stem}` palette entry, got {palette:?}",
            );
        }
    }
}
