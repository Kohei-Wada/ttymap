//! `ttymap.map` — Lua bridges for the map surface.
//!
//! Two distinct objects, both surfaced as `map` in Lua:
//!
//! - **[`HostMap`]** — persistent userdata installed as `ttymap.map`
//!   in the global. Mutators (`jump`, `set_camera`) are
//!   fire-and-forget; each enqueues an
//!   [`Op::Command(UserCommand::Map(...))`] onto the shared
//!   [`OpsBuffer`](ttymap_tui::compositor::op::OpsBuffer). `camera()`
//!   reads the latest view from a shared `Arc<Mutex<ViewMirror>>` the
//!   host refreshes through `LuaHandle::sync_view` in
//!   `App::request_map_redraw`.
//! - **[`make_map_table`]** — per-frame Lua table built inside
//!   `Lua::scope` and handed to `on_tick` callbacks as the `map`
//!   parameter. Drawing primitives (`point`, `label`, `text_anchored`,
//!   `polyline`) plus read-only frame state (`camera`,
//!   `area_width`, `show_ui`, `cursor`) plus theme accessors.
//!   `MapApi` carries a
//!   non-`'static` lifetime so we can't use
//!   `Scope::create_userdata_ref_mut`; instead the per-frame table
//!   wraps `scope.create_function` closures over a `RefCell` of the
//!   `MapApi` ref.
//!
//! Both `camera()`s return the same table shape,
//! `{lon, lat, zoom, heading, pitch, mode}`: `ttymap.map.camera()` is
//! the latest camera, the per-frame `frame:camera()` the one the frame
//! on screen was drawn from. Pitch counts from straight down (0) toward
//! the horizon, as web maps do; the engine's own convention is
//! converted here.
//!
//! Color args: `point` / `label` / `polyline` / `text_anchored`
//! accept a theme-aware keyword (`"body"` | `"accent"` |
//! `"accent_alt"` | `"muted"` | `"road"`, or any `ttymap.opt.colors` name),
//! a direct xterm-256 integer index (0..=255) or `"#rrggbb"`.

use super::ns::Methods;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use mlua::{Function, Lua, RegistryKey, Scope, Table, UserData};

use super::args::{self, check_keys, check_opts};
use crate::MapApi;
use crate::host::ViewMirror;
use crate::map_api::Anchor;
use crate::objects::{ObjectColor, Objects};
use crate::plugin_stats::{Charge, Drawn, Part, PluginStats};
use ttymap_engine::geo::LonLat;
use ttymap_engine::ipc::encoded_len;
use ttymap_engine::map::camera::engine_pitch;
use ttymap_engine::map::render::objects::{Model, Object, ObjectOp, Pose};
use ttymap_engine::map::render::overlay::UserMark;
use ttymap_engine::map::render::places::Recent;
use ttymap_engine::map::{Alt, CameraChange, Ended, FlyTo, FollowMouse, LookAt, MapAction, View3d};
use ttymap_engine::theme::{Color, Indexed};
use ttymap_shared::UserCommand;
use ttymap_tui::compositor::op::{Op, OpsBuffer};
use unicode_width::UnicodeWidthStr;

// ── ttymap.map (persistent userdata) ────────────────────────────────

pub(super) struct HostMap {
    /// Shared op buffer the lua subsystem drains every iteration.
    /// Fire-and-forget Lua intents (`jump` / `set_camera`)
    /// enqueue an `Op::Command(UserCommand::Map(...))`; the host treats
    /// them identically to a keymap-driven dispatch.
    ops: OpsBuffer,
    view: Arc<Mutex<ViewMirror>>,
    objects: Rc<RefCell<Objects>>,
    plugins: Rc<PluginStats>,
    drivers: Rc<Drivers>,
    /// The sky `set_sky` set for the session; `None` keeps the option's.
    sky: Cell<Option<ttymap_engine::config::Sky>>,
}

impl HostMap {
    pub(super) fn new(
        ops: OpsBuffer,
        view: Arc<Mutex<ViewMirror>>,
        objects: Rc<RefCell<Objects>>,
        plugins: Rc<PluginStats>,
        drivers: Rc<Drivers>,
    ) -> Self {
        Self {
            ops,
            view,
            objects,
            plugins,
            drivers,
            sky: Cell::new(None),
        }
    }
}

/// Charge the plugin running now, or else the caller, what `op` sends.
fn charge_object(plugins: &PluginStats, lua: &Lua, op: &ObjectOp) {
    let plugin = plugins
        .current()
        .unwrap_or_else(|| plugins.caller(lua, None));
    let (models, marks) = match op {
        ObjectOp::Put {
            object: Object::Marks(marks),
            ..
        } => (0, u32::try_from(marks.len()).unwrap_or(u32::MAX)),
        _ => (1, 0),
    };
    plugins.drew(
        plugin,
        Drawn {
            models,
            marks,
            bytes: u32::try_from(encoded_len(op)).unwrap_or(u32::MAX),
            ..Drawn::default()
        },
    );
}

/// The Lua camera table: `{lon, lat, zoom, heading, pitch, mode, alt,
/// sea, eye, fov, roll}`. Heading is the one drawn, flat or 3D, in
/// `0..360`; pitch that of the 3D view drawn, 0 on the flat map, where
/// the rest are as the keys leave them; `mode_3d` picks `"3d"` over
/// `"2d"`. `alt` is `false` for a camera circling the ground, as
/// `set_camera` takes it.
pub(crate) fn camera_table(
    lua: &Lua,
    center: LonLat,
    zoom: f64,
    heading: f64,
    view3d: Option<View3d>,
    mode_3d: bool,
) -> mlua::Result<Table> {
    let t = lua.create_table()?;
    t.set("lon", center.lon)?;
    t.set("lat", center.lat)?;
    t.set("zoom", zoom)?;
    t.set("heading", heading.rem_euclid(360.0))?;
    t.set("pitch", view3d.map_or(0.0, |v| v.user_pitch()))?;
    t.set("mode", if mode_3d { "3d" } else { "2d" })?;
    let view = view3d.unwrap_or_default();
    match view.alt {
        Some(alt) => t.set("alt", alt.m)?,
        None => t.set("alt", false)?,
    }
    t.set("sea", view.alt.is_some_and(|a| a.sea))?;
    t.set("eye", view.alt.is_some_and(|a| a.eye))?;
    t.set("fov", view.fov)?;
    t.set("roll", view.banked())?;
    Ok(t)
}

/// Read a camera table for `method` (`set_camera` and the like), and
/// its `turn` where `method` takes one. Unknown keys and non-finite
/// numbers are errors, so a typo does not silently keep the old value.
fn camera_change(
    t: &Table,
    method: &str,
    takes_turn: bool,
) -> mlua::Result<(CameraChange, Option<f64>)> {
    let mut change = CameraChange::default();
    let mut turn = None;
    let mut sea = false;
    let mut eye = false;
    for pair in t.pairs::<String, mlua::Value>() {
        let (key, value) = pair?;
        let number = || -> mlua::Result<f64> {
            let n = match &value {
                mlua::Value::Integer(n) => *n as f64,
                mlua::Value::Number(n) => *n,
                other => {
                    return Err(mlua::Error::runtime(format!(
                        "{method}: {key} must be a number, got {}",
                        other.type_name()
                    )));
                }
            };
            if n.is_finite() {
                Ok(n)
            } else {
                Err(mlua::Error::runtime(format!(
                    "{method}: {key} must be finite"
                )))
            }
        };
        match key.as_str() {
            "lon" => change.lon = Some(number()?),
            "lat" => change.lat = Some(args::lat(method, number()?)?),
            "zoom" => change.zoom = Some(number()?),
            "heading" => change.heading = Some(number()?),
            "pitch" => change.pitch = Some(engine_pitch(number()?)),
            "turn" if takes_turn => turn = Some(number()?),
            "alt" if !takes_turn => {
                change.alt = Some(match &value {
                    mlua::Value::Boolean(false) => None,
                    _ => Some(Alt {
                        m: number()?,
                        sea: false,
                        eye: false,
                    }),
                })
            }
            "eye" if !takes_turn => {
                eye = match value {
                    mlua::Value::Boolean(b) => b,
                    other => {
                        return Err(mlua::Error::runtime(format!(
                            "{method}: eye must be a boolean, got {}",
                            other.type_name()
                        )));
                    }
                }
            }
            "sea" if !takes_turn => {
                sea = match value {
                    mlua::Value::Boolean(b) => b,
                    other => {
                        return Err(mlua::Error::runtime(format!(
                            "{method}: sea must be a boolean, got {}",
                            other.type_name()
                        )));
                    }
                }
            }
            "fov" => {
                let fov = number()?;
                if fov <= 0.0 {
                    return Err(mlua::Error::runtime(format!(
                        "{method}: fov must be positive"
                    )));
                }
                change.fov = Some(fov);
            }
            "roll" => change.roll = Some(number()?),
            "look_at" if !takes_turn => change.look_at = Some(Box::new(look_at(&value, method)?)),
            "distance" if !takes_turn => {
                let m = number()?;
                if m <= 0.0 {
                    return Err(mlua::Error::runtime(format!(
                        "{method}: distance must be positive"
                    )));
                }
                change.distance = Some(m);
            }
            "mode" => {
                change.view3d = Some(match &value {
                    mlua::Value::String(s) if s.as_bytes() == b"3d" => true,
                    mlua::Value::String(s) if s.as_bytes() == b"2d" => false,
                    _ => {
                        return Err(mlua::Error::runtime(format!(
                            "{method}: mode must be \"2d\" or \"3d\""
                        )));
                    }
                })
            }
            _ => {
                let more = if takes_turn {
                    ", turn"
                } else {
                    ", alt, sea, eye, distance, look_at"
                };
                return Err(mlua::Error::runtime(format!(
                    "{method}: unknown field {key:?} (lon, lat, zoom, heading, pitch, mode, fov, roll{more})"
                )));
            }
        }
    }
    if change.look_at.is_some() && (change.heading.is_some() || change.pitch.is_some()) {
        return Err(mlua::Error::runtime(format!(
            "{method}: look_at gives the heading and pitch; leave them out"
        )));
    }
    for (flag, name) in [(sea, "sea"), (eye, "eye")] {
        if !flag {
            continue;
        }
        match &mut change.alt {
            Some(Some(alt)) => {
                alt.sea |= sea;
                alt.eye |= eye;
            }
            _ => {
                return Err(mlua::Error::runtime(format!(
                    "{method}: {name} goes with a number alt"
                )));
            }
        }
    }
    Ok((change, turn))
}

/// Ids for flights and followers, unique across Lua VMs since the map
/// knows them by id alone.
static NEXT_DRIVER: AtomicU64 = AtomicU64::new(1);

#[derive(Default)]
struct Entry {
    on_done: Option<RegistryKey>,
    on_cancel: Option<RegistryKey>,
    on_mouse: Option<RegistryKey>,
    /// False once the flight or follower ended.
    live: Option<Rc<Cell<bool>>>,
    charge: Option<Charge>,
}

/// The flights and followers Lua started that still hold, or wait for,
/// the camera, with their callbacks. The host reports how each ended
/// through [`Self::ended`].
#[derive(Default)]
pub struct Drivers {
    lua: RefCell<Option<mlua::WeakLua>>,
    entries: RefCell<HashMap<u64, Entry>>,
}

impl Drivers {
    fn add(&self, lua: &Lua, entry: Entry) -> u64 {
        *self.lua.borrow_mut() = Some(lua.weak());
        let id = NEXT_DRIVER.fetch_add(1, Ordering::Relaxed);
        self.entries.borrow_mut().insert(id, entry);
        id
    }

    /// Hand `mouse` to the follower `id` if it takes the mouse. Returns
    /// whether it did.
    pub fn mouse(&self, id: u64, mouse: FollowMouse) -> bool {
        let lua = self
            .lua
            .borrow()
            .as_ref()
            .and_then(mlua::WeakLua::try_upgrade);
        let Some(lua) = lua else { return false };
        let (f, charge) = {
            let entries = self.entries.borrow();
            let Some(entry) = entries.get(&id) else {
                return false;
            };
            let Some(f) = entry
                .on_mouse
                .as_ref()
                .and_then(|key| lua.registry_value::<Function>(key).ok())
            else {
                return false;
            };
            (f, entry.charge.clone())
        };
        let run = || {
            let t = lua.create_table()?;
            match mouse {
                FollowMouse::Wheel(n) => t.set("wheel", n)?,
                FollowMouse::Drag { turn, tilt } => {
                    t.set("turn", turn)?;
                    t.set("tilt", tilt)?;
                }
            }
            f.call::<()>(t)
        };
        let result = match &charge {
            Some(charge) => charge.run(run),
            None => run(),
        };
        if let Err(e) = result {
            crate::fault::report(&lua, &f, "follower mouse", &e);
        }
        true
    }

