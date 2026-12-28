//! Builder for the runtime `ttymap` Lua global — the API surface every
//! plugin script reaches into.
//!
//! `ttymap` is a Lua **table** whose fields are namespaces: tables of
//! functions called with a dot ([`ns`]). Each namespace owns the slice of
//! state its methods need; nothing forces every plugin's call to walk
//! a kitchen-sink struct. Adding a new domain (orbit propagation,
//! logging, scheduling, …) is one new namespace, no churn on existing
//! ones.
//!
//! Submodules: one per Lua namespace (`ttymap.<X>`).
//! - [`http`], [`json`], [`process`], [`sgp4`] — top-level namespaces
//! - [`map`] — `ttymap.map` (`HostMap`)
//! - [`draw`] — no namespace: the per-frame `frame` table handed to
//!   `on_tick` callbacks (`make_map_table`, wrapping the host-side
//!   [`crate::MapApi`])
//! - `log`, `tile` — host-state namespaces
//! - `keymap` — `ttymap.keymap.list()` (`set` / `del` come from `init_lua`)
//! - `imperative` — `ttymap.{window,palette,frame,ctl}`, `on_tick`, `now`
//! - `register` — setup-time `ttymap.register_*` / `on_event` capture
//!
//! Surface today:
//!
//! ```text
//! ttymap.http.fetch(url) -> Job          background HTTP GET (UTF-8 body;
//!                                            opts `json = true` → decoded
//!                                            table, built across frames).
//!                                            Job: :try_take() -> body, err
//!                                            polls (nil, nil in flight;
//!                                            nil, err on failure); :cancel()
//!                                            disposes (idempotent — buffered
//!                                            outcome becomes unreachable from
//!                                            try_take after cancel).
//! ttymap.http.fetch_cached(url, ttl) -> Job  disk-cached GET; on HTTP
//!                                            error falls back to the
//!                                            stale on-disk copy if any,
//!                                            and try_take's third value
//!                                            says so; { cache_only = true }
//!                                            never asks the network
//! ttymap.http.url_encode(s) -> string    RFC 3986 query encoding
//! ttymap.map.camera() -> table          latest {lon, lat, zoom, heading,
//!                                            pitch, mode}, refreshed per redraw
//! ttymap.map.set_camera(table)          change any of those fields in one
//!                                            dispatch (fire-and-forget)
//! ttymap.map.fly(target[, opts])        fly there; opts: duration,
//!                                            on_done, on_cancel
//! ttymap.map.follow([opts]) -> Follower  hold the camera, set each tick:
//!                                            :set(table), :stop(), :active();
//!                                            opts: on_cancel
//! ttymap.json.parse(s) -> value | nil, err  JSON → Lua tables
//! ttymap.json.stringify(value) -> string Lua → JSON (mixed-key tables /
//!                                            function / userdata → error;
//!                                            NaN / Infinity → null;
//!                                            empty `{}` → empty object)
//! ttymap.process.spawn(argv [, opts]) -> Job  run a program in the
//!                                            background, no shell. Job:
//!                                            :try_take() -> result, err polls
//!                                            (nil, nil while running; result
//!                                            is { code, stdout, stderr });
//!                                            :cancel() stops it. opts: `cwd`,
//!                                            `env` (false removes a variable)
//! ttymap.process.open(argv [, opts]) -> Connection  run a program and
//!                                            keep it open. Connection:
//!                                            :try_take() -> line, err polls
//!                                            its stdout a line at a time
//!                                            (nil, nil when none waits; nil,
//!                                            err once it has ended);
//!                                            :send(line) queues a line for its
//!                                            stdin; :close() stops it
//! ttymap.sgp4.parse_tle(text) -> handle  parse a TLE for SGP4 propagation
//! ttymap.sgp4.parse_tles(text) -> array  parse a multi-TLE block (groups)
//! ttymap.sgp4.propagate(h[, t]) -> table propagate a handle to unix time t
//! ttymap.sgp4.propagate_batch(hs[, t])   batch propagate (Starlink-scale)
//! ttymap.tile.attribution() -> string?   active tile provider's attribution
//! ttymap.world.elevation / roof / wall / place  the ground, buildings,
//!   / waterway                               waterways and place names
//!                                            the latest frame loaded
//! ttymap.keymap.list() -> list              every key: {id, keys, label, builtin}
//! ttymap.version                            workspace version string (e.g. "0.2.0")
//! ttymap.scripted() -> bool                 started with -c, --no-ui, --headless,
//!                                            --record or --listen, or in
//!                                            `ttymap test`
//! ttymap.data_dir                           per-user data directory (string),
//!                                            nil when none could be resolved
//! ttymap.config_dir                         per-user runtime layer, likewise
//! ttymap.log.info(msg) / :warn(msg) / :error(msg)
//!                                            forward to host log at
//!                                            target `lua`
//! ttymap.storage.open(ns) -> Store           per-namespace persistent KV
//! ttymap.areas.*                              saved areas for use offline
//!                                            under XDG data dir; values
//!                                            are JSON-encoded via the same
//!                                            `lua_to_json` rules as
//!                                            `ttymap.json.stringify`.
//!                                            Store: :get(k, default) -> v,
//!                                            :set(k, v), :delete(k).
//!                                            Atomic write (temp + rename);
//!                                            corrupt / missing files
//!                                            return `default`. Namespace
//!                                            and key match `[A-Za-z0-9_-]+`.
//! ttymap.window.open(spec) -> Handle    push a focused window
//!                                            (LuaCardComponent) onto
//!                                            the stack; handle:close()
//!                                            pops it (idempotent)
//! ttymap.window.focused() -> table       name and keys of the focused
//!                                            window; empty on the map
//! ttymap.palette.open(spec) -> Handle   push a palette provider
//!                                            onto the stack; handle:close()
//!                                            pops it (idempotent)
//! ttymap.frame.to_ansi() -> string?    latest frame as ANSI bytes,
//!                                            or nil if no frame yet (caller
//!                                            decides where to persist)
//! ttymap.on_tick(callback [, opts]) register a per-frame callback
//!                                            (called with `frame` and `dt`,
//!                                            the seconds since the previous
//!                                            frame); multiple calls per
//!                                            script are stacked.
//!                                            opts.before_map also fires it
//!                                            before the first map frame,
//!                                            where only screen-space text
//!                                            draws
//! ttymap.now() -> number          monotonic clock in seconds
//! ttymap.notify(msg [, opts])               post a transient status message;
//!                                            opts.level is `info` (default) /
//!                                            `warn` / `error`. Lowers to
//!                                            `Op::Publish(Event::Notify)`;
//!                                            the bundled `ttymap.toast`
//!                                            subscriber renders recent
//!                                            entries in a corner.
//! ttymap.on_event("notify", fn)              subscribe to bus events;
//!                                            `notify` payload is
//!                                            `{ message, level }` table.
//! ```
//!
//! `ttymap.map.set_camera(...)` is fire-and-forget from the Lua side;
//! the App drains the ops after each callback. `ttymap.map.camera()` reads a `Mutex<ViewMirror>` the
//! App refreshes on every redraw request, so callers see the latest
//! camera without threading anything through their signatures.
//!
//! `ttymap` is a Neovim-style **single-VM global**: `init.lua`
//! installs `ttymap.opt` / `ttymap.keymap` first; this module then
//! adds `ttymap.http` / `map` / `window` / `register_*` / `notify` /
//! `on_event` to the same table before plugins load. Every plugin
//! sees one unified `ttymap` namespace. A runtime lib with the name
//! of a namespace here (`ttymap.window`, `ttymap.ctl`) adds to that
//! same table and returns it.

