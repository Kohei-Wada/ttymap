//! The flight's chase camera over its whole range, each camera it sets
//! projected by the engine's own lens: the aircraft keeps its place on
//! screen as the look tilts, stays on screen, and the camera stays over
//! the ground.

use std::sync::Arc;

use ttymap_engine::geo::LonLat;
use ttymap_engine::map::camera::zoom_for_distance;
use ttymap_engine::map::render::view3d::{Lens, Relief};
use ttymap_engine::map::{Alt, View3d};

/// The stand-ins of the flight's specs.
const STUB: &str = include_str!("../../plugins/test/tps_stub.lua");

/// The map area, in cells.
const W: usize = 240;
const H: usize = 67;
/// Cells the camera keeps between the aircraft and the map's top and bottom.
const MARGIN: f64 = 3.0;

const SWEEP: &str = r#"
W, H, ONLY_ID, ONLY_HIGH = ...
view.eye = function() return { fov = 45, row = 0.5, min_look_down = -60 } end
view.area_width = function() return W end
view.area_height = function() return H end
pose = { lon = 138.73, lat = 35.36, alt = 1500, heading = 0, pitch = 0, roll = 0 }
GROUND, ridge = 1000, false
-- Metres ahead of the aircraft along its heading.
local function ahead(lon, lat)
    local north, east = offset({ lon = lon, lat = lat }, pose.lon, pose.lat)
    local h = math.rad(pose.heading)
    return north * math.cos(h) + east * math.sin(h)
end
-- Flat ground, or a ridge 10 m over the aircraft all along behind it.
view.elevation = function(_, lon, lat)
    if ridge and ahead(lon, lat) < -1 then return pose.alt + 10 end
    return GROUND
end
local IDS = { airliner = "Airliner", fighter = "Fighter", drone = "Drone", shuttle = "Shuttle" }
for id in pairs(IDS) do
    local a = require("plugin.tps.aircraft." .. id)
    a.step = function() end
    a.pose = function()
        return { lon = pose.lon, lat = pose.lat, alt = pose.alt, heading = pose.heading, pitch = pose.pitch, roll = pose.roll }
    end
end
-- Degrees from the bottom of each look's range to where it starts.
local START = { airliner = 65, fighter = 65, shuttle = 65, drone = 66 }
-- Metres over the ground: the drone flies 300 m up at most.
local HIGH = {
    { "low", 15 }, { "500 m", 500 }, { "15 km", 15000 }, { "orbit", 430000 },
}
local DRONE_HIGH = { { "2 m", 2 }, { "low", 15 }, { "300 m", 300 } }
local ATTITUDE = { { "level", 0, 0 }, { "banked", 0, 60 }, { "climbing", 25, 0 } }

