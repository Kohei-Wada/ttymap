//! `~/.config/ttymap/init.lua` loader — Neovim-style declarative
//! config in Lua, and the **only** entry point for plugin activation.
//!
//! ttymap's runtime is a single Lua VM. The `ttymap` global exposes
//! three layers of surface:
//!
//! ```lua
//! -- ~/.config/ttymap/init.lua
//!
//! ttymap.opt.render.style              = "bright"
//! ttymap.opt.cache.memory_tiles        = 1024
//! ttymap.opt.runtime.poll_timeout_ms   = 33   -- ~30 Hz
//!
//! ttymap.keymap.set("zoom_in", { "i", "+" })
//! ttymap.keymap.del("pan_left")
//!
//! require "myplug"   -- a user lib at ~/.config/ttymap/lua/myplug.lua
//! ```
//!
//! - `ttymap.opt.*` — pre-populated table tree seeded from Rust
//!   defaults. The user mutates leaves (`opt.cache.memory_tiles = N`)
//!   and we read the table back after the chunk runs.
//! - `ttymap.keymap.set/del` — real Lua functions that mutate a
//!   shared [`KeybindingOverrides`] map in Rust.
//! - `require "plugin.<name>"` — resolves via standard
//!   `package.path` (`<layer>/lua/plugin/<name>.lua`). The chunk
//!   runs in the shared VM and its `register_*` calls push
//!   directly into the live [`LuaRegistry`].
//!
//! Recovery posture matches the rest of the bridge: a missing,
//! unreadable, or throwing `init.lua` logs a warning and the loader
//! returns the unmodified defaults — the app keeps booting.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use crate::bridge::card_component::read_setting;
use mlua::{Function, Lua, Table, Value};

use ttymap_config::Config;
use ttymap_config::KeybindingOverrides;
use ttymap_engine::config::{RenderConfig, Sky, SkyTime};
use ttymap_engine::map::tile::TileSource;
use ttymap_engine::theme::{Color, ColorOverrides, Indexed};
use ttymap_shared::key::parse_key_binding;