    /// Mark the flights and followers in `ended` ended and run their
    /// `on_done` or `on_cancel`. Ids this VM didn't start are skipped.
    pub fn ended(&self, ended: &[(u64, Ended)]) {
        let lua = self
            .lua
            .borrow()
            .as_ref()
            .and_then(mlua::WeakLua::try_upgrade);
        let Some(lua) = lua else { return };
        for &(id, how) in ended {
            let Some(entry) = self.entries.borrow_mut().remove(&id) else {
                continue;
            };
            if let Some(live) = &entry.live {
                live.set(false);
            }
            let callback = match how {
                Ended::Done => entry.on_done,
                Ended::Cancelled => entry.on_cancel,
            };
            let call = |f: Function| match &entry.charge {
                Some(charge) => charge.run(|| f.call::<()>(())),
                None => f.call::<()>(()),
            };
            let Some(f) = callback.and_then(|key| lua.registry_value::<Function>(&key).ok()) else {
                continue;
            };
            if let Err(e) = call(f.clone()) {
                crate::fault::report(&lua, &f, "camera callback", &e);
            }
        }
    }
}

fn callback(lua: &Lua, opts: Option<&Table>, name: &str) -> mlua::Result<Option<RegistryKey>> {
    opts.map(|o| o.get::<Option<Function>>(name))
        .transpose()?
        .flatten()
        .map(|f| lua.create_registry_value(f))
        .transpose()
}

/// A flight or follower Lua started, as its handle sees it.
struct Driver {
    id: u64,
    live: Rc<Cell<bool>>,
    ops: OpsBuffer,
    drivers: Rc<Drivers>,
}

impl Driver {
    fn start(lua: &Lua, this: &HostMap, mut entry: Entry) -> Self {
        let live = Rc::new(Cell::new(true));
        entry.live = Some(live.clone());
        Self {
            id: this.drivers.add(lua, entry),
            live,
            ops: this.ops.clone(),
            drivers: this.drivers.clone(),
        }
    }

    /// Hand the camera back; `on_cancel` doesn't run.
    fn stop(&self) {
        if self.live.replace(false) {
            self.drivers.entries.borrow_mut().remove(&self.id);
            self.ops
                .borrow_mut()
                .push(Op::Command(UserCommand::Map(MapAction::Release(self.id))));
        }
    }
}

/// A `ttymap.map.fly()` handle.
struct Flight(Driver);

impl UserData for Flight {
    fn add_methods<M: mlua::UserDataMethods<Self>>(methods: &mut M) {
        // `flight:stop()` — stop where the camera is; `on_cancel` doesn't run.
        methods.add_method("stop", |_, this, ()| {
            this.0.stop();
            Ok(())
        });
        // `flight:active()` — false once it arrived, was stopped or cancelled.
        methods.add_method("active", |_, this, ()| Ok(this.0.live.get()));
    }
}

/// Read `look_at = { lon =, lat =, alt = }` of a camera table for
/// `method`; `alt` is 0 when left out.
fn look_at(value: &mlua::Value, method: &str) -> mlua::Result<LookAt> {
    let mlua::Value::Table(t) = value else {
        return Err(mlua::Error::runtime(format!(
            "{method}: look_at must be a table, got {}",
            value.type_name()
        )));
    };
    let (mut lon, mut lat, mut alt) = (None, None, 0.0);
    for pair in t.pairs::<String, mlua::Value>() {
        let (key, value) = pair?;
        let n = match value {
            mlua::Value::Integer(n) => n as f64,
            mlua::Value::Number(n) if n.is_finite() => n,
            other => {
                return Err(mlua::Error::runtime(format!(
                    "{method}: look_at.{key} must be a finite number, got {}",
                    other.type_name()
                )));
            }
        };
        match key.as_str() {
            "lon" => lon = Some(n),
            "lat" => lat = Some(args::lat(method, n)?),
            "alt" => alt = n,
            _ => {
                return Err(mlua::Error::runtime(format!(
                    "{method}: unknown field look_at.{key} (lon, lat, alt)"
                )));
            }
        }
    }
    match (lon, lat) {
        (Some(lon), Some(lat)) => Ok(LookAt { lon, lat, alt }),
        _ => Err(mlua::Error::runtime(format!(
            "{method}: look_at needs lon and lat"
        ))),
    }
}

/// A `ttymap.map.follow()` handle.
struct Follower(Driver);

impl UserData for Follower {
    fn add_methods<M: mlua::UserDataMethods<Self>>(methods: &mut M) {
        // `follower:set{lon=, lat=, zoom=, heading=, pitch=, mode=}` —
        // set the camera at once, as `set_camera` does, and hold the
        // axes given. Does nothing once the follower ended.
        methods.add_method("set", |_, this, t: Table| {
            let this = &this.0;
            if !this.live.get() {
                return Ok(());
            }
            let (change, _) = camera_change(&t, "follower:set", false)?;
            this.ops
                .borrow_mut()
                .push(Op::Command(UserCommand::Map(MapAction::Follow {
                    id: this.id,
                    change,
                    release: None,
                })));
            Ok(())
        });
        // `follower:stop()` — hand the camera back; `on_cancel` doesn't run.
        methods.add_method("stop", |_, this, ()| {
            this.0.stop();
            Ok(())
        });
        // `follower:active()` — false once stopped or cancelled.
        methods.add_method("active", |_, this, ()| Ok(this.0.live.get()));
    }
}

impl HostMap {
    pub(crate) fn add_methods(methods: &mut Methods<'_, Self>) {
        // `ttymap.map.camera()` -> `{lon, lat, zoom, heading, pitch, mode, driver}`
        // — the latest camera, refreshed by the host on every redraw
        // request. `mode` turns "2d" as soon as 3D starts easing out,
        // while heading and pitch still follow the easing.
        methods.add_method("camera", |lua, this, _: ()| {
            let m = *this.view.lock().expect("view mutex poisoned");
            let vp = m.viewport;
            let t = camera_table(lua, vp.center, vp.zoom, vp.heading, vp.view3d, m.mode_3d)?;
            t.set(
                "driver",
                match m.driver {
                    ttymap_engine::map::Driver::User => "user",
                    ttymap_engine::map::Driver::Flight => "flight",
                    ttymap_engine::map::Driver::Follow => "follow",
                },
            )?;
            Ok(t)
        });

        // `ttymap.map.set_camera{lon=, lat=, zoom=, heading=, pitch=, mode=}`
        // — change any part of the camera in one dispatch; omitted
        // fields keep their value. Applied at once, except that a
        // `mode` change eases in or out of 3D like the 3 key. Heading
        // turns the flat map and 3D alike; pitch only applies in 3D.
        methods.add_method("set_camera", |_, this, t: Table| {
            let (change, _) = camera_change(&t, "set_camera", false)?;
            this.ops
                .borrow_mut()
                .push(Op::Command(UserCommand::Map(MapAction::SetCamera(change))));
            Ok(())
        });

        // `ttymap.map.fly(target, { duration=, on_done=, on_cancel= }) -> flight`
        // — fly to `target`, shaped like `set_camera`'s table plus
        // `turn` (degrees clockwise, any amount), along a path that
        // zooms out on the way. See `MapState::process_action` for what
        // cancels it. `on_done` runs once it arrives, `on_cancel` if it
        // doesn't, both after the camera moved there. `flight:stop()`
        // stops it where it is without `on_cancel`.
        methods.add_method(
            "fly",
            |lua, this, (target, opts): (Table, Option<Table>)| {
                let (change, turn) = camera_change(&target, "fly", true)?;
                check_opts(opts.as_ref(), "fly", &["duration", "on_done", "on_cancel"])?;
                let duration = opts
                    .as_ref()
                    .map(|o| o.get::<Option<f64>>("duration"))
                    .transpose()?
                    .flatten();
                let entry = Entry {
                    on_done: callback(lua, opts.as_ref(), "on_done")?,
                    on_cancel: callback(lua, opts.as_ref(), "on_cancel")?,
                    on_mouse: None,
                    live: None,
                    charge: Some(this.plugins.charge(lua, Part::Camera)),
                };
                let flight = Driver::start(lua, this, entry);
                this.ops
                    .borrow_mut()
                    .push(Op::Command(UserCommand::Map(MapAction::Fly {
                        id: flight.id,
                        to: FlyTo {
                            change,
                            turn,
                            duration,
                        },
                    })));
                Ok(Flight(flight))
            },
        );

        // `ttymap.map.follow({ on_cancel=, release= }) -> follower` — a
        // handle that takes the camera at once, and whose `:set{}` moves
        // it at once and holds the axes it set, until the user or anyone
        // else moves one of them, or a flight or another follower takes
        // the camera; then the camera takes `release` (a `set_camera`
        // table) before that move, `on_cancel` runs and `:set` does nothing.
        methods.add_method("follow", |lua, this, opts: Option<Table>| {
            check_opts(
                opts.as_ref(),
                "follow",
                &["on_cancel", "on_mouse", "release"],
            )?;
            let release = opts
                .as_ref()
                .map(|o| o.get::<Option<Table>>("release"))
                .transpose()?
                .flatten()
                .map(|t| camera_change(&t, "follow: release", false).map(|(c, _)| Box::new(c)))
                .transpose()?;
            let entry = Entry {
                on_cancel: callback(lua, opts.as_ref(), "on_cancel")?,
                on_mouse: callback(lua, opts.as_ref(), "on_mouse")?,
                charge: Some(this.plugins.charge(lua, Part::Camera)),
                ..Entry::default()
            };
            let follower = Driver::start(lua, this, entry);
            this.ops
                .borrow_mut()
                .push(Op::Command(UserCommand::Map(MapAction::Follow {
                    id: follower.id,
                    change: CameraChange::default(),
                    release,
                })));
            Ok(Follower(follower))
        });

        // `ttymap.map.add_model{ segments =, lon =, lat =, ... }` -> handle
        // — a wireframe the 3D view draws in every frame until
        // `handle:remove()`; `handle:set{...}` moves it.
        methods.add_method("add_model", |lua, this, t: Table| {
            let model = new_model(lua, &t)?;
            let id = this.objects.borrow_mut().add(
                model.pose,
                model.segments.clone(),
                model.faces.clone(),
                model.face_colors.clone(),
                model.scale,
                model.color,
            );
            charge_object(
                &this.plugins,
                lua,
                &ObjectOp::Put {
                    id,
                    object: Object::Model(Model {
                        pose: model.pose,
                        segments: model.segments,
                        faces: model.faces,
                        face_colors: vec![Color::NONE; model.face_colors.len()].into(),
                        scale: model.scale,
                        color: Color::NONE,
                    }),
                },
            );
            lua.create_userdata(ModelHandle {
                id,
                objects: this.objects.clone(),
                plugins: this.plugins.clone(),
            })
        });

        // `ttymap.map.add_marks{ { lon =, lat =, glyph =, label = }, ... }`
        // -> handle — points and labels drawn in every frame, flat or
        // 3D, until `handle:remove()`; `handle:set{...}` replaces them.
        methods.add_method("add_marks", |lua, this, t: Table| {
            let (marks, colors) = new_marks(lua, "add_marks", &t)?;
            let id = this.objects.borrow_mut().add_marks(marks.clone(), colors);
            let object = Object::Marks(marks);
            charge_object(&this.plugins, lua, &ObjectOp::Put { id, object });
            lua.create_userdata(MarksHandle {
                id,
                objects: this.objects.clone(),
                plugins: this.plugins.clone(),
            })
        });

        // `ttymap.map.set_labels_visible(b)` — show / hide every
        // tile-rendered text label (place names, road names …).
        // Geometry features (roads, water, fills) keep rendering.
        // Used by `geo_quiz` hard mode to suppress city-name hints;
        // any plugin can flip it for screenshot-style clean views.
        // The flag flips on the render thread and a redraw fires
        // automatically (the dispatcher pairs it with
        // `request_map_redraw`).
        methods.add_method("set_labels_visible", |_, this, visible: bool| {
            this.ops
                .borrow_mut()
                .push(Op::Command(UserCommand::SetLabelsVisible(visible)));
            Ok(())
        });

        // `ttymap.map.set_sky(value)` — the 3D view's sky for the
        // session: what `ttymap.opt.render.sky` takes (`true`, `false`,
        // "HH:MM", "morning", "noon", "evening", "night"). A wrong value
        // is an error. `ttymap.map.sky()` gives it back.
        methods.add_method("set_sky", |_, this, value: mlua::Value| {
            let sky = crate::init_lua::read_sky(&value)
                .map_err(|e| mlua::Error::runtime(format!("set_sky: {e}")))?;
            this.sky.set(Some(sky));
            this.ops
                .borrow_mut()
                .push(Op::Command(UserCommand::SetSky(sky)));
            Ok(())
        });
        methods.add_method("sky", |lua, this, ()| {
            let sky = match this.sky.get() {
                Some(sky) => sky,
                None => {
                    let opt = lua
                        .globals()
                        .get::<Table>("ttymap")
                        .and_then(|t| t.get::<Table>("opt"))
                        .and_then(|t| t.get::<Table>("render"))
                        .and_then(|t| t.get::<mlua::Value>("sky"))
                        .unwrap_or(mlua::Value::Nil);
                    // A bad option left the clock, as the engine does.
                    crate::init_lua::read_sky(&opt).unwrap_or(ttymap_engine::config::Sky::Clock)
                }
            };
            crate::init_lua::sky_value(lua, sky)
        });

        // `ttymap.map.set_layer_visible(name, b)` — show / hide
        // every feature whose MVT `source_layer` matches `name`
        // (e.g. "water", "road", "building"). Skipped at the
        // outermost per-tile loop on the render thread, so hidden
        // layers cost nothing per feature. Orthogonal to
        // `set_labels_visible`. The dispatcher pairs the command
        // with `request_map_redraw`. A name the schema does not draw
        // is an error.
        methods.add_method(
            "set_layer_visible",
            |_, this, (layer, visible): (String, bool)| {
                let known = ttymap_engine::map::styler::Schema::OpenMapTiles.layers();
                if !known.contains(&layer.as_str()) {
                    return Err(args::unknown_value("set_layer_visible", &layer, known));
                }
                this.ops
                    .borrow_mut()
                    .push(Op::Command(UserCommand::SetLayerVisible { layer, visible }));
                Ok(())
            },
        );
    }
}

