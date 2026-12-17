//! The `aircraft` plugin's motion between fixes and its 3D models, in
//! plain Lua.

const PRELUDE: &str = r##"
motion = require "plugin.aircraft.motion"
-- An OpenSky state vector: icao, callsign, ..., time_position 4,
-- lon 6, lat 7, baro 8, on_ground 9, speed 10, track 11, climb 12, geo 14.
function plane(id, lon, lat, alt, speed, track, time, climb)
    return { id, "TEST1   ", "", time, time, lon, lat, alt, false, speed, track, climb or 0, nil, alt }
end
function near(a, b, eps)
    assert(math.abs(a - b) < (eps or 1e-6), a .. " ~= " .. b)
end
-- Metres north and east of `lat0`, `lon0`.
function offset(lon, lat, lon0, lat0)
    local north = math.rad(lat - lat0) * 6378137
    local east = math.rad(lon - lon0) * 6378137 * math.cos(math.rad(lat0))
    return north, east
end
"##;

fn run(body: &str) {
    super::runtimepath::ensure_runtime_path_for_tests();
    let lua = super::new_lua();
    super::vm::prepend_package_path(&lua, &crate::test_support::fetched_plugins());
    crate::test_support::exec(&lua, PRELUDE);
    crate::test_support::exec(&lua, body);
}

#[test]
fn a_plane_flies_on_from_its_fix_at_its_speed_heading_and_climb() {
    run(r#"
        motion.update({ plane("a", 139.0, 35.0, 3000, 100, 0, 1000, 5) }, 50, 1004)
        local lon, lat, alt, heading = motion.at(motion.tracks.a, 60)
        local north, east = offset(lon, lat, 139.0, 35.0)
        near(north, 1400, 1)
        near(east, 0, 1e-3)
        near(alt, 3070)
        near(heading, 0)
        "#);
}

#[test]
fn a_new_fix_is_eased_into_without_a_jump() {
    run(r#"
        motion.update({ plane("a", 139.0, 35.0, 3000, 100, 90, 1000) }, 0, 1000)
        local lon0, lat0 = motion.at(motion.tracks.a, 10)
        -- The next fix puts it 300 m further east than carried on.
        local ahead = 1300 / (6378137 * math.cos(math.rad(35))) * 180 / math.pi
        motion.update({ plane("a", 139.0 + ahead, 35.0, 3000, 100, 90, 1010) }, 10, 1010)
        local lon1, lat1 = motion.at(motion.tracks.a, 10)
        local north, east = offset(lon1, lat1, lon0, lat0)
        near(north, 0, 1e-3)
        near(east, 0, 1e-3)
        local last = 0
        for i = 1, 40 do
            local lon, lat = motion.at(motion.tracks.a, 10 + i * 0.1)
            local _, e = offset(lon, lat, 139.0, 35.0)
            local step = e - last
            -- At most its own 10 m plus the fastest the 300 m fades.
            assert(i == 1 or step < 10 + 0.1 * 1.5 * 300 / motion.EASE + 1e-6, "no lurch: " .. step)
            last = e
        end
        local lon, lat = motion.at(motion.tracks.a, 10 + motion.EASE)
        local _, east = offset(lon, lat, 139.0, 35.0)
        near(east, 1300 + 100 * motion.EASE, 1)
        "#);
}

#[test]
fn a_turn_seen_between_fixes_goes_on() {
    run(r#"
        motion.update({ plane("a", 139.0, 35.0, 3000, 100, 0, 1000) }, 0, 1000)
        motion.update({ plane("a", 139.0, 35.01, 3000, 100, 20, 1010) }, 10, 1010)
        local _, _, _, heading = motion.at(motion.tracks.a, 15)
        near(heading, 30, 1e-6)
        local _, _, _, later = motion.at(motion.tracks.a, 60)
        near(later, 50, 1e-6)
        "#);
}

#[test]
fn a_stale_fix_stays_put_and_a_far_one_jumps() {
    run(r#"
        motion.update({ plane("a", 139.0, 35.0, 3000, 100, 0, 800) }, 0, 1000)
        local lon, lat, alt = motion.at(motion.tracks.a, 20)
        near(lon, 139.0)
        near(lat, 35.0)
        near(alt, 3000)
        motion.update({ plane("a", 139.0, 35.5, 3000, 100, 0, 1020) }, 20, 1020)
        lon, lat = motion.at(motion.tracks.a, 20)
        near(lat, 35.5)
        "#);
}

#[test]
fn a_plane_the_feed_drops_is_dropped() {
    run(r#"
        motion.update({ plane("a", 139, 35, 3000, 100, 0, 1000), plane("b", 139, 35, 3000, 100, 0, 1000) }, 0, 1000)
        motion.update({ plane("b", 139, 35.01, 3000, 100, 0, 1010) }, 10, 1010)
        assert(motion.tracks.a == nil and motion.tracks.b ~= nil)
        "#);
}

#[test]
fn models_keep_a_size_to_see_out_to_the_horizon() {
    run(r#"
        local added, removed = {}, 0
        ttymap = { map = { add_model = function(spec)
            local m = { spec = spec }
            function m:set(p) self.pose = p end
            function m:remove() removed = removed + 1 end
            added[#added + 1] = m
            return m
        end } }
        local models = require "plugin.aircraft.models"
        local view = models.view({ lon = 139.78, lat = 35.55, alt = 500, fov = 60 }, 200)
        -- 300 m off, an airliner is forty dots across: the whole shape.
        local kind, scale = models.place(view, 139.78, 35.5527, 600)
        assert(kind == "shape" and scale == 1, kind)
        -- 100 km off it draws its strokes, big enough to see.
        local far_kind, far_scale = models.place(view, 139.78, 36.45, 10000)
        assert(far_kind == "far", far_kind)
        local dots = 39 * far_scale * 2 * (200 / (2 * math.tan(math.rad(30)))) / 100000
        assert(dots >= models.MIN_DOTS and dots < models.MIN_DOTS * 1.2, dots)
        -- 500 km off, at 3 km, it is under the horizon.
        assert(models.place(view, 139.78, 40.05, 3000) == nil)

        local pose = { lon = 139.78, lat = 35.5527, alt = 600, heading = 90, pitch = 0 }
        models.show("a", pose, "shape", 1, "aircraft")
        models.show("a", pose, "shape", 1, "aircraft")
        assert(#added == 1 and added[1].pose.heading == 90 and added[1].spec.faces)
        models.show("a", pose, "far", 2, "aircraft")
        assert(#added == 2 and removed == 1 and not added[2].spec.faces)
        models.sweep()
        models.sweep()
        assert(removed == 2, "gone once not shown")
        "#);
}