/// Snapshot config from the user init.lua only — no system init.lua,
/// no bundled plugin requires. Used by the `snap` subcommand
/// which is headless. Reuses the same `ttymap.user_config` Lua lib
/// the bundled `runtime/init.lua` calls in production, so user
/// config path resolution lives in exactly one place (Lua).
///
/// On any error (missing lib, IO, Lua syntax), logs a warning and
/// returns the seeded defaults. The app keeps booting.
///
/// The second value is what to tell the user, one line each.
pub fn read_init_lua_config_only(defaults: Config) -> (Config, Vec<String>) {
    let lua = match config_only_lua(&defaults) {
        Ok(lua) => lua,
        Err(e) => {
            log::warn!("init.lua: installing the ttymap global failed: {}", e);
            return (defaults, Vec::new());
        }
    };
    if let Err(e) = lua
        .load(r#"require("ttymap.user_config").load()"#)
        .set_name("read_init_lua_config_only")
        .exec()
    {
        log::warn!("init.lua: ttymap.user_config.load() failed: {}", e);
    }
    let mut config = read_back(&lua, &defaults).unwrap_or_else(|e| {
        log::warn!("init.lua: read_back failed: {}", e);
        defaults
    });
    let problems = read_problems(&lua, &mut config.engine.render);
    (config, problems)
}

/// A VM with the `ttymap` global the app gives init.lua, so a plugin
/// the user requires still loads; what it registers goes nowhere.
fn config_only_lua(defaults: &Config) -> mlua::Result<Lua> {
    let lua = crate::new_lua();
    install_ttymap_global(&lua, defaults)?;
    crate::api::install(
        &lua,
        std::sync::Arc::new(crate::LuaHostShared::new()),
        ttymap_tui::compositor::op::new_ops_buffer(),
        Rc::default(),
        Rc::default(),
        crate::new_lua_registry(),
        defaults.dirs.as_ref(),
    )?;
    Ok(lua)
}

/// Load and execute the bundled `<layer>/init.lua` (system tier) in
/// `lua`. The user `~/.config/ttymap/init.lua` is **not** loaded
/// here — system init.lua pulls it in itself via
/// `require("ttymap.user_config").load()` at the point of its
/// choosing. That puts ordering policy (defaults vs. user opts vs.
/// bundled plugin requires) on the Lua side, where it's editable
/// without touching Rust.
///
/// IO / Lua errors are recovered — a broken bundled init.lua still
/// lets the host boot with `Config::default()`. An error while it
/// runs, such as one in a user file that shadows a bundled plugin, is
/// logged and notified the way the user's init.lua's is.
pub(crate) fn run_system_init_lua(lua: &Lua, dirs: Option<&ttymap_config::AppDirs>) {
    let Some(path) = bundled_init_path(dirs) else {
        log::info!("init.lua: no bundled init found in runtime path");
        return;
    };
    run_init_file(lua, &path);
}

pub(crate) fn run_init_file(lua: &Lua, path: &Path) {
    let Some(source) = read_init_file(path) else {
        return;
    };
    let file = path.to_string_lossy();
    let ran = lua
        .load(&source)
        .set_name(format!("@{}", crate::vm::chunk_name(lua, &file)))
        .into_function()
        .and_then(|chunk| {
            lua.globals()
                .get::<Function>("pcall")?
                .call::<(bool, Value)>(chunk)
        });
    let err = match ran {
        Ok((true, _)) => return,
        Ok((false, err)) => err,
        Err(e) => match lua.create_string(e.to_string()) {
            Ok(s) => Value::String(s),
            Err(_) => {
                log::warn!("init.lua: {} failed: {}", path.display(), e);
                return;
            }
        },
    };
    let reported = lua
        .globals()
        .get::<Function>("require")
        .and_then(|require| require.call::<Table>("ttymap.user_config"))
        .and_then(|user_config| user_config.get::<Function>("report"))
        .and_then(|report| report.call::<()>((file.as_ref(), err.clone())));
    if let Err(e) = reported {
        log::warn!(
            "init.lua: {} failed: {:?}; notifying it failed: {}",
            path.display(),
            err,
            e
        );
    }
}

/// Read a single init.lua file, logging IO/missing-file outcomes.
/// Returns `None` (treated as "skip this layer") for any failure;
/// the chain keeps walking.
fn read_init_file(path: &Path) -> Option<String> {
    if !path.exists() {
        log::info!("init.lua: not found at {}, skipping", path.display());
        return None;
    }
    match std::fs::read_to_string(path) {
        Ok(s) => {
            log::info!("init.lua: loaded {}", path.display());
            Some(s)
        }
        Err(e) => {
            log::warn!("init.lua: read {} failed: {}", path.display(), e);
            None
        }
    }
}

/// Walk the runtime path looking for the bundled init.lua. Skips
/// the user tier (`AppDirs.config`) — that file is the *user's*
/// init.lua and is loaded by the `ttymap.user_config` Lua lib, not
/// by Rust. Returns the first hit so dev manifest beats stale
/// install (matches the runtime_path priority order).
fn bundled_init_path(dirs: Option<&ttymap_config::AppDirs>) -> Option<PathBuf> {
    let user = dirs.map(|d| d.config.as_path());
    for layer in crate::runtime_path() {
        if user == Some(layer.as_path()) {
            continue;
        }
        let candidate = layer.join("init.lua");
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

/// Build the `ttymap` global with `opt` (pre-populated table tree)
/// and `keymap` (functions backed by the returned state cell).
/// Caller harvests `keymap_state.borrow().clone()` after the init.lua
/// chain runs to fold mutations into a live `KeyMap`.
pub(crate) fn install_ttymap_global(
    lua: &Lua,
    defaults: &Config,
) -> mlua::Result<Rc<RefCell<KeybindingOverrides>>> {
    let keymap_state: Rc<RefCell<KeybindingOverrides>> =
        Rc::new(RefCell::new(KeybindingOverrides::new()));
    let ttymap = lua.create_table()?;
    ttymap.set("opt", build_opt_table(lua, defaults)?)?;
    ttymap.set("keymap", build_keymap_table(lua, keymap_state.clone())?)?;
    lua.globals().set("ttymap", ttymap)?;
    Ok(keymap_state)
}

/// Pre-populate every `Config` field as a Lua table leaf so users
/// can write `ttymap.opt.cache.memory_tiles = 1024` without first
/// having to ensure `cache` exists. Optional fields (e.g.
/// `map.zoom`) are left absent rather than seeded with a sentinel.
fn build_opt_table(lua: &Lua, d: &Config) -> mlua::Result<Table> {
    let opt = lua.create_table()?;

    let map = lua.create_table()?;
    // lat / lon mirror the `Option<f64>` shape: a binary that
    // hasn't seeded a starting view leaves the field absent rather
    // than guessing — `ttymap.opt.lat` in init.lua is then `nil`,
    // and the user (or `ttymap.opt.lat = ...`) decides.
    if let Some(lat) = d.map.lat {
        map.set("lat", lat)?;
    }
    if let Some(lon) = d.map.lon {
        map.set("lon", lon)?;
    }
    if let Some(z) = d.map.zoom {
        map.set("zoom", z)?;
    }
    map.set("max_zoom", d.map.max_zoom)?;
    map.set("zoom_step", d.map.zoom_step)?;
    opt.set("map", map)?;

    let render = lua.create_table()?;
    render.set("style", d.engine.render.style.clone())?;
    render.set("language", d.engine.render.language.clone())?;
    render.set("terrain", d.engine.render.terrain)?;
    render.set("sky", sky_value(lua, d.engine.render.sky)?)?;
    render.set("blocks", d.engine.render.blocks)?;
    render.set("stars", d.engine.render.stars)?;
    render.set("cell_aspect", d.map.cell_aspect)?;
    opt.set("render", render)?;

    let cache = lua.create_table()?;
    cache.set("tiles", d.engine.cache.tiles)?;
    cache.set("memory_tiles", d.engine.cache.memory_tiles)?;
    cache.set("memory_mb", d.engine.cache.memory_mb)?;
    cache.set("disk_mb", d.engine.cache.disk_mb)?;
    opt.set("cache", cache)?;

    let tile = lua.create_table()?;
    tile.set("source", d.engine.tile.source.name())?;
    opt.set("tile", tile)?;

    let runtime = lua.create_table()?;
    runtime.set("poll_timeout_ms", d.runtime.poll_timeout_ms)?;
    runtime.set("overlay_redraw_ms", d.runtime.overlay_redraw_ms)?;
    runtime.set("window_width", d.runtime.window_width)?;
    runtime.set("show_ui", d.runtime.show_ui)?;
    if let Some(words) = &d.runtime.engine_command {
        runtime.set("engine_command", words.clone())?;
    }
    opt.set("runtime", runtime)?;

    opt.set("windows", lua.create_table()?)?;
    opt.set("colors", lua.create_table()?)?;

    Ok(opt)
}

/// Build `ttymap.keymap` with `set` and `del` functions backed by
/// `keymap_state`: `set("zoom_in", "i")` or `set("help", { "?", "H" })`
/// binds a built-in action or a plugin key id; `del(name)` unbinds it.
fn build_keymap_table(lua: &Lua, state: Rc<RefCell<KeybindingOverrides>>) -> mlua::Result<Table> {
    let keymap = lua.create_table()?;

    let store = state.clone();
    let set = lua.create_function(move |_, (action, keys): (String, mlua::Value)| {
        let keys_vec = keys_to_vec(keys)?;
        if let Some(bad) = keys_vec.iter().find(|k| parse_key_binding(k).is_none()) {
            return Err(mlua::Error::external(format!(
                "ttymap.keymap.set: can't parse key {bad:?} (use \"x\", \"C-x\", \"Left\", …)"
            )));
        }
        store.borrow_mut().insert(action, keys_vec);
        Ok(())
    })?;
    keymap.set("set", set)?;

    let store = state.clone();
    let del = lua.create_function(move |_, action: String| {
        store.borrow_mut().insert(action, Vec::new());
        Ok(())
    })?;
    keymap.set("del", del)?;

    Ok(keymap)
}

/// Coerce the second argument of `ttymap.keymap.set(action, keys)`
/// into a `Vec<String>`. Accepts a bare string (single binding) or
/// an array of strings (multiple bindings). Anything else is a
/// runtime error reported up to Lua.
fn keys_to_vec(keys: mlua::Value) -> mlua::Result<Vec<String>> {
    match keys {
        mlua::Value::String(s) => Ok(vec![s.to_str()?.to_string()]),
        mlua::Value::Table(t) => Ok(t
            .sequence_values::<String>()
            .filter_map(Result::ok)
            .collect()),
        other => Err(mlua::Error::external(format!(
            "ttymap.keymap.set expected string or array of strings, got {:?}",
            other
        ))),
    }
}

/// Read every `ttymap.opt.*` leaf and merge it into a fresh `Config`
/// seeded with `defaults`. Type errors on any field fall back to the
/// seeded value; [`read_problems`] names an option in [`OPTIONS`] that does. The
/// loader's recovery posture: ttymap doesn't crash because of a
/// `ttymap.opt.cache.memory_tiles = "lots"` typo.
pub(crate) fn read_back(lua: &Lua, defaults: &Config) -> mlua::Result<Config> {
    let ttymap: Table = lua.globals().get("ttymap")?;
    let opt: Table = ttymap.get("opt")?;

    let mut cfg = defaults.clone();
    read_options(lua, &mut cfg);

    if let Ok(t) = opt.get::<Table>("runtime")
        && let Ok(v) = t.get::<Value>("engine_command")
    {
        cfg.runtime.engine_command = read_engine_command(&v).ok().flatten();
    }

    Ok(cfg)
}

/// Read what `ttymap.opt` says of colors and the sky into `render`, and
/// what to tell the user about it, one line each: bad colors, a bad
/// sky, a removed tile source and an option of a type ttymap cannot use.
pub(crate) fn read_problems(lua: &Lua, render: &mut RenderConfig) -> Vec<String> {
    let auto = env_truecolor();
    let (colors, mut problems) = read_colors(lua, auto);
    render.colors = colors;
    render.truecolor = read_truecolor(lua, auto).0;
    let sky = lua
        .globals()
        .get::<Table>("ttymap")
        .and_then(|t| t.get::<Table>("opt"))
        .and_then(|t| t.get::<Table>("render"))
        .and_then(|t| t.get::<Value>("sky"))
        .unwrap_or(Value::Nil);
    match read_sky(&sky) {
        Ok(sky) => render.sky = sky,
        Err(problem) => problems.push(format!("ttymap.opt.render.sky: {problem}")),
    }
    let source = lua
        .globals()
        .get::<Table>("ttymap")
        .and_then(|t| t.get::<Table>("opt"))
        .and_then(|t| t.get::<Table>("tile"))
        .and_then(|t| t.get::<String>("source"));
    if let Some(notice) = source.ok().and_then(|s| TileSource::removed_notice(&s)) {
        problems.push(format!("ttymap.opt.tile.source: {notice}"));
    }
    let command = lua
        .globals()
        .get::<Table>("ttymap")
        .and_then(|t| t.get::<Table>("opt"))
        .and_then(|t| t.get::<Table>("runtime"))
        .and_then(|t| t.get::<Value>("engine_command"));
    if let Ok(Err(problem)) = command.as_ref().map(read_engine_command) {
        problems.push(format!("ttymap.opt.runtime.engine_command: {problem}"));
    }
    problems.extend(read_options(lua, &mut Config::default()));
    problems.extend(read_windows(lua));
    problems
}

type SetOption = fn(&Lua, Value, &mut Config) -> Result<(), String>;

/// Every number, boolean and string in `ttymap.opt` but the sky, read
/// only through [`read_options`].
const OPTIONS: &[(&str, &str, SetOption)] = &[
    ("map", "lat", |l, v, c| {
        c.map.lat = number(l, v)?.or(c.map.lat);
        Ok(())
    }),
    ("map", "lon", |l, v, c| {
        c.map.lon = number(l, v)?.or(c.map.lon);
        Ok(())
    }),
    ("map", "zoom", |l, v, c| {
        c.map.zoom = number(l, v)?;
        Ok(())
    }),
    ("map", "max_zoom", |l, v, c| {
        c.map.max_zoom = number(l, v)?.unwrap_or(c.map.max_zoom);
        Ok(())
    }),
    ("map", "zoom_step", |l, v, c| {
        c.map.zoom_step = number(l, v)?.unwrap_or(c.map.zoom_step);
        Ok(())
    }),
    ("render", "cell_aspect", |l, v, c| {
        c.map.cell_aspect = number(l, v)?;
        Ok(())
    }),
    ("render", "style", |_, v, c| {
        if let Some(style) = string(v)? {
            c.engine.render.style = style;
        }
        Ok(())
    }),
    ("render", "language", |_, v, c| {
        if let Some(language) = string(v)? {
            c.engine.render.language = language;
        }
        Ok(())
    }),
    ("render", "terrain", |_, v, c| {
        c.engine.render.terrain = boolean(v)?.unwrap_or(c.engine.render.terrain);
        Ok(())
    }),
    ("render", "blocks", |_, v, c| {
        c.engine.render.blocks = boolean(v)?.unwrap_or(c.engine.render.blocks);
        Ok(())
    }),
    ("render", "stars", |_, v, c| {
        c.engine.render.stars = boolean(v)?.unwrap_or(c.engine.render.stars);
        Ok(())
    }),
    ("cache", "tiles", |_, v, c| {
        c.engine.cache.tiles = boolean(v)?.unwrap_or(c.engine.cache.tiles);
        Ok(())
    }),
    ("cache", "memory_tiles", |l, v, c| {
        let cache = &mut c.engine.cache;
        cache.memory_tiles = number(l, v)?.unwrap_or(cache.memory_tiles);
        Ok(())
    }),
    ("cache", "memory_mb", |l, v, c| {
        let cache = &mut c.engine.cache;
        cache.memory_mb = number(l, v)?.unwrap_or(cache.memory_mb);
        Ok(())
    }),
    ("cache", "disk_mb", |l, v, c| {
        let cache = &mut c.engine.cache;
        cache.disk_mb = number(l, v)?.unwrap_or(cache.disk_mb);
        Ok(())
    }),
    ("runtime", "poll_timeout_ms", |l, v, c| {
        let runtime = &mut c.runtime;
        runtime.poll_timeout_ms = number(l, v)?.unwrap_or(runtime.poll_timeout_ms);
        Ok(())
    }),
    ("runtime", "overlay_redraw_ms", |l, v, c| {
        let runtime = &mut c.runtime;
        runtime.overlay_redraw_ms = number(l, v)?.unwrap_or(runtime.overlay_redraw_ms);
        Ok(())
    }),
    ("runtime", "window_width", |l, v, c| {
        let runtime = &mut c.runtime;
        runtime.window_width = number(l, v)?.unwrap_or(runtime.window_width);
        Ok(())
    }),
    ("runtime", "show_ui", |_, v, c| {
        c.runtime.show_ui = boolean(v)?.unwrap_or(c.runtime.show_ui);
        Ok(())
    }),
    ("tile", "source", |_, v, c| {
        if let Some(name) = string(v)? {
            c.engine.tile.source = TileSource::from_name(&name);
        }
        Ok(())
    }),
];

/// Set each option in [`OPTIONS`] that ttymap can use into `cfg`, and
/// name each one set that it cannot; that one keeps its value in `cfg`.
fn read_options(lua: &Lua, cfg: &mut Config) -> Vec<String> {
    let opt = lua
        .globals()
        .get::<Table>("ttymap")
        .and_then(|t| t.get::<Table>("opt"));
    let Ok(opt) = opt else {
        return Vec::new();
    };
    OPTIONS
        .iter()
        .filter_map(|(table, key, set)| {
            let t = opt.get::<Table>(*table).ok()?;
            let value = t.get::<Value>(*key).ok()?;
            set(lua, value, cfg)
                .err()
                .map(|problem| format!("ttymap.opt.{table}.{key}: {problem}"))
        })
        .collect()
}

trait Number: mlua::FromLua {
    const WHAT: &'static str;
}

impl Number for f64 {
    const WHAT: &'static str = "a number";
}

impl Number for usize {
    const WHAT: &'static str = "a whole number, 0 or more";
}

impl Number for u64 {
    const WHAT: &'static str = "a whole number, 0 or more";
}

impl Number for u16 {
    const WHAT: &'static str = "a whole number from 0 to 65535";
}

/// `None` for nil.
fn number<T: Number>(lua: &Lua, value: Value) -> Result<Option<T>, String> {
    if value.is_nil() {
        return Ok(None);
    }
    lua.unpack(value.clone())
        .map(Some)
        .map_err(|_| format!("expected {}, got {}", T::WHAT, show(&value)))
}

/// `None` for nil.
fn boolean(value: Value) -> Result<Option<bool>, String> {
    match value {
        Value::Nil => Ok(None),
        Value::Boolean(b) => Ok(Some(b)),
        other => Err(format!("expected true or false, got {}", show(&other))),
    }
}

/// `None` for nil.
fn string(value: Value) -> Result<Option<String>, String> {
    match value {
        Value::Nil => Ok(None),
        Value::String(s) => Ok(Some(s.to_string_lossy())),
        other => Err(format!("expected a string, got {}", show(&other))),
    }
}

/// `ttymap.opt.runtime.engine_command`: nil, or a list of one or more
/// strings.
fn read_engine_command(value: &Value) -> Result<Option<Vec<String>>, String> {
    let words = match value {
        Value::Nil => return Ok(None),
        Value::Table(t) if t.raw_len() > 0 && t.pairs::<Value, Value>().count() == t.raw_len() => t
            .sequence_values::<Value>()
            .map(|v| match v {
                Ok(Value::String(s)) => Some(s.to_string_lossy()),
                _ => None,
            })
            .collect::<Option<Vec<_>>>(),
        _ => None,
    };
    words.map(Some).ok_or_else(|| {
        format!(
            "expected a list of words like {{ \"ssh\", \"host\", \"ttymap\", \"engine-worker\" }}, got {}",
            show(value)
        )
    })
}

/// What is wrong in the `ttymap.opt.windows` entries.
fn read_windows(lua: &Lua) -> Vec<String> {
    let windows = lua
        .globals()
        .get::<Table>("ttymap")
        .and_then(|t| t.get::<Table>("opt"))
        .and_then(|t| t.get::<Value>("windows"));
    let table = match windows {
        Ok(Value::Table(t)) => t,
        Ok(Value::Nil) | Err(_) => return Vec::new(),
        Ok(other) => {
            return vec![format!(
                "ttymap.opt.windows: expected a table, got {}",
                other.type_name()
            )];
        }
    };
    let mut problems: Vec<String> = table
        .pairs::<Value, Value>()
        .flatten()
        .flat_map(|(name, setting)| {
            let name = match &name {
                Value::String(s) => s.to_string_lossy(),
                other => format!("[{}]", other.type_name()),
            };
            read_setting(&setting, &format!("ttymap.opt.windows.{name}")).1
        })
        .collect();
    problems.sort();
    problems
}

/// Whether the terminal draws 24-bit colors: `$COLORTERM` is
/// `truecolor` or `24bit`, or `$WT_SESSION` is set (Windows Terminal,
/// which does not set `$COLORTERM`).
fn draws_truecolor(colorterm: Option<&str>, wt_session: bool) -> bool {
    matches!(colorterm, Some("truecolor" | "24bit")) || wt_session
}

/// Read `ttymap.opt.colors`. A bad entry is left out and named in the
/// second value. A `"#rrggbb"` color stays 24-bit only when the
/// terminal draws those: `ttymap.opt.render.truecolor`, else `auto`
/// (see [`draws_truecolor`]).
pub(crate) fn read_colors(lua: &Lua, auto: bool) -> (ColorOverrides, Vec<String>) {
    let mut colors = ColorOverrides::default();
    let mut problems = Vec::new();
    let opt = lua
        .globals()
        .get::<Table>("ttymap")
        .and_then(|t| t.get::<Table>("opt"));
    let (truecolor, problem) = read_truecolor(lua, auto);
    problems.extend(problem);
    let value = opt
        .and_then(|t| t.get::<Value>("colors"))
        .unwrap_or(Value::Nil);
    match value {
        Value::Nil => {}
        Value::Table(table) => {
            for (name, value) in table.pairs::<Value, Value>().flatten() {
                let name = match &name {
                    Value::String(s) => s.to_string_lossy(),
                    other => show(other),
                };
                if !ColorOverrides::has(&name) {
                    problems.push(format!("ttymap.opt.colors: no color {name:?}"));
                } else if let Some(color) = read_color(&value, truecolor) {
                    colors.set(&name, color);
                } else {
                    let value = show(&value);
                    problems.push(format!("ttymap.opt.colors.{name}: bad value {value}"));
                }
            }
        }
        other => problems.push(format!(
            "ttymap.opt.colors: expected a table, got {}",
            other.type_name()
        )),
    }
    problems.sort();
    let colors = if truecolor {
        colors
    } else {
        colors.without_truecolor()
    };
    (colors, problems)
}

/// Whether the terminal draws 24-bit colors, as [`read_problems`] finds.
pub(crate) fn truecolor(lua: &Lua) -> bool {
    read_truecolor(lua, env_truecolor()).0
}

fn env_truecolor() -> bool {
    let colorterm = std::env::var("COLORTERM").ok();
    draws_truecolor(
        colorterm.as_deref(),
        std::env::var_os("WT_SESSION").is_some(),
    )
}

/// Whether the terminal draws 24-bit colors: `ttymap.opt.render.truecolor`,
/// else `auto`; and what is wrong with that option.
fn read_truecolor(lua: &Lua, auto: bool) -> (bool, Option<String>) {
    let value = lua
        .globals()
        .get::<Table>("ttymap")
        .and_then(|t| t.get::<Table>("opt"))
        .and_then(|t| t.get::<Table>("render"))
        .and_then(|t| t.get::<Value>("truecolor"));
    match value {
        Ok(Value::Boolean(b)) => (b, None),
        Ok(Value::Nil) | Err(_) => (auto, None),
        Ok(other) => (
            auto,
            Some(format!(
                "ttymap.opt.render.truecolor: expected true, false or nil, got {}",
                other.type_name()
            )),
        ),
    }
}

/// `ttymap.opt.render.sky` and `ttymap.map.set_sky`: `true` (or nil)
/// follows the clock, `"HH:MM"` holds that solar time, `"morning"`,
/// `"noon"`, `"evening"` or `"night"` that look, `false` draws none.
pub(crate) fn read_sky(value: &Value) -> Result<Sky, String> {
    let time = |s: &str| {
        let (h, m) = s.split_once(':')?;
        let (h, m) = (h.parse::<u16>().ok()?, m.parse::<u16>().ok()?);
        (h < 24 && m < 60 && s.len() <= 5).then_some(h * 60 + m)
    };
    match value {
        Value::Nil | Value::Boolean(true) => Ok(Sky::Clock),
        Value::Boolean(false) => Ok(Sky::Off),
        Value::String(s) if time(&s.to_string_lossy()).is_some() => {
            Ok(Sky::SolarTime(time(&s.to_string_lossy()).unwrap_or(0)))
        }
        Value::String(s) if SkyTime::from_word(&s.to_string_lossy()).is_some() => Ok(Sky::Look(
            SkyTime::from_word(&s.to_string_lossy()).expect("a word"),
        )),
        other => Err(format!(
            "expected true, false, \"morning\", \"noon\", \"evening\", \"night\" or a time like \"18:30\", got {}",
            show(other)
        )),
    }
}

/// `sky` as `read_sky` takes it.
pub(crate) fn sky_value(lua: &Lua, sky: Sky) -> mlua::Result<Value> {
    Ok(match sky {
        Sky::Off => Value::Boolean(false),
        Sky::SolarTime(m) => {
            Value::String(lua.create_string(format!("{:02}:{:02}", m / 60, m % 60))?)
        }
        Sky::Look(t) => Value::String(lua.create_string(t.word())?),
        Sky::Clock | Sky::At(_) => Value::Boolean(true),
    })
}

/// An xterm color index, or `"#rrggbb"` / `"#rgb"`: 24-bit with
/// `truecolor`, else the nearest xterm color.
fn read_color(value: &Value, truecolor: bool) -> Option<Color> {
    match value {
        Value::Integer(i) => u8::try_from(*i).ok().map(Indexed),
        Value::Number(n) => (0..=255).find(|i| f64::from(*i) == *n).map(Indexed),
        Value::String(s) => {
            let color = Color::from_hex(&s.to_string_lossy())?;
            Some(if truecolor {
                color
            } else {
                Indexed(color.indexed())
            })
        }
        _ => None,
    }
}

fn show(value: &Value) -> String {
    match value {
        Value::String(s) => format!("{:?}", s.to_string_lossy()),
        Value::Integer(i) => i.to_string(),
        Value::Number(n) => n.to_string(),
        Value::Boolean(b) => b.to_string(),
        other => other.type_name().to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Run an init.lua-style source against a fresh VM with `ttymap`
    /// pre-pass installed (no plugin API), then read config back.
    /// Mirrors what the tests exercised before the unified bootstrap.
    fn run(source: &str) -> (Config, KeybindingOverrides) {
        crate::runtimepath::ensure_runtime_path_for_tests();
        let lua = crate::new_lua();
        let defaults = Config::default();
        let keymap_state = install_ttymap_global(&lua, &defaults).expect("install ttymap");
        if let Err(e) = lua.load(source).set_name("test").exec() {
            log::warn!("init.lua test source failed: {}", e);
        }
        let cfg = read_back(&lua, &defaults).expect("read_back");
        let km = keymap_state.borrow().clone();
        (cfg, km)
    }

    #[test]
    fn empty_init_returns_defaults() {
        let (cfg, km) = run("");
        let d = Config::default();
        assert_eq!(cfg.engine.render.style, d.engine.render.style);
        assert_eq!(cfg.engine.cache.memory_tiles, d.engine.cache.memory_tiles);
        assert!(km.is_empty());
    }

    #[test]
    fn opt_render_style_overrides_default() {
        let (cfg, _) = run(r#"ttymap.opt.render.style = "bright""#);
        assert_eq!(cfg.engine.render.style, "bright");
    }

    #[test]
    fn opt_tile_source_overrides_default() {
        let (cfg, _) = run(r#"ttymap.opt.tile.source = "openfreemap""#);
        assert_eq!(cfg.engine.tile.source, TileSource::OpenFreeMap);
    }

    #[test]
    fn opt_tile_source_unknown_falls_back_to_default() {
        let (cfg, _) = run(r#"ttymap.opt.tile.source = "nope""#);
        assert_eq!(cfg.engine.tile.source, TileSource::DEFAULT);
    }

    #[test]
    fn opt_tile_source_removed_falls_back_and_tells_the_user() {
        let (cfg, _) = run(r#"ttymap.opt.tile.source = "mapscii""#);
        assert_eq!(cfg.engine.tile.source, TileSource::DEFAULT);
        let (_, problems) = read_opt_problems(r#"ttymap.opt.tile.source = "mapscii""#);
        assert_eq!(
            problems,
            [r#"ttymap.opt.tile.source: "mapscii" removed; using openfreemap"#]
        );
        let (_, problems) = read_opt_problems(r#"ttymap.opt.tile.source = "openfreemap""#);
        assert!(problems.is_empty());
    }

    #[test]
    fn opt_runtime_engine_command_is_a_list_of_words() {
        let (cfg, _) = run(
            r#"ttymap.opt.runtime.engine_command = { "ssh", "-T", "far", "ttymap", "engine-worker" }"#,
        );
        assert_eq!(
            cfg.runtime.engine_command.as_deref(),
            Some(&["ssh", "-T", "far", "ttymap", "engine-worker"].map(String::from)[..])
        );
        let (cfg, _) = run("");
        assert_eq!(cfg.runtime.engine_command, None);
        let (_, problems) = read_opt_problems("");
        assert!(problems.is_empty(), "{problems:?}");
    }

    #[test]
    fn opt_runtime_engine_command_of_another_shape_is_named_and_not_used() {
        for value in [
            r#""ssh far ttymap engine-worker""#,
            "{}",
            r#"{ "ssh", 3 }"#,
            r#"{ "ssh", cmd = "x" }"#,
        ] {
            let source = format!("ttymap.opt.runtime.engine_command = {value}");
            let (cfg, _) = run(&source);
            assert_eq!(cfg.runtime.engine_command, None, "{source}");
            let (_, problems) = read_opt_problems(&source);
            assert_eq!(problems.len(), 1, "{source}: {problems:?}");
            assert!(
                problems[0]
                    .starts_with("ttymap.opt.runtime.engine_command: expected a list of words"),
                "{problems:?}"
            );
        }
    }

    #[test]
    fn opt_cache_memory_tiles_overrides_default() {
        let (cfg, _) = run(r#"ttymap.opt.cache.memory_tiles = 1024"#);
        assert_eq!(cfg.engine.cache.memory_tiles, 1024);
    }

    #[test]
    fn opt_cache_disk_mb_overrides_default() {
        let (cfg, _) = run(r#"ttymap.opt.cache.disk_mb = 64"#);
        assert_eq!(cfg.engine.cache.disk_mb, 64);
    }

    #[test]
    fn opt_cache_memory_mb_overrides_default() {
        let (cfg, _) = run(r#"ttymap.opt.cache.memory_mb = 128"#);
        assert_eq!(cfg.engine.cache.memory_mb, 128);
        assert_eq!(
            cfg.engine.cache.memory_tiles,
            Config::default().engine.cache.memory_tiles
        );
    }

    #[test]
    fn opt_map_zoom_optional_can_be_set() {
        let (cfg, _) = run(r#"ttymap.opt.map.zoom = 10"#);
        assert_eq!(cfg.map.zoom, Some(10.0));
    }

    #[test]
    fn keymap_set_with_string_records_single_binding() {
        let (_, km) = run(r#"ttymap.keymap.set("zoom_in", "i")"#);
        assert_eq!(
            km.get("zoom_in").map(|v| v.as_slice()),
            Some(&["i".to_string()][..])
        );
    }

    #[test]
    fn keymap_set_with_table_records_array() {
        let (_, km) = run(r#"ttymap.keymap.set("quit", { "Q", "C-q" })"#);
        assert_eq!(
            km.get("quit").map(|v| v.as_slice()),
            Some(&["Q".to_string(), "C-q".to_string()][..])
        );
    }

    #[test]
    fn keymap_del_unbinds() {
        let src = r#"
            ttymap.keymap.set("zoom_in", "i")
            ttymap.keymap.del("zoom_in")
            ttymap.keymap.del("help")
        "#;
        let (_, km) = run(src);
        assert_eq!(km.get("zoom_in"), Some(&Vec::new()));
        assert_eq!(km.get("help"), Some(&Vec::new()));
    }

    #[test]
    fn keymap_set_rejects_what_it_cannot_parse() {
        let lua = Lua::new();
        install_ttymap_global(&lua, &Config::default()).expect("install ttymap");
        let err = lua
            .load(r#"ttymap.keymap.set("zoom_in", { "i", "Ctrl-i" })"#)
            .exec()
            .expect_err("bad key")
            .to_string();
        assert!(err.contains(r#"can't parse key "Ctrl-i""#), "{err}");
    }

    #[test]
    fn type_error_on_opt_field_falls_back_to_default() {
        // Setting a string where an int is expected — must not crash;
        // the field stays at its default.
        let src = r#"ttymap.opt.cache.memory_tiles = "lots""#;
        let (cfg, _) = run(src);
        assert_eq!(
            cfg.engine.cache.memory_tiles,
            Config::default().engine.cache.memory_tiles
        );
    }

    #[test]
    fn a_number_ttymap_cannot_use_is_named_and_the_default_kept() {
        let default = Config::default().engine.cache.memory_mb;
        for (value, problem) in [
            ("256.5", "expected a whole number, 0 or more, got 256.5"),
            (
                r#""lots""#,
                r#"expected a whole number, 0 or more, got "lots""#,
            ),
            ("-1", "expected a whole number, 0 or more, got -1"),
        ] {
            let source = format!("ttymap.opt.cache.memory_mb = {value}");
            let (cfg, _) = run(&source);
            assert_eq!(cfg.engine.cache.memory_mb, default, "{source}");
            let (_, problems) = read_opt_problems(&source);
            assert_eq!(
                problems,
                vec![format!("ttymap.opt.cache.memory_mb: {problem}")],
                "{source}"
            );
        }
        let (_, problems) =
            read_opt_problems("ttymap.opt.runtime.window_width = 70000; ttymap.opt.map.zoom = {}");
        assert_eq!(
            problems,
            vec![
                "ttymap.opt.map.zoom: expected a number, got table",
                "ttymap.opt.runtime.window_width: expected a whole number from 0 to 65535, got 70000",
            ]
        );
    }

    #[test]
    fn a_number_ttymap_can_use_says_nothing() {
        for (source, memory_mb) in [
            ("ttymap.opt.cache.memory_mb = 256", 256),
            ("ttymap.opt.cache.memory_mb = 256.0", 256),
        ] {
            let (cfg, _) = run(source);
            assert_eq!(cfg.engine.cache.memory_mb, memory_mb, "{source}");
            let (_, problems) = read_opt_problems(source);
            assert!(problems.is_empty(), "{source}: {problems:?}");
        }
        let (_, problems) =
            read_opt_problems("ttymap.opt.map.lat = nil; ttymap.opt.map.zoom = nil");
        assert!(problems.is_empty(), "{problems:?}");
    }

    #[test]
    fn a_boolean_or_string_of_another_type_is_named_and_the_default_kept() {
        let d = Config::default();
        for (source, problem) in [
            (
                r#"ttymap.opt.render.terrain = "no""#,
                r#"ttymap.opt.render.terrain: expected true or false, got "no""#,
            ),
            (
                "ttymap.opt.render.blocks = 0",
                "ttymap.opt.render.blocks: expected true or false, got 0",
            ),
            (
                "ttymap.opt.render.stars = {}",
                "ttymap.opt.render.stars: expected true or false, got table",
            ),
            (
                r#"ttymap.opt.cache.tiles = "false""#,
                r#"ttymap.opt.cache.tiles: expected true or false, got "false""#,
            ),
            (
                "ttymap.opt.runtime.show_ui = 1",
                "ttymap.opt.runtime.show_ui: expected true or false, got 1",
            ),
            (
                "ttymap.opt.render.style = 5",
                "ttymap.opt.render.style: expected a string, got 5",
            ),
            (
                "ttymap.opt.render.language = true",
                "ttymap.opt.render.language: expected a string, got true",
            ),
            (
                "ttymap.opt.tile.source = 1",
                "ttymap.opt.tile.source: expected a string, got 1",
            ),
        ] {
            let (cfg, _) = run(source);
            let r = &cfg.engine.render;
            assert_eq!(
                (
                    r.terrain,
                    r.blocks,
                    r.stars,
                    r.style.as_str(),
                    r.language.as_str()
                ),
                (
                    d.engine.render.terrain,
                    d.engine.render.blocks,
                    d.engine.render.stars,
                    d.engine.render.style.as_str(),
                    d.engine.render.language.as_str()
                ),
                "{source}"
            );
            assert_eq!(
                (cfg.engine.cache.tiles, cfg.runtime.show_ui),
                (d.engine.cache.tiles, d.runtime.show_ui),
                "{source}"
            );
            assert_eq!(cfg.engine.tile.source, d.engine.tile.source, "{source}");
            let (_, problems) = read_opt_problems(source);
            assert_eq!(problems, [problem], "{source}");
        }
    }

    #[test]
    fn a_boolean_or_string_set_to_nil_keeps_the_default_and_says_nothing() {
        let source = "
            ttymap.opt.render.terrain = nil; ttymap.opt.render.blocks = nil
            ttymap.opt.render.stars = nil; ttymap.opt.cache.tiles = nil
            ttymap.opt.runtime.show_ui = nil; ttymap.opt.render.style = nil
            ttymap.opt.render.language = nil; ttymap.opt.tile.source = nil
        ";
        let (cfg, _) = run(source);
        let d = Config::default();
        assert_eq!(cfg.engine.render.terrain, d.engine.render.terrain);
        assert_eq!(cfg.engine.render.blocks, d.engine.render.blocks);
        assert_eq!(cfg.engine.render.stars, d.engine.render.stars);
        assert_eq!(cfg.engine.cache.tiles, d.engine.cache.tiles);
        assert_eq!(cfg.runtime.show_ui, d.runtime.show_ui);
        assert_eq!(cfg.engine.render.style, d.engine.render.style);
        assert_eq!(cfg.engine.render.language, d.engine.render.language);
        assert_eq!(cfg.engine.tile.source, d.engine.tile.source);
        let (_, problems) = read_opt_problems(source);
        assert!(problems.is_empty(), "{problems:?}");
    }

    #[test]
    fn documented_booleans_and_strings_say_nothing() {
        let source = r#"
            ttymap.opt.render.terrain = false; ttymap.opt.render.blocks = false
            ttymap.opt.render.stars = false; ttymap.opt.cache.tiles = false
            ttymap.opt.runtime.show_ui = false; ttymap.opt.render.style = "bright"
            ttymap.opt.render.language = "ja"; ttymap.opt.tile.source = "openfreemap"
            ttymap.opt.render.sky = "evening"; ttymap.opt.render.truecolor = false
        "#;
        let (cfg, _) = run(source);
        let r = &cfg.engine.render;
        assert!(!r.terrain && !r.blocks && !r.stars);
        assert!(!cfg.engine.cache.tiles && !cfg.runtime.show_ui);
        assert_eq!((r.style.as_str(), r.language.as_str()), ("bright", "ja"));
        let (_, problems) = read_opt_problems(source);
        assert!(problems.is_empty(), "{problems:?}");
    }

    #[test]
    fn every_option_seeded_in_opt_is_read_from_a_list_or_on_its_own() {
        let lua = Lua::new();
        let mut d = Config::default();
        d.map.lat = Some(0.0);
        d.map.lon = Some(0.0);
        d.map.zoom = Some(1.0);
        d.runtime.engine_command = Some(vec!["x".into()]);
        let opt = build_opt_table(&lua, &d).expect("opt");
        let on_their_own = ["render.sky", "runtime.engine_command"];
        for (table, t) in opt.pairs::<String, Table>().flatten() {
            for (key, _) in t.pairs::<String, Value>().flatten() {
                let name = format!("{table}.{key}");
                assert!(
                    OPTIONS.iter().any(|(t, k, _)| format!("{t}.{k}") == name)
                        || on_their_own.contains(&name.as_str()),
                    "ttymap.opt.{name} is in no list"
                );
            }
        }
    }

    #[test]
    fn programmatic_config_works_in_lua() {
        // Conditional / computed values — the killer feature over TOML.
        let src = r#"
            local heavy = true
            ttymap.opt.cache.memory_tiles = heavy and 2048 or 256
        "#;
        let (cfg, _) = run(src);
        assert_eq!(cfg.engine.cache.memory_tiles, 2048);
    }

    #[test]
    fn opt_runtime_poll_timeout_overrides_default() {
        let (cfg, _) = run(r#"ttymap.opt.runtime.poll_timeout_ms = 33"#);
        assert_eq!(cfg.runtime.poll_timeout_ms, 33);
    }

    #[test]
    fn opt_runtime_overlay_redraw_overrides_default() {
        let (cfg, _) = run(r#"ttymap.opt.runtime.overlay_redraw_ms = 200"#);
        assert_eq!(cfg.runtime.overlay_redraw_ms, 200);
    }

    #[test]
    fn opt_render_terrain_defaults_on_and_turns_off() {
        let (cfg, _) = run("");
        assert!(cfg.engine.render.terrain);
        let (cfg, _) = run(r#"ttymap.opt.render.terrain = false"#);
        assert!(!cfg.engine.render.terrain);
    }

    #[test]
    fn opt_render_cell_aspect_defaults_to_asking_the_terminal() {
        let (cfg, _) = run("");
        assert_eq!(cfg.map.cell_aspect, None);
        let (cfg, _) = run("ttymap.opt.render.cell_aspect = 2.25");
        assert_eq!(cfg.map.cell_aspect, Some(2.25));
    }

    #[test]
    fn opt_runtime_show_ui_overrides_default() {
        let (cfg, _) = run(r#"ttymap.opt.runtime.show_ui = false"#);
        assert!(!cfg.runtime.show_ui);
    }

    fn colors(source: &str) -> (ColorOverrides, Vec<String>) {
        crate::runtimepath::ensure_runtime_path_for_tests();
        let lua = crate::new_lua();
        install_ttymap_global(&lua, &Config::default()).expect("install ttymap");
        lua.load(source).exec().expect("exec");
        read_colors(&lua, false)
    }

    fn read_opt_problems(source: &str) -> (ColorOverrides, Vec<String>) {
        let (render, problems) = read_render(source);
        (render.colors, problems)
    }

    fn read_render(source: &str) -> (RenderConfig, Vec<String>) {
        crate::runtimepath::ensure_runtime_path_for_tests();
        let lua = crate::new_lua();
        install_ttymap_global(&lua, &Config::default()).expect("install ttymap");
        lua.load(source).exec().expect("exec");
        let mut render = RenderConfig::default();
        let problems = read_problems(&lua, &mut render);
        (render, problems)
    }

    fn overrides(entries: &[(&str, u8)]) -> ColorOverrides {
        let mut colors = ColorOverrides::default();
        for (name, color) in entries {
            assert!(colors.set(name, Indexed(*color)));
        }
        colors.without_truecolor()
    }

    #[test]
    fn opt_render_sky_follows_the_clock_holds_a_time_or_is_off() {
        for (source, sky) in [
            ("", Sky::Clock),
            ("ttymap.opt.render.sky = true", Sky::Clock),
            ("ttymap.opt.render.sky = false", Sky::Off),
            (
                r#"ttymap.opt.render.sky = "18:30""#,
                Sky::SolarTime(18 * 60 + 30),
            ),
            (
                r#"ttymap.opt.render.sky = "5:07""#,
                Sky::SolarTime(5 * 60 + 7),
            ),
            (
                r#"ttymap.opt.render.sky = "evening""#,
                Sky::Look(SkyTime::Evening),
            ),
        ] {
            let (render, problems) = read_render(source);
            assert_eq!((render.sky, problems), (sky, vec![]), "{source}");
        }
    }

    #[test]
    fn a_bad_sky_is_named_and_the_clock_kept() {
        for source in [
            r#"ttymap.opt.render.sky = "25:00""#,
            r#"ttymap.opt.render.sky = "dusk""#,
            "ttymap.opt.render.sky = 18",
        ] {
            let (render, problems) = read_render(source);
            assert_eq!(render.sky, Sky::Clock, "{source}");
            assert_eq!(problems.len(), 1, "{source}");
            assert!(
                problems[0].starts_with("ttymap.opt.render.sky: expected"),
                "{problems:?}"
            );
        }
    }

    #[test]
    fn opt_colors_takes_indices_and_hex() {
        let expected = overrides(&[("water", 117), ("road_motorway", 67), ("text", 255)]);
        for source in [
            r##"ttymap.opt.colors = { water = "#90daee", road_motorway = 67, text = 255.0 }"##,
            r##"local c = ttymap.opt.colors; c.water = "#90daee"; c.road_motorway = 67; c.text = 255"##,
        ] {
            assert_eq!(colors(source), (expected.clone(), vec![]), "{source}");
        }
    }

    #[test]
    fn opt_colors_hex_is_24_bit_where_the_terminal_draws_it() {
        let rgb = Color::Rgb([0x90, 0xda, 0xee]);
        for (source, colorterm, wt_session, water) in [
            ("", Some("truecolor"), false, rgb),
            ("", Some("24bit"), false, rgb),
            ("", None, false, Indexed(117)),
            ("", Some(""), false, Indexed(117)),
            ("", Some("yes"), false, Indexed(117)),
            ("", None, true, rgb),
            (
                "ttymap.opt.render.truecolor = false",
                Some("truecolor"),
                false,
                Indexed(117),
            ),
            (
                "ttymap.opt.render.truecolor = false",
                None,
                true,
                Indexed(117),
            ),
            ("ttymap.opt.render.truecolor = true", None, false, rgb),
        ] {
            crate::runtimepath::ensure_runtime_path_for_tests();
            let lua = crate::new_lua();
            install_ttymap_global(&lua, &Config::default()).expect("install ttymap");
            lua.load(source).exec().expect("exec");
            lua.load(r##"ttymap.opt.colors = { water = "#90daee", park = 2 }"##)
                .exec()
                .expect("exec");
            let (colors, problems) = read_colors(&lua, draws_truecolor(colorterm, wt_session));
            let mut expected = ColorOverrides::default();
            expected.set("water", water);
            expected.set("park", Indexed(2));
            let expected = if water == rgb {
                expected
            } else {
                expected.without_truecolor()
            };
            assert_eq!(
                (colors, problems),
                (expected, vec![]),
                "{source} {colorterm:?} {wt_session}"
            );
        }
        let (colors, problems) = colors(
            r##"ttymap.opt.render.truecolor = "yes"; ttymap.opt.colors = { water = "#90daee" }"##,
        );
        assert_eq!(
            (colors, problems),
            (
                overrides(&[("water", 117)]),
                vec![
                    "ttymap.opt.render.truecolor: expected true, false or nil, got string"
                        .to_string()
                ]
            )
        );
    }

    #[test]
    fn opt_windows_with_an_unknown_place_is_a_problem() {
        let (_, problems) = read_opt_problems(
            r#"ttymap.opt.windows = { wiki = "left", quake = "middle", aircraft = 3 }"#,
        );
        assert_eq!(
            problems,
            [
                "ttymap.opt.windows.aircraft: unknown place integer (expected left, right, center)",
                r#"ttymap.opt.windows.quake: unknown place "middle" (expected left, right, center)"#,
            ]
        );
        let (_, problems) = read_opt_problems(r#"ttymap.opt.windows = "left""#);
        assert_eq!(
            problems,
            ["ttymap.opt.windows: expected a table, got string"]
        );
    }

    #[test]
    fn opt_windows_with_a_wrong_size_is_a_problem() {
        let (_, problems) = read_opt_problems(
            r#"ttymap.opt.windows = {
                wiki = { place = "right", width = 60, height = 30 },
                quake = { place = "top", width = "wide", height = -1, size = 3 },
            }"#,
        );
        assert_eq!(
            problems,
            [
                r#"ttymap.opt.windows.quake.height must be 1 or more, got -1"#,
                r#"ttymap.opt.windows.quake.place: unknown place "top" (expected left, right, center)"#,
                r#"ttymap.opt.windows.quake.width must be a number, got string"#,
                r#"ttymap.opt.windows.quake: unknown field "size" (place, width, height)"#,
            ]
        );
    }

    #[test]
    fn opt_colors_unset_is_not_a_problem() {
        for source in ["", "ttymap.opt.colors = {}", "ttymap.opt.colors = nil"] {
            let none = ColorOverrides::default().without_truecolor();
            assert_eq!(colors(source), (none, vec![]), "{source}");
        }
    }

    #[test]
    fn opt_colors_bad_entries_are_named_and_the_rest_apply() {
        for (bad, problem) in [
            ("watr = 1", "ttymap.opt.colors: no color \"watr\""),
            ("[1] = 5", "ttymap.opt.colors: no color \"1\""),
            ("watr = 'x'", "ttymap.opt.colors: no color \"watr\""),
            ("[{}] = 5", "ttymap.opt.colors: no color \"table\""),
            ("water = -1", "ttymap.opt.colors.water: bad value -1"),
            ("water = 256", "ttymap.opt.colors.water: bad value 256"),
            ("water = 1.5", "ttymap.opt.colors.water: bad value 1.5"),
            (
                "water = 'blue'",
                "ttymap.opt.colors.water: bad value \"blue\"",
            ),
            ("water = '69'", "ttymap.opt.colors.water: bad value \"69\""),
            (
                "water = '#12'",
                "ttymap.opt.colors.water: bad value \"#12\"",
            ),
            (
                "water = '\\xff'",
                "ttymap.opt.colors.water: bad value \"\u{fffd}\"",
            ),
            ("water = true", "ttymap.opt.colors.water: bad value true"),
            ("water = {}", "ttymap.opt.colors.water: bad value table"),
        ] {
            assert_eq!(
                colors(&format!("ttymap.opt.colors = {{ park = 2, {bad} }}")),
                (overrides(&[("park", 2)]), vec![problem.to_string()]),
                "{bad}"
            );
        }
        let (_, problems) = colors("ttymap.opt.colors = { b = 1, a = 1, water = 'x' }");
        assert_eq!(problems.len(), 3);
        assert!(problems.is_sorted());
    }

    #[test]
    fn opt_colors_that_is_no_table_is_a_problem() {
        assert_eq!(
            colors("ttymap.opt.colors = 'red'"),
            (
                ColorOverrides::default().without_truecolor(),
                vec!["ttymap.opt.colors: expected a table, got string".to_string()]
            )
        );
    }

    #[test]
    fn opt_windows_takes_a_place_without_being_created_first() {
        crate::runtimepath::ensure_runtime_path_for_tests();
        let lua = crate::new_lua();
        install_ttymap_global(&lua, &Config::default()).expect("install ttymap");
        lua.load(r#"ttymap.opt.windows.wiki = "right""#)
            .exec()
            .expect("opt.windows starts as a table");
    }

    #[test]
    fn config_only_keeps_opts_set_after_requiring_a_plugin() {
        crate::runtimepath::ensure_runtime_path_for_tests();
        let defaults = Config::default();
        let lua = config_only_lua(&defaults).expect("config-only lua");
        lua.load(
            r#"
            require("plugin.compass").needle = 196
            ttymap.opt.render.style = "bright"
            "#,
        )
        .exec()
        .expect("init.lua runs");
        let cfg = read_back(&lua, &defaults).expect("read_back");
        assert_eq!(cfg.engine.render.style, "bright");
    }

    #[test]
    fn pack_setup_is_harmless_in_config_only_mode() {
        let (cfg, _) = run(r#"
            require("ttymap.pack").setup({ "o/r" })
            ttymap.opt.render.style = "bright"
            "#);
        assert_eq!(cfg.engine.render.style, "bright");
    }
}