// ── models (`ttymap.map.add_model`) ──────────────────────────────────

const POSE_FIELDS: &str = "lon, lat, alt, sea, heading, pitch, roll";

struct NewModel {
    pose: Pose,
    segments: Arc<[[f32; 6]]>,
    faces: Arc<[Vec<[f32; 3]>]>,
    face_colors: Arc<[ObjectColor]>,
    scale: f32,
    color: ObjectColor,
}

fn finite(what: &str, key: &str, value: &mlua::Value) -> mlua::Result<f64> {
    let n = match value {
        mlua::Value::Integer(i) => *i as f64,
        mlua::Value::Number(n) => *n,
        other => {
            return Err(mlua::Error::runtime(format!(
                "{what}: {key} must be a number, got {}",
                other.type_name()
            )));
        }
    };
    if n.is_finite() {
        Ok(n)
    } else {
        Err(mlua::Error::runtime(format!(
            "{what}: {key} must be finite"
        )))
    }
}

/// Set one pose field; false when `key` is not one.
fn pose_field(pose: &mut Pose, what: &str, key: &str, value: &mlua::Value) -> mlua::Result<bool> {
    let number = || finite(what, key, value);
    match key {
        "lon" => pose.at.lon = number()?,
        "lat" => pose.at.lat = args::lat(what, number()?)?,
        "alt" => pose.alt = number()? as f32,
        "heading" => pose.heading = number()? as f32,
        "pitch" => pose.pitch = number()? as f32,
        "roll" => pose.roll = number()? as f32,
        "sea" => {
            pose.sea = match value {
                mlua::Value::Boolean(b) => *b,
                other => {
                    return Err(mlua::Error::runtime(format!(
                        "{what}: sea must be a boolean, got {}",
                        other.type_name()
                    )));
                }
            }
        }
        _ => return Ok(false),
    }
    Ok(true)
}

fn new_model(lua: &Lua, t: &Table) -> mlua::Result<NewModel> {
    const WHAT: &str = "add_model";
    let mut pose = Pose {
        at: LonLat { lon: 0.0, lat: 0.0 },
        alt: 0.0,
        sea: false,
        heading: 0.0,
        pitch: 0.0,
        roll: 0.0,
    };
    let (mut lon, mut lat) = (false, false);
    let mut segments = None;
    let mut faces: Arc<[Vec<[f32; 3]>]> = Arc::from([]);
    let mut face_colors = Vec::new();
    let mut scale = 1.0;
    let mut color = ObjectColor::Name("accent".into());
    for pair in t.pairs::<String, mlua::Value>() {
        let (key, value) = pair?;
        lon |= key == "lon";
        lat |= key == "lat";
        if pose_field(&mut pose, WHAT, &key, &value)? {
            continue;
        }
        match key.as_str() {
            "segments" => segments = Some(model_segments(&value)?),
            "faces" => faces = model_faces(&value)?,
            "face_colors" => face_colors = model_face_colors(lua, &value)?,
            "scale" => {
                scale = finite(WHAT, &key, &value)? as f32;
                if scale <= 0.0 {
                    return Err(mlua::Error::runtime("add_model: scale must be positive"));
                }
            }
            "color" => color = object_color(lua, WHAT, &value, &dark_theme())?,
            _ => {
                return Err(mlua::Error::runtime(format!(
                    "add_model: unknown field {key:?} (segments, faces, face_colors, scale, color, {POSE_FIELDS})"
                )));
            }
        }
    }
    if !(lon && lat) {
        return Err(mlua::Error::runtime("add_model: lon and lat are required"));
    }
    let segments =
        segments.ok_or_else(|| mlua::Error::runtime("add_model: segments are required"))?;
    // Each face's color up to the last one given, the model's where
    // none is.
    let mut colors = Vec::new();
    for (n, face_color) in face_colors {
        if n > faces.len() {
            return Err(mlua::Error::runtime(format!(
                "add_model: face_colors names face {n} of {}",
                faces.len()
            )));
        }
        if colors.len() < n {
            colors.resize(n, color.clone());
        }
        colors[n - 1] = face_color;
    }
    Ok(NewModel {
        pose,
        segments,
        faces,
        face_colors: colors.into(),
        scale,
        color,
    })
}

/// `{ color, ... }` by face number, holes allowed: each with the number
/// of its face.
fn model_face_colors(lua: &Lua, value: &mlua::Value) -> mlua::Result<Vec<(usize, ObjectColor)>> {
    const WANT: &str = "add_model: face_colors must be a list of colors, one for each of faces";
    let mlua::Value::Table(t) = value else {
        return Err(mlua::Error::runtime(WANT));
    };
    let dark = dark_theme();
    let mut out = Vec::with_capacity(t.raw_len());
    for pair in t.pairs::<mlua::Value, mlua::Value>() {
        let (key, value) = pair?;
        let n = match key {
            mlua::Value::Integer(n) if n >= 1 => n as usize,
            _ => return Err(mlua::Error::runtime(WANT)),
        };
        out.push((n, object_color(lua, "add_model", &value, &dark)?));
    }
    Ok(out)
}

/// `{ {x1, y1, z1, x2, y2, z2, x3, y3, z3, ...}, ... }`: three corners
/// or more each.
fn model_faces(value: &mlua::Value) -> mlua::Result<Arc<[Vec<[f32; 3]>]>> {
    const WANT: &str =
        "add_model: faces must be a list of {x1, y1, z1, x2, y2, z2, x3, y3, z3, ...}";
    let mlua::Value::Table(t) = value else {
        return Err(mlua::Error::runtime(WANT));
    };
    let mut out = Vec::with_capacity(t.raw_len());
    for (n, f) in t.sequence_values::<mlua::Table>().enumerate() {
        let f = f.map_err(|_| mlua::Error::runtime(WANT))?;
        let len = f.raw_len();
        if len < 9 || len % 3 != 0 {
            return Err(mlua::Error::runtime(format!(
                "add_model: face {} needs three corners or more, x y z each",
                n + 1
            )));
        }
        let mut corners = Vec::with_capacity(len / 3);
        for c in 0..len / 3 {
            let mut v = [0.0f32; 3];
            for (k, slot) in v.iter_mut().enumerate() {
                *slot = finite(
                    "add_model",
                    &format!("face {} value {}", n + 1, c * 3 + k + 1),
                    &f.raw_get(c * 3 + k + 1)?,
                )? as f32;
            }
            corners.push(v);
        }
        out.push(corners);
    }
    Ok(out.into())
}

/// `{ {x1, y1, z1, x2, y2, z2}, ... }`.
fn model_segments(value: &mlua::Value) -> mlua::Result<Arc<[[f32; 6]]>> {
    let mlua::Value::Table(t) = value else {
        return Err(mlua::Error::runtime(
            "add_model: segments must be a list of {x1, y1, z1, x2, y2, z2}",
        ));
    };
    let mut out = Vec::with_capacity(t.raw_len());
    for (n, s) in t.sequence_values::<mlua::Table>().enumerate() {
        let s = s.map_err(|_| {
            mlua::Error::runtime(format!("add_model: segment {} is not a table", n + 1))
        })?;
        let mut v = [0.0f32; 6];
        for (k, slot) in v.iter_mut().enumerate() {
            *slot = finite(
                "add_model",
                &format!("segment {} value {}", n + 1, k + 1),
                &s.raw_get(k + 1)?,
            )? as f32;
        }
        out.push(v);
    }
    Ok(out.into())
}

fn dark_theme() -> ttymap_tui::theme::UiTheme {
    ttymap_tui::theme::UiTheme::from_palette(&ttymap_engine::theme::DARK)
}

/// An xterm-256 index, `"#rrggbb"`, or a name `point` and `polyline`
/// take; `dark` tells the names.
fn object_color(
    lua: &Lua,
    what: &str,
    value: &mlua::Value,
    dark: &ttymap_tui::theme::UiTheme,
) -> mlua::Result<ObjectColor> {
    match value {
        mlua::Value::Integer(n) => Ok(ObjectColor::Value(Indexed((*n).clamp(0, 255) as u8))),
        mlua::Value::String(s) => {
            let name = s.to_str()?;
            if let Some(color) = hex_color(lua, what, &name)? {
                Ok(ObjectColor::Value(color))
            } else if dark.named_color(&name).is_some() {
                Ok(ObjectColor::Name(name.as_ref().into()))
            } else {
                Err(crate::bridge::card_parse::unknown_color(what, &name))
            }
        }
        other => Err(mlua::Error::runtime(format!(
            "{what}: color must be a name or an xterm-256 index, got {}",
            other.type_name()
        ))),
    }
}

// ── marks (`ttymap.map.add_marks`) ───────────────────────────────────

