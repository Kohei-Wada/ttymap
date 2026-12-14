//! The `tps` plugin's flight model and its replayed approach, stepped
//! in plain Lua.

const PRELUDE: &str = r##"
flight = require "plugin.tps.flight"
approach = require "plugin.tps.approach"
near = function(a, b, eps)
    assert(math.abs(a - b) < (eps or 1e-6), a .. " ~= " .. b)
end
-- Metres north and east of where it started.
function offset(p, lon, lat)
    local north = math.rad(p.lat - lat) * 6378137
    local east = math.rad(p.lon - lon) * 6378137 * math.cos(math.rad(lat))
    return north, east
end
function fly(p, seconds, ground)
    local pushed = false
    for _ = 1, math.floor(seconds * 10 + 0.5) do
        pushed = flight.step(p, 0.1, ground) or pushed
    end
    return pushed
end
"##;

fn run(body: &str) {
    super::runtimepath::ensure_runtime_path_for_tests();
    let lua = super::new_lua();
    super::vm::prepend_package_path(
        &lua,
        &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../plugins/lua"),
    );
    lua.load(PRELUDE).exec().expect("prelude");
    if let Err(e) = lua.load(body).exec() {
        panic!("{e}");
    }
}

#[test]
fn it_flies_straight_and_level_at_its_speed() {
    run(r#"
        local p = flight.new(138.7, 35.3, 1000, 0, 100)
        fly(p, 10)
        local north, east = offset(p, 138.7, 35.3)
        near(north, 1000, 1)
        near(east, 0, 1e-3)
        near(p.alt, 1000)
        near(p.heading, 0)
        "#);
}

#[test]
fn a_bank_turns_it_and_it_levels_out_once_the_presses_stop() {
    run(r#"
        local p = flight.new(138.7, 35.3, 1000, 90)
        flight.press(p, "turn", 1)
        flight.press(p, "turn", 1)
        flight.press(p, "turn", 1)
        flight.press(p, "turn", 1)
        assert(p.bank_in == flight.MAX_BANK)
        fly(p, 0.5)
        assert(p.bank > 30 and p.heading > 90, p.bank .. " " .. p.heading)
        fly(p, 8)
        assert(math.abs(p.bank) < 1, p.bank)
        local turned = p.heading
        fly(p, 2)
        near(p.heading, turned, 0.5)
        flight.press(p, "turn", -1)
        fly(p, 1)
        assert(p.heading < turned, "left turns left")
        "#);
}

#[test]
fn up_climbs_down_descends_and_neither_holds() {
    run(r#"
        local p = flight.new(138.7, 35.3, 1000, 0, 100)
        for _ = 1, 10 do flight.press(p, "climb", 1) end
        near(p.pitch_in, flight.MAX_PITCH)
        fly(p, 1)
        assert(p.alt > 1020, p.alt)
        fly(p, 10)
        local top = p.alt
        assert(math.abs(p.pitch) < 1, p.pitch)
        fly(p, 2)
        near(p.alt, top, 5)
        flight.press(p, "climb", -1)
        fly(p, 1)
        assert(p.alt < top)
        "#);
}

#[test]
fn the_throttle_moves_the_speed_within_its_range() {
    run(r#"
        local p = flight.new(0, 0, 1000, 0, 80)
        for _ = 1, 100 do flight.press(p, "throttle", 1) end
        near(p.target_speed, flight.MAX_SPEED)
        fly(p, 20)
        near(p.speed, flight.MAX_SPEED, 1)
        for _ = 1, 100 do flight.press(p, "throttle", -1) end
        fly(p, 20)
        near(p.speed, flight.MIN_SPEED, 1)
        "#);
}

#[test]
fn the_ground_pushes_it_up_and_it_pulls_up() {
    run(r#"
        local p = flight.new(138.7, 35.3, 950, 0, 100)
        for _ = 1, 10 do flight.press(p, "climb", -1) end
        assert(fly(p, 20, 900), "pushed")
        assert(p.alt >= 900 + flight.CLEARANCE)
        assert(p.pitch >= 0)
        -- Unknown ground is the sea.
        local q = flight.new(0, 0, 10, 0, 100)
        flight.press(q, "climb", -1)
        fly(q, 5, nil)
        assert(q.alt >= flight.CLEARANCE)
        "#);
}

#[test]
fn the_approach_turns_onto_the_final_and_stops_on_the_runway() {
    run(r#"
        local start = approach.at(0)
        near(start.heading, 60.2, 0.01)
        assert(start.alt > 700)
        local final = approach.at(80)
        near(final.heading, 330.2, 0.01)
        assert(final.pitch < 0)
        local stop = approach.at(approach.DURATION)
        near(stop.alt, 6)
        local moved = approach.at(approach.DURATION - 0.1)
        near(stop.lat, moved.lat, 1e-6)
        -- Heights only come down.
        local last = math.huge
        for t = 0, approach.DURATION, 1 do
            local a = approach.at(t).alt
            assert(a <= last + 1e-9, t)
            last = a
        end
        "#);
}
