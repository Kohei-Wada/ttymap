//! `ttymap.world` — the terrain, buildings, bridge decks, tunnels, water, waterways and place names
//! the latest frame loaded, asked at any time. The per-frame `frame:elevation`,
//! `roof`, `wall` and `place` ask the same questions of their frame.

use std::collections::HashMap;
use std::sync::Arc;

use mlua::{Lua, Value};

use super::args::{self, check_opts};
use super::ns::Methods;
use crate::host::LuaHostShared;
use ttymap_engine::geo::LonLat;
use ttymap_engine::map::render::places::Recent;
use ttymap_engine::map::render::view3d::World;

/// `lon, lat, alt, heading, distance, {width, trees}?`, as `wall` takes them.
pub(crate) type WallArgs = (f64, f64, f64, f64, f64, Option<mlua::Table>);

/// `metres, top, facing | false | nil`, as `wall` answers.
pub(crate) type WallAnswer = (Value, Option<f64>, Option<f64>);

/// The names `place` gave lately, by the line that asked and the point
/// it asked about last, so they stay put.
struct PlaceMemory {
    start: std::time::Instant,
    sites: HashMap<String, Vec<(LonLat, Recent)>>,
}

/// Lines asking `place` remembered at once, and points for each.
const PLACE_SITES: usize = 32;
/// Metres from the point a line asked about last within which a point
/// is taken to be the same one moved.
const PLACE_NEAR_M: f64 = 2_000.0;

/// The ground a test under `ttymap test` set with `ttymap.test.ground`,
/// where the frame has none.
pub(crate) struct Ground(pub f32);

/// `elevation(lon, lat) -> metres | nil`.
pub(crate) fn elevation(lua: &Lua, world: &World, lon: f64, lat: f64) -> mlua::Result<Option<f32>> {
    Ok(world
        .elevation(args::point("elevation", lon, lat)?)
        .or_else(|| lua.app_data_ref::<Ground>().map(|g| g.0)))
}

/// `roof(lon, lat) -> metres | false | nil`.
pub(crate) fn roof(world: &World, lon: f64, lat: f64) -> mlua::Result<Value> {
    Ok(match world.roof(args::point("roof", lon, lat)?) {
        Some(Some(top)) => Value::Number(f64::from(top)),
        Some(None) => Value::Boolean(false),
        None => Value::Nil,
    })
}

/// `deck(lon, lat, alt?) -> metres | false | nil`.
pub(crate) fn deck(world: &World, lon: f64, lat: f64, alt: Option<f64>) -> mlua::Result<Value> {
    let at = args::point("deck", lon, lat)?;
    let alt = alt.unwrap_or(f64::INFINITY);
    if alt.is_nan() {
        return Err(mlua::Error::runtime("deck: alt must be a number"));
    }
    Ok(match world.deck(at, alt as f32) {
        Some(Some(top)) => Value::Number(f64::from(top)),
        Some(None) => Value::Boolean(false),
        None => Value::Nil,
    })
}

/// `tunnel(lon, lat, alt) -> metres | false | nil`.
pub(crate) fn tunnel(world: &World, lon: f64, lat: f64, alt: f64) -> mlua::Result<Value> {
    let at = args::point("tunnel", lon, lat)?;
    if !alt.is_finite() {
        return Err(mlua::Error::runtime("tunnel: alt must be finite"));
    }
    Ok(match world.tunnel(at, alt as f32) {
        Some(Some(floor)) => Value::Number(f64::from(floor)),
        Some(None) => Value::Boolean(false),
        None => Value::Nil,
    })
}

/// `water(lon, lat) -> boolean | nil`.
pub(crate) fn water(world: &World, lon: f64, lat: f64) -> mlua::Result<Option<bool>> {
    Ok(world.water(args::point("water", lon, lat)?))
}

/// `width, surface, bearing | false | nil`, as `waterway` answers.
pub(crate) type WaterwayAnswer = (Value, Option<f64>, Option<f64>);

/// `waterway(lon, lat) -> width, surface, bearing | false | nil`.
pub(crate) fn waterway(world: &World, lon: f64, lat: f64) -> mlua::Result<WaterwayAnswer> {
    Ok(match world.waterway(args::point("waterway", lon, lat)?) {
        Some(Some(w)) => (
            Value::Number(f64::from(w.width)),
            Some(f64::from(w.surface)),
            Some(w.bearing),
        ),
        Some(None) => (Value::Boolean(false), None, None),
        None => (Value::Nil, None, None),
    })
}

/// `wall(lon, lat, alt, heading, distance, {width, trees}?) -> metres, top,
/// facing | false | nil`.
pub(crate) fn wall(
    world: &World,
    (lon, lat, alt, heading, distance, opts): WallArgs,
) -> mlua::Result<WallAnswer> {
    let at = args::point("wall", lon, lat)?;
    check_opts(opts.as_ref(), "wall", &["width", "trees"])?;
    let (width, trees) = match &opts {
        Some(o) => (
            o.get::<Option<f64>>("width")?.unwrap_or(0.0),
            o.get::<Option<bool>>("trees")?.unwrap_or(true),
        ),
        None => (0.0, true),
    };
    if ![alt, heading, distance, width]
        .iter()
        .all(|v| v.is_finite())
    {
        return Err(mlua::Error::runtime(
            "wall: alt, heading, distance and width must be finite",
        ));
    }
    let met = world.wall(at, alt as f32, heading, distance, width, trees);
    Ok(match met {
        Some(Some(w)) => (
            Value::Number(w.distance),
            Some(f64::from(w.top)),
            Some(w.facing),
        ),
        Some(None) => (Value::Boolean(false), None, None),
        None => (Value::Nil, None, None),
    })
}

/// `place(lon, lat) -> name | nil`: each line that asks keeps its own
/// names, so two points asked each frame do not take turns.
pub(crate) fn place(lua: &Lua, world: &World, at: LonLat) -> mlua::Result<Option<String>> {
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
    Ok(world.place(at, &mut asked[i].1, now))
}

pub(super) struct HostWorld {
    shared: Arc<LuaHostShared>,
}

impl HostWorld {
    pub(super) fn new(shared: Arc<LuaHostShared>) -> Self {
        Self { shared }
    }

    fn world(&self) -> Arc<World> {
        self.shared
            .world
            .lock()
            .map(|w| w.clone())
            .unwrap_or_default()
    }

    pub(crate) fn add_methods(methods: &mut Methods<'_, Self>) {
        methods.add_method("elevation", |lua, this, (lon, lat): (f64, f64)| {
            elevation(lua, &this.world(), lon, lat)
        });
        methods.add_method("roof", |_, this, (lon, lat): (f64, f64)| {
            roof(&this.world(), lon, lat)
        });
        methods.add_method(
            "deck",
            |_, this, (lon, lat, alt): (f64, f64, Option<f64>)| deck(&this.world(), lon, lat, alt),
        );
        methods.add_method("tunnel", |_, this, (lon, lat, alt): (f64, f64, f64)| {
            tunnel(&this.world(), lon, lat, alt)
        });
        methods.add_method("water", |_, this, (lon, lat): (f64, f64)| {
            water(&this.world(), lon, lat)
        });
        methods.add_method("waterway", |_, this, (lon, lat): (f64, f64)| {
            waterway(&this.world(), lon, lat)
        });
        methods.add_method("wall", |_, this, a: WallArgs| wall(&this.world(), a));
        methods.add_method("place", |lua, this, (lon, lat): (f64, f64)| {
            place(lua, &this.world(), args::point("place", lon, lat)?)
        });
    }
}