/// `{ { lon =, lat =, glyph =, label =, color =, alt =, sea = }, ... }`: a mark
/// for each glyph, then each label beside it, colors left 0 and given
/// apart.
fn new_marks(
    lua: &Lua,
    what: &str,
    t: &Table,
) -> mlua::Result<(Arc<[UserMark]>, Vec<ObjectColor>)> {
    let mut dark = None;
    let mut names: Vec<(mlua::String, ObjectColor)> = Vec::new();
    let mut marks = Vec::with_capacity(t.raw_len());
    let mut colors = Vec::with_capacity(t.raw_len());
    for (n, item) in t.sequence_values::<mlua::Value>().enumerate() {
        let n = n + 1;
        let mlua::Value::Table(item) = item? else {
            return Err(mlua::Error::runtime(format!(
                "{what}: mark {n} is not a table"
            )));
        };
        let (mut lon, mut lat, mut alt, mut sea) = (None, None, 0.0, false);
        let (mut glyph, mut label) = (None, None);
        let mut color = ObjectColor::Name("accent".into());
        for pair in item.pairs::<mlua::String, mlua::Value>() {
            let (key, value) = pair?;
            let text = |value: &mlua::Value| match value {
                mlua::Value::String(s) => Ok(s.to_str()?.to_string()),
                other => Err(mlua::Error::runtime(format!(
                    "{what}: mark {n} {} must be a string, got {}",
                    key.to_string_lossy(),
                    other.type_name()
                ))),
            };
            match &*key.as_bytes() {
                b"lon" => lon = Some(finite(what, &format!("mark {n} lon"), &value)?),
                b"lat" => {
                    let v = finite(what, &format!("mark {n} lat"), &value)?;
                    lat = Some(args::lat(&format!("{what}: mark {n}"), v)?)
                }
                b"alt" => alt = finite(what, &format!("mark {n} alt"), &value)? as f32,
                b"sea" => {
                    sea = match value {
                        mlua::Value::Boolean(b) => b,
                        other => {
                            return Err(mlua::Error::runtime(format!(
                                "{what}: mark {n} sea must be a boolean, got {}",
                                other.type_name()
                            )));
                        }
                    }
                }
                b"glyph" => glyph = Some(text(&value)?.chars().next().unwrap_or(' ')),
                b"label" => label = Some(text(&value)?),
                b"color" => {
                    color = match &value {
                        mlua::Value::String(s) => {
                            match names.iter().find(|(k, _)| k.as_bytes() == s.as_bytes()) {
                                Some((_, c)) => c.clone(),
                                None => {
                                    let dark = dark.get_or_insert_with(dark_theme);
                                    let c = object_color(lua, what, &value, dark)?;
                                    names.push((s.clone(), c.clone()));
                                    c
                                }
                            }
                        }
                        _ => object_color(lua, what, &value, dark.get_or_insert_with(dark_theme))?,
                    }
                }
                _ => {
                    return Err(mlua::Error::runtime(format!(
                        "{what}: unknown field {:?} in mark {n} (lon, lat, glyph, label, color, alt, sea)",
                        key.to_string_lossy()
                    )));
                }
            }
        }
        let (Some(lon), Some(lat)) = (lon, lat) else {
            return Err(mlua::Error::runtime(format!(
                "{what}: mark {n} needs lon and lat"
            )));
        };
        if glyph.is_none() && label.is_none() {
            return Err(mlua::Error::runtime(format!(
                "{what}: mark {n} needs a glyph or a label"
            )));
        }
        let at = LonLat { lon, lat };
        let texts = glyph
            .map(|g| (g.to_string(), 0))
            .into_iter()
            .chain(label.map(|l| (l, 1)));
        for (text, skip) in texts {
            marks.push(UserMark {
                at,
                alt,
                sea,
                text,
                color: Color::NONE,
                skip,
            });
            colors.push(color.clone());
        }
    }
    Ok((marks.into(), colors))
}

/// What `ttymap.map.add_marks` returns.
struct MarksHandle {
    id: u32,
    objects: Rc<RefCell<Objects>>,
    plugins: Rc<PluginStats>,
}

impl UserData for MarksHandle {
    fn add_methods<M: mlua::UserDataMethods<Self>>(methods: &mut M) {
        // `handle:set{ { lon =, lat =, ... }, ... }` — the marks drawn
        // from now on. Nothing once removed.
        methods.add_method("set", |lua, this, t: Table| {
            let (marks, colors) = new_marks(lua, "set", &t)?;
            if this
                .objects
                .borrow_mut()
                .set_marks(this.id, marks.clone(), colors)
            {
                let (id, object) = (this.id, Object::Marks(marks));
                charge_object(&this.plugins, lua, &ObjectOp::Put { id, object });
            }
            Ok(())
        });

        methods.add_method("remove", |_, this, ()| {
            this.objects.borrow_mut().remove(this.id);
            Ok(())
        });
    }
}

/// What `ttymap.map.add_model` returns.
struct ModelHandle {
    id: u32,
    objects: Rc<RefCell<Objects>>,
    plugins: Rc<PluginStats>,
}

impl UserData for ModelHandle {
    fn add_methods<M: mlua::UserDataMethods<Self>>(methods: &mut M) {
        // `handle:set{ lon =, lat =, alt =, sea =, heading =, pitch =, roll = }`
        // — omitted fields keep their value. Nothing once removed.
        methods.add_method("set", |lua, this, t: Table| {
            let Some(mut pose) = this.objects.borrow().pose(this.id) else {
                return Ok(());
            };
            for pair in t.pairs::<String, mlua::Value>() {
                let (key, value) = pair?;
                if !pose_field(&mut pose, "set", &key, &value)? {
                    return Err(mlua::Error::runtime(format!(
                        "set: unknown field {key:?} ({POSE_FIELDS})"
                    )));
                }
            }
            this.objects.borrow_mut().set_pose(this.id, pose);
            charge_object(&this.plugins, lua, &ObjectOp::Move { id: this.id, pose });
            Ok(())
        });

        methods.add_method("remove", |_, this, ()| {
            this.objects.borrow_mut().remove(this.id);
            Ok(())
        });
    }
}

// ── per-frame draw table (on_tick callback `map` parameter) ─────────

/// Build the Lua-facing `map` table for a single per-frame `on_tick`
/// call. The closures borrow `cell` for `'scope`; once the host's
/// `Lua::scope` returns the closures are dropped and the borrow is
/// released, so it's safe to take the ratatui buffer back out.
/// The names `map:place` gave lately, by the line that asked and the
/// point it asked about last, so they stay put.
struct PlaceMemory {
    start: std::time::Instant,
    sites: HashMap<String, Vec<(LonLat, Recent)>>,
}

/// Lines asking `map:place` remembered at once, and points for each.
const PLACE_SITES: usize = 32;
/// Metres from the point a line asked about last within which a point
/// is taken to be the same one moved.
const PLACE_NEAR_M: f64 = 2_000.0;

