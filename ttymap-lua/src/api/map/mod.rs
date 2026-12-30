//! `ttymap.map` — the persistent Lua bridge for the map surface.
//!
//! **[`HostMap`]** is the userdata installed as `ttymap.map` in the
//! global. Mutators (`set_camera`) are fire-and-forget; each
//! enqueues an [`Op::Command(UserCommand::Map(...))`] onto the shared
//! [`OpsBuffer`](ttymap_tui::compositor::op::OpsBuffer). `camera()`
//! reads the latest view from a shared `Arc<Mutex<ViewMirror>>` the
//! host refreshes through `LuaHandle::sync_view` in
//! `App::request_map_redraw`.
//!
//! [`camera`] holds the camera table, flights and followers;
//! [`objects`] the models and marks. The per-frame `map` table handed
//! to `on_tick` is [`super::draw`].
//!
//! Both `camera()`s return the same table shape,
//! `{lon, lat, zoom, heading, pitch, mode}`: `ttymap.map.camera()` is
//! the latest camera, the per-frame `frame:camera()` the one the frame
//! on screen was drawn from. Pitch counts from straight down (0) toward
//! the horizon, as web maps do; the engine's own convention is
//! converted here.

mod camera;
mod objects;

pub use camera::Drivers;
pub(crate) use camera::camera_table;

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use mlua::{Lua, Table};

use super::args::{self, check_opts};
use super::ns::Methods;
use crate::host::ViewMirror;
use crate::objects::Objects;
use crate::plugin_stats::{Drawn, Part, PluginStats};
use camera::{Driver, Entry, Flight, Follower, callback, camera_change};
use objects::{MarksHandle, ModelHandle, new_marks, new_model};
use ttymap_engine::ipc::encoded_len;
use ttymap_engine::map::render::objects::{Object, ObjectOp};
use ttymap_engine::map::{CameraChange, FlyTo, MapAction};
use ttymap_engine::theme::Color;
use ttymap_shared::UserCommand;
use ttymap_tui::compositor::op::{Op, OpsBuffer};

// ── ttymap.map (persistent userdata) ────────────────────────────────

pub(super) struct HostMap {
    /// Shared op buffer the lua subsystem drains every iteration.
    /// Fire-and-forget Lua intents (`set_camera`)
    /// enqueue an `Op::Command(UserCommand::Map(...))`; the host treats
    /// them identically to a keymap-driven dispatch.
    ops: OpsBuffer,
    view: Arc<Mutex<ViewMirror>>,
    objects: Rc<RefCell<Objects>>,
    plugins: Rc<PluginStats>,
    drivers: Rc<Drivers>,
    /// The sky `set_sky` set for the session; `None` keeps the option's.
    sky: Cell<Option<ttymap_engine::config::Sky>>,
    /// Counts the weathers set: the last one's handle takes it back.
    weather: Rc<Cell<u64>>,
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
            weather: Rc::default(),
        }
    }
}

/// What `set_weather` takes: each amount a number from 0 up.
fn read_weather(spec: &Table) -> mlua::Result<ttymap_engine::config::Weather> {
    let known = ["cloud", "visibility", "rain", "snow", "thunder"];
    check_opts(Some(spec), "set_weather", &known)?;
    let amount = |name: &str, most: f64| match spec.get::<Option<f64>>(name)? {
        Some(v) if !(0.0..=most).contains(&v) => Err(mlua::Error::runtime(format!(
            "set_weather: {name} must be a number from 0{}",
            if most.is_finite() {
                format!(" to {most}")
            } else {
                " up".into()
            }
        ))),
        v => Ok(v.map(|v| v as f32)),
    };
    let thunder = match spec.get::<mlua::Value>("thunder")? {
        mlua::Value::Nil => false,
        mlua::Value::Boolean(b) => b,
        _ => {
            let e = "set_weather: thunder must be true or false";
            return Err(mlua::Error::runtime(e));
        }
    };
    Ok(ttymap_engine::config::Weather {
        cloud: amount("cloud", 1.0)?.unwrap_or(0.0),
        visibility: amount("visibility", f64::MAX)?,
        rain: amount("rain", f64::MAX)?.unwrap_or(0.0),
        snow: amount("snow", f64::MAX)?.unwrap_or(0.0),
        thunder: f32::from(u8::from(thunder)),
    })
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
            let object = Object::Model(model.map_colors(|_| Color::NONE));
            let id = this.objects.borrow_mut().add(model);
            charge_object(&this.plugins, lua, &ObjectOp::Put { id, object });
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

        // `ttymap.map.set_weather{ cloud=, visibility=, rain=, snow=,
        // thunder= }` — the weather the 3D view shows, until the handle's `:remove()` or another
        // `set_weather`.
        methods.add_method("set_weather", |_, this, spec: Table| {
            let weather = read_weather(&spec)?;
            let id = this.weather.get() + 1;
            this.weather.set(id);
            let send = |ops: &OpsBuffer, w| {
                ops.borrow_mut()
                    .push(Op::Command(UserCommand::SetWeather(w)));
            };
            send(&this.ops, weather);
            let (ops, last) = (this.ops.clone(), Rc::clone(&this.weather));
            Ok(crate::bridge::event_handle::EventHandle::new(Rc::new(
                move || {
                    if last.get() == id {
                        send(&ops, Default::default());
                    }
                },
            )))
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
