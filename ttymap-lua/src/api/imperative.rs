//! The imperative primitives a plugin calls from inside its callbacks
//! (palette `invoke`, `register_keybind` callback, `on_tick`):
//!
//! - `ttymap.window.open(spec) -> OpsCloseHandle` — push a focused
//!   [`LuaCardComponent`](crate::bridge::card_component::LuaCardComponent)
//!   onto the compositor stack.
//! - `ttymap.window.focused() -> table` — name and keys of the
//!   focused window.
//! - `ttymap.palette.open(spec) -> OpsCloseHandle` — push a
//!   palette provider (a `PaletteComponent` wrapping a
//!   [`LuaPaletteProvider`](crate::bridge::palette_provider::LuaPaletteProvider))
//!   onto the stack. Returning `{ switch = sub_spec }` from the
//!   provider's `execute` swaps the provider in place (sub-mode
//!   transition, no stacking).
//! - `ttymap.frame.to_ansi() -> string|nil` — return the latest
//!   `MapFrame` rendered as an ANSI string. Producers (today
//!   `export.lua`) decide where / how to persist it.
//! - `ttymap.on_tick(fn [, opts])` — subscribe a per-frame
//!   callback; `opts.before_map` also fires it before the first map
//!   frame, over a `frame` with no map (screen-space text only).
//! - `ttymap.frame.tick_stats([opts]) -> table` — per-subscriber and
//!   whole-fan-out tick cost; with `opts.plugins`, each plugin's cost
//!   per frame too.
//! - `ttymap.now() -> number` — monotonic seconds, for
//!   timing that must not depend on the tick rate.
//! - `ttymap.ctl.handle(method, spec, fn(params, reply))` — answer the
//!   control socket's requests for `method` (see [`super::ctl`]).
//!
//! `ttymap.api`, where these lived before, raises an error naming the
//! new place for one release.

use mlua::{Function, Lua, Table};

use std::rc::Rc;
use std::sync::Arc;

use super::args::check_opts;
use crate::bridge::card_component::LuaCardComponent;
use crate::bridge::ops_close_handle::OpsCloseHandle;
use crate::bridge::palette_provider::LuaPaletteProvider;
use crate::host::LuaHostShared;
use crate::plugin_stats::{Part, PluginReport, PluginStats};
use crate::tick::{TICK_BUDGET, TickRegistry, TickStat};
use ttymap_tui::compositor::op::{Op, OpsBuffer};
use ttymap_tui::compositor::{CardId, Component};
use ttymap_tui::palette::PaletteComponent;

/// Attach these to `ttymap`. Called from
/// [`super::install`] after activation surfaces are registered.
pub(super) fn install(
    lua: &Lua,
    ttymap: &Table,
    ops: OpsBuffer,
    shared: Arc<LuaHostShared>,
    ticks: Rc<TickRegistry>,
    ctl: Rc<super::ctl::CtlHandlers>,
) -> mlua::Result<()> {
    use super::ns::Namespace;
    let plugins = Rc::clone(ticks.plugins());
    let guarded = |name: &str, t: Table| Namespace::of(t, &format!("ttymap.{name}")).guard(lua);
    ttymap.set(
        "ctl",
        guarded(
            "ctl",
            super::ctl::build_ctl_table(lua, ctl, plugins.clone())?,
        )?,
    )?;
    ttymap.set(
        "window",
        guarded(
            "window",
            build_window_table(lua, ops.clone(), shared.clone(), plugins.clone())?,
        )?,
    )?;
    ttymap.set(
        "palette",
        guarded(
            "palette",
            build_palette_table(lua, ops.clone(), shared.clone(), plugins)?,
        )?,
    )?;
    let frame = build_frame_table(lua, ops, shared, ticks)?;
    for key in ["on_tick", "now"] {
        ttymap.set(key, frame.get::<Function>(key)?)?;
        frame.set(key, mlua::Value::Nil)?;
    }
    ttymap.set("frame", guarded("frame", frame)?)?;
    ttymap.set("api", moved_api(lua)?)?;
    Ok(())
}