pub(crate) fn make_map_table<'scope, 'lua_scope>(
    lua: &Lua,
    scope: &'scope Scope<'scope, 'lua_scope>,
    cell: &'scope RefCell<&mut MapApi<'_>>,
) -> mlua::Result<Table>
where
    'lua_scope: 'scope,
{
    let table = lua.create_table()?;
    table.set(
        "point",
        scope.create_function(|lua, args| point(lua, cell, args))?,
    )?;
    table.set(
        "label",
        scope.create_function(|lua, args| label(lua, cell, args))?,
    )?;
    table.set(
        "text_at",
        scope.create_function(|lua, args| text_at(lua, cell, args))?,
    )?;
    table.set(
        "text_anchored",
        scope.create_function(|lua, args| text_anchored(lua, cell, args))?,
    )?;
    table.set(
        "polyline",
        scope.create_function(|lua, args| polyline(lua, cell, args))?,
    )?;
    table.set(
        "arc",
        scope.create_function(|lua, args| arc(lua, cell, args))?,
    )?;
    table.set(
        "camera",
        scope.create_function(|lua, _: mlua::Table| {
            let p = cell.borrow();
            camera_table(
                lua,
                p.center(),
                p.zoom(),
                p.heading(),
                p.view3d(),
                p.view3d().is_some(),
            )
        })?,
    )?;
    table.set(
        "area_width",
        scope.create_function(|_, _: mlua::Table| Ok(cell.borrow().area_width()))?,
    )?;
    // `map:inset{ lon, lat, zoom, heading, cols, rows }` — a small flat
    // map of the coast, rivers and large roads, drawn with the next frame.
    table.set(
        "inset",
        scope.create_function(|_, (_, spec): (mlua::Table, mlua::Table)| {
            let inset = ttymap_engine::map::render::overlay::Inset {
                center: LonLat {
                    lon: spec.get("lon")?,
                    lat: spec.get("lat")?,
                },
                zoom: spec.get("zoom")?,
                heading: spec.get::<Option<f64>>("heading")?.unwrap_or(0.0),
                cols: spec.get("cols")?,
                rows: spec.get("rows")?,
            };
            cell.borrow_mut().set_inset(inset);
            Ok(())
        })?,
    )?;
    // `map:draw_inset(col, row) -> bool` — paint this frame's inset
    // with its top left at that cell.
    table.set(
        "draw_inset",
        scope.create_function(|_, (_, col, row): (mlua::Table, u16, u16)| {
            Ok(cell.borrow_mut().draw_inset(col, row))
        })?,
    )?;
    table.set(
        "area_height",
        scope.create_function(|_, _: mlua::Table| Ok(cell.borrow().area_height()))?,
    )?;
    // `map:meters_per_cell() -> number?` — ground metres one terminal
    // cell spans across the screen at the frame's center (the 3D pivot,
    // or for an eye the ground it looks at), nil where that is sky.
    table.set(
        "meters_per_cell",
        scope.create_function(|_, _: mlua::Table| Ok(cell.borrow().meters_per_cell()))?,
    )?;
    // `map:anchored_width(anchor, rows_in) -> integer` — width of the
    // widest text drawn so far this frame `rows_in` rows in from the
    // corner `anchor`.
    table.set(
        "anchored_width",
        scope.create_function(
            |_, (_, anchor, rows_in): (mlua::Table, mlua::String, u16)| {
                let anchor = anchor_from_str("anchored_width", &anchor)?;
                Ok(cell.borrow().anchored_width(anchor, rows_in))
            },
        )?,
    )?;
    // `map:anchored_rows(anchor) -> integer` — rows in from the corner
    // `anchor` down to the farthest text drawn there so far this frame.
    table.set(
        "anchored_rows",
        scope.create_function(|_, (_, anchor): (mlua::Table, mlua::String)| {
            let anchor = anchor_from_str("anchored_rows", &anchor)?;
            Ok(cell.borrow().anchored_rows(anchor))
        })?,
    )?;
    table.set(
        "show_ui",
        scope.create_function(|_, _: mlua::Table| Ok(cell.borrow().show_ui()))?,
    )?;
    // `map:credits() -> string | nil` — credit for data in this frame
    // besides the map tiles (the 3D terrain), for the attribution line.
    table.set(
        "credits",
        scope
            .create_function(|_, _: mlua::Table| Ok(cell.borrow().credits().map(str::to_string)))?,
    )?;
    // `map:labels() -> { {text, lon, lat, col, row, kind, color, street?}, ... }` —
    // the names the frame shows, in 2D and 3D, at their map cells.
    table.set(
        "labels",
        scope.create_function(|lua, _: mlua::Table| {
            let p = cell.borrow();
            let labels = p.labels();
            let out = lua.create_table_with_capacity(labels.len(), 0)?;
            for (i, l) in labels.iter().enumerate() {
                let t = lua.create_table_with_capacity(0, 8)?;
                t.raw_set("text", l.text.as_str())?;
                t.raw_set("lon", l.ll.lon)?;
                t.raw_set("lat", l.ll.lat)?;
                t.raw_set("col", l.col)?;
                t.raw_set("row", l.row)?;
                t.raw_set("kind", l.kind.as_str())?;
                t.raw_set("street", l.street.as_deref())?;
                match l.color {
                    Indexed(i) => t.raw_set("color", i)?,
                    Color::Rgb([r, g, b]) => {
                        t.raw_set("color", format!("#{r:02x}{g:02x}{b:02x}"))?
                    }
                }
                out.raw_set(i + 1, t)?;
            }
            Ok(out)
        })?,
    )?;
    // `map:cursor() -> lon, lat | nil, nil` — returns two values so
    // a plugin can `local lon, lat = map:cursor() if lon then ... end`
    // without unwrapping a tuple. `Option<(f64,f64)>` doesn't satisfy
    // mlua's `IntoLuaMulti`, hence the pair of `Option<f64>`.
    table.set(
        "cursor",
        scope.create_function(|_, _: mlua::Table| match cell.borrow().cursor() {
            Some(ll) => Ok((Some(ll.lon), Some(ll.lat))),
            None => Ok((None, None)),
        })?,
    )?;
    // `map:cursor_cell() -> col, row | nil, nil` — the map cell of the
    // mouse cursor while it is over the map, also over the
    // 3D view's sky, where `cursor` has no ground.
    table.set(
        "cursor_cell",
        scope.create_function(|_, _: mlua::Table| match cell.borrow().cursor_cell() {
            Some((c, r)) => Ok((Some(c), Some(r))),
            None => Ok((None, None)),
        })?,
    )?;
    // `map:project(lon, lat, opts?) -> col, row | nil, nil` — the map
    // cell a world coordinate draws at, `opts.alt`
    // metres above the ground as `point` draws it, above the sea with
    // `opts.sea` as a mark with `sea` draws it (nil when off the
    // visible map area, or in 3D behind the camera; with `opts.occlude`
    // also where terrain hides it). For screen-space
    // hit-testing, e.g. matching `map:cursor_cell()` against plugin
    // markers.
    table.set(
        "project",
        scope.create_function(
            |_, (_self, lon, lat, opts): (mlua::Table, f64, f64, Option<mlua::Table>)| {
                let at = args::point("project", lon, lat)?;
                check_opts(opts.as_ref(), "project", &["alt", "sea", "occlude"])?;
                let (alt, sea, occlude) = match &opts {
                    Some(o) => (
                        o.get::<Option<f64>>("alt")?.unwrap_or(0.0) as f32,
                        o.get::<Option<bool>>("sea")?.unwrap_or(false),
                        o.get::<Option<bool>>("occlude")?.unwrap_or(false),
                    ),
                    None => (0.0, false, false),
                };
                match cell.borrow().project(at, alt, sea, occlude) {
                    Some((c, r)) => Ok((Some(c), Some(r))),
                    None => Ok((None, None)),
                }
            },
        )?,
    )?;
    // `map:unproject(col, row) -> lon, lat | nil, nil` — the ground
    // under a map cell, as `cursor` reads it.
    table.set(
        "unproject",
        scope.create_function(|_, (_self, col, row): (mlua::Table, u16, u16)| {
            match cell.borrow().ground_at((col, row)) {
                Some(ll) => Ok((Some(ll.lon), Some(ll.lat))),
                None => Ok((None, None)),
            }
        })?,
    )?;
    // `map:elevation(lon, lat) -> metres | nil` — the terrain the 3D
    // frame was drawn on; nil on the flat map and where it has none.
    table.set(
        "elevation",
        scope.create_function(|_, (_self, lon, lat): (mlua::Table, f64, f64)| {
            let at = args::point("elevation", lon, lat)?;
            Ok(cell.borrow().elevation(at))
        })?,
    )?;
    // `map:place(lon?, lat?) -> name | nil` — the place at the point,
    // the frame's center by default, from the tiles about the center.
    table.set(
        "place",
        scope.create_function(
            |lua, (_self, lon, lat): (mlua::Table, Option<f64>, Option<f64>)| {
                let api = cell.borrow();
                let at = match (lon, lat) {
                    (Some(lon), Some(lat)) => args::point("place", lon, lat)?,
                    (None, None) => api.center(),
                    _ => {
                        return Err(mlua::Error::runtime(
                            "place: give both lon and lat, or neither",
                        ));
                    }
                };
                // Each line that asks keeps its own names, so two points
                // asked each frame do not take turns.
                let mut site = String::new();
                for level in 0..4 {
                    let found = lua.inspect_stack(level, |d| {
                        d.current_line()
                            .map(|line| format!("{}:{line}", d.source().source.unwrap_or_default()))
                    });
                    match found {
                        Some(Some(s)) => {
                            site = s;
                            break;
                        }
                        Some(None) => {}
                        None => break,
                    }
                }
                if lua.app_data_ref::<PlaceMemory>().is_none() {
                    lua.set_app_data(PlaceMemory {
                        start: std::time::Instant::now(),
                        sites: HashMap::new(),
                    });
                }
                let mut memory = lua
                    .app_data_mut::<PlaceMemory>()
                    .ok_or_else(|| mlua::Error::runtime("place: no memory"))?;
                let now = memory.start.elapsed().as_secs_f64();
                if memory.sites.len() >= PLACE_SITES && !memory.sites.contains_key(&site) {
                    memory.sites.clear();
                }
                // A line asking about many points keeps one memory for each.
                let asked = memory.sites.entry(site).or_default();
                let i = match asked.iter().position(|(last, _)| {
                    let dx = (last.lon - at.lon) * at.lat.to_radians().cos();
                    dx.hypot(last.lat - at.lat) * 111_320.0 < PLACE_NEAR_M
                }) {
                    Some(i) => i,
                    None => {
                        if asked.len() >= PLACE_SITES {
                            asked.remove(0);
                        }
                        asked.push((at, Recent::default()));
                        asked.len() - 1
                    }
                };
                asked[i].0 = at;
                Ok(api.place(at, &mut asked[i].1, now))
            },
        )?,
    )?;
    // `map:roof(lon, lat) -> metres | false | nil` — the roof of the
    // building the 3D frame drew over the point; false over open ground,
    // nil where it has no buildings.
    table.set(
        "roof",
        scope.create_function(|_, (_self, lon, lat): (mlua::Table, f64, f64)| {
            let at = args::point("roof", lon, lat)?;
            Ok(match cell.borrow().roof(at) {
                Some(Some(top)) => mlua::Value::Number(f64::from(top)),
                Some(None) => mlua::Value::Boolean(false),
                None => mlua::Value::Nil,
            })
        })?,
    )?;
    // `map:wall(lon, lat, alt, heading, distance, {width}?) -> metres,
    // top, facing | false | nil` — the first building whose roof stands
    // above `alt` that a path `width` wide meets.
    table.set(
        "wall",
        scope.create_function(
            |_,
             (_self, lon, lat, alt, heading, distance, opts): (
                mlua::Table,
                f64,
                f64,
                f64,
                f64,
                f64,
                Option<mlua::Table>,
            )| {
                let at = args::point("wall", lon, lat)?;
                check_opts(opts.as_ref(), "wall", &["width"])?;
                let width = match &opts {
                    Some(o) => o.get::<Option<f64>>("width")?.unwrap_or(0.0),
                    None => 0.0,
                };
                if ![alt, heading, distance, width]
                    .iter()
                    .all(|v| v.is_finite())
                {
                    return Err(mlua::Error::runtime(
                        "wall: alt, heading, distance and width must be finite",
                    ));
                }
                let none = (mlua::Value::Nil, None, None);
                Ok(
                    match cell.borrow().wall(at, alt as f32, heading, distance, width) {
                        Some(Some(w)) => (
                            mlua::Value::Number(w.distance),
                            Some(f64::from(w.top)),
                            Some(w.facing),
                        ),
                        Some(None) => (mlua::Value::Boolean(false), None, None),
                        None => none,
                    },
                )
            },
        )?,
    )?;
    // `map:eye() -> {lon, lat, alt, fov, row, min_look_down} | nil` — where
    // the 3D frame's camera stands, how wide it sees, how far down the map
    // (0 top, 1 bottom) the point it circles lies, and the least angle it
    // looks down; nil on the flat map.
    table.set(
        "eye",
        scope.create_function(|lua, _: mlua::Table| {
            let Some(eye) = cell.borrow().eye() else {
                return Ok(None);
            };
            let t = lua.create_table()?;
            t.set("lon", eye.at.lon)?;
            t.set("lat", eye.at.lat)?;
            t.set("alt", eye.alt)?;
            t.set("fov", eye.fov)?;
            t.set("row", eye.row)?;
            t.set("min_look_down", eye.min_look_down)?;
            Ok(Some(t))
        })?,
    )?;
    Ok(table)
}

const ANCHORS: &[&str] = &[
    "top-left",
    "top-right",
    "bottom-left",
    "bottom-right",
    "bottom",
];

/// Parse a Lua-side anchor keyword. Hyphenated form matches the
/// `layout.anchor` convention used elsewhere in the bridge. Anything
/// else is an error.
fn anchor_from_str(what: &str, s: &mlua::String) -> mlua::Result<Anchor> {
    match &*s.as_bytes() {
        b"top-left" | b"topleft" => Ok(Anchor::TopLeft),
        b"top-right" | b"topright" => Ok(Anchor::TopRight),
        b"bottom-left" | b"bottomleft" => Ok(Anchor::BottomLeft),
        b"bottom-right" | b"bottomright" => Ok(Anchor::BottomRight),
        b"bottom" => Ok(Anchor::Bottom),
        _ => Err(args::unknown_value(
            &format!("{what}: anchor"),
            &s.to_string_lossy(),
            ANCHORS,
        )),
    }
}

/// Resolve a Lua-side colour argument used by all three drawing
/// primitives (`point`, `label`, `polyline`).
///
/// Accepts:
/// - **`nil`** → default to the theme's accent colour.
/// - **String keyword** → any style keyword window lines accept
///   (`"body"`, `"accent"`, `"accent_alt"`, `"highlight"`, `"link"`, …),
///   or any `ttymap.opt.colors` name (`"water"`, `"label_city"`, …),
///   resolved through the active palette. An unknown one is an error.
/// - **Integer** → used as a raw xterm-256 palette index (0..=255).
///   Out-of-range values are clamped (negative → 0, >255 → 255).
///
/// Anything else (table, function, …) falls back to accent.
fn resolve_color_arg(
    lua: &Lua,
    what: &str,
    p: &MapApi<'_>,
    arg: Option<&mlua::Value>,
) -> mlua::Result<Color> {
    match arg {
        Some(mlua::Value::Integer(n)) => Ok(Indexed((*n).clamp(0, 255) as u8)),
        Some(mlua::Value::String(s)) => resolve_keyword(lua, what, p, s),
        _ => Ok(p.accent_color()),
    }
}

/// `"#rrggbb"`, a style keyword, else a `ttymap.opt.colors` name.
fn resolve_keyword(
    lua: &Lua,
    what: &str,
    p: &MapApi<'_>,
    keyword: &mlua::String,
) -> mlua::Result<Color> {
    let name = keyword.to_str()?;
    if let Some(color) = hex_color(lua, what, &name)? {
        return Ok(color);
    }
    p.named_color(&name)
        .ok_or_else(|| crate::bridge::card_parse::unknown_color(what, &name))
}

/// `"#rrggbb"` or `"#rgb"` as a color, the nearest xterm one when the
/// terminal does not draw 24-bit colors; `None` for what is not one.
fn hex_color(lua: &Lua, what: &str, name: &str) -> mlua::Result<Option<Color>> {
    if !name.starts_with('#') {
        return Ok(None);
    }
    let color = Color::from_hex(name)
        .ok_or_else(|| crate::bridge::card_parse::unknown_color(what, name))?;
    Ok(Some(if crate::init_lua::truecolor(lua) {
        color
    } else {
        Indexed(color.indexed())
    }))
}

/// Thin wrapper around [`resolve_color_arg`] that returns a ratatui
/// color for use by buffer-side primitives (`point`, `label`) that take
/// one.
fn resolve_color_value(
    lua: &Lua,
    what: &str,
    p: &MapApi<'_>,
    arg: Option<&mlua::Value>,
) -> mlua::Result<ratatui::style::Color> {
    Ok(ttymap_tui::theme::ui::color(resolve_color_arg(
        lua, what, p, arg,
    )?))
}

// First param is the receiver from Lua's `map:point(...)` colon
// syntax — `map:point(a, b, c)` desugars to `map.point(map, a, b, c)`,
// so the closure sees the map table itself as its first argument.
// We discard it; the actual `MapApi` handle is the captured `cell`.
fn point(
    lua: &Lua,
    cell: &RefCell<&mut MapApi<'_>>,
    (_self, lon, lat, glyph, color_arg, opts): (
        mlua::Table,
        f64,
        f64,
        mlua::String,
        Option<mlua::Value>,
        Option<mlua::Table>,
    ),
) -> mlua::Result<()> {
    let at = args::point("point", lon, lat)?;
    let glyph_str = glyph.to_str()?;
    let glyph_char = glyph_str.chars().next().unwrap_or(' ');
    let alt = opts_alt("point", opts.as_ref())?.unwrap_or(0.0);
    let mut p = cell.borrow_mut();
    let color = resolve_color_value(lua, "point", &p, color_arg.as_ref())?;
    p.point(at, alt, glyph_char, color);
    Ok(())
}

/// `opts.alt`: meters above the ground, used by the 3D view. `alt` is
/// the only option `what` takes.
fn opts_alt(what: &str, opts: Option<&mlua::Table>) -> mlua::Result<Option<f32>> {
    match opts {
        Some(o) => {
            check_keys(o, what, &["alt"])?;
            Ok(o.get::<Option<f64>>("alt")?.map(|a| a as f32))
        }
        None => Ok(None),
    }
}

