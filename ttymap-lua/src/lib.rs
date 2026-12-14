//! Lua runtime scaffold for scripted plugins.
//!
//! Owns the shared [`mlua::Lua`] state. The bridge surface (Component
//! adapter, MapApi, widget descriptors, etc.) lives in the submodules
//! below — see `docs/lua-architecture.md` for the full per-namespace
//! tour.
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
pub use registrar::{LuaActivationIndex, LuaRegistry, LuaRegistryHandle, new_lua_registry};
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
) -> (LuaSubsystem, Config, KeybindingOverrides, KeyMap) {
    let keymap = KeyMap::with_overrides(&KeybindingOverrides::new());
    (
        LuaSubsystem {
            handle: LuaHandle::new(ticks.clone(), Vec::new(), ops, shared),
            bus,
            ticks,
            registry,
        },
        defaults,
        KeybindingOverrides::new(),
        keymap,
    )
}

/// Build the Lua plugin subsystem: create the shared VM, install
/// the API surface, run the init.lua chain (which loads every
/// bundled plugin as `plugin.<name>` via standard `package.path`,
/// and lets the user's `~/.config/ttymap/init.lua` add or override),
/// then return the populated subsystem alongside the parsed
/// [`Config`] and [`KeybindingOverrides`].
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
) -> mlua::Result<(LuaSubsystem, Config, KeybindingOverrides, KeyMap)> {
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
    let (colors, problems) = init_lua::read_problems(&lua);
    config.engine.render.colors = colors;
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

    let handle = LuaHandle::new(ticks.clone(), vec![host_handles], ops, shared);

    Ok((
        LuaSubsystem {
            handle,
            bus,
            ticks,
            registry,
        },
        config,
        keymap_overrides,
        keymap,
    ))
}

#[cfg(test)]
mod autospin_tests;
#[cfg(test)]
mod tps_tests;

#[cfg(test)]
mod bookmark_tests;

#[cfg(test)]
mod caption_tests;

#[cfg(test)]
mod chrome_tests;

#[cfg(test)]
mod ctl_tests;

#[cfg(test)]
mod hidden_window_tests;

#[cfg(test)]
mod info_tests;

#[cfg(test)]
mod tests {
    use super::vm::{extend_package_path, install_builtin_searcher, prepend_package_path};
    use super::*;
    use mlua::{Lua, Result};
    use std::path::PathBuf;

    #[test]
    fn lua_evaluates_a_basic_expression() {
        let lua = new_lua();
        let n: i64 = lua.load("return 2 + 2").eval().expect("eval 2+2");
        assert_eq!(n, 4);
    }

    /// The default keybindings live in the bundled `runtime/init.lua`
    /// (`ttymap.keymap.set`), not in Rust. Boot the real subsystem and
    /// confirm a representative map binding (`h` → pan_left) and the
    /// non-map `quit` (`q`) land in the harvested `KeyMap`.
    #[test]
    fn bundled_init_lua_seeds_default_keymap() {
        use ttymap_engine::map::MapAction;
        use ttymap_shared::UserCommand;
        runtimepath::ensure_runtime_path_for_tests();
        let (_sub, _cfg, _ov, keymap) = build_subsystem(Config::default(), None).expect("build");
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
        build_subsystem(Config::default(), Some(chunk)).map(|(sub, cfg, _, km)| (sub, cfg, km))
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
        assert_eq!(config.engine.map.zoom, Some(7.0));
        assert_eq!(keymap.keys_for(&UserCommand::Quit), ["Q"]);
    }