pub(crate) mod args;
pub(crate) mod connection;
pub mod ctl;
pub(crate) mod draw;
pub mod http;
pub mod json;
pub mod map;
pub mod process;
pub mod sgp4;

mod areas;
mod imperative;
mod keymap;
mod log;
pub(crate) mod ns;
mod register;
mod storage;
mod tile;
pub(crate) mod world;

use log::HostLog;
use map::HostMap;
use storage::HostStorage;
use tile::HostTile;

use std::sync::{Arc, Mutex};

use mlua::{Lua, Table};

use crate::host::{LuaHostHandles, LuaHostShared, ViewMirror};
use ttymap_engine::geo::LonLat;
use ttymap_engine::map::{Driver, Viewport};
use ttymap_engine::shared::http::HttpClient;
use ttymap_shared::event::{Event, Level};
use ttymap_tui::compositor::op::Op;

// ── Install entry point ─────────────────────────────────────────────

/// `ttymap.clock()`, the world's time, and `ttymap.set_clock{ at, rate }`,
/// which holds it until its handle's `:remove()` or another hold.
fn install_clock(
    lua: &Lua,
    ttymap: &Table,
    ticks: &std::rc::Rc<crate::tick::TickRegistry>,
) -> mlua::Result<()> {
    let ticks_for_clock = std::rc::Rc::clone(ticks);
    ttymap.set(
        "clock",
        lua.create_function(move |_, ()| Ok(ticks_for_clock.clock()))?,
    )?;
    let ticks = std::rc::Rc::clone(ticks);
    ttymap.set(
        "set_clock",
        lua.create_function(move |_, spec: Option<Table>| {
            args::check_opts(spec.as_ref(), "set_clock", &["at", "rate"])?;
            let field = |name: &str| -> mlua::Result<Option<f64>> {
                let v = match &spec {
                    Some(t) => t.get::<Option<f64>>(name)?,
                    None => None,
                };
                match v {
                    Some(v) if !v.is_finite() => Err(mlua::Error::runtime(format!(
                        "set_clock: {name} must be a finite number"
                    ))),
                    v => Ok(v),
                }
            };
            let id = ticks.set_clock(field("at")?, field("rate")?.unwrap_or(1.0));
            let ticks = std::rc::Rc::clone(&ticks);
            Ok(crate::bridge::event_handle::EventHandle::new(
                std::rc::Rc::new(move || ticks.release_clock(id)),
            ))
        })?,
    )
}