// `map:text_anchored(anchor, rows_in, text, color?, opts?)` — paints `text`
// at one of the four screen-space corners, or centred at the bottom.
// Anchor is a hyphenated keyword ("top-left" / "top-right" /
// "bottom-left" / "bottom-right") or "bottom";
// `rows_in` offsets toward the interior. `opts.front = true` paints it
// after all windows; `opts.width` fills the line with the background to
// that many columns, on the side away from the corner, so the rows of a
// panel end in one straight edge.
fn text_anchored(
    lua: &Lua,
    cell: &RefCell<&mut MapApi<'_>>,
    (_self, anchor, rows_in, text, color_arg, opts): (
        mlua::Table,
        mlua::String,
        u16,
        mlua::String,
        Option<mlua::Value>,
        Option<mlua::Table>,
    ),
) -> mlua::Result<()> {
    let anchor = anchor_from_str("text_anchored", &anchor)?;
    check_opts(opts.as_ref(), "text_anchored", &["front", "width"])?;
    let front = match &opts {
        Some(o) => o.get::<Option<bool>>("front")?.unwrap_or(false),
        None => false,
    };
    let width = match &opts {
        Some(o) => o.get::<Option<u16>>("width")?,
        None => None,
    };
    let text_str = padded(anchor, &text.to_str()?, width.unwrap_or(0));
    let mut p = cell.borrow_mut();
    let color = resolve_color_value(lua, "text_anchored", &p, color_arg.as_ref())?;
    if front {
        p.text_anchored_front(anchor, rows_in, &text_str, color);
    } else {
        p.text_anchored(anchor, rows_in, &text_str, color);
    }
    Ok(())
}

/// `text` with spaces on the side away from `anchor` up to `width`
/// display columns; centred text gets them on both sides.
fn padded(anchor: Anchor, text: &str, width: u16) -> String {
    let short = usize::from(width).saturating_sub(text.width());
    let (left, right) = match anchor {
        Anchor::TopLeft | Anchor::BottomLeft => (0, short),
        Anchor::TopRight | Anchor::BottomRight => (short, 0),
        Anchor::Bottom => (short / 2, short - short / 2),
    };
    format!("{}{text}{}", " ".repeat(left), " ".repeat(right))
}

// `map:label(lon, lat, text, color?, opts?)` — paints `text` starting one
// cell to the right of the projected point. Multi-cell text picks up
// the same colour fallback as `point`; `opts.alt` as `point`.
fn label(
    lua: &Lua,
    cell: &RefCell<&mut MapApi<'_>>,
    (_self, lon, lat, text, color_arg, opts): (
        mlua::Table,
        f64,
        f64,
        mlua::String,
        Option<mlua::Value>,
        Option<mlua::Table>,
    ),
) -> mlua::Result<()> {
    let at = args::point("label", lon, lat)?;
    let text_str = text.to_str()?;
    let alt = opts_alt("label", opts.as_ref())?.unwrap_or(0.0);
    let mut p = cell.borrow_mut();
    let color = resolve_color_value(lua, "label", &p, color_arg.as_ref())?;
    p.label(at, alt, &text_str, color);
    Ok(())
}

// `map:text_at(col, row, text, color?, opts?)` — paints `text` from an
// map cell, cut at the map's edge, e.g. over a name
// from `map:labels()`. `opts.reverse = true` swaps its colours.
fn text_at(
    lua: &Lua,
    cell: &RefCell<&mut MapApi<'_>>,
    (_self, col, row, text, color_arg, opts): (
        mlua::Table,
        u16,
        u16,
        mlua::String,
        Option<mlua::Value>,
        Option<mlua::Table>,
    ),
) -> mlua::Result<()> {
    let text_str = text.to_str()?;
    check_opts(opts.as_ref(), "text_at", &["reverse"])?;
    let reverse = match &opts {
        Some(o) => o.get::<Option<bool>>("reverse")?.unwrap_or(false),
        None => false,
    };
    let mut p = cell.borrow_mut();
    let color = resolve_color_value(lua, "text_at", &p, color_arg.as_ref())?;
    p.text_at_cell(col, row, &text_str, color, reverse);
    Ok(())
}

// `map:polyline(coords, color?, opts?)` — coords is a Lua sequence of
// `{lon, lat}` or `{lon, lat, alt}`; color is either a theme keyword
// string (`"accent"` / `"accent_alt"` / `"muted"` / `"road"`) or a
// direct xterm-256 integer index (0..=255). A vertex without its own
// alt takes `opts.alt`, else the ground. Length-1 coords are silently
// dropped (matches `point`/`label`'s off-canvas behaviour). The
// polyline is queued for the next frame's render task — there is a
// 1-frame latency.
fn polyline(
    lua: &Lua,
    cell: &RefCell<&mut MapApi<'_>>,
    (_self, coords_table, color_arg, opts): (
        mlua::Table,
        mlua::Table,
        Option<mlua::Value>,
        Option<mlua::Table>,
    ),
) -> mlua::Result<()> {
    let base = opts_alt("polyline", opts.as_ref())?;
    let mut coords: Vec<LonLat> = Vec::new();
    let mut alts: Vec<Option<f32>> = Vec::new();
    for pair_res in coords_table.sequence_values::<mlua::Table>() {
        let pair = pair_res?;
        coords.push(lonlat_from_pair("polyline", &pair)?);
        alts.push(pair.get::<Option<f64>>(3)?.map(|a| a as f32));
    }
    if coords.len() < 2 {
        return Ok(());
    }
    let alts = if base.is_some() || alts.iter().any(Option::is_some) {
        alts.iter().map(|a| a.or(base).unwrap_or(0.0)).collect()
    } else {
        Vec::new()
    };
    let mut p = cell.borrow_mut();
    let color = resolve_color_arg(lua, "polyline", &p, color_arg.as_ref())?;
    p.push_polyline_overlay(coords, alts, color);
    Ok(())
}

// `map:arc({lon1, lat1}, {lon2, lat2}, color?)` — draw the
// great-circle (shortest-path) arc between two coordinates. Unlike a
// 2-point `polyline`, long-haul links bow toward the pole instead of
// flattening into a wrong-looking straight Mercator line. Colour
// resolution is identical to `polyline`; the densely-sampled arc
// lowers onto a single `UserPolyline` overlay — the renderer wraps it
// across the antimeridian per-point, the same way `terminator`'s
// full-width polyline is drawn, so no caller-side seam split is
// needed (splitting would break one arc into two on-screen lines).
//
// Altitude as `polyline`: `{lon, lat, alt}` ends or `opts.alt`; the
// arc climbs evenly from one end's altitude to the other's.
fn arc(
    lua: &Lua,
    cell: &RefCell<&mut MapApi<'_>>,
    (_self, a_table, b_table, color_arg, opts): (
        mlua::Table,
        mlua::Table,
        mlua::Table,
        Option<mlua::Value>,
        Option<mlua::Table>,
    ),
) -> mlua::Result<()> {
    let a = lonlat_from_pair("arc", &a_table)?;
    let b = lonlat_from_pair("arc", &b_table)?;
    let coords = ttymap_engine::geo::great_circle_samples(a, b);
    if coords.len() < 2 {
        return Ok(());
    }
    let base = opts_alt("arc", opts.as_ref())?;
    let alt_a = a_table.get::<Option<f64>>(3)?.map(|a| a as f32);
    let alt_b = b_table.get::<Option<f64>>(3)?.map(|a| a as f32);
    let alts = if base.is_some() || alt_a.is_some() || alt_b.is_some() {
        let (from, to) = (alt_a.or(base).unwrap_or(0.0), alt_b.or(base).unwrap_or(0.0));
        let last = (coords.len() - 1) as f32;
        (0..coords.len())
            .map(|i| from + (to - from) * i as f32 / last)
            .collect()
    } else {
        Vec::new()
    };
    let mut p = cell.borrow_mut();
    let color = resolve_color_arg(lua, "arc", &p, color_arg.as_ref())?;
    p.push_polyline_overlay(coords, alts, color);
    Ok(())
}

