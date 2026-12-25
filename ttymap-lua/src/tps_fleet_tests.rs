//! The aircraft flown from outside (`plugin.tps.fleet`): the control
//! methods, called as the host calls them, against the stub map of the
//! `tps` tests with more than one `on_tick` subscriber.

use super::tps_tests::PLUGIN;

const FLEET: &str = r##"
local subs = {}
ttymap.on_tick = function(fn)
    local h = { fn = fn }
    function h:remove() h.removed = true end
    subs[#subs + 1] = h
    return h
end
-- `on_tick` subscribers still on.
function subscribers()
    local n = 0
    for _, h in ipairs(subs) do if not h.removed then n = n + 1 end end
    return n
end
function tick(dt)
    dt = dt or 0.1
    clock = clock + dt
    local snapshot = {}
    for i, h in ipairs(subs) do snapshot[i] = h end
    for _, h in ipairs(snapshot) do if not h.removed then h.fn(view, dt) end end
end
function ticks(n) for _ = 1, n do tick() end end
-- No buildings unless a test puts some up.
view.roof = function() return false end
view.wall = function() return false end
view.label = function() end
models = {}
local add_model = ttymap.map.add_model
ttymap.map.add_model = function(spec)
    if spec.color == 214 then models[#models + 1] = spec end
    return add_model(spec)
end
handlers = {}
local handle = ttymap.ctl.handle
ttymap.ctl.handle = function(method, spec, fn)
    handle(method, spec, fn)
    handlers[method] = fn
end
tps.setup({})
-- Call `method`; the returned table gets `result` or `err` once it replies.
function call(method, params)
    local out = {}
    handlers[method](params or {}, function(r, e) out.replied = true; out.result = r; out.err = e end)
    return out
end
-- Call `method` and tick until it replies; raise on an error reply.
function answer(method, params)
    local out = call(method, params)
    if not out.replied then tick() end
    assert(out.replied, method .. " did not reply")
    assert(not out.err, tostring(out.err))
    return out.result
end
function failed(method, params)
    local out = call(method, params)
    if not out.replied then tick() end
    assert(out.replied and out.err, method .. " did not fail")
    return out.err
end
function ids()
    local out = {}
    for i, a in ipairs(answer("aircraft").aircraft) do out[i] = a.id end
    return table.concat(out, " ")
end
"##;

fn run(body: &str) {
    let vm = crate::test_support::Vm::new();
    super::vm::prepend_package_path(&vm.lua, &crate::test_support::fetched_plugins());
    vm.exec(super::tps_tests::PRELUDE);
    vm.exec(PLUGIN);
    vm.exec(FLEET);
    vm.exec(body);
}

#[test]
fn with_none_added_it_does_not_tick_and_the_list_is_empty() {
    run(r#"
        assert(subscribers() == 0)
        local list = answer("aircraft").aircraft
        assert(type(list) == "table" and next(list) == nil)
        assert(ttymap.json.stringify(answer("aircraft")) == '{"aircraft":[]}')
        assert(subscribers() == 0, "a read leaves no tick behind")
        "#);
}

#[test]
fn the_user_is_listed_first_only_while_the_user_flies() {
    run(r#"
        answer("aircraft_add", {})
        assert(ids() == "ai1", ids())
        choose("Fighter")
        tick()
        assert(ids() == "user ai1", ids())
        local user = answer("aircraft").aircraft[1]
        assert(user.aircraft == "fighter" and user.over_ground and user.speed > 0)
        press("f")
        tick()
        assert(ids() == "ai1", ids())
        "#);
}

#[test]
fn flying_with_none_added_ticks_only_the_flight() {
    run(r#"
        choose("Fighter")
        ticks(20)
        assert(subscribers() == 1, subscribers())
        answer("aircraft")
        assert(subscribers() == 1, subscribers())
        "#);
}

#[test]
fn add_answers_the_aircraft_after_its_first_frame_and_names_it() {
    run(r#"
        local a = answer("aircraft_add", { lon = 138.7, lat = 35.3, alt = 1500, heading = 90, speed = 200,
            label = "wing", color = 214 })
        assert(a.id == "ai1" and a.label == "wing" and a.aircraft == "fighter", a.id)
        near(a.alt, 1500, 1)
        near(a.over_ground, 500, 1)
        near(a.heading, 90, 0.1)
        assert(a.wall == false and #a.ahead == 4 and a.touching == false)
        assert(a.hits.ground == 0 and a.hits.building == 0)
        assert(#models == 1 and models[1].faces, "drawn as the user's is")
        assert(answer("aircraft_add", { color = 214 }).id == "ai2")
        assert(answer("aircraft_add", { id = "lead", aircraft = "airliner" }).aircraft == "airliner")
        assert(failed("aircraft_add", { id = "ai1" }) == "id ai1 is taken")
        assert(failed("aircraft_add", { id = "user" }) == "id user is taken")
        assert(failed("aircraft_add", { aircraft = "nope" }) == "no aircraft nope")
        "#);
}

#[test]
fn removing_takes_it_off_the_map_and_the_last_one_stops_the_tick() {
    run(r#"
        answer("aircraft_add", { color = 214 })
        answer("aircraft_add", {})
        assert(subscribers() == 1)
        assert(answer("aircraft_remove", { id = "ai1" }).removed == "ai1")
        assert(models[1].removed)
        assert(ids() == "ai2", ids())
        assert(failed("aircraft_remove", { id = "ai1" }) == "no aircraft ai1")
        answer("aircraft_remove", { id = "ai2" })
        tick()
        assert(subscribers() == 0, subscribers())
        "#);
}

#[test]
fn the_autopilot_holds_a_heading_a_height_and_a_speed() {
    run(r#"
        answer("aircraft_add", { lon = 138.7, lat = 35.3, alt = 1500, heading = 0, speed = 200 })
        local a = answer("stick", { id = "ai1", heading = 90, alt = 1800, speed = 300 })
        assert(a.hold.heading == 90 and a.hold.alt == 1800 and a.hold.speed == 300)
        ticks(300)
        a = answer("aircraft").aircraft[1]
        near(a.heading, 90, 1)
        near(a.alt, 1800, 5)
        near(a.speed, 300, 1)
        assert(next(answer("stick", { id = "ai1", off = true }).hold or {}) == nil)
        "#);
}

#[test]
fn a_raw_stick_banks_for_its_seconds_then_levels_out() {
    run(r#"
        answer("aircraft_add", { lon = 138.7, lat = 35.3, alt = 1500, heading = 0, speed = 200 })
        answer("stick", { id = "ai1", turn = 1, seconds = 1 })
        ticks(5)
        local a = answer("aircraft").aircraft[1]
        assert(a.bank > 30 and a.heading > 0 and a.heading < 180, a.bank .. " " .. a.heading)
        ticks(60)
        assert(math.abs(answer("aircraft").aircraft[1].bank) < 1)
        assert(failed("stick", { id = "nope", turn = 1 }) == "no aircraft nope")
        "#);
}

#[test]
fn it_flies_a_quarter_faster_than_the_users_top_speed() {
    run(r#"
        local top = FIGHTER.max_speed
        answer("aircraft_add", { lon = 138.7, lat = 35.3, alt = 3000, heading = 0, speed = top })
        assert(answer("stick", { id = "ai1", speed = 1e6 }).hold.speed == top * 1.25)
        ticks(100)
        near(answer("aircraft").aircraft[1].speed, top * 1.25, 1)
        assert(FIGHTER.max_speed == top, "the user's aircraft keeps its own")
        answer("aircraft_add", { id = "d", aircraft = "drone" })
        local fast = require("plugin.tps.aircraft.drone").speeds[3].h
        assert(answer("stick", { id = "d", speed = 1e6 }).hold.speed == fast * 1.25)
        "#);
}

#[test]
fn a_drone_moves_on_each_axis_of_its_stick() {
    run(r#"
        answer("aircraft_add", { id = "d", aircraft = "drone", lon = 138.7, lat = 35.3, heading = 0 })
        local a = answer("stick", { id = "d", fwd = 1, up = 1, seconds = 2 })
        ticks(20)
        local b = answer("aircraft").aircraft[1]
        assert(b.lat > a.lat and b.alt > a.alt, b.lat .. " " .. b.alt)
        "#);
}

#[test]
fn wall_looks_along_each_heading_and_says_where_none_are_loaded() {
    run(r#"
        answer("aircraft_add", { lon = 138.7, lat = 35.3, alt = 1100 })
        view.wall = function(_, lon, lat, alt, heading)
            if heading == 90 then return 120.4, 1300.7, 270 end
            if heading == 180 then return nil end
            return false
        end
        local out = answer("wall", { id = "ai1", headings = { 90, 0, 180 } })
        assert(out[1].heading == 90 and out[1].m == 120 and out[1].top == 1300)
        assert(out[2].m == false and out[2].top == nil)
        assert(out[3].m == "unknown")
        assert(answer("wall", { id = "ai1", headings = 90 })[1].m == 120)
        assert(failed("wall", { id = "ai1", headings = "x" }) == "headings: a number or a list of numbers")
        assert(failed("wall", { id = "ai1", headings = {} }) == "headings: a number or a list of numbers")
        assert(failed("wall", { id = "nope", headings = 0 }) == "no aircraft nope")
        view.wall = function() return nil end
        tick()
        assert(answer("aircraft").aircraft[1].wall == "unknown")
        "#);
}

#[test]
fn a_building_stops_it_and_counts_as_a_hit() {
    run(r#"
        answer("aircraft_add", { lon = 138.7, lat = 35.3, alt = 1100, heading = 0, speed = 100 })
        view.roof = function() return 1200 end
        ticks(3)
        local a = answer("aircraft").aircraft[1]
        assert(a.hits.building == 1, a.hits.building)
        assert(a.alt >= 1200, "lifted over the roof as the user's is")
        "#);
}

#[test]
fn held_low_over_water_it_meets_no_floor_and_pressed_down_it_does() {
    run(r#"
        view.elevation = function() return 0 end
        view.water = function() return true end
        answer("aircraft_add", { alt = 8, heading = 90, speed = 200, color = 214 })
        answer("stick", { id = "ai1", alt = 8 })
        ticks(100)
        local a = answer("aircraft").aircraft[1]
        assert(a.alt > 5 and a.alt < 11, a.alt)
        assert(a.hits.ground == 0, "8 m over water is over its floor: " .. a.hits.ground)
        answer("stick", { id = "ai1", alt = -50 })
        ticks(50)
        a = answer("aircraft").aircraft[1]
        assert(a.hits.ground == 1, "down on it: " .. a.hits.ground)
        "#);
}