/// `ttymap.api` for one release: every name under it raises an error
/// that names where it went.
fn moved_api(lua: &Lua) -> mlua::Result<Table> {
    lua.load(
        r#"
local moved = {
    frame = { on_tick = "ttymap.on_tick", now = "ttymap.now",
              to_ansi = "ttymap.frame.to_ansi", tick_stats = "ttymap.frame.tick_stats" },
}
local function gone(path, to)
    error(path .. " is now " .. to .. " (see docs/migrating.md)", 3)
end
return setmetatable({}, { __index = function(_, ns)
    return setmetatable({}, { __index = function(_, key)
        local path = "ttymap.api." .. tostring(ns) .. "." .. tostring(key)
        local to = moved[ns] and moved[ns][key] or ("ttymap." .. tostring(ns) .. "." .. tostring(key))
        gone(path, to)
    end })
end })
"#,
    )
    .set_name("=ttymap.api")
    .eval()
}

fn build_window_table(
    lua: &Lua,
    ops: OpsBuffer,
    shared: Arc<LuaHostShared>,
    plugins: Rc<PluginStats>,
) -> mlua::Result<Table> {
    let window_api = lua.create_table()?;
    window_api.set(
        "open",
        install_open_for(lua, ops, shared.clone(), move |lua, spec| {
            let charge = plugins.charge(&lua, Part::Window);
            Ok(LuaCardComponent::from_spec(lua, spec, "lua")?.charged(Some(charge)))
        })?,
    )?;
    // `focused() -> { name, keys = {{key, label}, …} }`: the focused
    // window, empty on the map. While the palette has focus, what had
    // it before.
    window_api.set(
        "focused",
        lua.create_function(move |lua, ()| {
            let (name, keys) = shared
                .focused_window
                .lock()
                .map(|f| f.clone())
                .unwrap_or_default();
            let rows = lua.create_table()?;
            for (key, label) in keys {
                let row = lua.create_table()?;
                row.set("key", key)?;
                row.set("label", label)?;
                rows.push(row)?;
            }
            let table = lua.create_table()?;
            table.set("name", name)?;
            table.set("keys", rows)?;
            Ok(table)
        })?,
    )?;
    Ok(window_api)
}

fn build_palette_table(
    lua: &Lua,
    ops: OpsBuffer,
    shared: Arc<LuaHostShared>,
    plugins: Rc<PluginStats>,
) -> mlua::Result<Table> {
    let palette_api = lua.create_table()?;
    palette_api.set(
        "open",
        install_open_for(lua, ops, shared, move |lua, spec| {
            let charge = plugins.charge(&lua, Part::Palette);
            let provider = LuaPaletteProvider::from_spec(lua, spec, "lua")?.charged(Some(charge));
            Ok(PaletteComponent::with_provider(Box::new(provider)))
        })?,
    )?;
    Ok(palette_api)
}

/// Build an `open(spec) -> OpsCloseHandle` Lua function: reserve a
/// [`CardId`], build the component from `spec`, enqueue
/// [`Op::Push`], and return a handle that closes that id.
///
/// The id is reserved at the call site so the handle can target this
/// exact component even though the push applies only when the App
/// drains the [`OpsBuffer`] next iteration. `build` receives a clone
/// of the **same** Lua VM that ran `open` (cheap Arc bump): the
/// spec's callbacks capture upvalues in this state, so the
/// component must call back into it.
fn install_open_for<C, F>(
    lua: &Lua,
    ops: OpsBuffer,
    shared: Arc<LuaHostShared>,
    build: F,
) -> mlua::Result<Function>
where
    C: Component + 'static,
    F: Fn(Lua, Table) -> mlua::Result<C> + 'static,
{
    lua.create_function(move |lua, spec: Table| -> mlua::Result<OpsCloseHandle> {
        let id = CardId::next();
        let component = build(lua.clone(), spec)?;
        ops.borrow_mut().push(Op::Push {
            id,
            component: Box::new(component),
        });
        Ok(OpsCloseHandle::new(id, ops.clone(), shared.clone()))
    })
}

