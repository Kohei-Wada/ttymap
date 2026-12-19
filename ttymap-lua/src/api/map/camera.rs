//! The camera half of `ttymap.map`: the camera table, `set_camera`'s
//! reader, and the flights and followers that drive the camera.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};

use mlua::{Function, Lua, RegistryKey, Table, UserData};

use super::HostMap;
use crate::api::args;
use crate::plugin_stats::Charge;
use ttymap_engine::geo::LonLat;
use ttymap_engine::map::camera::engine_pitch;
use ttymap_engine::map::{Alt, CameraChange, Ended, FollowMouse, LookAt, MapAction, View3d};
use ttymap_shared::UserCommand;
use ttymap_tui::compositor::op::{Op, OpsBuffer};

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
pub(super) fn camera_change(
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
pub(super) struct Entry {
    pub(super) on_done: Option<RegistryKey>,
    pub(super) on_cancel: Option<RegistryKey>,
    pub(super) on_mouse: Option<RegistryKey>,
    /// False once the flight or follower ended.
    pub(super) live: Option<Rc<Cell<bool>>>,
    pub(super) charge: Option<Charge>,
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

pub(super) fn callback(
    lua: &Lua,
    opts: Option<&Table>,
    name: &str,
) -> mlua::Result<Option<RegistryKey>> {
    opts.map(|o| o.get::<Option<Function>>(name))
        .transpose()?
        .flatten()
        .map(|f| lua.create_registry_value(f))
        .transpose()
}

/// A flight or follower Lua started, as its handle sees it.
pub(super) struct Driver {
    pub(super) id: u64,
    live: Rc<Cell<bool>>,
    ops: OpsBuffer,
    drivers: Rc<Drivers>,
}

impl Driver {
    pub(super) fn start(lua: &Lua, this: &HostMap, mut entry: Entry) -> Self {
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
pub(super) struct Flight(pub(super) Driver);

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
pub(super) struct Follower(pub(super) Driver);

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