fn lonlat_from_pair(what: &str, pair: &mlua::Table) -> mlua::Result<LonLat> {
    args::point(what, pair.get(1)?, pair.get(2)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::MapApi;
    use crate::test_support::fixture;
    use mlua::Lua;
    use ratatui::style::Modifier;
    use ttymap_engine::map::render::frame::MapFrame;
    use ttymap_engine::map::render::overlay::Overlays;
    use ttymap_tui::theme::DARK;

    /// Run `f` with the global `map` drawing on `api`.
    fn with_map<R>(api: &mut MapApi, f: impl FnOnce(&Lua) -> mlua::Result<R>) -> mlua::Result<R> {
        let lua = Lua::new();
        let cell = std::cell::RefCell::new(api);
        let out = lua.scope(|scope| {
            lua.globals()
                .set("map", make_map_table(&lua, scope, &cell)?)?;
            f(&lua)
        });
        cell.into_inner().draw_chrome();
        out
    }

    /// `map:polyline({{0,0},{1,1}}, "accent")` pushes one entry into the
    /// overlay sink with both points and the resolved accent colour.
    #[test]
    fn polyline_pushes_to_sink() {
        let (mut buf, area, frame, theme) = fixture(40, 10);
        let mut sink = Overlays::default();
        let mut api = MapApi::new(&mut buf.grid, area, &frame, &theme, None, &mut sink);
        with_map(&mut api, |lua| {
            lua.load(r#"map:polyline({{0,0},{1,1}}, "accent")"#).exec()
        })
        .expect("scope");
        assert_eq!(sink.lines.len(), 1);
        assert_eq!(sink.lines[0].coords.len(), 2);
        assert_eq!(sink.lines[0].coords[0], LonLat { lon: 0.0, lat: 0.0 });
        assert_eq!(sink.lines[0].coords[1], LonLat { lon: 1.0, lat: 1.0 });
    }

    /// Single-point polyline is a silent drop — sink stays empty.
    #[test]
    fn polyline_with_single_point_is_dropped() {
        let (mut buf, area, frame, theme) = fixture(40, 10);
        let mut sink = Overlays::default();
        let mut api = MapApi::new(&mut buf.grid, area, &frame, &theme, None, &mut sink);
        with_map(&mut api, |lua| lua.load(r#"map:polyline({{0,0}})"#).exec()).expect("scope");
        assert!(sink.lines.is_empty());
    }

    /// `"road"` keyword resolves to `palette.road_motorway` — the same
    /// colour the map renderer uses for motorway-class roads.
    #[test]
    fn polyline_road_keyword_resolves_to_road_motorway() {
        let (mut buf, area, frame, theme) = fixture(40, 10);
        let mut sink = Overlays::default();
        let road_idx = DARK.road_motorway;
        let mut api = MapApi::new(&mut buf.grid, area, &frame, &theme, None, &mut sink);
        with_map(&mut api, |lua| {
            lua.load(r#"map:polyline({{0,0},{1,1}}, "road")"#).exec()
        })
        .expect("scope");
        assert_eq!(sink.lines.len(), 1);
        assert_eq!(
            sink.lines[0].color, road_idx,
            "the \"road\" keyword must resolve to palette.road_motorway"
        );
    }

    /// A short arc that stays clear of the antimeridian lowers to a
    /// single polyline batch.
    #[test]
    fn arc_short_lowers_to_single_polyline() {
        let (mut buf, area, frame, theme) = fixture(40, 10);
        let mut sink = Overlays::default();
        let mut api = MapApi::new(&mut buf.grid, area, &frame, &theme, None, &mut sink);
        with_map(&mut api, |lua| {
            lua.load(r#"map:arc({0, 0}, {10, 5}, "accent")"#).exec()
        })
        .expect("scope");
        assert_eq!(sink.lines.len(), 1);
        assert!(sink.lines[0].coords.len() >= 2);
    }

    /// An arc crossing the antimeridian (Tokyo → Honolulu) still lowers
    /// to one polyline — the renderer wraps it per-point. Splitting it
    /// caller-side would break a single arc into two on-screen lines.
    #[test]
    fn arc_across_antimeridian_stays_one_polyline() {
        let (mut buf, area, frame, theme) = fixture(40, 10);
        let mut sink = Overlays::default();
        let mut api = MapApi::new(&mut buf.grid, area, &frame, &theme, None, &mut sink);
        with_map(&mut api, |lua| {
            lua.load(r#"map:arc({139.69, 35.69}, {-157.86, 21.31}, "accent")"#)
                .exec()
        })
        .expect("scope");
        assert_eq!(sink.lines.len(), 1);
        assert!(sink.lines[0].coords.len() > 2);
    }

    /// `map:project(lon, lat)` returns the on-screen cell for a visible
    /// point (here, the frame centre) and `nil` for an off-canvas one.
    #[test]
    fn project_maps_center_onscreen_and_far_point_off() {
        let (mut buf, area, frame, theme) = fixture(40, 10);
        let mut sink = Overlays::default();
        let mut api = MapApi::new(&mut buf.grid, area, &frame, &theme, None, &mut sink);
        let (c1, r1, c2, _r2): (Option<u16>, Option<u16>, Option<u16>, Option<u16>) =
            with_map(&mut api, |lua| {
                lua.load(
                    r#"local c1, r1 = map:project(0, 0)
                       local c2, r2 = map:project(179, 85)
                       return c1, r1, c2, r2"#,
                )
                .eval()
            })
            .expect("scope");
        assert!(c1.is_some() && r1.is_some(), "centre on-screen");
        assert!(c2.is_none(), "far point off the small canvas");
    }

    /// Over a 3D frame `cursor`, `unproject` and `project` meet at the
    /// cursor's cell, and `opts.alt` raises the projected point.
    #[test]
    fn cursor_unproject_and_project_agree_over_a_3d_frame() {
        let (mut buf, area, mut frame, theme) = fixture(40, 10);
        frame.center = LonLat {
            lon: 139.76,
            lat: 35.68,
        };
        frame.zoom = 15.0;
        frame.view3d = Some(View3d {
            heading: 40.0,
            pitch: 16.0,
            alt: None,
            ..View3d::default()
        });
        frame.relief = Some(std::sync::Arc::new(
            ttymap_engine::map::render::view3d::Relief::new(80, 40, 3.0, 0.0),
        ));
        let mut sink = Overlays::default();
        let mut api = MapApi::new(
            &mut buf.grid,
            area,
            &frame,
            &theme,
            Some((22, 6)),
            &mut sink,
        );
        let got: Vec<Option<f64>> = with_map(&mut api, |lua| {
            lua.load(
                r#"local lon, lat = map:cursor()
                       local ulon, ulat = map:unproject(22, 6)
                       local cc, cr = map:cursor_cell()
                       local c, r = map:project(lon, lat)
                       local hc, hr = map:project(lon, lat, { alt = 40 })
                       local _, sky = map:unproject(20, 0)
                       return { lon - ulon, lat - ulat, cc, cr, c, r, hc, hr, sky }"#,
            )
            .eval::<mlua::Table>()
            .map(|t| (1..=9).map(|i| t.get(i).ok()).collect())
        })
        .expect("scope");
        let n = |i: usize| got[i].unwrap_or(f64::NAN);
        assert_eq!((n(0), n(1)), (0.0, 0.0), "cursor is unproject at its cell");
        assert_eq!((n(2), n(3)), (22.0, 6.0));
        assert_eq!((n(4), n(5)), (22.0, 6.0), "project finds the cursor's cell");
        assert!(n(7) < 6.0, "raised: {got:?}");
        assert_eq!(got[8], None, "no ground in the sky");
    }

    /// `eye` and `elevation` answer only over a 3D frame, `elevation`
    /// only where its terrain is in; `occlude` changes nothing on open
    /// ground.
    #[test]
    fn eye_elevation_and_occlude_follow_the_frame() {
        let (mut buf, area, mut frame, theme) = fixture(40, 10);
        frame.center = LonLat {
            lon: 138.7274,
            lat: 35.3606,
        };
        frame.zoom = 14.0;
        let run = |frame: &MapFrame, buf: &mut ttymap_tui::grid::Grid| -> Vec<Option<f64>> {
            let mut sink = Overlays::default();
            let mut api = MapApi::new(buf, area, frame, &theme, None, &mut sink);
            with_map(&mut api, |lua| {
                lua.load(
                    r#"local cam = map:camera()
                       local eye = map:eye() or {}
                       local c, r = map:project(cam.lon, cam.lat)
                       local oc, orow = map:project(cam.lon, cam.lat, { occlude = true })
                       local roof = map:roof(cam.lon, cam.lat)
                       local wall = map:wall(cam.lon, cam.lat, 0, 90, 500, { width = 10 })
                       return { map:elevation(cam.lon, cam.lat), eye.lon, eye.lat,
                                eye.alt, eye.fov, c, r, oc, orow, eye.row, eye.min_look_down,
                                roof == nil and 1 or 0, wall == nil and 1 or 0 }"#,
                )
                .eval::<mlua::Table>()
                .map(|t| (1..=13).map(|i| t.get(i).ok().flatten()).collect())
            })
            .expect("scope")
        };
        let flat = run(&frame, &mut buf.grid);
        assert_eq!(flat[..5], [None; 5], "2D: {flat:?}");
        assert_eq!(flat[9..11], [None; 2], "2D: {flat:?}");
        assert_eq!(flat[11..], [Some(1.0); 2], "2D has no buildings: {flat:?}");
        assert!(flat[5].is_some() && flat[5..7] == flat[7..9]);

        frame.view3d = Some(View3d {
            heading: 0.0,
            pitch: 40.0,
            alt: None,
            ..View3d::default()
        });
        frame.relief = Some(std::sync::Arc::new(
            ttymap_engine::map::render::view3d::Relief::new(80, 40, 3.0, 0.0),
        ));
        let got = run(&frame, &mut buf.grid);
        assert_eq!(got[0], None, "no terrain in yet");
        assert_eq!(got[11..], [Some(1.0); 2], "no buildings in yet: {got:?}");
        let (lon, lat, alt, fov) = (got[1].unwrap(), got[2].unwrap(), got[3].unwrap(), got[4]);
        assert!(
            (lon - frame.center.lon).abs() < 1e-9 && lat < frame.center.lat,
            "{got:?}"
        );
        assert!(alt > 0.0);
        assert_eq!(fov.map(f64::round), Some(45.0));
        assert!(got[5].is_some() && got[5..7] == got[7..9], "{got:?}");
        let row = got[9].unwrap();
        assert!(
            row > 0.5 && row < 0.75,
            "the center drops as the camera tilts: {row}"
        );
        assert_eq!(got[10], Some(12.0));
    }

    /// A plugin's ordinary calls over a 3D frame reach the engine, with
    /// `alt` from opts or from a third element per vertex.
    #[test]
    fn drawing_over_a_3d_frame_goes_to_the_engine_with_altitude() {
        let (mut buf, area, mut frame, theme) = fixture(40, 10);
        frame.view3d = Some(View3d {
            heading: 0.0,
            pitch: 35.0,
            alt: None,
            ..View3d::default()
        });
        let mut sink = Overlays::default();
        let mut api = MapApi::new(&mut buf.grid, area, &frame, &theme, None, &mut sink);
        with_map(&mut api, |lua| {
            lua.load(
                r#"
                map:point(1, 2, "●", 196)
                map:point(1, 2, "✈", 196, { alt = 1000 })
                map:label(1, 2, "JAL1", "accent", { alt = 1000 })
                map:polyline({{0,0},{1,1}}, "muted")
                map:polyline({{0,0,10},{1,1}}, "muted", { alt = 50 })
                map:arc({0,0}, {10,0,900}, "muted")
                map:text_anchored("top-left", 0, "hud")
                "#,
            )
            .exec()
        })
        .expect("scope");
        let marks: Vec<_> = sink
            .marks
            .iter()
            .map(|m| (m.text.as_str(), m.alt, m.skip))
            .collect();
        assert_eq!(
            marks,
            [("●", 0.0, 0), ("✈", 1000.0, 0), ("JAL1", 1000.0, 1)]
        );
        assert_eq!(sink.marks[0].at, LonLat { lon: 1.0, lat: 2.0 });
        assert!(sink.lines[0].alts.is_empty(), "on the ground");
        assert_eq!(sink.lines[1].alts, [10.0, 50.0]);
        let arc = &sink.lines[2].alts;
        assert_eq!((arc[0], *arc.last().unwrap()), (0.0, 900.0));
        assert!(arc.windows(2).all(|w| w[0] <= w[1]));
        buf.show();
        assert_eq!(buf[(0, 0)].symbol(), "h", "screen text still draws");
    }

    #[test]
    fn body_is_the_text_color_and_accent_keeps_the_map_yellow() {
        let (mut buf, area, frame, theme) = fixture(40, 10);
        let mut sink = Overlays::default();
        let mut api = MapApi::new(&mut buf.grid, area, &frame, &theme, None, &mut sink);
        with_map(&mut api, |lua| {
            lua.load(
                r#"map:polyline({{0,0},{1,1}}, "body"); map:polyline({{0,0},{1,1}}, "accent")"#,
            )
            .exec()
        })
        .expect("scope");
        assert_eq!(
            (sink.lines[0].color, sink.lines[1].color),
            (Indexed(231), Indexed(226))
        );
    }

    /// Only `{ front = true }` holds the text back.
    #[test]
    fn text_anchored_front_option() {
        let (mut buf, area, frame, theme) = fixture(40, 10);
        let mut sink = Overlays::default();
        let mut api = MapApi::new(&mut buf.grid, area, &frame, &theme, None, &mut sink);
        with_map(&mut api, |lua| {
            lua.load(
                r#"
                map:text_anchored("top-left", 0, "a")
                map:text_anchored("top-left", 1, "b", "accent", {})
                map:text_anchored("top-left", 2, "c", nil, { front = false })
                map:text_anchored("top-left", 3, "d", nil, { front = true })
                "#,
            )
            .exec()
        })
        .expect("scope");
        assert_eq!(api.into_front().len(), 1);
        buf.show();
        let drawn: Vec<&str> = (0..4).map(|y| buf[(0, y)].symbol()).collect();
        assert_eq!(drawn, ["a", "b", "c", " "]);
    }

    #[test]
    fn unknown_anchors_and_draw_options_are_errors() {
        let (mut buf, area, frame, theme) = fixture(40, 10);
        let mut sink = Overlays::default();
        let mut api = MapApi::new(&mut buf.grid, area, &frame, &theme, None, &mut sink);
        with_map(&mut api, |lua| {
            for (code, expected) in [
                (
                    r#"map:text_anchored("top-centre", 0, "a")"#,
                    r#"text_anchored: anchor: unknown "top-centre" (expected "top-left", "top-right", "bottom-left", "bottom-right", "bottom")"#,
                ),
                (
                    r#"map:anchored_rows("middle")"#,
                    r#"anchored_rows: anchor: unknown "middle""#,
                ),
                (
                    r#"map:text_anchored("top-left", 0, "a", nil, { bg = true })"#,
                    r#"text_anchored: unknown field "bg" (front, width)"#,
                ),
                (
                    r#"map:point(0, 0, "x", nil, { altitude = 3 })"#,
                    r#"point: unknown field "altitude" (alt)"#,
                ),
                (
                    r#"map:text_at(0, 0, "x", nil, { invert = true })"#,
                    r#"text_at: unknown field "invert" (reverse)"#,
                ),
                (
                    r#"map:project(0, 0, { hide = true })"#,
                    r#"project: unknown field "hide" (alt, sea, occlude)"#,
                ),
                (
                    r#"map:polyline({ { 0, 0 }, { 1, 95 } })"#,
                    "polyline: lat must be within -90..90, got 95",
                ),
                (
                    r#"map:roof(35.6, 139.7)"#,
                    "roof: lat must be within -90..90, got 139.7 (lon comes first)",
                ),
                (
                    r#"map:wall(139.7, 35.6, 0, 90, 100, { span = 3 })"#,
                    r#"wall: unknown field "span" (width)"#,
                ),
                (
                    r#"map:wall(139.7, 35.6, 0, 0 / 0, 100)"#,
                    "wall: alt, heading, distance and width must be finite",
                ),
                (
                    r#"map:place(35.6, 139.7)"#,
                    "place: lat must be within -90..90, got 139.7 (lon comes first)",
                ),
                (
                    r#"map:place(139.7)"#,
                    "place: give both lon and lat, or neither",
                ),
                (
                    r#"map:elevation(35.6, 139.7)"#,
                    "elevation: lat must be within -90..90, got 139.7 (lon comes first)",
                ),
            ] {
                let err = lua.load(code).exec().expect_err(code).to_string();
                assert!(err.contains(expected), "{code}: {err}");
            }
            Ok(())
        })
        .expect("scope");
    }

    /// `map:place` names a point, the frame's center by default, from
    /// the tiles the frame carries, and nil where none reach.
    #[test]
    fn place_names_a_point_from_the_frames_tiles() {
        use std::sync::Arc;
        use ttymap_engine::map::render::places::{Places, SharedPlaces};
        use ttymap_engine::map::tile::TileKey;
        let bytes = std::fs::read(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../ttymap-engine/tests/fixtures/shinjuku-14-14549-6451.pbf"
        ))
        .expect("fixture");
        let tile = ttymap_engine::map::tile::decode::decode(&bytes);
        let (mut buf, area, mut frame, theme) = fixture(40, 10);
        frame.center = LonLat {
            lon: 139.6917,
            lat: 35.6896,
        };
        let mut sink = Overlays::default();
        let run = |frame: &MapFrame, buf: &mut ttymap_tui::grid::Grid, sink: &mut Overlays| {
            let mut api = MapApi::new(buf, area, frame, &theme, None, sink);
            with_map(&mut api, |lua| {
                lua.load(r#"return { map:place(), map:place(139.6917, 35.6896), map:place(0, 0) }"#)
                    .eval::<mlua::Table>()
                    .map(|t| (1..=3).map(|i| t.get(i).ok().flatten()).collect())
            })
            .expect("scope")
        };
        let none: Vec<Option<String>> = run(&frame, &mut buf.grid, &mut sink);
        assert_eq!(none, [None, None, None]);
        frame.places = vec![SharedPlaces::new(Arc::new(Places::new(
            &TileKey::new(14, 14549, 6451),
            &tile,
            "en",
        )))];
        let named: Vec<Option<String>> = run(&frame, &mut buf.grid, &mut sink);
        let shinjuku = Some("Nishi-Shinjuku, Shinjuku".to_string());
        assert_eq!(named, [shinjuku.clone(), shinjuku, None]);
    }

    #[test]
    fn text_anchored_bottom_centres_by_display_width() {
        let (mut buf, area, frame, theme) = fixture(40, 10);
        let mut sink = Overlays::default();
        let mut api = MapApi::new(&mut buf.grid, area, &frame, &theme, None, &mut sink);
        with_map(&mut api, |lua| {
            lua.load(
                r#"
                map:text_anchored("bottom", 0, "abcd")
                map:text_anchored("bottom", 1, "伊勢神宮")
                assert(map:anchored_width("bottom", 1) == 8)
                "#,
            )
            .exec()
        })
        .expect("scope");
        buf.show();
        assert_eq!(buf[(18, 9)].symbol(), "a");
        assert_eq!(buf[(16, 8)].symbol(), "伊");
        assert_eq!(buf[(15, 8)].symbol(), " ");
    }

    #[test]
    fn text_anchored_fills_to_a_width_away_from_its_corner() {
        let (mut buf, area, frame, theme) = fixture(40, 10);
        for x in 0..40 {
            buf[(x, 0)].set_symbol("⣿");
        }
        let mut sink = Overlays::default();
        let mut api = MapApi::new(&mut buf.grid, area, &frame, &theme, None, &mut sink);
        with_map(&mut api, |lua| {
            lua.load(
                r#"
                map:text_anchored("top-left", 0, "ab", nil, { width = 5 })
                map:text_anchored("top-right", 0, "xy", nil, { width = 4 })
                map:text_anchored("top-left", 1, "longer than five", nil, { width = 5 })
                assert(map:anchored_width("top-left", 0) == 5)
                "#,
            )
            .exec()
        })
        .expect("scope");
        buf.show();
        let row: String = (0..40).map(|x| buf[(x, 0)].symbol().to_string()).collect();
        assert_eq!(row, format!("ab   {}  xy", "⣿".repeat(31)));
        assert_eq!(buf[(15, 1)].symbol(), "e", "a longer line is not cut");
    }

    #[test]
    fn text_at_reverses_a_wide_name_at_its_cell_within_the_map() {
        let (mut buf, area, frame, theme) = fixture(10, 3);
        let mut sink = Overlays::default();
        let mut api = MapApi::new(&mut buf.grid, area, &frame, &theme, None, &mut sink);
        with_map(&mut api, |lua| {
            lua.load(
                r#"
                map:text_at(2, 1, "新宿駅", "highlight", { reverse = true })
                map:text_at(7, 2, "abcdef")
                map:text_at(0, 3, "below")
                "#,
            )
            .exec()
        })
        .expect("scope");
        buf.show();
        let reversed = |x: u16, y: u16| buf[(x, y)].modifier.contains(Modifier::REVERSED);
        assert_eq!(buf[(2, 1)].symbol(), "新");
        assert_eq!(buf[(6, 1)].symbol(), "駅");
        assert!((2..8).all(|x| reversed(x, 1)));
        assert!(!reversed(1, 1) && !reversed(8, 1));
        assert_eq!(buf[(9, 2)].symbol(), "c");
        assert!(!reversed(7, 2));
    }

    /// `map:show_ui()` reflects the host's active chrome visibility,
    /// including CLI overrides such as `--no-ui`.
    #[test]
    fn show_ui_accessor_reflects_host_setting() {
        let (mut buf, area, frame, theme) = fixture(40, 10);
        let mut sink = Overlays::default();
        let mut api =
            MapApi::new_with_ui(&mut buf.grid, area, &frame, &theme, None, &mut sink, false);
        let result: bool = with_map(&mut api, |lua| {
            lua.load(r#"return map:show_ui()"#).eval::<bool>()
        })
        .expect("scope");
        assert!(!result);
    }

    /// `arc` resolves colour through the same path as `polyline`.
    #[test]
    fn arc_color_resolves_like_polyline() {
        let (mut buf, area, frame, theme) = fixture(40, 10);
        let mut sink = Overlays::default();
        let road_idx = DARK.road_motorway;
        let mut api = MapApi::new(&mut buf.grid, area, &frame, &theme, None, &mut sink);
        with_map(&mut api, |lua| {
            lua.load(r#"map:arc({0, 0}, {10, 5}, "road")"#).exec()
        })
        .expect("scope");
        assert_eq!(sink.lines.len(), 1);
        assert_eq!(sink.lines[0].color, road_idx);
    }

    /// Unknown colour keyword falls back to "accent" — same behaviour
    /// as `resolve_color` for `point`/`label`.
    #[test]
    fn polyline_unknown_color_is_an_error() {
        let (mut buf, area, frame, theme) = fixture(40, 10);
        let mut sink = Overlays::default();
        let mut api = MapApi::new(&mut buf.grid, area, &frame, &theme, None, &mut sink);
        let err = with_map(&mut api, |lua| {
            lua.load(r#"map:polyline({{0,0},{1,1}}, "zzzz")"#).exec()
        })
        .unwrap_err()
        .to_string();
        assert!(err.contains(r#"polyline: unknown color "zzzz""#), "{err}");
        assert!(sink.lines.is_empty());
    }

    #[test]
    fn drawing_takes_a_hex_color() {
        let (mut buf, area, frame, theme) = fixture(40, 10);
        let mut sink = Overlays::default();
        let mut api = MapApi::new(&mut buf.grid, area, &frame, &theme, None, &mut sink);
        with_map(&mut api, |lua| {
            lua.load(
                r##"ttymap = { opt = { render = { truecolor = true } } }
                map:polyline({{0,0},{1,1}}, "#ff8800")
                ttymap.opt.render.truecolor = false
                map:arc({0,0}, {1,1}, "#f80")"##,
            )
            .exec()
        })
        .expect("scope");
        let orange = Color::Rgb([0xff, 0x88, 0]);
        assert_eq!(sink.lines[0].color, orange);
        assert_eq!(
            sink.lines[1].color,
            Indexed(orange.indexed()),
            "in 256 colors"
        );
    }

    #[test]
    fn a_bad_hex_color_is_an_error() {
        let (mut buf, area, frame, theme) = fixture(40, 10);
        let mut sink = Overlays::default();
        let mut api = MapApi::new(&mut buf.grid, area, &frame, &theme, None, &mut sink);
        let err = with_map(&mut api, |lua| {
            lua.load(r##"map:polyline({{0,0},{1,1}}, "#ff88")"##).exec()
        })
        .unwrap_err()
        .to_string();
        assert!(
            err.contains(r##"polyline: unknown color "#ff88""##),
            "{err}"
        );
    }

    #[test]
    fn polyline_takes_a_color_name_from_the_palette() {
        let (mut buf, area, frame, theme) = fixture(40, 10);
        let mut sink = Overlays::default();
        let mut api = MapApi::new(&mut buf.grid, area, &frame, &theme, None, &mut sink);
        with_map(&mut api, |lua| {
            lua.load(
                r#"map:polyline({{0,0},{1,1}}, "water"); map:polyline({{0,0},{1,1}}, "muted")"#,
            )
            .exec()
        })
        .expect("scope");
        assert_eq!(sink.lines[0].color, DARK.water);
        assert_eq!(sink.lines[1].color, DARK.muted);
    }

    /// `map:polyline({coords}, 222)` accepts an integer as a direct
    /// xterm-256 index.
    #[test]
    fn polyline_accepts_integer_xterm_index() {
        let (mut buf, area, frame, theme) = fixture(40, 10);
        let mut sink = Overlays::default();
        let mut api = MapApi::new(&mut buf.grid, area, &frame, &theme, None, &mut sink);
        with_map(&mut api, |lua| {
            lua.load(r#"map:polyline({{0,0},{1,1}}, 222)"#).exec()
        })
        .expect("scope");
        assert_eq!(sink.lines.len(), 1);
        assert_eq!(
            sink.lines[0].color,
            Indexed(222),
            "integer arg used as direct xterm-256 index"
        );
    }

    /// Out-of-range integer arguments clamp into 0..=255.
    #[test]
    fn polyline_clamps_out_of_range_integer_color() {
        let (mut buf, area, frame, theme) = fixture(40, 10);
        let mut sink = Overlays::default();
        let mut api = MapApi::new(&mut buf.grid, area, &frame, &theme, None, &mut sink);
        with_map(&mut api, |lua| {
            lua.load(r#"map:polyline({{0,0},{1,1}}, -50); map:polyline({{0,0},{1,1}}, 500)"#)
                .exec()
        })
        .expect("scope");
        assert_eq!(sink.lines.len(), 2);
        assert_eq!(
            sink.lines[0].color,
            Indexed(0),
            "negative integer clamps to 0"
        );
        assert_eq!(
            sink.lines[1].color,
            Indexed(255),
            ">255 integer clamps to 255"
        );
    }

    /// `map:point(0, 0, "x", 196)` accepts an integer as a direct
    /// xterm-256 index — the painted cell's fg must be `Indexed(196)`.
    #[test]
    fn point_accepts_integer_xterm_index() {
        let (mut buf, area, frame, theme) = fixture(40, 10);
        let mut sink = Overlays::default();
        let mut api = MapApi::new(&mut buf.grid, area, &frame, &theme, None, &mut sink);
        with_map(&mut api, |lua| {
            lua.load(r#"map:point(0, 0, "x", 196)"#).exec()
        })
        .expect("scope");
        let mut found = false;
        for x in 0..area.width {
            for y in 0..area.height {
                buf.show();
                let cell = &buf[(x, y)];
                if cell.symbol() == "x" {
                    assert_eq!(
                        cell.style().fg,
                        Some(ratatui::style::Color::Indexed(196)),
                        "fg must be Indexed(196)"
                    );
                    found = true;
                }
            }
        }
        assert!(found, "expected 'x' cell painted somewhere");
    }

    /// `map:label(0, 0, "hi", 214)` accepts an integer colour — the
    /// painted cells' fg must all be `Indexed(214)`.
    #[test]
    fn label_accepts_integer_xterm_index() {
        let (mut buf, area, frame, theme) = fixture(40, 10);
        let mut sink = Overlays::default();
        let mut api = MapApi::new(&mut buf.grid, area, &frame, &theme, None, &mut sink);
        with_map(&mut api, |lua| {
            lua.load(r#"map:label(0, 0, "hi", 214)"#).exec()
        })
        .expect("scope");
        let mut found = false;
        for x in 0..area.width {
            for y in 0..area.height {
                buf.show();
                let cell = &buf[(x, y)];
                if cell.symbol() == "h" || cell.symbol() == "i" {
                    assert_eq!(
                        cell.style().fg,
                        Some(ratatui::style::Color::Indexed(214)),
                        "fg must be Indexed(214)"
                    );
                    found = true;
                }
            }
        }
        assert!(found, "expected 'h' or 'i' cell painted somewhere");
    }
}