fn build_frame_table(
    lua: &Lua,
    _ops: OpsBuffer,
    shared: Arc<LuaHostShared>,
    ticks: Rc<TickRegistry>,
) -> mlua::Result<Table> {
    let frame_api = lua.create_table()?;

    // `to_ansi()` returns the latest [`MapFrame`] rendered as an
    // ANSI string, or `nil` if no frame has arrived yet. Callers
    // (today: bundled `export.lua`) decide where + how to persist
    // it — the host hands over the bytes and gets out of the way.
    let shared_for_ansi = shared;
    frame_api.set(
        "to_ansi",
        lua.create_function(move |_, _: ()| -> mlua::Result<Option<String>> {
            let Ok(slot) = shared_for_ansi.current_frame.lock() else {
                return Ok(None);
            };
            Ok(slot.as_ref().map(|f| f.to_ansi()))
        })?,
    )?;

    // `tick_stats()` returns the per-frame Lua cost: the whole
    // fan-out plus one entry per `on_tick` subscriber, labelled by
    // where its callback was defined, and with `{ plugins = true }`
    // each plugin's cost per frame from every kind of callback. Only on
    // request: info reads the total every frame. Durations are
    // milliseconds.
    let ticks_for_stats = Rc::clone(&ticks);
    frame_api.set(
        "tick_stats",
        lua.create_function(move |lua, opts: Option<Table>| -> mlua::Result<Table> {
            check_opts(opts.as_ref(), "tick_stats", &["plugins"])?;
            let stats = ticks_for_stats.stats();
            let out = lua.create_table()?;
            out.set("budget_ms", TICK_BUDGET.as_secs_f64() * 1000.0)?;
            out.set("total", tick_stat_table(lua, &stats.total)?)?;
            let subs = lua.create_table()?;
            for sub in &stats.subscribers {
                let t = tick_stat_table(lua, &sub.stat)?;
                t.set("label", sub.label.as_str())?;
                subs.push(t)?;
            }
            out.set("subscribers", subs)?;
            if let Some(opts) = opts
                && opts.get::<Option<bool>>("plugins")?.unwrap_or(false)
            {
                let plugins = lua.create_table()?;
                for report in ticks_for_stats.plugins().report() {
                    plugins.push(plugin_table(lua, &report)?)?;
                }
                out.set("plugins", plugins)?;
            }
            Ok(out)
        })?,
    )?;

    let ticks_for_now = Rc::clone(&ticks);
    frame_api.set(
        "now",
        lua.create_function(move |_, _: ()| Ok(ticks_for_now.now_secs()))?,
    )?;

    // `on_tick(fn)` is the only per-frame subscription (`on_event`
    // carries bus events). It subscribes against the [`TickRegistry`]
    // and returns an [`EventHandle`] whose `:remove()` drops it.
    let ticks_for_on_tick = ticks;
    frame_api.set(
        "on_tick",
        lua.create_function(
            move |lua,
                  (callback, opts): (mlua::Function, Option<Table>)|
                  -> mlua::Result<crate::bridge::event_handle::EventHandle> {
                use crate::bridge::event_handle::EventHandle;
                check_opts(opts.as_ref(), "on_tick", &["before_map", "animate"])?;
                let flag = |name: &str| -> mlua::Result<bool> {
                    Ok(match &opts {
                        Some(t) => t.get::<Option<bool>>(name)?.unwrap_or(false),
                        None => false,
                    })
                };
                let tick_opts = crate::tick::TickOpts {
                    before_map: flag("before_map")?,
                    animate: flag("animate")?,
                };
                let key = lua.create_registry_value(callback)?;
                let id = ticks_for_on_tick.subscribe_with(lua.clone(), key, tick_opts);
                let ticks_for_remove = Rc::clone(&ticks_for_on_tick);
                Ok(EventHandle::new(Rc::new(move || {
                    ticks_for_remove.remove(id);
                })))
            },
        )?,
    )?;
    Ok(frame_api)
}

fn plugin_table(lua: &Lua, r: &PluginReport) -> mlua::Result<Table> {
    let t = lua.create_table()?;
    t.set("name", r.name.as_str())?;
    t.set("frames", r.frames)?;
    t.set("mean_ms", r.mean_ms)?;
    t.set("p95_ms", r.p95_ms)?;
    t.set("max_ms", r.max_ms)?;
    t.set("marks", r.marks)?;
    t.set("lines", r.lines)?;
    t.set("models", r.models)?;
    t.set("bytes", r.bytes)?;
    let parts = lua.create_table()?;
    for &(part, ms, calls) in &r.parts {
        let p = lua.create_table()?;
        p.set("ms", ms)?;
        p.set("calls", calls)?;
        parts.set(part.name(), p)?;
    }
    t.set("parts", parts)?;
    Ok(t)
}

fn tick_stat_table(lua: &Lua, stat: &TickStat) -> mlua::Result<Table> {
    let ms = |d: std::time::Duration| d.as_secs_f64() * 1000.0;
    let t = lua.create_table()?;
    t.set("last_ms", ms(stat.last))?;
    t.set("avg_ms", ms(stat.avg))?;
    t.set("max_ms", ms(stat.max))?;
    t.set("calls", stat.calls)?;
    t.set("over_budget", stat.over_budget)?;
    Ok(t)
}