-- The model's corners where they are, as the chase camera's `fit` turns them.
local function corners(a)
    local out = {}
    local sr, cr = math.sin(math.rad(pose.roll)), math.cos(math.rad(pose.roll))
    local sp, cp = math.sin(math.rad(pose.pitch)), math.cos(math.rad(pose.pitch))
    for _, s in ipairs(a.shape) do
        for _, c in ipairs({ { s[1], s[2], s[3] }, { s[4], s[5], s[6] } }) do
            local x = c[1] * cr + c[3] * sr
            local z = -c[1] * sr + c[3] * cr
            local y = c[2] * cp - z * sp
            z = c[2] * sp + z * cp
            local lon, lat = flight.move(pose.lon, pose.lat, pose.heading, y)
            lon, lat = flight.move(lon, lat, pose.heading + 90, x)
            out[#out + 1] = { lon, lat, pose.alt + z }
        end
    end
    return out
end

records, shapes = {}, {}
do
    local id, name = ONLY_ID, IDS[ONLY_ID]
    local a = require("plugin.tps.aircraft." .. id)
    pose.heading, pose.alt, pose.pitch, pose.roll = 0, GROUND + 500, 0, 0
    cam.heading = 0
    choose(name); tick()
    local mouse = follow_opts.on_mouse
    local turned = 0
    local function face(heading)
        pose.heading = heading
        -- An aircraft that aims its own camera turns it with a drag.
        if a.drag then mouse({ turn = heading - turned, tilt = 0 }); turned = heading end
        for _ = 1, 30 do tick(0.2) end
    end
    local shape
    local function record(high, terrain, attitude, step, tilt)
        local cam = {}
        for k, v in pairs(last_follow) do cam[k] = v end
        records[#records + 1] = {
            id = id, high = high, terrain = terrain, attitude = attitude,
            heading = pose.heading, step = step, tilt = tilt, far = step == #a.chase,
            cam = cam,
            origin = { pose.lon, pose.lat, pose.alt },
            shape = step > 0 and shape or 0,
        }
    end
    local highs = {}
    for _, h in ipairs(id == "drone" and DRONE_HIGH or HIGH) do
        if h[1] == ONLY_HIGH then highs[#highs + 1] = h end
    end
    for _, h in ipairs(highs) do
        local high = h[2]
        for _, terrain in ipairs({ "flat", "ridge" }) do
            ridge = terrain == "ridge"
            for _, att in ipairs(ATTITUDE) do
                if id ~= "drone" or att[1] == "level" then
                    pose.alt, pose.pitch, pose.roll = GROUND + high, att[2], att[3]
                    for heading = 0, 315, 45 do
                        face(heading)
                        shapes[#shapes + 1] = corners(a)
                        shape = #shapes
                        for _ = 1, 10 do press("z") end
                        for step = #a.chase, 0, -1 do
                            mouse({ turn = 0, tilt = -1000 })
                            mouse({ turn = 0, tilt = START[id] })
                            tick()
                            record(h[1], terrain, att[1], step, "start")
                            mouse({ turn = 0, tilt = -1000 })
                            for i = 0, 18 do
                                tick()
                                record(h[1], terrain, att[1], step, i * 10)
                                mouse({ turn = 0, tilt = 10 })
                            end
                            press("a")
                        end
                    end
                end
            end
        end
    end
    press("f"); tick()
end
"#;

struct Shot {
    case: String,
    group: String,
    far: bool,
    start: bool,
    cockpit: bool,
    /// Where the follower put the camera: an eye, or the point a camera
    /// circles at its distance.
    cam: [f64; 5],
    distance: Option<f64>,
    /// The ridge behind the aircraft is up, and the aircraft's heading.
    ridge: bool,
    heading: f64,
    origin: [f64; 3],
    /// Index into the corners of each pose, 0 in the cockpit.
    shape: usize,
}

/// The shots of aircraft `id` at height `high`, and the aircraft's
/// corners where they are in each pose.
fn shots(id: &str, high: &str) -> (Vec<Shot>, Vec<Vec<[f64; 3]>>) {
    let vm = crate::test_support::Vm::new();
    super::vm::prepend_package_path(&vm.lua, &crate::test_support::fetched_plugins());
    let stub: mlua::Table = vm.lua.load(STUB).eval().expect("tps_stub");
    for part in ["prelude", "plugin"] {
        stub.get::<mlua::Function>(part)
            .and_then(|f| f.call::<()>(()))
            .unwrap_or_else(|e| panic!("{e}"));
    }
    vm.exec("tps.setup({ look_back = false })");
    vm.lua
        .load(SWEEP)
        .call::<()>((W, H, id, high))
        .unwrap_or_else(|e| panic!("{e}"));
    let records: mlua::Table = vm.lua.globals().get("records").expect("records");
    let xyz = |t: mlua::Table| -> [f64; 3] {
        [
            t.get(1).expect("x"),
            t.get(2).expect("y"),
            t.get(3).expect("z"),
        ]
    };
    let shapes: mlua::Table = vm.lua.globals().get("shapes").expect("shapes");
    let mut corners = vec![Vec::new()];
    corners.extend(shapes.sequence_values::<mlua::Table>().map(|c| {
        c.expect("shape")
            .sequence_values::<mlua::Table>()
            .map(|c| xyz(c.expect("corner")))
            .collect()
    }));
    let shots = records
        .sequence_values::<mlua::Table>()
        .map(|r| {
            let r = r.expect("record");
            let cam: mlua::Table = r.get("cam").expect("cam");
            let tilt: mlua::Value = r.get("tilt").expect("tilt");
            let step: i64 = r.get("step").expect("step");
            let case = format!(
                "{} {} {} {} heading {} step {} tilt {}",
                r.get::<String>("id").expect("id"),
                r.get::<String>("high").expect("high"),
                r.get::<String>("terrain").expect("terrain"),
                r.get::<String>("attitude").expect("attitude"),
                r.get::<f64>("heading").expect("heading"),
                step,
                tilt.to_string().expect("tilt"),
            );
            let group =
                case.split(" heading").next().unwrap_or("").to_string() + &format!(" step {step}");
            Shot {
                case,
                group,
                far: r.get("far").expect("far"),
                start: tilt.is_string(),
                cockpit: step == 0,
                cam: ["lon", "lat", "alt", "heading", "pitch"]
                    .map(|k| cam.get(k).unwrap_or(f64::NAN)),
                distance: (!cam
                    .get::<Option<bool>>("eye")
                    .expect("eye")
                    .unwrap_or(false))
                .then(|| cam.get("distance").expect("distance")),
                ridge: r.get::<String>("terrain").expect("terrain") == "ridge",
                heading: r.get("heading").expect("heading"),
                origin: xyz(r.get("origin").expect("origin")),
                shape: r.get("shape").expect("shape"),
            }
        })
        .collect();
    (shots, corners)
}

/// The ground under `ll` as the sweep's `view.elevation` has it.
fn ground(s: &Shot, ll: LonLat) -> f64 {
    let m = 6_378_137.0_f64.to_radians();
    let north = (ll.lat - s.origin[1]) * m;
    let east = (ll.lon - s.origin[0]) * m * s.origin[1].to_radians().cos();
    let (sh, ch) = s.heading.to_radians().sin_cos();
    if s.ridge && north * ch + east * sh < -1.0 {
        s.origin[2] + 10.0
    } else {
        1000.0
    }
}

/// The engine's lens for the camera the follower set, as the map draws
/// it: an eye, or circling a point at a distance, which here does not
/// climb over the ground around it as the map's does.
fn lens(s: &Shot) -> Lens {
    let [lon, lat, alt, heading, pitch] = s.cam;
    let center = LonLat { lon, lat };
    let under = ground(s, center);
    let pivot = if s.distance.is_some() { alt } else { under };
    let flat = Relief::new(2 * W, 4 * H, 3.0, pivot as f32);
    let mut v = serde_json::to_value(&flat).expect("relief");
    v["rise"] = serde_json::json!(alt - under);
    let relief: Relief = serde_json::from_value(v).expect("relief");
    let pitch = 90.0 - pitch;
    let view = View3d {
        heading,
        pitch,
        alt: Some(Alt {
            m: alt,
            sea: true,
            eye: s.distance.is_none(),
        }),
        ..View3d::default()
    };
    let zoom = s
        .distance
        .map_or(16.0, |d| zoom_for_distance(lat, d, 2 * W, pitch).min(22.0));
    Lens::new(center, zoom, view, Arc::new(relief))
}

/// The cell `p` lands in, column and row from the map's top left.
fn cell(l: &Lens, p: &[f64; 3]) -> Option<(f64, f64)> {
    l.screen(
        LonLat {
            lon: p[0],
            lat: p[1],
        },
        p[2] as f32,
        true,
    )
    .map(|(x, y)| (f64::from(x) / 2.0, f64::from(y) / 4.0))
}

/// Whether the aircraft's `corners` seen from `cam` span no more of the
/// map's height than it has inside its margins, so all of it can show.
fn fits(cam: [f64; 5], corners: &[[f64; 3]]) -> bool {
    let [lon, lat, alt, heading, pitch] = cam;
    // Metres a degree of latitude spans.
    let m = 6_378_137.0_f64.to_radians();
    let (sh, ch) = heading.to_radians().sin_cos();
    let (sp, cp) = pitch.to_radians().sin_cos();
    let fwd = [sh * sp, ch * sp, -cp];
    let up = [sh * cp, ch * cp, sp];
    let (mut lo, mut hi) = (f64::INFINITY, f64::NEG_INFINITY);
    for c in corners {
        let v = [
            (c[0] - lon) * m * lat.to_radians().cos(),
            (c[1] - lat) * m,
            c[2] - alt,
        ];
        let dot = |a: [f64; 3]| a[0] * v[0] + a[1] * v[1] + a[2] * v[2];
        let a = dot(up).atan2(dot(fwd));
        (lo, hi) = (lo.min(a), hi.max(a));
    }
    let f = W as f64 / 22.5_f64.to_radians().tan();
    hi - lo <= 2.0 * (2.0 * H as f64 - 4.0 * MARGIN).atan2(f)
}

/// The chase camera of aircraft `id` at height `high` keeps the aircraft
/// in place on screen over the ground over its whole range.
fn holds(id: &str, high: &str) {
    let (shots, corners) = shots(id, high);
    assert!(!shots.is_empty(), "no shots for {id} {high}");
    // Failed shots by what failed and in which group of cases, and the first of each.
    let mut fails = std::collections::BTreeMap::<String, (usize, String)>::new();
    let mut fail = |kind: &str, s: &Shot, why: String| {
        let e = fails
            .entry(format!("{kind}: {}", s.group))
            .or_insert((0, format!("{}: {why}", s.case)));
        e.0 += 1;
    };
    // Where the aircraft lands at the start of the farthest step, which
    // takes no fitting: column and row.
    let mut home = (f64::NAN, f64::NAN);
    for s in &shots {
        let l = lens(s);
        let eye = l.eye();
        // An eye, or the point a camera circles, which the map's climbs
        // over the ground only by its eye.
        let (at, alt) = match s.distance {
            None => (eye.at, eye.alt),
            Some(_) => (
                LonLat {
                    lon: s.cam[0],
                    lat: s.cam[1],
                },
                s.cam[2],
            ),
        };
        let under = ground(s, at);
        if alt < under {
            fail(
                "under the ground",
                s,
                format!("camera {alt:.1} m, ground {under:.1} m"),
            );
        }
        if s.cockpit {
            continue;
        }
        let Some((col, row)) = cell(&l, &s.origin) else {
            fail("off screen", s, "the aircraft".into());
            continue;
        };
        if s.far && s.start {
            home = (col, row);
        }
        let mut top = f64::INFINITY;
        let mut bottom = f64::NEG_INFINITY;
        let mut lost = 0;
        let shape = &corners[s.shape];
        for c in shape {
            match cell(&l, c) {
                Some((_, r)) => (top, bottom) = (top.min(r), bottom.max(r)),
                None => lost += 1,
            }
        }
        if lost > 0 {
            if fits([eye.at.lon, eye.at.lat, eye.alt, s.cam[3], s.cam[4]], shape) {
                fail(
                    "off screen",
                    s,
                    format!("{lost} of {} corners", shape.len()),
                );
            }
            continue;
        }
        // Moved only as far as keeps the aircraft's far end at the margin.
        let (col0, row0) = home;
        let up = row < row0 - 1.0 && bottom < H as f64 - MARGIN - 1.0;
        let down = row > row0 + 1.0 && top > MARGIN + 1.0;
        if (col - col0).abs() > 1.0 || up || down {
            fail(
                "moved",
                s,
                format!(
                    "at ({col:.1}, {row:.1}), not ({col0:.1}, {row0:.1}); rows {top:.1}..{bottom:.1}"
                ),
            );
        }
    }
    let lines: Vec<String> = fails
        .iter()
        .map(|(k, (n, first))| format!("{k}: {n}, first {first}"))
        .collect();
    assert!(
        lines.is_empty(),
        "{} shots; failed:\n{}",
        shots.len(),
        lines.join("\n")
    );
}

macro_rules! holds {
    ($($name:ident: $id:literal $high:literal,)*) => {
        $(#[test]
        fn $name() {
            holds($id, $high);
        })*
    };
}

holds! {
    the_airliner_low_keeps_its_place: "airliner" "low",
    the_airliner_at_500_m_keeps_its_place: "airliner" "500 m",
    the_airliner_at_15_km_keeps_its_place: "airliner" "15 km",
    the_airliner_in_orbit_keeps_its_place: "airliner" "orbit",
    the_fighter_low_keeps_its_place: "fighter" "low",
    the_fighter_at_500_m_keeps_its_place: "fighter" "500 m",
    the_fighter_at_15_km_keeps_its_place: "fighter" "15 km",
    the_fighter_in_orbit_keeps_its_place: "fighter" "orbit",
    the_shuttle_low_keeps_its_place: "shuttle" "low",
    the_shuttle_at_500_m_keeps_its_place: "shuttle" "500 m",
    the_shuttle_at_15_km_keeps_its_place: "shuttle" "15 km",
    the_shuttle_in_orbit_keeps_its_place: "shuttle" "orbit",
    the_drone_at_2_m_keeps_its_place: "drone" "2 m",
    the_drone_low_keeps_its_place: "drone" "low",
    the_drone_at_300_m_keeps_its_place: "drone" "300 m",
}