/// Extend the `ttymap` global with the plugin runtime API
/// (`http` / `map` / `api` / `register_*` / `notify` / `on_event` …)
/// and return the host handles plugins read view state through.
///
/// The `ttymap` global must already exist — `init.lua`'s pre-pass
/// (see [`crate::init_lua`]) creates it with `opt` / `keymap`
/// before this runs. We add fields to the same table rather than
/// replace it, so `ttymap.opt.*` mutations from `init.lua` survive.
///
/// "Plugin" is a Lua-side concept — a `.lua` file's worth of
/// `register_palette_command` / `register_keybind` / `on_event`
/// calls. The host keeps no per-script slot; each `register_*` call
/// pushes directly into `registry` and returns a handle to Lua. It
/// only charges each callback's time to the plugin that registered it
/// (see [`crate::plugin_stats`]).
pub fn install(
    lua: &Lua,
    shared: Arc<LuaHostShared>,
    ops: ttymap_tui::compositor::op::OpsBuffer,
    bus: std::rc::Rc<ttymap_shared::event::EventBus>,
    ticks: std::rc::Rc<crate::tick::TickRegistry>,
    registry: crate::registrar::LuaRegistryHandle,
    dirs: Option<&ttymap_config::AppDirs>,
) -> mlua::Result<LuaHostHandles> {
    // Fire-and-forget Lua intents (`map.set_camera`,
    // `frame.export`) enqueue `Op::Command(UserCommand::...)` onto
    // `ops`; the App drains and dispatches per iteration alongside
    // every other source. Plugin trust model is nvim-style (anything
    // the user could do, a plugin can also do).
    crate::fault::install(lua, ops.clone());
    let plugins = std::rc::Rc::clone(ticks.plugins());
    let objects = std::rc::Rc::new(std::cell::RefCell::new(crate::objects::Objects::default()));
    let connections = std::rc::Rc::new(connection::Connections::default());
    let view = Arc::new(Mutex::new(ViewMirror {
        viewport: Viewport {
            aspect: 1.0,
            center: LonLat { lon: 0.0, lat: 0.0 },
            zoom: 0.0,
            width: 0,
            height: 0,
            heading: 0.0,
            view3d: None,
            hold: None,
        },
        mode_3d: false,
        driver: Driver::User,
    }));

    let drivers = std::rc::Rc::new(map::Drivers::default());

    let ttymap: Table = match lua.globals().get::<mlua::Value>("ttymap")? {
        mlua::Value::Table(t) => t,
        _ => {
            // No init pre-pass ran (test paths or future callers). Create
            // an empty `ttymap` so the rest of install can proceed.
            let t = lua.create_table()?;
            lua.globals().set("ttymap", t.clone())?;
            t
        }
    };

    // One row per `ttymap.<name>` namespace — adding a domain
    // is one line here. `tests::NAMESPACES` mirrors the list
    // and the coverage test compares the two in both directions, so a
    // namespace added to only one of them fails loudly.
    use ns::Namespace;
    let build = |name: &str| format!("ttymap.{name}");
    let namespaces = [
        (
            "http",
            Namespace::build(
                lua,
                &build("http"),
                http::HostHttp {
                    http: HttpClient::new("lua"),
                    cache_root: dirs.map(|d| d.cache.clone()),
                },
                http::HostHttp::add_methods,
            )?,
        ),
        ("map", {
            let map = Namespace::build(
                lua,
                &build("map"),
                HostMap::new(
                    ops.clone(),
                    view.clone(),
                    objects.clone(),
                    plugins.clone(),
                    drivers.clone(),
                ),
                HostMap::add_methods,
            )?;
            ns::moved(
                lua,
                &map,
                &build("map"),
                &[("jump", "ttymap.map.set_camera{ lon = lon, lat = lat }")],
            )?;
            map
        }),
        (
            "json",
            Namespace::build(
                lua,
                &build("json"),
                json::HostJson,
                json::HostJson::add_methods,
            )?,
        ),
        (
            "process",
            Namespace::build(
                lua,
                &build("process"),
                process::HostProcess::new(connections.clone()),
                process::HostProcess::add_methods,
            )?,
        ),
        (
            "sgp4",
            Namespace::build(
                lua,
                &build("sgp4"),
                sgp4::HostSgp4 {
                    ticks: std::rc::Rc::clone(&ticks),
                },
                sgp4::HostSgp4::add_methods,
            )?,
        ),
        (
            "tile",
            Namespace::build(
                lua,
                &build("tile"),
                HostTile::new(shared.clone()),
                HostTile::add_methods,
            )?,
        ),
        (
            "world",
            Namespace::build(
                lua,
                &build("world"),
                world::HostWorld::new(shared.clone()),
                world::HostWorld::add_methods,
            )?,
        ),
        (
            "log",
            Namespace::build(
                lua,
                &build("log"),
                HostLog::new("lua".to_string()),
                HostLog::add_methods,
            )?,
        ),
    ];
    for (name, table) in namespaces {
        ttymap.set(name, table)?;
    }

    if let Some(host_areas) = areas::HostAreas::new(dirs) {
        ttymap.set(
            "areas",
            Namespace::build(
                lua,
                &build("areas"),
                host_areas,
                areas::HostAreas::add_methods,
            )?,
        )?;
    }

    if let Some(host_storage) = HostStorage::new(dirs) {
        ttymap.set(
            "storage",
            Namespace::build(
                lua,
                &build("storage"),
                host_storage,
                HostStorage::add_methods,
            )?,
        )?;
    } else {
        // No per-user data dir resolved — `open` would have nowhere
        // to write. Plugins probing `ttymap.storage` for nil see
        // "feature unavailable" instead of cryptic ProjectDirs failures.
        ::log::warn!("lua-host: ttymap.storage not installed (no data dir resolved)");
    }

    // Activation surfaces (`register_palette_command` /
    // `register_keybind` / `on_event`) — every call pushes directly
    // into the live `LuaRegistry` (or, for `on_event`, subscribes
    // directly against the bus / tick registry) and returns a
    // Lua-facing handle. No deferred capture, no per-script slot.
    register::install(lua, &ttymap, bus, registry.clone(), plugins)?;
    keymap::install(lua, &ttymap, registry, shared.clone())?;
    ns::Namespace::of(ttymap.get("keymap")?, "ttymap.keymap").guard(lua)?;

    // Imperative primitives (`ttymap.{window,palette,frame,ctl}`) —
    // runtime-time `open` / `to_ansi` / `on_tick` calls a plugin
    // makes from inside its callbacks.
    let ctl = std::rc::Rc::new(ctl::CtlHandlers::default());
    imperative::install(
        lua,
        &ttymap,
        ops.clone(),
        shared.clone(),
        std::rc::Rc::clone(&ticks),
        ctl.clone(),
    )?;
    install_clock(lua, &ttymap, &ticks)?;

    let shared_for_scripted = shared.clone();
    ttymap.set(
        "scripted",
        lua.create_function(move |_, ()| {
            Ok(shared_for_scripted
                .scripted
                .load(std::sync::atomic::Ordering::Relaxed))
        })?,
    )?;

    // ── ttymap.notify ────────────────────────────────────────────────
    //
    // Top-level write surface for transient status messages. Kept as
    // a plain function (not method-style) so callers write
    // `ttymap.notify("ok")` instead of `ttymap.notify:post("ok")` —
    // the call site is the common one. The notification rides the
    // shared `OpsBuffer` as `Op::Publish(Event::Notify {...})`; the
    // App-side dispatcher hands it to `EventBus::publish`, which
    // fans out to whoever subscribed (today: bundled `notify.lua`).
    let ops_for_notify = ops;
    ttymap.set(
        "notify",
        lua.create_function(move |_, (msg, opts): (String, Option<Table>)| {
            args::check_opts(opts.as_ref(), "ttymap.notify", &["level"])?;
            let level = match opts.map(|t| t.get::<Option<String>>("level")).transpose()? {
                None | Some(None) => Level::Info,
                Some(Some(name)) => Level::parse(&name).ok_or_else(|| {
                    args::unknown_value("ttymap.notify: level", &name, Level::NAMES)
                })?,
            };
            ops_for_notify.borrow_mut().push(Op::Publish(Event::Notify {
                message: msg,
                level,
            }));
            Ok(())
        })?,
    )?;

    // ── ttymap.sun ───────────────────────────────────────────────────
    //
    // The subsolar point at unix time `t` (`ttymap.clock()` when nil), by
    // the sums the 3D view lights the earth with.
    let ticks_for_sun = std::rc::Rc::clone(&ticks);
    ttymap.set(
        "sun",
        lua.create_function(move |lua, t: Option<f64>| {
            let t = t.unwrap_or_else(|| ticks_for_sun.clock());
            let at = ttymap_engine::geo::subsolar(t);
            let out = lua.create_table()?;
            out.set("lon", at.lon)?;
            out.set("lat", at.lat)?;
            Ok(out)
        })?,
    )?;

    ttymap.set(
        "read_dir",
        lua.create_function(|lua, path: String| match std::fs::read_dir(&path) {
            Ok(entries) => {
                let mut names: Vec<String> = entries
                    .filter_map(|e| e.ok()?.file_name().into_string().ok())
                    .collect();
                names.sort();
                Ok((Some(lua.create_sequence_from(names)?), None))
            }
            Err(e) => Ok((None, Some(e.to_string()))),
        })?,
    )?;

    // ── ttymap.runtime_path ──────────────────────────────────────────
    //
    // The resolved runtime layer list as a 1-indexed Lua array.
    // Mostly informational on the Lua side today (vm::new_lua
    // already prepends `<layer>/lua/` to package.path for every
    // layer); kept exposed so future Lua libs that need to walk
    // the layer list (alternate searchers, lazy-loaders, etc.)
    // have it available without a Rust round-trip.
    let layers: Vec<String> = crate::runtime_path()
        .iter()
        .map(|p| p.to_string_lossy().into_owned())
        .collect();
    ttymap.set("runtime_path", lua.create_sequence_from(layers)?)?;

    // ── ttymap.version ───────────────────────────────────────────────
    //
    // The workspace version (`version.workspace = true`), so plugins —
    // the bundled help popup today — can show it without a CLI round-trip.
    ttymap.set("version", env!("CARGO_PKG_VERSION"))?;

    ttymap.set("data_dir", dirs.and_then(|d| d.data.to_str()))?;
    ttymap.set("config_dir", dirs.and_then(|d| d.config.to_str()))?;

    Ok(LuaHostHandles {
        view,
        ctl,
        objects,
        drivers,
        connections,
    })
}

#[cfg(test)]
mod tests;