    #[test]
    fn startup_chunk_moves_are_queued() {
        use ttymap_engine::map::MapAction;
        use ttymap_shared::UserCommand;
        use ttymap_tui::compositor::op::Op;
        let (subsystem, ..) = build_with("ttymap.map:jump(134.5, 34.75)").expect("build");
        let ops = subsystem.handle.drain_ops();
        assert!(
            matches!(
                ops[..],
                [Op::Command(UserCommand::Map(MapAction::Jump(to)))]
                    if to.lon == 134.5 && to.lat == 34.75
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
    fn lua_can_call_a_rust_closure() {
        let lua = new_lua();
        let double = lua
            .create_function(|_, n: i64| Ok(n * 2))
            .expect("create_function");
        lua.globals().set("double", double).expect("set global");
        let n: i64 = lua.load("return double(7)").eval().expect("call");
        assert_eq!(n, 14);
    }

    #[test]
    fn lua_can_return_a_table_to_rust() -> Result<()> {
        let lua = new_lua();
        let table: mlua::Table = lua.load("return { name = 'hi', n = 3 }").eval()?;
        let name: String = table.get("name")?;
        let n: i64 = table.get("n")?;
        assert_eq!(name, "hi");
        assert_eq!(n, 3);
        Ok(())
    }

    /// Helper for inspection tests. Drives the host API install (so
    /// `ttymap.register_*` etc. exist), runs the source as a plain
    /// Lua chunk, and returns the live `(lua, registry, bus, ticks)`
    /// tuple so callers can read what landed in the registries
    /// directly. No deferred capture — registrations apply
    /// immediately as the chunk runs.
    fn run_in_fresh_vm(
        source: &'static str,
    ) -> (
        mlua::Lua,
        LuaRegistryHandle,
        std::rc::Rc<ttymap_shared::event::EventBus>,
        std::rc::Rc<crate::tick::TickRegistry>,
    ) {
        let lua = new_lua();
        let bus = std::rc::Rc::new(ttymap_shared::event::EventBus::default());
        let ticks = std::rc::Rc::new(crate::tick::TickRegistry::default());
        let registry = new_lua_registry();
        api::install(
            &lua,
            host::LuaHostShared::empty(),
            op::new_ops_buffer(),
            bus.clone(),
            ticks.clone(),
            registry.clone(),
            None,
        )
        .expect("install ttymap");
        lua.load(source).exec().expect("exec source");
        (lua, registry, bus, ticks)
    }

    /// Build a Lua VM with `package.path` extended for a custom
    /// runtime layer. Returns `(lua, registry, shared, bus, ticks)`
    /// so tests can drive `lua.load(r#"require 'plugin.<name>'"#).exec()`
    /// and assert what landed in the registry / shared snapshot.
    ///
    /// Plugins resolve as standard Lua modules under
    /// `<layer>/lua/plugin/<name>.lua` via the prepended
    /// `package.path` — there is no custom searcher, no host-side
    /// plugin attribution.
    fn fresh_lua_layer_state(
        layer: &Path,
    ) -> (
        mlua::Lua,
        LuaRegistryHandle,
        Arc<host::LuaHostShared>,
        std::rc::Rc<ttymap_shared::event::EventBus>,
        std::rc::Rc<crate::tick::TickRegistry>,
    ) {
        runtimepath::ensure_runtime_path_for_tests();
        let lua = new_lua();
        // Prepend the test layer's `lua/` to package.path so
        // `require "plugin.<name>"` (and lib requires) resolve from
        // the temp dir before the global runtime layers.
        vm::prepend_package_path(&lua, &layer.join("lua"));
        let shared = host::LuaHostShared::empty();
        let bus = std::rc::Rc::new(ttymap_shared::event::EventBus::default());
        let ticks = std::rc::Rc::new(crate::tick::TickRegistry::default());
        let registry = new_lua_registry();
        api::install(
            &lua,
            shared.clone(),
            op::new_ops_buffer(),
            bus.clone(),
            ticks.clone(),
            registry.clone(),
            None,
        )
        .expect("install ttymap");

        (lua, registry, shared, bus, ticks)
    }

    /// Build a private temp directory rooted at the OS's temp dir.
    /// `unique` should differ per test so parallel runs don't
    /// stomp on each other.
    fn temp_layer(unique: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("ttymap-lua-test-{}", unique));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("lua").join("plugin")).expect("mkdir lua/plugin");
        dir
    }

    fn write_plugin(layer: &Path, file_name: &str, lua: &str) {
        std::fs::write(layer.join("lua").join("plugin").join(file_name), lua)
            .expect("write plugin");
    }

    fn write_plugin_dir(layer: &Path, name: &str, lua: &str) {
        let dir = layer.join("lua").join("plugin").join(name);
        std::fs::create_dir_all(&dir).expect("mkdir plugin dir");
        std::fs::write(dir.join("init.lua"), lua).expect("write plugin init.lua");
    }

    fn labels(r: &LuaRegistryHandle) -> Vec<String> {
        r.borrow()
            .palette_entries()
            .iter()
            .map(|(_, e)| e.label.clone())
            .collect()
    }

    #[test]
    fn register_palette_command_and_keybind_land_in_registry() {
        use crossterm::event::{KeyCode, KeyModifiers};
        // `register_palette_command` / `register_keybind` push directly
        // into the live `LuaRegistry`: visible the moment the chunk
        // returns.
        let (_lua, registry, _bus, _ticks) = run_in_fresh_vm(
            r#"
            ttymap.register_palette_command({ label = "Toggle x", invoke = function() end })
            ttymap.register_palette_command({ id = "y", label = "Toggle y", key = "y", invoke = function() end })
            ttymap.register_keybind({ id = "x", key = { "C-x", "Left" }, invoke = function() end })
            "#,
        );
        let r = registry.borrow();
        let palette: Vec<String> = r
            .palette_entries()
            .into_iter()
            .map(|(_, e)| format!("{}|{}", e.label, e.hint))
            .collect();
        assert_eq!(palette, ["Toggle x|", "Toggle y|y"]);
        assert_eq!(r.key_count(), 2);
        assert!(
            r.find_key(KeyCode::Char('x'), KeyModifiers::CONTROL)
                .is_some()
        );
        assert!(r.find_key(KeyCode::Left, KeyModifiers::NONE).is_some());
        assert!(r.find_key(KeyCode::Char('C'), KeyModifiers::NONE).is_none());
        assert!(r.find_key(KeyCode::Char('y'), KeyModifiers::NONE).is_some());
    }

    #[test]
    fn bad_key_registrations_are_errors() {
        let (lua, registry, _bus, _ticks) = run_in_fresh_vm(
            r#"ttymap.register_keybind({ id = "taken", key = "t", invoke = function() end })"#,
        );
        let cases = [
            (
                r#"{ id = "a", key = "Ctrl-x" }"#,
                "can't parse key \"Ctrl-x\"",
            ),
            (r#"{ id = "a", key = "xy" }"#, "can't parse key \"xy\""),
            (r#"{ id = "a", key = {} }"#, "spec.key is empty"),
            (r#"{ id = "a" }"#, "spec.key is required"),
            (r#"{ key = "a" }"#, "spec.id is required"),
            (r#"{ id = "zoom_in", key = "a" }"#, "is a built-in action"),
            (r#"{ id = "taken", key = "a" }"#, "is already registered"),
        ];
        for (spec, want) in cases {
            let err = lua
                .load(format!(
                    "local s = {spec}; s.invoke = function() end; ttymap.register_keybind(s)"
                ))
                .exec()
                .expect_err(spec)
                .to_string();
            assert!(err.contains(want), "{spec}: {err}");
        }
        let err = lua
            .load(r#"ttymap.register_palette_command({ label = "p", key = "p", invoke = function() end })"#)
            .exec()
            .expect_err("key without id")
            .to_string();
        assert!(err.contains("spec.key needs spec.id"), "{err}");
        assert_eq!(registry.borrow().key_count(), 1);
    }

    #[test]
    fn keys_live_and_die_with_their_registration() {
        use crossterm::event::{KeyCode, KeyModifiers};
        let none = KeyModifiers::NONE;
        let lua = new_lua();
        let overrides = init_lua::install_ttymap_global(&lua, &Config::default()).expect("opt");
        let registry = new_lua_registry();
        registry.borrow_mut().set_overrides(overrides);
        api::install(
            &lua,
            host::LuaHostShared::empty(),
            op::new_ops_buffer(),
            std::rc::Rc::new(ttymap_shared::event::EventBus::default()),
            std::rc::Rc::new(crate::tick::TickRegistry::default()),
            registry.clone(),
            None,
        )
        .expect("install ttymap");
        lua.load(
            r#"
            local h = ttymap.register_keybind({ id = "k", key = "k", invoke = function() end })
            h:remove()
            ttymap.register_keybind({ id = "k", key = "K", invoke = function() end })
            ttymap.register_palette_command({ id = "unbound", label = "Unbound", invoke = function() end })
            "#,
        )
        .exec()
        .expect("register");
        assert!(
            registry
                .borrow()
                .find_key(KeyCode::Char('k'), none)
                .is_none()
        );
        assert!(
            registry
                .borrow()
                .find_key(KeyCode::Char('K'), none)
                .is_some()
        );
        assert_eq!(registry.borrow().palette_entries()[0].1.hint, "");

        // Later, e.g. from a callback: takes effect on the next press.
        lua.load(r#"ttymap.keymap.set("unbound", "u")"#)
            .exec()
            .expect("set");
        assert!(
            registry
                .borrow()
                .find_key(KeyCode::Char('u'), none)
                .is_some()
        );
        assert_eq!(registry.borrow().palette_entries()[0].1.hint, "u");

        let err = lua
            .load(r#"ttymap.register_keybind("x", function() end)"#)
            .exec()
            .expect_err("old form")
            .to_string();
        assert!(
            err.contains("takes a spec { id, key, invoke }, not (key, fn)"),
            "{err}"
        );
    }

    #[test]
    fn keymap_set_and_del_rebind_plugin_keys() {
        use crossterm::event::{KeyCode, KeyModifiers};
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
        assert!(r.find_key(KeyCode::Char('/'), none).is_none());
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
            palette.contains(&"Search location|".to_string()),
            "{palette:?}"
        );
    }

    /// Run every `on_tick` subscriber once over a blank 120x80 map and
    /// return its rows, trimmed.
    fn tick_once(handle: &LuaHandle) -> Vec<String> {
        use ratatui::{buffer::Buffer, layout::Rect};
        let area = Rect::new(0, 0, 120, 80);
        let mut buf = Buffer::empty(area);
        let frame = ttymap_engine::map::render::frame::MapFrame {
            zoom: 1.0,
            ..ttymap_engine::map::render::frame::MapFrame::new(Vec::new(), area.width, area.height)
        };
        let theme = ttymap_tui::theme::UiTheme::from_palette(&ttymap_tui::theme::DARK);
        let mut sink = ttymap_engine::map::render::overlay::Overlays::default();
        handle.tick(&mut MapApi::new(
            &mut buf, area, &frame, &theme, None, &mut sink,
        ));
        (0..area.height)
            .map(|y| {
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
                ttymap.api.frame.on_tick(function(map)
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

    #[test]
    fn on_tick_subscriptions_land_in_the_tick_registry() {
        // Each `ttymap.api.frame.on_tick(fn)` call subscribes
        // directly against the per-frame `TickRegistry` (not the
        // typed-event bus — the tick payload is a borrowed
        // `MapApi`, see `lua/tick.rs`).
        let (_lua, _registry, _bus, ticks) = run_in_fresh_vm(
            r#"
            ttymap.api.frame.on_tick(function(_map) end)
            ttymap.api.frame.on_tick(function(_map) end)
            "#,
        );
        assert_eq!(ticks.len(), 2);
    }

    #[test]
    fn require_pushes_palette_entry_into_registry() {
        // `require "plugin.demo"` from init.lua-equivalent driver
        // executes the chunk via standard `package.path`; the
        // chunk's `register_*` calls push directly into the live
        // registry.
        let layer = temp_layer("require-pushes-entry");
        write_plugin(
            &layer,
            "demo.lua",
            r#"
            ttymap.api.frame.on_tick(function(_map) end)
            ttymap.register_palette_command({ id = "demo", label = "Toggle demo", key = "d", invoke = function() return true end })
            "#,
        );

        let (lua, registry, _shared, _bus, _ticks) = fresh_lua_layer_state(&layer);
        lua.load(r#"require "plugin.demo""#)
            .exec()
            .expect("require plugin.demo");

        let labels: Vec<String> = registry
            .borrow()
            .palette_entries()
            .iter()
            .map(|(_, e)| e.label.clone())
            .collect();
        assert!(
            labels.iter().any(|l| l == "Toggle demo"),
            "plugin's palette entry should be pushed into the registry, got {:?}",
            labels
        );

        let rows = registry.borrow().key_rows();
        assert_eq!(
            rows,
            [("demo".into(), vec!["d".into()], "Toggle demo".into())]
        );
    }

    #[test]
    fn directory_plugin_is_required_via_init_lua() {
        // `<layer>/lua/plugin/wiki/init.lua` is the plugin entry;
        // user does `require "plugin.wiki"`. Mirrors a directory-
        // shaped bundled plugin (e.g. satellite/).
        let layer = temp_layer("require-dir-plugin");
        write_plugin_dir(
            &layer,
            "biggie",
            r#"ttymap.register_palette_command({ label = "biggie", invoke = function() return true end })"#,
        );

        let (lua, registry, _shared, _bus, _ticks) = fresh_lua_layer_state(&layer);
        lua.load(r#"require "plugin.biggie""#)
            .exec()
            .expect("require plugin.biggie");
        let ls = labels(&registry);
        assert!(
            ls.iter().any(|l| l.contains("biggie")),
            "expected biggie/init.lua to register, got {:?}",
            ls
        );
    }

    #[test]
    fn lib_require_does_not_register_anything() {
        // A lib at `lua/ttymap/foo.lua` is required via
        // `require "ttymap.foo"`. Resolves through package.path the
        // same way a plugin require does — there is no special
        // attribution path. The lib just returns a value; no
        // `register_*` calls fire, so the registry stays empty.
        let layer = temp_layer("lib-require");
        std::fs::create_dir_all(layer.join("lua").join("ttymap")).expect("mkdir lua/ttymap");
        std::fs::write(
            layer.join("lua").join("ttymap").join("foo.lua"),
            r#"return { value = 42 }"#,
        )
        .expect("write lib");

        let (lua, registry, _shared, _bus, _ticks) = fresh_lua_layer_state(&layer);
        let v: i64 = lua
            .load(r#"return require("ttymap.foo").value"#)
            .eval()
            .expect("require ttymap.foo");
        assert_eq!(v, 42);
        assert_eq!(registry.borrow().palette_entry_count(), 0);
    }

    #[test]
    fn requiring_same_plugin_twice_only_fires_once() {
        // Lua's `package.loaded` cache: after the first require runs
        // the chunk, subsequent `require "plugin.demo"` calls return
        // the cached value without re-executing. So system + user
        // init.lua both doing the same require register exactly
        // one entry.
        let layer = temp_layer("dedup");
        write_plugin(
            &layer,
            "demo.lua",
            r#"ttymap.register_palette_command({ label = "demo", invoke = function() return true end })"#,
        );

        let (lua, registry, _shared, _bus, _ticks) = fresh_lua_layer_state(&layer);
        lua.load(r#"require "plugin.demo"; require "plugin.demo""#)
            .exec()
            .expect("double require");

        assert_eq!(
            registry.borrow().palette_entry_count(),
            1,
            "duplicate require must not double-register"
        );
    }

    #[test]
    fn submodule_require_resolves_as_plain_module() {
        // `require "plugin.tour.routes.italy"` from inside the
        // tour plugin's init.lua resolves through package.path
        // the same way the top-level `require "plugin.tour"`
        // does — both are just Lua module requires now. The
        // submodule returns a value used by the parent plugin's
        // `register_palette_command` call.
        let layer = temp_layer("submodule");
        let tour_dir = layer.join("lua").join("plugin").join("tour");
        std::fs::create_dir_all(tour_dir.join("routes")).expect("mkdir routes");
        std::fs::write(
            tour_dir.join("routes").join("italy.lua"),
            r#"return { city = "Rome" }"#,
        )
        .expect("write submodule");
        std::fs::write(
            tour_dir.join("init.lua"),
            r#"
            local italy = require "plugin.tour.routes.italy"
            ttymap.register_palette_command({
                label = italy.city,
                invoke = function() return true end,
            })
            "#,
        )
        .expect("write tour/init.lua");

        let (lua, registry, _shared, _bus, _ticks) = fresh_lua_layer_state(&layer);
        lua.load(r#"require "plugin.tour""#)
            .exec()
            .expect("require plugin.tour");
        let labels: Vec<String> = registry
            .borrow()
            .palette_entries()
            .iter()
            .map(|(_, e)| e.label.clone())
            .collect();
        // Exactly one palette entry — the submodule returned a
        // value, parent registered with that value as label.
        assert_eq!(labels, vec!["Rome"]);
    }

    #[test]
    fn package_path_extension_lets_require_find_siblings() {
        // Drop a `helper.lua` into a tempdir, point Lua's
        // `package.path` at it, then `require "helper"` from a
        // plain Lua chunk. The require must resolve to the file
        // we wrote — proves the extension is wired.
        let dir = std::env::temp_dir().join("ttymap-lua-test-pkgpath-helper");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("mkdir");
        std::fs::write(
            dir.join("helper.lua"),
            "return { greet = function(name) return 'hi ' .. name end }",
        )
        .unwrap();

        let lua = Lua::new();
        prepend_package_path(&lua, &dir);
        let greeting: String = lua
            .load(r#"return require("helper").greet("world")"#)
            .eval()
            .expect("require should find helper.lua via prepended package.path");
        assert_eq!(greeting, "hi world");
    }

    #[test]
    fn higher_priority_layer_shadows_lower_through_package_path() {
        // Mirrors new_lua: builtin searcher appended, then package.path
        // extended. The stdlib package.path searcher runs first, so it
        // decides which layer wins.
        let high = temp_layer("pkgpath-order-high");
        let low = temp_layer("pkgpath-order-low");
        for (layer, tag) in [(&high, "high"), (&low, "low")] {
            std::fs::create_dir_all(layer.join("lua")).expect("mkdir lua");
            std::fs::write(
                layer.join("lua").join("shadowed.lua"),
                format!("return '{tag}'"),
            )
            .expect("write module");
        }

        runtimepath::ensure_runtime_path_for_tests();
        let lua = Lua::new();
        install_builtin_searcher(&lua).expect("install searcher");
        extend_package_path(&lua, &[high, low]);
        let got: String = lua
            .load(r#"return require("shadowed")"#)
            .eval()
            .expect("require shadowed");
        assert_eq!(got, "high");
    }

    #[test]
    fn builtin_searcher_resolves_ttymap_fmt() {
        // Bundled lib script `ttymap.fmt` must be reachable via
        // `require` once the searcher is installed — proves the disk-
        // backed runtime-path searcher is wired into package.searchers.
        runtimepath::ensure_runtime_path_for_tests();
        let lua = Lua::new();
        install_builtin_searcher(&lua).expect("install searcher");
        let out: String = lua
            .load(r#"return require("ttymap.fmt").distance(1500)"#)
            .eval()
            .expect("require ttymap.fmt should succeed");
        assert_eq!(out, "1.5km");
    }

    /// The text help shows, one line per row.
    fn help_lines(focused: &str) -> Vec<String> {
        runtimepath::ensure_runtime_path_for_tests();
        let (lua, ..) = run_in_fresh_vm(
            r#"
            ttymap.version = "9.9"
            ttymap.api.window.open = function(spec)
                spec_render = spec.render
                return { close = function() end }
            end
            ttymap.api.window.focused = function() return focused end
            ttymap.register_palette_command = function(spec) toggle = spec.invoke end
            ttymap.keymap.list = function()
                return {
                    { id = "pan_left", keys = { "h", "Left" }, label = "Pan left", builtin = true },
                    { id = "pan_up", keys = {}, label = "Pan up", builtin = true },
                    { id = "wiki", keys = { "i" }, label = "Toggle wiki", builtin = false },
                    { id = "quiet", keys = { "z" }, label = "", builtin = false },
                }
            end
            require "plugin.help"
            "#,
        );
        lua.load(format!("focused = {focused}\ntoggle()"))
            .exec()
            .expect("open help");
        // What has focus later does not matter.
        let lines: Vec<String> = lua
            .load(
                r#"
                focused = { name = "help", keys = { { key = "x", label = "later" } } }
                local out = {}
                for _, line in ipairs(spec_render()) do
                    local text = ""
                    for _, span in ipairs(line) do text = text .. span.text end
                    out[#out + 1] = text
                end
                return out
                "#,
            )
            .eval()
            .expect("render help");
        lines
            .iter()
            .map(|l| l.split_whitespace().collect::<Vec<_>>().join(" "))
            .collect()
    }

    #[test]
    fn help_starts_with_the_keys_of_the_focused_window() {
        let lines = help_lines(
            r#"{ name = "wiki", keys = {
                { key = "↑↓", label = "select" }, { key = "q", label = "close" } } }"#,
        );
        assert_eq!(lines[..5], ["wiki", "↑↓ select", "q close", "", "windows"]);
    }

    #[test]
    fn help_on_the_map_starts_with_the_windows() {
        let lines = help_lines(r#"{ name = "", keys = {} }"#);
        assert_eq!(
            lines[..10],
            [
                "windows",
                "Tab/S-Tab Cycle focus",
                ": Command palette",
                "i Toggle wiki",
                "",
                "map",
                "h, Left Pan left",
                "gg Zoom to world",
                "Drag / Scroll Pan / zoom (mouse)",
                "Right / C-Left drag Turn, and tilt in 3D (mouse)",
            ]
        );
        assert_eq!(lines[11], "ttymap v9.9");
    }

    /// The rows a 40x12 map shows after `messages` were notified.
    fn notified(setup: &'static str, messages: &[&str]) -> Vec<String> {
        use ratatui::{buffer::Buffer, layout::Rect};
        use ttymap_shared::event::{Event, Level};
        runtimepath::ensure_runtime_path_for_tests();
        let (_lua, _registry, bus, ticks) = run_in_fresh_vm(setup);
        for message in messages {
            bus.publish(Event::Notify {
                message: message.to_string(),
                level: Level::Info,
            });
        }
        // Tall enough for the nine rows kept free under the popups.
        let area = Rect::new(0, 0, 40, 18);
        let mut buf = Buffer::empty(area);
        let frame = ttymap_engine::map::render::frame::MapFrame {
            zoom: 1.0,
            ..ttymap_engine::map::render::frame::MapFrame::new(Vec::new(), 40, 18)
        };
        let theme = ttymap_tui::theme::UiTheme::from_palette(&ttymap_tui::theme::DARK);
        let mut sink = ttymap_engine::map::render::overlay::Overlays::default();
        let mut api = MapApi::new(&mut buf, area, &frame, &theme, None, &mut sink);
        ticks.dispatch(&mut api);
        let front = api.into_front();
        map_api::draw_front(&front, &mut buf, area, &theme);
        let wide = |x: u16, y: u16| {
            x > 0 && unicode_width::UnicodeWidthStr::width(buf[(x - 1, y)].symbol()) == 2
        };
        (0..18)
            .map(|y| {
                (0..40)
                    .filter(|&x| !wide(x, y))
                    .map(|x| buf[(x, y)].symbol())
                    .collect()
            })
            .collect()
    }

    const NOTIFY: &str = r#"require("ttymap.notify").setup()"#;

    #[test]
    fn notification_borders_line_up() {
        let rows = notified(NOTIFY, &["first", "書写山 ok"]);
        let popup: Vec<&str> = rows[6..9].iter().map(|r| r.trim()).collect();
        assert_eq!(popup, ["╭───────────╮", "│ 書写山 ok │", "╰───────────╯"]);
        for row in &rows[6..9] {
            assert_eq!(unicode_width::UnicodeWidthStr::width(row.as_str()), 40);
            assert!(!row.ends_with(' '), "{row:?}");
        }
        assert!(rows[3].contains("│ first │"), "older ones are above");
        assert!(rows[9..].iter().all(|r| r.trim().is_empty()));
    }

    #[test]
    fn long_notification_is_cut_between_characters() {
        let rows = notified(
            r#"require("ttymap.notify").setup({ max_text_width = 10 })"#,
            &["書写山円教寺"],
        );
        assert!(rows[7].contains("│ 書写山... │"), "{:?}", rows[7]);
    }

    #[test]
    fn notification_of_several_lines_stays_on_one_row() {
        let rows = notified(NOTIFY, &["a\nb\tc"]);
        assert!(rows[7].contains("│ a b c │"), "{:?}", rows[7]);
        assert!(rows[6].contains(&format!("╭{}╮", "─".repeat(7))));
    }

    #[test]
    fn geohash_algorithm_matches_published_points() {
        // Expected points from xkcd #426, the wiki's 30W compliance table,
        // and geohashing.site expedition pages (DJIA values from geo.crox.net).
        runtimepath::ensure_runtime_path_for_tests();
        let lua = Lua::new();
        install_builtin_searcher(&lua).expect("install searcher");
        prepend_package_path(&lua, &fetched_plugins());
        let out: String = lua
            .load(
                r#"
                local a = require "plugin.geohash.algorithm"
                local cases = {
                    { "2005-05-26", "10458.68", 37.5, -122.5 },
                    { "2008-05-27", "12479.63", 68.5, -30.5 },
                    { "2008-05-27", "12620.90", 68.5, -29.5 },
                    { "2026-10-02", "51241.18", 41.5, -87.5 },
                    { "2026-10-02", "51008.36", -36.5, 144.5 },
                    { "2026-10-08", "51406.44", 51.5, -0.5 },
                }
                local out = {}
                for _, c in ipairs(cases) do
                    local lat, lon = a.compute(c[1], c[2], a.graticule_of(c[3]), a.graticule_of(c[4]))
                    out[#out + 1] = string.format("%.5f,%.5f", lat, lon)
                end
                return table.concat(out, " ")
            "#,
            )
            .eval()
            .expect("geohash algorithm");
        assert_eq!(
            out,
            "37.85771,-122.54454 68.20968,-30.10144 68.12537,-29.57711 \
             41.87718,-87.97394 -36.87241,144.51703 51.47908,-0.15883"
        );
    }

    #[test]
    fn geohash_djia_date_follows_30w_rule() {
        runtimepath::ensure_runtime_path_for_tests();
        let lua = Lua::new();
        install_builtin_searcher(&lua).expect("install searcher");
        prepend_package_path(&lua, &fetched_plugins());
        let out: String = lua
            .load(
                r#"
                local a = require "plugin.geohash.algorithm"
                local g = a.graticule_of
                return table.concat({
                    a.djia_date("2008-05-27", g(-30.0)),
                    a.djia_date("2008-05-27", g(-29.5)),
                    a.djia_date("2008-05-26", g(10.5)),
                    a.djia_date("2026-03-01", g(139.7)),
                    a.djia_date("2026-10-08", g(-0.2)),
                    a.graticule_label(g(-0.5)),
                    a.graticule_label(g(0.5)),
                }, " ")
            "#,
            )
            .eval()
            .expect("geohash djia_date");
        assert_eq!(
            out,
            "2008-05-27 2008-05-26 2008-05-26 2026-02-28 2026-10-07 -0 0"
        );
    }

    #[test]
    fn builtin_searcher_misses_fall_through_to_standard_searchers() {
        // The custom searcher must signal "no match" with a string
        // (Lua's searcher protocol) rather than throwing, so unknown
        // requires still hit the standard "module not found" path.
        runtimepath::ensure_runtime_path_for_tests();
        let lua = Lua::new();
        install_builtin_searcher(&lua).expect("install searcher");
        let res: mlua::Result<i64> = lua.load(r#"return require("nope.nope")"#).eval();
        assert!(res.is_err(), "unknown require should error normally");
    }

    #[test]
    fn package_path_unchanged_for_unrelated_modules() {
        // The extension only adds a *prefix*; existing entries
        // (system Lua paths, mlua's defaults) stay reachable, so
        // a `require "doesnotexist"` still produces the standard
        // "module not found" error rather than something exotic.
        let dir = std::env::temp_dir().join("ttymap-lua-test-pkgpath-passthrough");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("mkdir");
        let lua = Lua::new();
        prepend_package_path(&lua, &dir);
        let res: mlua::Result<i64> = lua.load(r#"return require("doesnotexist")"#).eval();
        assert!(res.is_err(), "non-existent require should still error");
    }

    /// The whole point of unifying init.lua's VM with the plugin VM:
    /// a config-holder lib at `runtime/lua/ttymap/<name>.lua` is
    /// reachable via `require "ttymap.<name>"` from BOTH init.lua
    /// AND a plugin script, and both round-trips return the same
    /// cached table — so a user's init.lua can pre-mutate the table
    /// and the plugin sees the mutation when it loads later.
    #[test]
    fn init_lua_can_seed_config_for_a_plugin_via_require() {
        let layer = temp_layer("init-seeds-plugin-config");
        std::fs::create_dir_all(layer.join("lua").join("ttymap")).expect("mkdir lua/ttymap");
        std::fs::write(
            layer.join("lua").join("ttymap").join("myplug.lua"),
            "return { label = 'default-label' }",
        )
        .expect("write lib");
        write_plugin(
            &layer,
            "myplug.lua",
            r#"
            local cfg = require "ttymap.myplug"
            ttymap.register_palette_command({
                label = cfg.label,
                invoke = function() return true end,
            })
            "#,
        );

        let (lua, registry, _shared, _bus, _ticks) = fresh_lua_layer_state(&layer);
        // init.lua-style pre-pass: mutate the lib's table BEFORE the
        // plugin requires it. Lua's module cache makes the plugin's
        // `require "ttymap.myplug"` return the same table.
        lua.load(r#"require("ttymap.myplug").label = "from-init""#)
            .exec()
            .expect("init pre-pass");
        // Now activate the plugin; it should pick up the mutated
        // label.
        lua.load(r#"require "plugin.myplug""#)
            .exec()
            .expect("require plugin.myplug");

        let labels: Vec<String> = registry
            .borrow()
            .palette_entries()
            .iter()
            .map(|(_, e)| e.label.clone())
            .collect();
        assert!(
            labels.iter().any(|l| l == "from-init"),
            "plugin should read the mutated lib's `label`, got {:?}",
            labels,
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
        let (subsystem, _config, _km, _keymap) =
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
            "terminator",
            "geo quiz",
            "antipode",
            "autospin",
            "geohash",
        ] {
            assert!(
                palette.iter().any(|l| l.contains(stem)),
                "expected `{stem}` palette entry, got {palette:?}",
            );
        }
    }

    /// Run the shipped `runtime/init.lua` after `stubs`, without the
    /// developer's own init.lua or a spawned process.
    fn run_shipped_init(
        name: &str,
        stubs: &str,
    ) -> (
        Lua,
        LuaRegistryHandle,
        std::rc::Rc<crate::tick::TickRegistry>,
    ) {
        runtimepath::ensure_runtime_path_for_tests();
        let lua = new_lua();
        let defaults = Config::default();
        init_lua::install_ttymap_global(&lua, &defaults).expect("install opt + keymap");
        let registry = new_lua_registry();
        let ticks = std::rc::Rc::new(crate::tick::TickRegistry::default());
        let root = temp_layer(name);
        let dirs = ttymap_config::AppDirs {
            config: root.join("config"),
            data: root.join("data"),
            cache: root.join("cache"),
            state: root.join("state"),
        };
        api::install(
            &lua,
            host::LuaHostShared::empty(),
            op::new_ops_buffer(),
            std::rc::Rc::new(ttymap_shared::event::EventBus::default()),
            ticks.clone(),
            registry.clone(),
            Some(&dirs),
        )
        .expect("install ttymap");
        lua.load(
            r#"
            require("ttymap.user_config").load = function() end
            spawned = 0
            ttymap.process = { spawn = function() spawned = spawned + 1 end }
            "#,
        )
        .exec()
        .expect("stubs");
        lua.load(stubs).exec().expect("test stubs");
        let init = runtime_path()[0].join("init.lua");
        lua.load(std::fs::read_to_string(init).expect("init.lua"))
            .exec()
            .expect("run init.lua");
        (lua, registry, ticks)
    }

    fn palette_of(registry: &LuaRegistryHandle) -> Vec<String> {
        let mut palette: Vec<String> = registry
            .borrow()
            .palette_entries()
            .iter()
            .map(|(_, e)| format!("{}|{}", e.label, e.hint))
            .collect();
        palette.sort();
        palette
    }

    const SHIPPED_PALETTE: [&str; 24] = [
        "Export frame as ANSI|",
        "Fly to antipode|",
        "Geo quiz · easy|",
        "Geo quiz · hard|",
        "Geohash in map-center graticule (date)|",
        "Geohash today (your graticule)|",
        "Haneda approach demo|",
        "Jump to here (current location)|",
        "Plugins|",
        "Search location|/",
        "Show quake panel|",
        "Toggle aircraft|",
        "Toggle autospin|",
        "Toggle bookmarks|m",
        "Toggle center marker|c",
        "Toggle flight|f",
        "Toggle help|?",
        "Toggle ping simulation|",
        "Toggle quakes|",
        "Toggle satellite|",
        "Toggle terminator|",
        "Toggle traceroute display|",
        "Toggle wiki|i",
        "Traceroute to host|r",
    ];

    /// Moving a plugin out of `runtime/` must not change what a checkout
    /// registers, and loading it must fetch nothing.
    #[test]
    fn checkout_registers_the_same_surface() {
        use crossterm::event::{KeyCode, KeyModifiers};

        let (lua, registry, ticks) = run_shipped_init("same-surface", "");

        let spawned: usize = lua.globals().get("spawned").unwrap();
        assert_eq!(spawned, 0);
        // Only the plugins' own subscriptions: nothing waits for a tick to install.
        assert_eq!(ticks.len(), 7);
        assert_eq!(palette_of(&registry), SHIPPED_PALETTE);
        let registry = registry.borrow();
        assert_eq!(registry.key_count(), 7);
        for key in "/?cfimr".chars() {
            assert!(
                registry
                    .find_key(KeyCode::Char(key), KeyModifiers::NONE)
                    .is_some(),
                "{key}"
            );
        }
    }

    #[test]
    fn a_failing_shipped_plugin_leaves_out_only_itself() {
        let (lua, registry, _ticks) = run_shipped_init(
            "help-fails",
            r#"
            package.preload["plugin.help"] = function() error("broken help", 0) end
            notes = {}
            ttymap.notify = function(msg) notes[#notes + 1] = msg end
            require("ttymap.user_config").load = function() user_ran = true end
            "#,
        );

        let notes: Vec<String> = lua.globals().get("notes").unwrap();
        assert_eq!(notes, ["broken help"]);
        assert!(lua.globals().get::<bool>("user_ran").unwrap());
        let without_help: Vec<&str> = SHIPPED_PALETTE
            .into_iter()
            .filter(|e| *e != "Toggle help|?")
            .collect();
        assert_eq!(palette_of(&registry), without_help);
    }

    #[test]
    fn default_list_matches_the_plugins_directory() {
        runtimepath::ensure_runtime_path_for_tests();
        let listed: Vec<String> = new_lua()
            .load(r#"return require("ttymap.pack.defaults").plugins"#)
            .eval()
            .expect("defaults");
        let mut present: Vec<String> = std::fs::read_dir(fetched_plugins().join("plugin"))
            .expect("plugins directory")
            .map(|e| e.unwrap().path())
            .map(|p| p.file_stem().unwrap().to_string_lossy().into_owned())
            .collect();
        present.sort();
        assert_eq!(listed, present);
    }

    /// The `lua/` of the plugins that are fetched rather than shipped.
    fn fetched_plugins() -> PathBuf {
        let runtime = &runtime_path()[0];
        runtime.parent().unwrap().join("plugins").join("lua")
    }

    /// Driver test for the Lua-driven user-config flow: bundled
    /// `runtime/init.lua` runs the plugins it ships FIRST, then
    /// pulls in user config via
    /// `require("ttymap.user_config").load()`. User init.lua
    /// activates user plugins via `require "plugin.<name>"` (same
    /// path as bundled — both go through `package.path`).
    ///
    /// Stubs `ttymap.user_config` via `package.preload` so the test
    /// doesn't have to mutate the real `~/.config/ttymap/init.lua`
    /// (or the user's HOME).
    #[test]
    fn user_init_lua_runs_after_bundled_plugin_set() {
        let layer = temp_layer("user-after-bundled");
        // Bundled plugin.
        write_plugin(
            &layer,
            "alpha.lua",
            r#"ttymap.register_palette_command({ label = "alpha", invoke = function() return true end })"#,
        );
        // "User" plugin (lives in the same layer for the test;
        // production would put this under
        // `~/.config/ttymap/lua/plugin/`).
        write_plugin(
            &layer,
            "user_beta.lua",
            r#"ttymap.register_palette_command({ label = "user-beta", invoke = function() return true end })"#,
        );
        // Bundled init.lua: standard order — bundled plugin first,
        // user config last.
        std::fs::write(
            layer.join("init.lua"),
            r#"
            require "plugin.alpha"
            require("ttymap.user_config").load()
            "#,
        )
        .expect("write bundled init.lua");

        let (lua, registry, _shared, _bus, _ticks) = fresh_lua_layer_state(&layer);

        // Stub `ttymap.user_config.load()`: simulates a user
        // init.lua. At the point it runs, the bundled plugin's
        // palette entry must already exist — proving user runs
        // AFTER bundled. Then it requires a user plugin.
        lua.load(
            r#"
            package.preload["ttymap.user_config"] = function()
                return {
                    load = function()
                        _G.bundled_loaded_at_user_time =
                            package.loaded["plugin.alpha"] and 1 or 0
                        require "plugin.user_beta"
                    end,
                }
            end
            "#,
        )
        .exec()
        .expect("install user_config stub");

        let bundled_init = std::fs::read_to_string(layer.join("init.lua")).unwrap();
        lua.load(&bundled_init)
            .set_name("bundled-init")
            .exec()
            .expect("run bundled init");

        // Bundled was already loaded by the time user_config.load ran.
        let count: i64 = lua
            .globals()
            .get("bundled_loaded_at_user_time")
            .expect("global");
        assert_eq!(
            count, 1,
            "bundled plugin should have loaded BEFORE user config"
        );
        // Both entries land in registration order: bundled first,
        // then user.
        let labels: Vec<String> = registry
            .borrow()
            .palette_entries()
            .iter()
            .map(|(_, e)| e.label.clone())
            .collect();
        assert_eq!(labels, vec!["alpha", "user-beta"]);
    }

    use std::path::Path;
}
