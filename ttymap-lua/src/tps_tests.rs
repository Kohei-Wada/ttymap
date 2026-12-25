//! The `tps` plugin's flight model, stepped in plain Lua.

pub(super) const PRELUDE: &str = r##"
flight = require "plugin.tps.plane"
AIRLINER = require("plugin.tps.aircraft.airliner").handling
FIGHTER = require("plugin.tps.aircraft.fighter").handling
SHUTTLE = require("plugin.tps.aircraft.shuttle").handling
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
    super::vm::prepend_package_path(&lua, &crate::test_support::fetched_plugins());
    crate::test_support::exec(&lua, PRELUDE);
    crate::test_support::exec(&lua, body);
}

#[test]
fn it_flies_straight_and_level_at_its_speed() {
    run(r#"
        local p = flight.new(AIRLINER, 138.7, 35.3, 1000, 0, 100)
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
        local p = flight.new(AIRLINER, 138.7, 35.3, 1000, 90)
        flight.press(p, "turn", 1)
        flight.press(p, "turn", 1)
        flight.press(p, "turn", 1)
        flight.press(p, "turn", 1)
        assert(p.bank_in == AIRLINER.max_bank)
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
        local p = flight.new(AIRLINER, 138.7, 35.3, 1000, 0, 100)
        for _ = 1, 10 do flight.press(p, "climb", 1) end
        near(p.pitch_in, AIRLINER.max_pitch)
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
        local p = flight.new(AIRLINER, 0, 0, 1000, 0, 80)
        for _ = 1, 100 do flight.press(p, "throttle", 1) end
        near(p.target_speed, AIRLINER.max_speed)
        fly(p, 20)
        near(p.speed, AIRLINER.max_speed, 1)
        for _ = 1, 100 do flight.press(p, "throttle", -1) end
        fly(p, 20)
        near(p.speed, AIRLINER.min_speed, 1)
        "#);
}

#[test]
fn the_throttle_steps_coarser_above_cruise() {
    run(r#"
        local p = flight.new(AIRLINER, 0, 0, 1000, 0, 240)
        local seen = {}
        for _ = 1, 3 do
            flight.press(p, "throttle", 1)
            seen[#seen + 1] = p.target_speed
        end
        for _ = 1, 3 do
            flight.press(p, "throttle", -1)
            seen[#seen + 1] = p.target_speed
        end
        assert(table.concat(seen, " ") == "250 300 350 300 250 240", table.concat(seen, " "))
        "#);
}

#[test]
fn it_climbs_faster_the_faster_it_flies() {
    run(r#"
        local p = flight.new(AIRLINER, 138.7, 35.3, 1000, 0, AIRLINER.max_speed)
        for _ = 1, 10 do flight.press(p, "climb", 1) end
        fly(p, 1)
        assert(p.alt > 1300, p.alt)
        "#);
}

#[test]
fn the_ground_pushes_it_up_and_it_pulls_up() {
    run(r#"
        local p = flight.new(AIRLINER, 138.7, 35.3, 950, 0, 100)
        for _ = 1, 10 do flight.press(p, "climb", -1) end
        assert(fly(p, 20, 900), "pushed")
        assert(p.alt >= 900 + flight.CLEARANCE)
        assert(p.pitch >= 0)
        -- Unknown ground is the sea.
        local q = flight.new(AIRLINER, 0, 0, 10, 0, 100)
        flight.press(q, "climb", -1)
        fly(q, 5, nil)
        assert(q.alt >= flight.CLEARANCE)
        "#);
}

#[test]
fn the_airliner_handles_as_it_did() {
    run(r#"
        local a = AIRLINER
        local got = { a.max_bank, a.bank_step, a.max_pitch, a.pitch_step,
                      a.turn_rate, a.attitude_tau, a.speed_tau, a.start_speed }
        assert(table.concat(got, " ") == "45 15 20 5 20 0.3 1.5 80", table.concat(got, " "))
        local p = flight.new(a, 138.7, 35.3, 1000, 0)
        assert(p.speed == 80 and p.target_speed == 80)
        "#);
}

#[test]
fn the_fighter_banks_steeper_and_turns_faster() {
    run(r#"
        local p = flight.new(FIGHTER, 138.7, 35.3, 1000, 0)
        for _ = 1, 3 do flight.press(p, "turn", 1) end
        near(p.bank_in, FIGHTER.max_bank)
        assert(FIGHTER.max_bank > AIRLINER.max_bank)
        local h
        for i = 1, 20 do
            if i == 11 then h = p.heading end
            flight.press(p, "turn", 1)
            fly(p, 0.1)
        end
        near(p.heading - h, FIGHTER.turn_rate, 0.5)
        assert(FIGHTER.turn_rate > 2 * AIRLINER.turn_rate)
        "#);
}

#[test]
fn the_fighter_climbs_steeper_and_its_speed_follows_sooner() {
    run(r#"
        local f = flight.new(FIGHTER, 138.7, 35.3, 1000, 0, 250)
        local a = flight.new(AIRLINER, 138.7, 35.3, 1000, 0, 250)
        for _ = 1, 10 do
            flight.press(f, "climb", 1)
            flight.press(a, "climb", 1)
        end
        near(f.pitch_in, FIGHTER.max_pitch)
        fly(f, 0.5); fly(a, 0.5)
        local fa, aa = f.alt, a.alt
        fly(f, 0.5); fly(a, 0.5)
        near((f.alt - fa) * 2, 250 * math.sin(math.rad(FIGHTER.max_pitch)), 3)
        assert(f.alt - fa > 1.8 * (a.alt - aa), (f.alt - fa) .. " " .. (a.alt - aa))
        for _ = 1, 10 do
            flight.press(f, "throttle", 1)
            flight.press(a, "throttle", 1)
        end
        fly(f, 1); fly(a, 1)
        assert(f.speed > 650 and a.speed < 550, f.speed .. " " .. a.speed)
        assert(flight.new(FIGHTER, 0, 0, 0, 0).speed == FIGHTER.start_speed)
        "#);
}

#[test]
fn each_plane_climbs_to_its_own_ceiling() {
    run(r#"
        for plane, top in pairs({ [AIRLINER] = 12000, [FIGHTER] = 15000 }) do
            assert(plane.ceiling == top)
            local p = flight.new(plane, 0, 0, top - 2000, 0, AIRLINER.max_speed)
            for _ = 1, 60 do
                flight.press(p, "climb", 1)
                fly(p, 0.5)
            end
            near(p.alt, top)
        end
        "#);
}

#[test]
fn the_shuttle_climbs_free_past_1000_km_in_three_minutes() {
    run(r#"
        local p = flight.new(SHUTTLE, 139.78, 35.55, 15, 0)
        for _ = 1, 20 do flight.press(p, "throttle", 1) end
        -- K held: the terminal repeats it 25 times a second.
        local t = 0
        while p.alt < 1000000 and t < 180 do
            flight.press(p, "climb", 1)
            flight.step(p, 0.04)
            t = t + 0.04
            assert(not p.orbit, "free at " .. p.alt)
        end
        assert(p.alt > 1000000 and t < 180, p.alt)
        "#);
}

#[test]
fn free_it_crosses_100_km_both_ways_without_a_jump() {
    run(r#"
        local p = flight.new(SHUTTLE, 139, 35, 99000, 90, 3000)
        p.pitch, p.pitch_in = 30, 30
        local function across(want)
            local crossed = false
            for _ = 1, 100 do
                local alt, speed, heading, pitch = p.alt, p.speed, p.heading, p.pitch
                flight.step(p, 0.1)
                assert(not p.orbit, "free at " .. p.alt)
                near(p.alt - alt, 300 * math.sin(math.rad(p.pitch)), 1)
                near(p.speed, speed, 1e-6)
                near(p.heading, heading, 1e-9)
                near(p.pitch, pitch, 1e-3)
                crossed = crossed or (alt - SHUTTLE.orbit_above) * (p.alt - SHUTTLE.orbit_above) < 0
            end
            assert(crossed and (p.alt > SHUTTLE.orbit_above) == want, p.alt)
        end
        across(true)
        for _ = 1, 6 do flight.press(p, "climb", -1) end
        fly(p, 2)
        across(false)
        "#);
}

#[test]
fn far_out_held_k_brings_the_moon_s_distance_minutes_away_and_coming_down_slows_it() {
    run(r#"
        near(flight.top(SHUTTLE, 50000), SHUTTLE.max_speed)
        near(flight.top(SHUTTLE, SHUTTLE.orbit_above), SHUTTLE.max_speed)
        near(flight.top(SHUTTLE, SHUTTLE.orbit_above + SHUTTLE.speed_reach), 2 * SHUTTLE.max_speed)
        assert(flight.top(FIGHTER, 1e9) == FIGHTER.max_speed)
        local p = flight.new(SHUTTLE, 139.78, 35.55, 15, 0)
        local t = 0
        while p.alt < 384400000 and t < 600 do
            flight.press(p, "throttle", 1)
            flight.press(p, "climb", 1)
            flight.step(p, 0.04)
            t = t + 0.04
        end
        assert(t < 300, t)
        -- Nose down, no throttle: back to the ground, slower and slower.
        for _ = 1, 15 do flight.press(p, "climb", -1) end
        local marks, last = { 1e8, 1e7, 1e6, SHUTTLE.orbit_above }, math.huge
        t = 0
        for _, m in ipairs(marks) do
            while p.alt > m and t < 600 do
                flight.step(p, 0.04)
                t = t + 0.04
            end
            assert(p.speed < last and p.speed < flight.top(SHUTTLE, m) * 1.1, m .. ": " .. p.speed)
            last = p.speed
        end
        assert(t < 300 and not p.orbit, t)
        local landed = false
        t = 0
        while t < 600 and not landed do
            if p.alt < 15000 then flight.press(p, "throttle", -1) end
            flight.press(p, "climb", -1)
            landed = flight.step(p, 0.04, 0)
            t = t + 0.04
        end
        assert(landed and p.alt == flight.CLEARANCE, p.alt)
        fly(p, 30, 0)
        near(p.speed, SHUTTLE.min_speed, 1)
        "#);
}

#[test]
fn above_hold_above_the_nose_stays_and_below_it_levels_out() {
    run(r#"
        local p = flight.new(SHUTTLE, 0, 0, 50000, 0, 3000)
        for _ = 1, 3 do flight.press(p, "climb", -1) end
        fly(p, 5)
        near(p.pitch, -30, 0.1)
        local low = flight.new(SHUTTLE, 0, 0, 5000, 0, 300)
        for _ = 1, 3 do flight.press(low, "climb", -1) end
        fly(low, 8)
        assert(math.abs(low.pitch) < 1, low.pitch)
        -- Without hold_above, as the fighter, it levels out high up too.
        local f = flight.new(FIGHTER, 0, 0, 14000, 0, 250)
        for _ = 1, 3 do flight.press(f, "climb", -1) end
        fly(f, 8)
        assert(math.abs(f.pitch) < 1, f.pitch)
        "#);
}

#[test]
fn high_up_the_least_speed_rises_with_the_height() {
    run(r#"
        local tau = flight.HIGH_TAU
        for _, alt in ipairs({ 30000, 60000, 100000 }) do
            local p = flight.new(SHUTTLE, 0, 0, alt, 0, 3000)
            for _ = 1, 40 do flight.press(p, "throttle", -1) end
            near(p.target_speed, SHUTTLE.min_speed)
            fly(p, 20)
            near(p.speed, SHUTTLE.min_speed + (alt - SHUTTLE.hold_above) / tau, 1)
        end
        -- Under it the throttle has the say again.
        local low = flight.new(SHUTTLE, 0, 0, 10000, 0, 3000)
        for _ = 1, 40 do flight.press(low, "throttle", -1) end
        fly(low, 15)
        near(low.speed, SHUTTLE.min_speed, 1)
        "#);
}

/// `beside_iss(t, free)`: the ISS at `t` on a fixed TLE, and a shuttle
/// there flying as it does over the ground, in orbit unless `free`; `apart(p, t)`: metres between
/// the shuttle and the ISS at `t`.
const ISS: &str = r#"
ISS = ttymap.sgp4.parse_tle([[ISS (ZARYA)
1 25544U 98067A   26331.91134031  .00003140  00000+0  63767-4 0  9997
2 25544  51.6314 209.8520 0007387  72.3375 287.8420 15.49635013597133]])
-- An hour after the TLE's epoch.
T = 1795816339 + 3600
local A, E2 = 6378137, (2 - 1 / 298.257223563) / 298.257223563
function xyz(lon, lat, alt)
    local l, f = math.rad(lon), math.rad(lat)
    local n = A / math.sqrt(1 - E2 * math.sin(f) ^ 2)
    return { (n + alt) * math.cos(f) * math.cos(l), (n + alt) * math.cos(f) * math.sin(l), (n * (1 - E2) + alt) * math.sin(f) }
end
function iss(t)
    local q = ttymap.sgp4.propagate(ISS, t)
    return xyz(q.lon, q.lat, q.alt), q
end
function beside_iss(t, free)
    local a, b = iss(t - 0.5), iss(t + 0.5)
    local _, q = iss(t)
    local l, f = math.rad(q.lon), math.rad(q.lat)
    local v = { b[1] - a[1], b[2] - a[2], b[3] - a[3] }
    local ve = -math.sin(l) * v[1] + math.cos(l) * v[2]
    local vn = -math.sin(f) * math.cos(l) * v[1] - math.sin(f) * math.sin(l) * v[2] + math.cos(f) * v[3]
    local vu = math.cos(f) * math.cos(l) * v[1] + math.cos(f) * math.sin(l) * v[2] + math.sin(f) * v[3]
    local flat = math.sqrt(ve * ve + vn * vn)
    local p = flight.new(SHUTTLE, q.lon, q.lat, q.alt, math.deg(math.atan(ve, vn)), math.sqrt(flat * flat + vu * vu))
    p.pitch = math.deg(math.atan(vu, flat))
    p.pitch_in = p.pitch
    if not free then assert(flight.toggle(p) == nil) end
    return p
end
function apart(p, t)
    local a, b = xyz(p.lon, p.lat, p.alt), iss(t)
    return math.sqrt((a[1] - b[1]) ^ 2 + (a[2] - b[2]) ^ 2 + (a[3] - b[3]) ^ 2)
end
"#;

/// With the `ttymap` global, for `ttymap.sgp4`.
fn run_iss(body: &str) {
    let vm = crate::test_support::Vm::new();
    super::vm::prepend_package_path(&vm.lua, &crate::test_support::fetched_plugins());
    vm.exec(PRELUDE);
    vm.exec(ISS);
    vm.exec(body);
}

#[test]
fn beside_the_iss_with_no_input_the_shuttle_stays_with_it_for_a_minute() {
    run_iss(
        r#"
        local p = beside_iss(T)
        local worst = 0
        for i = 1, 3600 do
            flight.step(p, 1 / 60)
            if i % 60 == 0 then worst = math.max(worst, apart(p, T + i / 60)) end
        end
        assert(worst < 100, worst)
        -- However long the frames: one long one, then a hitch.
        local q = beside_iss(T)
        flight.step(q, 0.01)
        flight.step(q, 3)
        assert(apart(q, T + 3.01) < 1, apart(q, T + 3.01))
        "#,
    );
}

#[test]
fn switched_into_orbit_beside_the_iss_it_stays_with_it_and_switched_out_flies_on_free() {
    run_iss(
        r#"
        local p = beside_iss(T, true)
        flight.step(p, 1 / 60)
        assert(not p.orbit, "free until switched")
        assert(flight.toggle(p) == nil)
        local worst = 0
        for i = 1, 3600 do
            flight.step(p, 1 / 60)
            assert(p.orbit, "in orbit")
            if i % 60 == 0 then worst = math.max(worst, apart(p, T + 1 / 60 + i / 60)) end
        end
        assert(worst < 100, worst)
        -- Out of orbit: where it was, as fast, the same way, the nose where its path went.
        local function pose(q) return { q.lon, q.lat, q.alt, q.speed, q.heading, q.orbit and q.gamma + q.pitch or q.pitch } end
        local before = pose(p)
        assert(flight.toggle(p) == nil)
        assert(not p.orbit and not p.orbiting)
        local after = pose(p)
        for i = 1, 6 do near(after[i], before[i], 1e-9) end
        local alt = p.alt
        flight.step(p, 1 / 60)
        assert(not p.orbit, "stays free")
        near(p.speed, before[4], 1e-6)
        near(p.alt - alt, before[4] / 60 * math.sin(math.rad(before[6])), 1e-3)
        -- Not below 100 km.
        local low = flight.new(SHUTTLE, 0, 0, 90000, 0, 3000)
        assert(flight.toggle(low) == "orbit only over 100 km")
        flight.step(low, 0.1)
        assert(not low.orbit)
        assert(flight.toggle(flight.new(FIGHTER, 0, 0, 200000, 0)) == "no orbit for this aircraft")
        "#,
    );
}

#[test]
fn in_orbit_slower_sinks_faster_climbs_and_each_press_pushes_a_fixed_step() {
    run_iss(
        r#"
        local function after(seconds, ...)
            local p = beside_iss(T)
            flight.step(p, 0)
            for _, k in ipairs({ ... }) do flight.press(p, k[1], k[2]) end
            for _ = 1, seconds * 60 do flight.step(p, 1 / 60) end
            local _, q = iss(T + seconds)
            return p, q
        end
        local slow, q = after(60, { "throttle", -1 })
        assert(slow.alt < q.alt - 30, slow.alt - q.alt)
        local fast = after(60, { "throttle", 1 })
        assert(fast.alt > q.alt + 30, fast.alt - q.alt)
        -- Against one flown with no press: m/s faster along, right of and over its path.
        local still = after(10)
        local o = still.orbit
        local function pushed(p)
            local l, f = math.rad(still.lon), math.rad(still.lat)
            local e = { -math.sin(l), math.cos(l), 0 }
            local n = { -math.sin(f) * math.cos(l), -math.sin(f) * math.sin(l), math.cos(f) }
            local u = { math.cos(f) * math.cos(l), math.cos(f) * math.sin(l), math.sin(f) }
            local function dot(x, y) return x[1] * y[1] + x[2] * y[2] + x[3] * y[3] end
            -- Its path in space, not over the turning ground.
            local w = 7.2921158553e-5
            local v = { o[4] - w * o[2], o[5] + w * o[1], o[6] }
            local ve, vn = dot(v, e), dot(v, n)
            local h = math.sqrt(ve * ve + vn * vn)
            local ahead, right = {}, {}
            for i = 1, 3 do
                ahead[i] = (ve * e[i] + vn * n[i]) / h
                right[i] = (vn * e[i] - ve * n[i]) / h
            end
            local d = { p.orbit[4] - o[4], p.orbit[5] - o[5], p.orbit[6] - o[6] }
            return dot(d, ahead), dot(d, right), dot(d, u)
        end
        local a, r, u = pushed(after(10, { "turn", 1 }))
        near(r, flight.NUDGE, 0.02)
        near(a, 0, 0.02)
        near(u, 0, 0.02)
        a, r, u = pushed(after(10, { "turn", -1 }, { "turn", -1 }, { "turn", -1 }))
        near(r, -3 * flight.NUDGE, 0.05)
        a, r, u = pushed(after(10, { "climb", 1 }))
        near(u, flight.NUDGE, 0.02)
        near(r, 0, 0.02)
        a, r, u = pushed(after(10, { "climb", -1 }, { "climb", 1 }, { "climb", -1 }))
        near(u, -flight.NUDGE, 0.02)
        a, r, u = pushed(after(10, { "throttle", 1 }))
        near(a, SHUTTLE.speed_step, 0.1)
        -- And it does not bank or pitch for it.
        local p = after(1, { "turn", 1 }, { "climb", 1 })
        assert(p.bank == 0 and p.pitch == 0, p.bank .. " " .. p.pitch)
        "#,
    );
}

#[test]
fn in_orbit_it_tells_how_far_the_picked_satellite_is_and_how_fast_it_closes() {
    run_iss(
        r#"
        local p = beside_iss(T)
        flight.step(p, 0)
        flight.press(p, "throttle", -1)
        local apart_at, r, c = {}, nil, nil
        for i = 1, 12 * 60 do
            flight.step(p, 1 / 60)
            if i % 60 == 0 then apart_at[i / 60] = apart(p, T + i / 60) end
            if i == 10 * 60 then r, c = flight.closing(p, ISS, T + 10) end
        end
        near(r, apart_at[10], 0.01)
        -- 20 m/s slower: it falls back at about that.
        near(c, -(apart_at[11] - apart_at[9]) / 2, 0.2)
        assert(c < -15 and c > -21, c)
        assert(flight.target_line(p, T + 12) == nil, "nothing picked")
        package.loaded["plugin.satellite"] = { target = function() return { name = "ISS", tle = ISS } end }
        local line = flight.target_line(p, T + 12)
        assert(line:find(string.format("^ISS %d m, .*, opening %.0f m/s$", math.floor(apart_at[12] + 0.5),
            select(2, flight.closing(p, ISS, T + 12)) * -1)), line)
        -- One that stands still over the ground, now: a number, not NaN.
        local propagate = ttymap.sgp4.propagate
        ttymap.sgp4.propagate = function() return { lon = 0, lat = 0, alt = 35786000, speed = 0 } end
        local far, rate = flight.closing(p, ISS)
        ttymap.sgp4.propagate = propagate
        assert(far == far and rate == rate and far > 3e7, far .. " " .. rate)
        -- Under 100 km it says nothing.
        assert(flight.target_line(flight.new(SHUTTLE, 0, 0, 50000, 0), T) == nil)
        "#,
    );
}

#[test]
fn in_orbit_it_tells_whether_the_target_is_ahead_above_or_right_as_its_presses_push() {
    run_iss(
        r#"
        -- Where the ISS is from a shuttle pushed once from beside it, 10 s on.
        local function after(what, sign)
            local p = beside_iss(T)
            flight.step(p, 0)
            for _ = 1, 3 do flight.press(p, what, sign) end
            for _ = 1, 600 do flight.step(p, 1 / 60) end
            local a, r, u = flight.offset(p, ISS, T + 10)
            near(math.sqrt(a * a + r * r + u * u), (flight.closing(p, ISS, T + 10)), 0.01)
            return a, r, u, p
        end
        local a, r, u = after("climb", 1)
        assert(u < -25 and math.abs(a) < 10 and math.abs(r) < 1, a .. " " .. r .. " " .. u)
        a, r, u = after("turn", 1)
        assert(r < -25 and math.abs(a) < 10 and math.abs(u) < 10, a .. " " .. r .. " " .. u)
        a, r, u = after("turn", -1)
        assert(r > 25, r)
        local p
        a, r, u, p = after("throttle", -1)
        assert(a > 500 and math.abs(r) < 1 and math.abs(u) < 50, a .. " " .. r .. " " .. u)
        package.loaded["plugin.satellite"] = { target = function() return { name = "ISS", tle = ISS } end }
        local function m(x) return math.floor(math.abs(x) + 0.5) end
        local line = flight.target_line(p, T + 10)
        local want = string.format("ISS %d m, %d m ahead, %d m %s, %d m %s, opening ", m((flight.closing(p, ISS, T + 10))),
            m(a), m(u), u >= 0 and "above" or "below", m(r), r >= 0 and "right" or "left")
        assert(line:sub(1, #want) == want, line .. " | " .. want)
        package.loaded["plugin.satellite"] = nil
        assert(flight.offset(flight.new(SHUTTLE, 0, 0, 50000, 0), ISS, T) == nil, "not in orbit")
        "#,
    );
}

#[test]
fn falling_out_of_orbit_it_flies_on_as_a_plane() {
    run(r#"
        local p = flight.new(SHUTTLE, 139, 35, 100500, 90, 3000)
        p.pitch = -10
        flight.toggle(p)
        flight.step(p, 0)
        assert(p.orbit)
        local before
        for _ = 1, 200 do
            before = p.alt
            flight.step(p, 0.1)
            if p.alt < SHUTTLE.orbit_above then break end
        end
        assert(p.alt < SHUTTLE.orbit_above and p.alt > before - 1000, p.alt)
        assert(not p.orbit and not p.orbiting)
        local speed, heading, pitch = p.speed, p.heading, p.pitch
        fly(p, 1)
        near(p.speed, speed, 1)
        near(p.heading, heading, 0.1)
        near(p.pitch, pitch, 0.1)
        "#);
}

#[test]
fn a_switch_keeps_where_it_flies_and_eases_into_the_new_limits() {
    run(r#"
        local p = flight.new(FIGHTER, 138.7, 35.3, 14000, 90, 600)
        for _ = 1, 3 do flight.press(p, "turn", 1) end
        fly(p, 0.5)
        local lon, lat, alt, heading, bank = p.lon, p.lat, p.alt, p.heading, p.bank
        flight.switch(p, AIRLINER)
        assert(p.lon == lon and p.lat == lat and p.alt == alt and p.heading == heading)
        assert(p.speed == 600 and p.target_speed == 600 and p.bank == bank)
        assert(p.bank_in == AIRLINER.max_bank)
        local last = p.alt
        for _ = 1, 600 do
            fly(p, 0.1)
            assert(p.alt <= last and last - p.alt < 0.1 * 600, "sinks smoothly: " .. last .. " -> " .. p.alt)
            last = p.alt
        end
        near(p.alt, AIRLINER.ceiling)
        assert(p.bank <= AIRLINER.max_bank + 1e-6)
        "#);
}

/// The plugin against stub map and keymap: the keys it binds while a
/// flight runs, and where the follower puts the camera.
pub(super) const PLUGIN: &str = r##"
-- The parts of the chrome the flight held in this tick.
held = {}
package.loaded["ttymap.chrome"] = {
    hold = function(part) held[part] = true end,
    held = function() return false end,
}
map_keys = {
    { id = "pan_left", keys = { "h", "Left" }, builtin = true },
    { id = "pan_right", keys = { "l", "Right" }, builtin = true },
    { id = "pan_up", keys = { "k", "Up" }, builtin = true },
    { id = "pan_down", keys = { "j", "Down" }, builtin = true },
    { id = "zoom_in", keys = { "a", "+" }, builtin = true },
    { id = "zoom_out", keys = { "z", "-" }, builtin = true },
    { id = "rotate_left", keys = { "<" }, builtin = true },
    { id = "rotate_right", keys = { ">" }, builtin = true },
    { id = "pitch_up", keys = { "(" }, builtin = true },
    { id = "pitch_down", keys = { ")" }, builtin = true },
    { id = "north_up", keys = { "n" }, builtin = true },
}
ttymap.keymap.list = function() return map_keys end
bound = {}
ttymap.register_keybind = function(spec)
    for _, k in ipairs(type(spec.key) == "table" and spec.key or { spec.key }) do
        assert(not bound[k], k .. " bound twice")
        bound[k] = spec
    end
    return { remove = function()
        for k, s in pairs(bound) do if s == spec then bound[k] = nil end end
    end }
end
commands = {}
ttymap.register_palette_command = function(spec) commands[spec.label] = spec.invoke end
ttymap.palette = { open = function(spec) palette = spec end }
-- Open `:` Fly and press Enter on the row labelled `name`.
function choose(name)
    commands["Fly"]()
    for i, row in ipairs(palette.items()) do
        if row.label == name then return palette.execute(i) end
    end
    error("no row " .. name)
end
ttymap.notify = function() end
cam = { lon = 138.73, lat = 35.36, zoom = 12, heading = 0, pitch = 0, mode = "3d" }
view = {
    camera = function() return cam end,
    elevation = function() return 1000 end,
    eye = function() return nil end,
    area_width = function() return 200 end,
    text_anchored = function() end,
    -- The line bottom left, as with `--no-ui`; the dials' tests turn the UI on.
    show_ui = function() return false end,
}
-- The world answers as the stand-in frame does; nil where it has no answer.
ttymap.world = setmetatable({}, {
    __index = function(_, k)
        return function(...) if view[k] then return view[k](view, ...) end end
    end,
})
ttymap.map = {
    camera = function() return cam end,
    follow = function(opts)
        follow_opts = opts
        return {
            set = function(_, t)
                last_follow = t
                for k, v in pairs(t) do cam[k] = v end
            end,
            active = function() return true end,
            stop = function() end,
        }
    end,
    add_model = function(spec)
        -- The afterburner and the splash's ages are models of their own, by their colors.
        if spec.color == "#ff7a1a" then
            flame = spec
        elseif ({ ["#ffffff"] = 1, ["#dce9f7"] = 1, ["#a9c4ef"] = 1, river = 1 })[spec.color] then
            splashes[#splashes + 1] = spec
        else
            model = spec
        end
        return {
            set = function(_, t) for k, v in pairs(t) do spec[k] = v end end,
            remove = function() spec.removed = true end,
        }
    end,
    set_camera = function(t) last_set = t end,
}
splashes = {}
local on_tick
ttymap.on_tick = function(fn)
    on_tick = fn
    return { remove = function() on_tick = nil end }
end
clock = 0
ttymap.now = function() return clock end
function tick(dt)
    dt = dt or 0.1
    clock = clock + dt
    if on_tick then on_tick(view, dt) end
end
function press(key) bound[key].invoke() end
function release(key) if bound[key] and bound[key].on_release then bound[key].on_release() end end
releases = false
ttymap.keymap.releases = function() return releases end
-- Keys bound besides `f`, which is bound while nothing flies too.
function flight_keys()
    local n = 0
    for k in pairs(bound) do if k ~= "f" then n = n + 1 end end
    return n
end
-- Metres from the chase camera to the aircraft, and degrees it looks down at it.
function sight()
    local north = math.rad(model.lat - cam.lat) * 6378137
    local east = math.rad((model.lon - cam.lon + 180) % 360 - 180) * 6378137 * math.cos(math.rad(cam.lat))
    local flat = math.sqrt(north * north + east * east)
    local drop = cam.alt - model.alt
    return math.sqrt(flat * flat + drop * drop), math.deg(math.atan(drop, flat))
end
-- The chase camera's distance to the aircraft, to the metre.
function distance() return math.floor(sight() + 0.5) end
tps = require "plugin.tps"
"##;

fn run_plugin(body: &str) {
    run_plugin_with("{}", body);
}

/// The plugin started with `opts`.
fn run_plugin_with(opts: &str, body: &str) {
    run_unstarted(&format!("tps.setup({opts})\n{body}"));
}

fn run_unstarted(body: &str) {
    let vm = crate::test_support::Vm::new();
    super::vm::prepend_package_path(&vm.lua, &crate::test_support::fetched_plugins());
    vm.exec(PRELUDE);
    vm.exec(PLUGIN);
    vm.exec(body);
}

#[test]
fn the_map_keys_fly_the_plane_only_while_it_flies() {
    run_plugin(
        r#"
        assert(flight_keys() == 0 and bound.f.id == "tps")
        choose("Airliner")
        tick()
        local want = {
            h = "tps_left", Left = "tps_left", ["<"] = "tps_look_left",
            l = "tps_right", Right = "tps_right", [">"] = "tps_look_right",
            ["("] = "tps_look_up", [")"] = "tps_look_down", K = "tps_climb", J = "tps_descend",
            k = "tps_faster", Up = "tps_faster", j = "tps_slower", Down = "tps_slower",
            a = "tps_closer", ["+"] = "tps_closer", z = "tps_farther", ["-"] = "tps_farther",
        }
        for key, id in pairs(want) do
            assert(bound[key] and bound[key].id == id, key)
        end
        assert(bound.n == nil, "n keeps its map meaning")
        assert(bound.K.on_release and bound.J.on_release)
        local heading = cam.heading
        for _ = 1, 3 do press("l") end
        for _ = 1, 20 do tick() end
        local turned = (cam.heading - heading + 180) % 360 - 180
        assert(turned > 1, "l turns right: " .. turned)
        choose("Airliner")
        assert(flight_keys() == 0 and bound.f)
        "#,
    );
}

#[test]
fn the_shuttle_help_names_what_its_turn_and_climb_keys_do_in_orbit() {
    run_plugin(
        r#"
        choose("Fighter")
        assert(bound.h.label == "Flight: turn left" and bound.K.label == "Flight: nose up")
        assert(bound.o == nil, "only the shuttle has o")
        choose("Shuttle")
        assert(bound.o.label == "Flight: orbit on / off, over 100 km", bound.o.label)
        assert(utf8.len(bound.o.label) <= 36)
        assert(bound.h.label == "Flight: turn left / push in orbit", bound.h.label)
        assert(bound.l.label == "Flight: turn right / push in orbit")
        assert(bound.K.label == "Flight: nose up / push in orbit")
        assert(bound.J.label == "Flight: nose down / push in orbit")
        assert(bound.k.label == "Flight: speed up" and bound.K.on_release)
        "#,
    );
}

#[test]
fn the_flight_takes_the_keys_the_map_was_given() {
    run_plugin(
        r#"
        map_keys[1].keys = { "y" }
        choose("Airliner")
        assert(bound.y.id == "tps_left")
        assert(bound.h == nil and bound.Left == nil)
        "#,
    );
}

#[test]
fn zooming_steps_the_chase_camera_and_in_past_the_nearest_enters_the_cockpit() {
    run_plugin(
        r#"
        choose("Airliner")
        tick()
        assert(distance() == 120 and math.abs(cam.pitch - 75) < 1e-9, distance())
        press("z"); tick()
        assert(distance() == 250)
        for _ = 1, 5 do press("-") end
        tick()
        assert(distance() == 1000)
        for _ = 1, 4 do press("a") end
        tick()
        assert(distance() == 60 and math.abs(cam.pitch - 75) < 1e-9)
        view.eye = function() return { fov = 45, row = 0.75, min_look_down = 12 } end
        view.area_height = function() return 50 end
        -- An eye at the nose, the line 15 degrees down three quarters down the view.
        local up = math.deg(math.atan(0.25 * 4 * 50, 200 / math.tan(math.rad(22.5))))
        press("+"); tick()
        assert(last_follow.eye and model.removed, "an eye, no airliner drawn")
        local at = tps.current()
        near(last_follow.alt, at.alt + 2, 1e-9)
        near(select(1, offset(last_follow, at.lon, at.lat)), 19, 1e-6)
        near(cam.pitch, 75 + up, 1e-9)
        press("+"); tick()
        near(cam.pitch, 75 + up, 1e-9)
        press("z"); tick()
        assert(distance() == 60 and math.abs(select(2, sight()) - 15) < 1e-9)
        "#,
    );
}

#[test]
fn f_flies_the_airliner_and_stops_whatever_flies() {
    run_plugin(
        r#"
        press("f")
        tick()
        assert(distance() == 120, distance())
        press("f")
        assert(flight_keys() == 0)
        choose("Fighter")
        tick()
        assert(distance() == 60, distance())
        press("f")
        assert(flight_keys() == 0)
        "#,
    );
}

#[test]
fn the_palette_switches_the_plane_in_flight_and_stops_the_one_flying() {
    run_plugin(
        r#"
        choose("Airliner")
        tick()
        local airliner = model.segments
        for _ = 1, 10 do press("k") end
        press("l")
        for _ = 1, 20 do tick() end
        local before = { cam.lon, cam.lat, cam.alt, cam.heading }
        choose("Fighter")
        assert(flight_keys() > 0, "still flying")
        tick()
        assert(model.segments ~= airliner)
        assert(distance() == 60, distance())
        near(cam.lon, before[1], 1e-3)
        near(cam.lat, before[2], 1e-3)
        near(cam.alt, before[3], 50)
        near(cam.heading, before[4], 10)
        choose("Airliner")
        assert(flight_keys() > 0, "still flying")
        tick()
        assert(model.segments == airliner and distance() == 120)
        choose("Airliner")
        assert(flight_keys() == 0)
        "#,
    );
}

#[test]
fn the_follower_releases_to_zoom_16_and_f_comes_back_to_it() {
    run_plugin(
        r#"
        press("f")
        tick()
        local release = follow_opts.release
        assert(release.alt == false and release.zoom == 16, tostring(release.zoom))
        last_set = nil
        follow_opts.on_cancel()
        assert(flight_keys() == 0, "stopped")
        assert(last_set == nil, "the release, set before the other move, is enough")
        press("f")
        tick()
        press("f")
        assert(last_set.alt == false and last_set.zoom == 16, tostring(last_set.zoom))
        "#,
    );
}

#[test]
fn the_wheel_steps_the_camera_once_a_swipe_and_a_drag_looks_around() {
    run_plugin(
        r#"
        choose("Airliner")
        tick()
        local mouse = follow_opts.on_mouse
        for _ = 1, 30 do mouse({ wheel = -1 }) end
        tick()
        assert(distance() == 250, "one swipe, one step: " .. distance())
        for _ = 1, 3 do tick() end
        mouse({ wheel = 1 }); tick()
        assert(distance() == 120, distance())
        local behind = cam.heading
        mouse({ turn = -40, tilt = 2 }); mouse({ turn = -50, tilt = -12 })
        tick()
        local off = (cam.heading - behind + 180) % 360 - 180
        assert(math.abs(off + 90) < 1, "looks 90 degrees left: " .. off)
        assert(math.abs(cam.pitch - 65) < 1e-9, cam.pitch)
        for _ = 1, 15 do tick() end
        off = (cam.heading - behind + 180) % 360 - 180
        assert(math.abs(off + 90) < 1, "holds the look a while: " .. off)
        for _ = 1, 40 do tick() end
        off = (cam.heading - behind + 180) % 360 - 180
        assert(math.abs(off) < 1 and math.abs(cam.pitch - 75) < 1, "back behind: " .. off)
        "#,
    );
}

#[test]
fn the_fighter_camera_goes_no_farther_than_500_m() {
    run_plugin(
        r#"
        choose("Fighter")
        for _ = 1, 10 do press("z") end
        tick()
        assert(distance() == 500, distance())
        "#,
    );
}

#[test]
fn the_chase_camera_looks_lower_to_keep_a_banked_plane_on_screen() {
    run_plugin(
        r#"
        view.eye = function() return { fov = 45, row = 0.75, min_look_down = 12 } end
        view.area_height = function() return 50 end
        -- Degrees the view looks lower than puts the plane three quarters down.
        local up = math.deg(math.atan(0.25 * 4 * 50, 200 / math.tan(math.rad(22.5))))
        local function lower()
            local _, look = sight()
            return 90 - cam.pitch - (look - up)
        end
        choose("Fighter")
        for _ = 1, 20 do tick() end
        near(lower(), 0)
        local drop, most = 0, 0
        for _ = 1, 20 do
            press("l")
            tick()
            local now = lower()
            assert(math.abs(now - drop) < 1.5, "no jump: " .. drop .. " -> " .. now)
            drop, most = now, math.max(most, now)
        end
        assert(most > 1, most)
        for _ = 1, 60 do tick() end
        near(lower(), 0, 0.1)
        "#,
    );
}

#[test]
fn it_starts_500_m_over_the_ground_the_finer_terrain_shows() {
    run_plugin(
        r#"
        local ground = 656
        view.elevation = function() return ground end
        choose("Airliner")
        for _ = 1, 10 do tick() end
        near(model.alt, 1156)
        ground = 3700
        for _ = 1, 10 do tick() end
        near(model.alt, 4200)
        choose("Airliner")

        -- Not known before the plane starts, then known.
        ground = nil
        choose("Airliner")
        for _ = 1, 40 do tick() end
        near(model.alt, 500)
        ground = 2000
        tick()
        near(model.alt, 2500)
        "#,
    );
}

/// `climb_shuttle(seconds)`: the shuttle flown from where it stands at
/// full speed, nose up.
const SHUTTLE_UP: &str = r#"
function climb_shuttle(seconds, each)
    choose("Shuttle")
    tick()
    for _ = 1, 30 do press("k") end
    for _ = 1, math.floor(seconds / 0.2) do
        press("K")
        tick(0.2)
        if each then each() end
    end
end
"#;

#[test]
fn the_shuttle_starts_at_a_runway_height() {
    run_plugin(
        r#"
        choose("Shuttle")
        for _ = 1, 5 do tick() end
        near(model.alt, 1015, 1)
        "#,
    );
}

#[test]
fn high_up_the_chase_camera_looks_past_the_horizon() {
    run_plugin(&format!(
        "{SHUTTLE_UP}{}",
        r#"
        local function dip(m) return math.deg(math.acos(6371000 / (6371000 + m))) end
        local lowest = 90
        climb_shuttle(160, function() lowest = math.min(lowest, cam.pitch) end)
        local high = model.alt - 1000
        assert(high > 900000, high)
        near(cam.pitch, 90 - (dip(high) + 10), 0.5)
        assert(cam.pitch < 90 - dip(high), "past the dip: " .. cam.pitch)
        -- A look up from there still turns it, no further than it could.
        for _ = 1, 4 do press("(") end
        for _ = 1, 3 do tick(0.2) end
        assert(cam.pitch > 90 - (dip(high) + 10) + 5, cam.pitch)
        -- Low down it looks down as before.
        press("f"); tick()
        choose("Fighter")
        for _ = 1, 10 do tick() end
        near(cam.pitch, 75, 0.5)
        "#
    ));
}

#[test]
fn the_speed_dial_runs_from_still_to_each_aircraft_s_top_speed() {
    run_plugin(
        r#"
        local dials = require("plugin.tps.dials")
        for _, id in ipairs({ "airliner", "fighter", "drone", "shuttle" }) do
            local top = dials.top_kmh(require("plugin.tps.aircraft." .. id))
            assert(dials.speed_frac(0, top) == 0, id)
            near(dials.speed_frac(top, top), 1)
            assert(dials.speed_frac(top * 1.5, top) == 1, id)
            local last = 0
            for i = 1, 1000 do
                local f = dials.speed_frac(top * i / 1000, top)
                assert(f > last, id .. " at " .. i)
                last = f
            end
        end
        near(dials.top_kmh(require("plugin.tps.aircraft.airliner")), AIRLINER.max_speed * 3.6)
        near(dials.top_kmh(require("plugin.tps.aircraft.drone")), 28 * 3.6)
        near(dials.top_kmh({ handling = { max_speed = 160 } }), 576)
        assert(dials.top_kmh({}) == 1000)
        "#,
    );
}

#[test]
fn the_dials_read_km_high_up_and_fit() {
    run_ui(&format!(
        "{SHUTTLE_UP}{}",
        r#"
        ui(160, 45)
        drawn, lines, line_colors = {}, {}, {}
        climb_shuttle(30)
        for _ = 1, 5 do look(0.2) end
        local l = labels()
        assert(l[1]:find("^ +%d+ km/h +$") and l[2]:find("^ +%d+ km high *$"), l[1] .. "|" .. l[2])
        assert(utf8.len(l[2]) <= 13, "within the dial's width: " .. l[2])
        local km = tonumber(l[2]:match("%d+"))
        assert(math.abs(km - (model.alt - 1000) / 1000) < 20, km .. " " .. model.alt)
        assert(tonumber(l[1]:match("%d+")) > 27000, l[1])
        for _, d in ipairs(drawn) do
            assert(d.col >= 0 and d.col + utf8.len(d.text) <= 160, d.text)
        end
        "#
    ));
}

#[test]
fn o_puts_the_shuttle_in_orbit_and_out_over_100_km_and_the_line_says_which() {
    run_ui(
        r#"
        local said
        ttymap.notify = function(msg) said = msg end
        ui(160, 45)
        local function line()
            for _ = 1, 5 do look(0.1) end
            return lines["bottom-left1"] or ""
        end
        choose("Shuttle")
        assert(not line():find("free flight") and not line():find("orbit"))
        press("o")
        assert(said == "Flight: orbit only over 100 km", said)
        tps.fly("shuttle", { lon = 140, lat = 36, alt = 420000, heading = 60, speed = 7660 })
        assert(line():find("^free flight"), line())
        press("o")
        assert(line():find("^in orbit"), line())
        press("o")
        assert(line():find("^free flight"), line())
        tps.fly("shuttle", { lon = 140, lat = 36, alt = 420000, heading = 60, speed = 7660, orbit = true })
        assert(line():find("^in orbit"), line())
        "#,
    );
}

#[test]
fn far_out_the_chase_camera_keeps_the_earth_in_view() {
    run_plugin(
        r#"
        view.eye = function() return { fov = 45 } end
        view.area_height = function() return 50 end
        local half = math.deg(math.atan(2 * 50, 200 / math.tan(math.rad(22.5))))
        for _, alt in ipairs({ 100000000, 384400000 }) do
            tps.fly("shuttle", { lon = 140, lat = 36, alt = alt, heading = 60 })
            for _ = 1, 20 do tick() end
            -- The earth's middle lies straight down, cam.pitch from the view's middle.
            assert(cam.pitch < half, alt .. ": " .. cam.pitch .. " " .. half)
        end
        "#,
    );
}

#[test]
fn far_out_the_cockpit_looks_down_at_the_earth_in_the_middle_of_the_view() {
    run_plugin(
        r#"
        view.eye = function() return { fov = 45 } end
        view.area_height = function() return 50 end
        for _, alt in ipairs({ 20000000, 100000000 }) do
            tps.fly("shuttle", { lon = 140, lat = 36, alt = alt, heading = 60 })
            tick()
            for _ = 1, 8 do press("a") end
            for _ = 1, 5 do tick() end
            assert(model.removed, "in the cockpit")
            near(cam.pitch, 90 - 86, 1e-9)
        end
        "#,
    );
}

#[test]
fn far_out_the_dials_read_km_s_and_km_and_fit() {
    run_ui(
        r#"
        ui(160, 45)
        tps.fly("shuttle", { lon = 140, lat = 36, alt = 384400000, heading = 60, speed = 14000000 })
        for _ = 1, 5 do look(0.1) end
        local l = labels()
        assert(l[1]:find("^ *%d+ km/s *$") and l[2]:find("^ *%d+ km *$"), l[1] .. "|" .. l[2])
        local kms, km = tonumber(l[1]:match("%d+")), tonumber(l[2]:match("%d+"))
        assert(math.abs(kms - 14000) < 200, kms)
        assert(math.abs(km - (model.alt - 1000) / 1000) < 20, km .. " " .. model.alt)
        for _, d in ipairs(drawn) do
            assert(d.col >= 0 and d.col + utf8.len(d.text) <= 160, d.text)
            assert(utf8.len(d.text) <= 13 or d.row ~= rows - 2, "within the dial's width: " .. d.text)
        end
        "#,
    );
}

#[test]
fn the_start_height_follows_no_slope_and_yields_to_the_pilot() {
    run_plugin(
        r#"
        local base = 1000
        view.elevation = function(_, _, lat) return base + (lat - 35.36) * 10000 end
        choose("Airliner")
        for _ = 1, 50 do tick() end
        near(model.alt, 1500)
        press("K")
        for _ = 1, 30 do tick() end
        local alt = model.alt
        base = 1100
        tick()
        near(model.alt, alt, 5)
        "#,
    );
}

#[test]
fn a_held_key_holds_the_bank_and_letting_go_levels_out_at_once() {
    run(r#"
        local p = flight.new(AIRLINER, 138.7, 35.3, 1000, 90)
        for _ = 1, 3 do flight.press(p, "turn", 1) end
        flight.hold(p, "turn", 1, true)
        fly(p, 3)
        near(p.bank_in, AIRLINER.max_bank)
        flight.hold(p, "turn", 1, false)
        fly(p, 0.5)
        assert(p.bank_in < 0.7 * AIRLINER.max_bank, p.bank_in)
        "#);
}

#[test]
fn a_tap_still_holds_for_a_moment() {
    run(r#"
        local p = flight.new(AIRLINER, 138.7, 35.3, 1000, 90)
        flight.press(p, "turn", 1)
        flight.hold(p, "turn", 1, true)
        fly(p, 0.1)
        flight.hold(p, "turn", 1, false)
        fly(p, 0.2)
        near(p.bank_in, AIRLINER.bank_step)
        fly(p, 1)
        assert(p.bank_in < AIRLINER.bank_step, p.bank_in)
        assert(p.heading > 91, p.heading)
        "#);
}

#[test]
fn letting_go_of_one_key_leaves_the_other_held() {
    run(r#"
        local p = flight.new(AIRLINER, 138.7, 35.3, 1000, 90)
        for _ = 1, 4 do flight.press(p, "climb", 1) end
        flight.hold(p, "climb", 1, true)
        flight.press(p, "turn", 1)
        flight.hold(p, "turn", 1, true)
        flight.press(p, "turn", -1)
        flight.hold(p, "turn", -1, true)
        fly(p, 1)
        flight.hold(p, "turn", 1, false)
        fly(p, 2)
        near(p.pitch_in, 4 * AIRLINER.pitch_step)
        flight.hold(p, "turn", -1, false)
        flight.hold(p, "climb", 1, false)
        fly(p, 3)
        assert(p.pitch_in < 2, p.pitch_in)
        "#);
}

#[test]
fn the_plane_turns_while_a_key_is_held_where_releases_come() {
    run_plugin(
        r#"
        releases = true
        press("f"); tick()
        for _ = 1, 3 do press("l") end
        for _ = 1, 30 do tick() end
        local plane_bank = model.roll
        assert(plane_bank > 30, plane_bank)
        release("l")
        for _ = 1, 10 do tick() end
        assert(model.roll < 0.5 * plane_bank, model.roll)
        "#,
    );
}

#[test]
fn without_releases_the_plane_flies_as_before() {
    run_plugin(
        r#"
        press("f"); tick()
        for _ = 1, 3 do press("l") end
        for _ = 1, 3 do tick() end
        local bank = model.roll
        release("l")
        for _ = 1, 4 do tick() end
        assert(model.roll > bank, model.roll .. " " .. bank)
        "#,
    );
}

const LOOK: &str = r#"
function off() return (cam.heading - model.heading + 180) % 360 - 180 end
function ticks(n) for _ = 1, n do tick() end end
"#;

fn run_look(body: &str) {
    run_plugin(&format!("{LOOK}\n{body}"));
}

#[test]
fn a_held_look_key_swings_the_view_round_the_plane_and_back_once_let_go() {
    run_look(
        r#"
        releases = true
        press("f"); ticks(5)
        near(off(), 0, 1e-6)
        press(">")
        ticks(2)
        near(off(), 5, 1e-6)
        ticks(10)
        near(off(), 95, 1e-6)
        for _ = 1, 10 do press(">") end
        ticks(30)
        near(off(), 95 + 270 - 360, 1e-6)
        near(model.roll, 0, 1e-6)
        release(">")
        local let_go = off()
        ticks(19)
        near(off(), let_go, 1e-6)
        ticks(40)
        assert(math.abs(off()) < 1, "back behind: " .. off())
        "#,
    );
}

#[test]
fn a_look_tap_is_one_small_step_the_way_the_map_turns() {
    run_look(
        r#"
        releases = true
        press("f"); ticks(5)
        press("<")
        release("<")
        ticks(5)
        near(off(), -5, 1e-6)
        press(">"); tick(); release(">"); ticks(3)
        near(off(), 0, 1e-6)
        "#,
    );
}

#[test]
fn without_releases_each_look_press_is_a_step_eased_in() {
    run_look(
        r#"
        press("f"); ticks(5)
        press(">")
        tick()
        local first = off()
        assert(first > 2 and first < 5, first)
        ticks(6)
        near(off(), 5, 1e-6)
        for _ = 1, 10 do press(">"); tick() end
        assert(off() > 40 and off() < 55, off())
        ticks(19)
        assert(off() > 50, "holds the look a while: " .. off())
        ticks(40)
        assert(math.abs(off()) < 1, "back behind: " .. off())
        "#,
    );
}

#[test]
fn with_look_back_off_the_look_stays_where_it_was_left() {
    run_plugin_with(
        "{ look_back = false }",
        &format!(
            "{LOOK}\n{}",
            r#"
        press("f"); ticks(5)
        for _ = 1, 6 do press("<") end
        press("("); press("(")
        ticks(10)
        near(off(), -30, 1e-6)
        local pitch = cam.pitch
        ticks(30)
        near(off(), -30, 1e-6)
        near(cam.pitch, pitch, 1e-6)
        "#
        ),
    );
}

#[test]
fn the_palette_turns_look_back_off_and_on() {
    run_look(
        r#"
        local said
        ttymap.notify = function(msg) said = msg end
        press("f"); ticks(5)
        commands["Flight: look back"]()
        assert(said == "Flight: look back off", said)
        for _ = 1, 6 do press(">") end
        ticks(30)
        near(off(), 30, 1e-6)
        commands["Flight: look back"]()
        assert(said == "Flight: look back on", said)
        ticks(40)
        assert(math.abs(off()) < 1, "back behind: " .. off())
        "#,
    );
}

#[test]
fn v_swings_the_look_behind_the_plane_at_once_on_or_off() {
    run_look(
        r#"
        press("f"); ticks(5)
        for _ = 1, 6 do press(">") end
        ticks(10)
        near(off(), 30, 1e-6)
        assert(bound.v.id == "tps_look_back")
        press("v")
        ticks(15)
        assert(math.abs(off()) < 3, "back before the hold ends: " .. off())
        ticks(40)
        commands["Flight: look back"]()
        for _ = 1, 6 do press("<") end
        ticks(10)
        near(off(), -30, 1e-6)
        press("v")
        ticks(30)
        assert(math.abs(off()) < 1 and math.abs(cam.pitch - 75) < 1, "back behind: " .. off())
        local behind = off()
        for _ = 1, 6 do press("<") end
        ticks(40)
        near(off(), behind - 30, 1e-6)
        "#,
    );
}

#[test]
fn the_plane_turns_and_the_view_looks_with_their_keys_held_together() {
    run_look(
        r#"
        releases = true
        press("f"); ticks(5)
        for _ = 1, 3 do press("l") end
        press(">")
        ticks(10)
        assert(model.roll > 10, "the plane banks: " .. model.roll)
        local looking = off()
        assert(looking > 60, looking)
        release(">")
        ticks(10)
        near(off(), looking, 5)
        assert(model.roll > 30, "l still held: " .. model.roll)
        release("l")
        press("<"); ticks(5)
        assert(off() < looking - 10, off())
        release("<")
        ticks(5)
        assert(model.roll < 30, "l let go: " .. model.roll)
        "#,
    );
}

#[test]
fn the_look_keys_look_in_the_cockpit() {
    run_look(
        r#"
        releases = true
        view.eye = function() return { fov = 45, row = 0.75, min_look_down = 12 } end
        view.area_height = function() return 50 end
        press("f"); ticks(5)
        for _ = 1, 3 do press("a") end
        ticks(30)
        local behind = cam.heading
        press(">"); ticks(4); release(">"); tick()
        local by = (cam.heading - behind + 180) % 360 - 180
        assert(by > 10, "cockpit looks right: " .. by)
        "#,
    );
}

#[test]
fn the_pitch_keys_look_down_and_up_past_level_and_back() {
    run_look(
        r#"
        releases = true
        press("f"); ticks(5)
        near(cam.pitch, 75, 1e-6)
        press(")"); release(")"); ticks(3)
        near(cam.pitch, 70, 1e-6)
        press("("); ticks(10)
        assert(last_follow.alt < model.alt, "below the plane, looking up at it")
        near(cam.pitch, 95, 1e-6)
        release("(")
        press(")")
        ticks(30)
        near(cam.pitch, 10, 1e-6)
        release(")")
        ticks(19)
        near(cam.pitch, 10, 1e-6)
        ticks(60)
        near(cam.pitch, 75, 1)
        "#,
    );
}

#[test]
fn tilting_turns_the_camera_round_the_plane_which_keeps_its_place_on_screen() {
    run_look(
        r#"
        releases = true
        view.eye = function() return { fov = 45, row = 0.5, min_look_down = -60 } end
        view.area_width = function() return 240 end
        view.area_height = function() return 67 end
        -- Degrees below the middle that three quarters down the map lies.
        local up = math.deg(math.atan(0.25 * 4 * 67, 240 / math.tan(math.rad(22.5))))
        local lowest, highest = math.huge, -math.huge
        local function check(ground)
            local d, look = sight()
            near(d, 120, 0.5)
            near(90 - cam.pitch + up, look, 1e-6)
            assert(cam.alt >= ground + 2 - 1e-6, "over the ground: " .. cam.alt)
            lowest, highest = math.min(lowest, look), math.max(highest, look)
        end
        choose("Fighter"); press("z"); ticks(5)
        press(")")
        for _ = 1, 40 do tick(); check(1000) end
        release(")")
        press("(")
        for _ = 1, 60 do tick(); check(1000) end
        near(highest, 80, 1e-6)
        near(lowest, -5, 1e-6)
        -- Looking up with a ridge behind and under it, it swings up round the plane.
        view.elevation = function(_, _, lat) return lat < model.lat - 1e-4 and model.alt + 10 or 1000 end
        tick()
        check(model.alt + 10)
        assert(select(2, sight()) > 0, "looks down at the plane from the ridge")
        "#,
    );
}

#[test]
fn looking_level_keeps_the_camera_over_the_ground() {
    run_look(
        r#"
        -- A ridge behind the plane, which flies north.
        view.elevation = function(_, _, lat) return lat < 35.355 and 1600 or 1000 end
        press("f"); ticks(5)
        for _ = 1, 4 do press("z") end
        mouse = follow_opts.on_mouse
        mouse({ turn = 0, tilt = 60 })
        tick()
        assert(last_follow.eye, "an eye")
        near(last_follow.alt, 1602, 1e-6)
        assert(cam.pitch < 90, "looks down at the plane from the ridge: " .. cam.pitch)
        "#,
    );
}

#[test]
fn f_flies_the_last_one_flown_at_first_the_airliner() {
    run_plugin(
        r#"
        press("f"); tick()
        assert(distance() == 120, "the airliner at first")
        press("f")
        choose("Fighter"); tick()
        press("f")
        press("f"); tick()
        assert(distance() == 60, "the fighter, flown last")
        press("f")
        "#,
    );
}

#[test]
fn f_flies_the_default_aircraft_whichever_flew_last() {
    run_plugin_with(
        r#"{ default = "airliner" }"#,
        r#"
        choose("Fighter"); tick()
        press("f")
        press("f"); tick()
        assert(distance() == 120, "the default one")
        press("f")
        "#,
    );
}

#[test]
fn each_aircraft_flies_in_its_paint_and_a_color_from_the_settings_is_all_of_it() {
    run_plugin_with(
        r##"{ colors = { fighter = "#ff8800" } }"##,
        r##"
        press("f"); tick()
        assert(model.color == "accent_alt", model.color)
        assert(#model.face_colors == #model.faces and model.face_colors[1] == "#ffffff")
        local fin = model.face_colors[#model.faces]
        assert(fin ~= "#ffffff", "the fin is not the fuselage's white")
        choose("Drone"); tick()
        assert(#model.faces == 5 and #model.face_colors == 5)
        assert(model.face_colors[1] ~= model.face_colors[2], "the body and a rotor")
        choose("Fighter"); tick()
        assert(model.color == "#ff8800" and model.faces and model.face_colors == nil)
        press("f")
        "##,
    );
}

/// `skim(name, ground, wet, key, seconds)`: `name`, with `key` held to
/// the end of its speed range, pressed down with `J` onto ground `ground`
/// m above sea that is water or not, for `seconds` at its floor, then let
/// go for 5 s: the highest spray in metres over the water, the most
/// faces at once, the farthest any came ahead of the aircraft and over
/// it, the farthest behind it and the colors the spray took.
const SKIM: &str = r##"
function live()
    local n = 0
    for _, s in ipairs(splashes) do
        if not s.removed then n = n + 1 end
    end
    return n
end
function skim(name, ground, wet, key, seconds)
    view.elevation = function() return ground end
    view.water = function() return wet end
    splashes = {}
    choose(name); tick()
    for _ = 1, key and 60 or 0 do press(key) end
    local low, done = 0, nil
    local highest, most, ahead, over, behind, colors = 0, 0, -math.huge, -math.huge, 0, {}
    for _ = 1, 2000 do
        if not done then press("J") end
        tick()
        local f = tps.current()
        if f.alt < ground + flight.CLEARANCE + 1 then low = low + 0.1 end
        if not done and low >= seconds then done = clock end
        local now = 0
        local h = math.rad(f.heading)
        local fx, fy = math.sin(h), math.cos(h)
        for _, s in ipairs(splashes) do
            if not s.removed then
                now = now + #(s.faces or {})
                colors[s.color] = true
                for _, c in ipairs(s.face_colors or {}) do
                    colors[c] = true
                end
                assert(s.unlit, "filled in its own color")
                local north = math.rad(f.lat - s.lat) * 6378137
                local east = math.rad(f.lon - s.lon) * 6378137 * math.cos(math.rad(s.lat))
                for _, face in ipairs(s.faces or {}) do
                    for i = 1, #face, 3 do
                        local c = { face[i], face[i + 1], face[i + 2] }
                        local dx, dy = c[1] - east, c[2] - north
                        local along = dx * fx + dy * fy
                        ahead = math.max(ahead, along)
                        behind = math.max(behind, -along)
                        over = math.max(over, c[3] + s.alt - f.alt)
                        highest = math.max(highest, c[3] + s.alt - math.max(ground, 0))
                    end
                end
            end
        end
        most = math.max(most, now)
        if done and clock - done > 5 then break end
    end
    assert(done, name .. " came down")
    for _, s in ipairs(splashes) do
        assert(s.removed, "nothing left once it fades")
    end
    local span = tps.current().span
    choose(name)
    return highest, most, ahead, over, span, behind, colors
end
"##;

#[test]
fn pressed_on_the_water_it_throws_up_spray_no_higher_than_it_flies() {
    run_plugin(&format!(
        "{SKIM}{}",
        r##"
        local slow, most, ahead, over, span = skim("Fighter", 0, true, "j", 2)
        assert(slow > 0 and most > 0, "spray: " .. slow .. " " .. most)
        assert(ahead < span * 0.1 and over <= 0, "none ahead of it or over it: " .. ahead .. " " .. over)
        local fast, most_fast, ahead_fast, over_fast, _, behind, colors = skim("Fighter", 0, true, "k", 2)
        assert(fast < span * 0.2, "low and flat, about the fuselage's height: " .. fast)
        assert(most_fast >= 60 and most_fast <= 300, "a mass of faces, few enough to draw fast: " .. most_fast)
        assert(behind > 150, "the band on the water reaches far back: " .. behind)
        assert(colors["#ffffff"] and colors.river, "white where it starts, the water's color far back")
        assert(ahead_fast < span * 0.1 and over_fast <= 0, "none ahead or over it fast: " .. ahead_fast .. " " .. over_fast)
        local airliner, _, ahead_air, over_air, aspan = skim("Airliner", 0, true, nil, 2)
        assert(airliner > slow, "the airliner flies higher, its plume too: " .. airliner .. " " .. slow)
        assert(airliner < flight.CLEARANCE / 3 + 1, "a third of its height at most: " .. airliner)
        assert(ahead_air < aspan * 0.1 and over_air <= 0, ahead_air .. " " .. over_air)
        "##
    ));
}

/// `lowest(m)`: metres above the sea of the lowest point of the model
/// `m`, in its pose, rolled and pitched as the 3D view draws it.
const LOWEST: &str = r##"
function lowest(m)
    local sr, cr = math.sin(math.rad(m.roll or 0)), math.cos(math.rad(m.roll or 0))
    local sp, cp = math.sin(math.rad(m.pitch or 0)), math.cos(math.rad(m.pitch or 0))
    local least = math.huge
    local function at(x, y, z) least = math.min(least, y * sp + (-x * sr + z * cr) * cp) end
    for _, s in ipairs(m.segments) do
        at(s[1], s[2], s[3]); at(s[4], s[5], s[6])
    end
    for _, f in ipairs(m.faces or {}) do
        for i = 1, #f, 3 do at(f[i], f[i + 1], f[i + 2]) end
    end
    return m.alt + least
end
"##;

#[test]
fn over_water_it_flies_as_low_as_its_own_shape_lets_it_and_never_in_it() {
    run_plugin(&format!(
        "{LOWEST}{}",
        r##"
        view.elevation = function() return 0 end
        view.water = function() return true end
        local level = {}
        for _, name in ipairs({ "Fighter", "Airliner" }) do
            choose(name); tick()
            local least = math.huge
            for i = 1, 600 do
                press("J")
                -- Banked as far as it goes in the second half.
                if i > 300 then press("l") end
                tick()
                least = math.min(least, lowest(model))
                if i == 300 then level[name] = model.alt end
            end
            assert(least > 0.5, name .. " never in the water: " .. least)
            assert(model.alt > level[name] + 1, name .. " banked, its wing lifts it: " .. model.alt)
            choose(name)
        end
        assert(level.Fighter < 4, "the fighter skims the water: " .. level.Fighter)
        assert(level.Airliner > level.Fighter, "each by its own size: " .. level.Airliner .. " " .. level.Fighter)
        assert(level.Airliner < flight.CLEARANCE / 2, "the airliner too: " .. level.Airliner)
        "##
    ));
}

#[test]
fn held_down_over_water_it_skims_level_without_a_bounce() {
    run_plugin(
        r##"
        view.elevation = function() return 0 end
        view.water = function() return true end
        tps.fly("airliner", { lon = cam.lon, lat = cam.lat, alt = 8, heading = 0 }); tick()
        -- Coming down nose first, it touches without dropping faster than it flies down.
        local last, drop = model.alt, 0
        for _ = 1, 100 do
            press("J"); tick()
            drop, last = math.max(drop, last - model.alt), model.alt
        end
        assert(drop <= tps.current().speed * 0.1 * math.sin(math.rad(20)) + 0.01, "no drop on touching: " .. drop)
        local floor, most, nose = model.alt, 0, -math.huge
        for _ = 1, 100 do
            press("J"); tick()
            most = math.max(most, model.alt - floor)
            nose = math.max(nose, model.pitch)
        end
        assert(most < 0.5, "it stays down: " .. most)
        assert(nose < 1, "its nose is not thrown up: " .. nose)
        -- Let go, it flies on low and level.
        for _ = 1, 50 do tick() end
        assert(model.alt - floor < 2, "no climb of its own: " .. model.alt - floor)
        choose("Airliner")
        "##,
    );
}

#[test]
fn an_empty_or_odd_shape_keeps_the_least_gap_over_water() {
    run_plugin(
        r##"
        view.elevation = function() return 0 end
        view.water = function() return true end
        local odd = {
            { shape = {} },
            { shape = { { 1, 2 } }, faces = { {}, { 1, 2, 3, 4 } } },
            { shape = { { 0, 0, -3, 0, 1, -3 } }, faces = { { "x", 0, 0 } } },
        }
        for i, o in ipairs(odd) do
            local a = flight.aircraft({ name = "Odd", shape = o.shape, faces = o.faces, chase = { 10 }, eye = { 0, 0 },
                handling = FIGHTER })
            local p = a.start({ lon = 139.8, lat = 35.5, heading = 0, ground = 0, alt = 30 })
            for _ = 1, 100 do
                flight.press(p, "climb", -1)
                a.step(p, 0.1, function() return 0 end)
            end
            local want = i == 3 and 3 + flight.WATER_GAP or flight.WATER_GAP
            near(p.alt, want, 0.05)
        end
        "##,
    );
}

#[test]
fn from_the_water_onto_land_it_climbs_to_its_floor_there_without_a_jump() {
    run_plugin(
        r##"
        choose("Fighter"); tick()
        local lat0 = tps.current().lat
        choose("Fighter")
        -- Water to 3 km north of the start, then land 2 m high.
        local function wet(lat) return lat < lat0 + 3000 / 111320 end
        view.water = function(_, _, lat) return wet(lat) end
        view.elevation = function(_, _, lat) return wet(lat) and 0 or 2 end
        choose("Fighter"); tick()
        local last, most, ashore = model.alt, 0, nil
        for _ = 1, 400 do
            press("J"); tick()
            local f = tps.current()
            if not wet(f.lat) then
                ashore = ashore or clock
                most = math.max(most, model.alt - last)
            end
            last = model.alt
        end
        assert(ashore, "it crossed the shore")
        assert(model.alt >= 2 + flight.CLEARANCE - 0.01, "over land at its floor there: " .. model.alt)
        local f = tps.current()
        assert(most < f.speed * 0.1 * 0.3, "a climb, not a jump: " .. most .. " m in a tick")
        "##,
    );
}

#[test]
fn pressed_on_the_water_the_camera_stays_where_it_is_over_land() {
    run_plugin(
        r##"
        view.elevation = function() return 0 end
        local function settle(wet)
            view.water = function() return wet end
            choose("Fighter"); tick()
            for _ = 1, 60 do press("k") end
            for _ = 1, 300 do press("J"); tick() end
            local far, down = sight()
            local drop = cam.pitch
            choose("Fighter")
            return far, down, drop
        end
        local far, down, pitch = settle(false)
        local wet_far, wet_down, wet_pitch = settle(true)
        assert(math.abs(wet_far - far) < 1, "as far back: " .. far .. " " .. wet_far)
        assert(math.abs(wet_down - down) < 0.5, "looking down at it as much: " .. down .. " " .. wet_down)
        assert(math.abs(wet_pitch - pitch) < 0.5, "the view tilted as much: " .. pitch .. " " .. wet_pitch)
        "##,
    );
}

#[test]
fn along_a_shore_the_spray_stays_on_the_water() {
    run_plugin(&format!(
        "{SKIM}{}",
        r##"
        -- How far left of the line the fighter starts on, along its heading,
        -- the spray reached, with the shore `shore` m left of it or none.
        local function leftmost(shore)
            choose("Fighter"); tick()
            local f = tps.current()
            local lon0, lat0, h = f.lon, f.lat, math.rad(f.heading)
            choose("Fighter")
            local m = 6378137 * math.pi / 180
            local function side(lon, lat)
                local e, n = (lon - lon0) * m * math.cos(math.rad(lat0)), (lat - lat0) * m
                return e * math.cos(h) - n * math.sin(h)
            end
            local most = 0
            view.elevation = function() return 0 end
            view.water = function(_, lon, lat) return not shore or side(lon, lat) > -shore end
            splashes = {}
            choose("Fighter"); tick()
            for _ = 1, 60 do press("k") end
            for _ = 1, 400 do
                press("J"); tick()
                for _, s in ipairs(splashes) do
                    if not s.removed then
                        for _, face in ipairs(s.faces) do
                            for i = 1, #face, 3 do
                                local lon = s.lon + face[i] / (m * math.cos(math.rad(s.lat)))
                                local lat = s.lat + face[i + 1] / m
                                most = math.min(most, side(lon, lat))
                            end
                        end
                    end
                end
            end
            choose("Fighter")
            return most
        end
        local open = leftmost(nil)
        assert(open < -20, "on open water it spreads: " .. open)
        local shore = leftmost(5)
        assert(shore > -9, "to the shore 5 m off and no farther: " .. shore)
        "##
    ));
}

#[test]
fn no_spray_on_land_where_water_is_unknown_or_from_a_drone_hovering_low() {
    run_plugin(&format!(
        "{SKIM}{}",
        r##"
        skim("Fighter", 0, false, "k", 2)
        assert(#splashes == 0, "none on land")
        skim("Fighter", 0, nil, "k", 2)
        assert(#splashes == 0, "none where water is not known")
        skim("Drone", 0, true, nil, 3)
        assert(#splashes == 0, "none from a drone that stops low")
        "##
    ));
}

#[test]
fn a_splash_is_cleared_when_the_flight_stops() {
    run_plugin(&format!(
        "{SKIM}{}",
        r##"
        view.elevation = function() return 0 end
        view.water = function() return true end
        choose("Fighter"); tick()
        for _ = 1, 1200 do
            press("J"); tick()
            if live() > 0 then break end
        end
        assert(live() > 0, "it splashed")
        press("f")
        assert(live() == 0, "cleared with the flight")
        "##
    ));
}

/// Bring the fighter to `speed` m/s, with `key` held to the end of its range, and measure its flame.
const FLAME: &str = r##"
function flame_at(speed, key)
    for _ = 1, key and 60 or 0 do press(key) end
    for _ = 1, 50 do tick() end
    near(tps.current().speed, speed, 2)
    local longest = 0
    for _ = 1, 10 do
        tick()
        local s = flame.segments[1]
        longest = math.max(longest, s[2] - s[5])
    end
    return longest, #flame.faces / 12
end
"##;

#[test]
fn the_fighter_flame_grows_with_its_speed_and_follows_it() {
    run_plugin(&format!(
        "{FLAME}{}",
        r##"
        choose("Fighter"); tick()
        assert(not flame.removed and flame.sea)
        near(flame.segments[1][2], -8.5 - 1.6)
        local cruise, diamonds = flame_at(250)
        local slow, one = flame_at(40, "j")
        local fast, five = flame_at(1400, "k")
        assert(slow < 2 and slow < cruise and cruise < fast and fast > 12, slow .. " " .. cruise .. " " .. fast)
        assert(one == 1 and diamonds > 1 and five == 5, one .. " " .. diamonds .. " " .. five)
        assert(#flame.face_colors == #flame.faces and flame.face_colors[1] == "#ffd34d")
        local f = tps.current()
        assert(flame.lon == f.lon and flame.lat == f.lat and flame.alt == f.alt, "the pose drawn this frame")
        assert(flame.heading == model.heading and flame.pitch == model.pitch and flame.roll == model.roll)
        "##
    ));
}

#[test]
fn the_flame_flickers_and_is_drawn_again_only_when_it_changes() {
    run_plugin(
        r##"
        choose("Fighter"); tick(0.01)
        local first = flame
        tick(0.01)
        assert(flame == first and not first.removed, "the same model within a flicker frame")
        assert(first.lat == tps.current().lat, "moved with the aircraft")
        tick(0.08)
        assert(flame ~= first and first.removed and not flame.removed, "the next flicker frame")
        "##,
    );
}

#[test]
fn the_flame_goes_with_the_flight_the_fighter_and_its_drawing() {
    run_plugin_with(
        r##"{ colors = { fighter = "#00ff00" } }"##,
        r##"
        choose("Airliner"); tick()
        assert(flame == nil, "the airliner has none")
        choose("Fighter"); tick()
        assert(model.color == "#00ff00" and flame.face_colors[1] == "#ffd34d", "the flame keeps its colors")
        local seen = flame
        choose("Drone")
        assert(seen.removed, "gone at the switch")
        tick()
        assert(flame == seen, "the drone has none")
        choose("Fighter"); tick()
        assert(not flame.removed)
        for _ = 1, 3 do press("a") end
        tick()
        assert(flame.removed and model.removed, "none from the cockpit")
        press("z"); tick()
        assert(not flame.removed)
        press("f")
        assert(flame.removed, "gone when the flight ends")
        choose("Fighter"); tick()
        seen = flame
        follow_opts.on_cancel()
        assert(seen.removed, "gone when the map takes the camera")
        "##,
    );
}

#[test]
fn the_afterburner_option_turns_the_flame_off() {
    run_plugin_with(
        "{ afterburner = false }",
        r#"
        choose("Fighter"); tick(); tick()
        assert(flame == nil and model and not model.removed)
        "#,
    );
}

#[test]
fn a_wrong_option_name_is_an_error_that_lists_the_options() {
    run_unstarted(
        r#"
        local ok, err = pcall(tps.setup, { defualt = "fighter" })
        assert(not ok and err == "unknown option defualt; the options: afterburner, aircraft, colors, default, dials, leave_out, look_back", err)
        "#,
    );
}

#[test]
fn the_list_shows_each_aircraft_and_marks_which_flies() {
    run_plugin(
        r#"
        commands["Fly"]()
        local rows = palette.items()
        assert(#rows == 4, #rows)
        assert(rows[1].label == "Airliner" and rows[1].hint == "f")
        assert(rows[2].label == "Fighter" and rows[2].hint == "")
        assert(rows[3].label == "Drone")
        assert(rows[4].label == "Shuttle")
        palette.execute(2)
        commands["Fly"]()
        assert(palette.items()[2].hint == "flying")
        palette.filter("FIG")
        rows = palette.items()
        assert(#rows == 1 and rows[1].label == "Fighter")
        "#,
    );
}

#[test]
fn a_broken_aircraft_module_is_left_out_with_a_warning() {
    run_plugin_with(
        r#"{ aircraft = {
            "plugin.tps.aircraft.airliner", "plugin.tps.aircraft.fighter",
            "plugin.tps.aircraft.drone", "no_wings", "not_there",
        } }"#,
        r#"
        local said = {}
        ttymap.notify = function(msg) said[#said + 1] = msg end
        package.preload["no_wings"] = function() return { name = "No wings" } end
        commands["Fly"]()
        assert(#palette.items() == 3)
        assert(said[1]:find("no_wings: its ", 1, true), said[1])
        assert(said[2]:find("not_there", 1, true), said[2])
        commands["Fly"]()
        assert(#said == 2, "warned once")
        "#,
    );
}

#[test]
fn another_plugin_sees_each_step_with_the_time_the_aircraft_moved_by() {
    run_plugin(
        r#"
        local seen = {}
        local h = tps.on_step(function(f, frame) seen[#seen + 1] = f; assert(frame == view) end)
        assert(tps.current() == nil)
        choose("Fighter")
        tick(0.1)
        assert(#seen == 1)
        near(seen[1].speed, 250, 1)
        for _, dt in ipairs({ 0.016, 0.02, 0.033 }) do
            local before = seen[#seen]
            tick(dt)
            local f = seen[#seen]
            assert(f.dt == dt, f.dt)
            assert(f.lon == model.lon and f.lat == model.lat and f.alt == model.alt, "the pose drawn this frame")
            assert(f.heading == model.heading and f.pitch == model.pitch and f.roll == model.roll)
            near(f.speed, 250, 1)
            local north, east = offset(f, before.lon, before.lat)
            near(math.sqrt(north * north + east * east), 250 * dt, 0.5)
        end
        local f = tps.current()
        assert(f == seen[#seen] and f.id == "fighter" and f.name == "Fighter")
        near(f.span, 11, 1e-9)
        h:remove(); h:remove()
        tick()
        assert(#seen == 4, "removed")
        "#,
    );
}

#[test]
fn another_plugin_is_told_when_a_flight_starts_switches_and_ends() {
    run_plugin(
        r#"
        local told = {}
        tps.on_change(function(f) told[#told + 1] = f and f.id or "end" end)
        choose("Airliner")
        assert(#told == 0, "not before it flies")
        tick(); tick()
        choose("Fighter"); tick()
        press("f")
        assert(tps.current() == nil)
        choose("Drone"); tick()
        near(tps.current().span, 2 * (0.45 + 0.22) * 1.5, 1e-9)
        follow_opts.on_cancel()
        assert(table.concat(told, " ") == "airliner fighter end drone end", table.concat(told, " "))
        "#,
    );
}

/// The plugin with the ISS of `ISS`, the clock's seconds after `T` its
/// now, and `behind_iss(back)`: the shuttle flown `back` m behind it on
/// its orbit, the chase camera seeing as through a 45 degree lens.
fn run_plugin_iss(body: &str) {
    let vm = crate::test_support::Vm::new();
    super::vm::prepend_package_path(&vm.lua, &crate::test_support::fetched_plugins());
    vm.exec(PRELUDE);
    vm.exec(ISS);
    vm.exec(PLUGIN);
    vm.exec(
        r#"
        tps.setup({})
        os.time = function() return T + math.floor(clock) end
        local propagate = ttymap.sgp4.propagate
        ttymap.sgp4.propagate = function(tle, t) return propagate(tle, t or T + clock) end
        view.eye = function() return { fov = 45 } end
        view.area_height = function() return 50 end
        function behind_iss(back)
            local p = beside_iss(T - back / 7660)
            tps.fly("shuttle", { lon = p.lon - math.deg(7.2921158553e-5 * back / 7660), lat = p.lat, alt = p.alt,
                heading = p.heading, speed = p.speed, pitch = p.pitch, orbit = true })
        end
        function pick(on)
            package.loaded["plugin.satellite"] = on and { target = function() return { name = "ISS", tle = ISS } end } or nil
        end
        -- Degrees under the middle of the view the ISS is, and how far that may be either way.
        function iss_in_view()
            local at, cam_at = iss(T + clock), xyz(cam.lon, cam.lat, cam.alt)
            local l, f = math.rad(cam.lon), math.rad(cam.lat)
            local d = { at[1] - cam_at[1], at[2] - cam_at[2], at[3] - cam_at[3] }
            local e = -math.sin(l) * d[1] + math.cos(l) * d[2]
            local n = -math.sin(f) * math.cos(l) * d[1] - math.sin(f) * math.sin(l) * d[2] + math.cos(f) * d[3]
            local u = math.cos(f) * math.cos(l) * d[1] + math.cos(f) * math.sin(l) * d[2] + math.sin(f) * d[3]
            local below = -math.deg(math.atan(u, math.sqrt(e * e + n * n)))
            local half = math.deg(math.atan(2 * 50, 200 / math.tan(math.rad(22.5))))
            return below - (90 - cam.pitch), half
        end
        "#,
    );
    vm.exec(body);
}

#[test]
fn in_orbit_the_chase_camera_looks_up_to_keep_the_target_ahead_in_view() {
    run_plugin_iss(
        r#"
        behind_iss(2000)
        for _ = 1, 30 do tick() end
        local off, half = iss_in_view()
        assert(off < -half, "nothing picked: over the top, " .. off)
        local pitch = cam.pitch
        pick(true)
        local last = cam.pitch
        for _ = 1, 30 do
            tick()
            assert(math.abs(cam.pitch - last) < 3, "no jump: " .. last .. " -> " .. cam.pitch)
            last = cam.pitch
        end
        off = iss_in_view()
        -- A fifth of the way down the view.
        near(off, -math.deg(math.atan(0.3 * 4 * 50, 200 / math.tan(math.rad(22.5)))), 0.5)
        assert(cam.pitch > pitch + 5, cam.pitch .. " " .. pitch)
        -- A look down is the pilot's: it lets go of the target.
        press(")")
        for _ = 1, 10 do tick() end
        assert(iss_in_view() < -half, "looked down")
        -- Too far up to bring in: it looks as before.
        local p = beside_iss(T + clock)
        tps.fly("shuttle", { lon = p.lon, lat = p.lat, alt = p.alt - 300, heading = p.heading, speed = p.speed, pitch = p.pitch,
            orbit = true })
        for _ = 1, 60 do tick() end
        assert(iss_in_view() < -half, "over the top")
        near(cam.pitch, pitch, 0.5)
        -- Nothing picked, it looks as before.
        pick(false)
        for _ = 1, 60 do tick() end
        near(cam.pitch, pitch, 0.5)
        "#,
    );
}

#[test]
fn in_orbit_the_chase_camera_does_not_look_up_for_a_target_behind() {
    run_plugin_iss(
        r#"
        behind_iss(-2000)
        for _ = 1, 30 do tick() end
        local pitch = cam.pitch
        pick(true)
        for _ = 1, 30 do tick() end
        near(cam.pitch, pitch, 0.1)
        "#,
    );
}

#[test]
fn another_plugin_starts_a_flight_where_how_high_and_how_fast_it_says() {
    run_plugin(
        r#"
        tps.fly("shuttle", { lon = 140, lat = 36, alt = 420000, heading = 60, speed = 7350 })
        tick(0.1)
        local f = tps.current()
        assert(f.id == "shuttle")
        near(f.lat, 36, 0.01)
        near(f.alt, 420000, 10)
        near(f.heading, 60, 0.1)
        near(f.speed, 7350, 10)
        tps.fly("fighter", { lon = 139, lat = 35 })
        tick(0.1)
        f = tps.current()
        assert(f.id == "fighter")
        near(f.speed, 250, 1)
        assert(not pcall(tps.fly, "glider", { lon = 0, lat = 0 }))
        "#,
    );
}

#[test]
fn a_watcher_that_fails_is_dropped_and_the_flight_flies_on() {
    run_plugin(
        r#"
        local said
        ttymap.notify = function(msg) said = msg end
        local n = 0
        tps.on_step(function() n = n + 1; error("boom") end)
        press("f"); tick(); tick()
        assert(n == 1 and said:find("boom", 1, true), tostring(said))
        assert(tps.current() and flight_keys() > 0, "still flying")
        local ok = pcall(tps.on_step, "nope")
        assert(not ok)
        "#,
    );
}

/// The ```lua block of `docs/<page>` whose text contains `marker`.
fn doc_block(page: &str, marker: &str) -> String {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../docs")
        .join(page);
    let text = std::fs::read_to_string(path)
        .expect(page)
        .replace("\r\n", "\n");
    text.split("```lua\n")
        .skip(1)
        .map(|b| b.split("```").next().unwrap())
        .find(|b| b.contains(marker))
        .unwrap_or_else(|| panic!("no block with {marker}"))
        .to_string()
}

#[test]
fn the_glider_in_the_docs_flies_with_the_settings_there() {
    let glider = doc_block("flight-api.md", "~/.config/ttymap/lua/glider.lua");
    let settings = doc_block("flight.md", "tps = {");
    run_unstarted(&format!(
        r##"
        package.preload["glider"] = load([==[{glider}]==])
        package.loaded["ttymap.pack"] = {{ setup = function(list) tps.setup(list[1].opts.tps) end }}
        load([==[{settings}]==])()
        press("f"); tick()
        assert(distance() == 60, "f flies the fighter")
        press("f")
        local lon, lat = cam.lon, cam.lat
        choose("Glider")
        for _ = 1, 10 do tick() end
        assert(distance() == 30 and model.color == "#e0e0e0", distance())
        near(offset(model, lon, lat), 25, 0.1)
        choose("Airliner"); tick()
        assert(model.color == "#ff8800", model.color)
        "##
    ));
}

#[test]
fn the_shadow_in_the_docs_follows_the_aircraft_and_goes_when_it_stops() {
    let shadow = doc_block("flight-api.md", "plugin/shadow.lua");
    run_plugin(&format!(
        r##"
        local marks
        ttymap.map.add_marks = function(list)
            marks = list
            return {{ set = function(_, l) marks = l end }}
        end
        load([==[{shadow}]==])()
        press("f"); tick(); tick()
        assert(#marks == 1 and marks[1].lon == model.lon and marks[1].lat == model.lat)
        press("f")
        assert(#marks == 0)
        "##
    ));
}

const DRONE: &str = r#"
-- Metres north and east the drone moved since `from`.
function moved(from)
    local north, east = offset(model, from.lon, from.lat)
    return north, east
end
function at() return { lon = model.lon, lat = model.lat, alt = model.alt, heading = model.heading } end
function ticks(n) for _ = 1, n do tick() end end
"#;

fn run_drone(body: &str) {
    run_plugin(&format!("{DRONE}\n{body}"));
}

#[test]
fn the_drone_takes_the_map_keys_and_its_own_while_it_flies() {
    run_drone(
        r#"
        choose("Drone"); tick()
        local want = {
            k = "drone_fwd", Up = "drone_fwd", j = "drone_back", Down = "drone_back",
            h = "drone_left", Left = "drone_left", l = "drone_right", Right = "drone_right",
            ["<"] = "drone_turn_left", [">"] = "drone_turn_right",
            ["("] = "drone_look_up", [")"] = "drone_look_down", K = "drone_up", J = "drone_down",
            e = "drone_speed", [" "] = "drone_stop", a = "tps_closer", z = "tps_farther",
        }
        for key, id in pairs(want) do assert(bound[key] and bound[key].id == id, key) end
        assert(bound.n == nil and bound.m == nil, "the map keeps n and m")
        press("f")
        assert(flight_keys() == 0, "nothing bound once it stops")
        "#,
    );
}

#[test]
fn the_drone_starts_150_m_over_the_ground_and_climbs_straight_up() {
    run_drone(
        r#"
        releases = true
        choose("Drone"); tick()
        near(model.alt, 1150, 1e-6)
        local from = at()
        press("K"); ticks(10); release("K"); ticks(3)
        local north, east = moved(from)
        near(north, 0, 1e-6); near(east, 0, 1e-6)
        -- 0.2 s at half speed, 0.8 s at 4 m/s, then 0.04 s to a stop.
        near(model.alt - 1150, 0.4 + 3.2 + 0.08, 1e-6)
        press("J"); ticks(400); release("J"); ticks(3)
        near(model.alt, 1001.5, 1e-6)
        "#,
    );
}

#[test]
fn a_held_drone_key_moves_at_full_speed_and_letting_go_stops_it_at_once() {
    run_drone(
        r#"
        releases = true
        choose("Drone"); tick()
        local from = at()
        press("k"); ticks(15)
        local north = moved(from)
        near(north, 0.8 + 1.3 * 8, 0.05)
        release("k"); tick()
        local stopped = moved(from)
        ticks(10)
        near(moved(from), stopped, 1e-9)
        -- A tap is one small step, 0.1 s at full speed.
        from = at()
        press("l"); release("l"); ticks(5)
        local _, east = moved(from)
        near(east, 0.8, 1e-6)
        "#,
    );
}

#[test]
fn without_releases_a_drone_key_moves_while_the_repeats_come() {
    run_drone(
        r#"
        choose("Drone"); tick()
        local from = at()
        press("k"); tick()
        assert(moved(from) > 0, "moves at once")
        for _ = 1, 20 do press("k"); tick() end
        local going = moved(from)
        ticks(5)
        local stopped = moved(from)
        assert(stopped - going < 2, "stops once the repeats stop: " .. (stopped - going))
        ticks(5)
        near(moved(from), stopped, 1e-9)
        "#,
    );
}

#[test]
fn the_drone_turns_and_its_camera_looks_from_straight_down_to_sixty_up() {
    run_drone(
        r#"
        releases = true
        choose("Drone"); tick()
        local heading = model.heading
        press(">"); ticks(10); release(">"); ticks(2)
        near(model.heading - heading, (0.1 + 0.8 + 0.02) * 70, 1e-6)
        near(cam.heading, model.heading, 1e-9)
        assert(last_follow.eye, "an eye")
        press("("); ticks(40); release("(")
        near(cam.pitch, 150, 1e-9)
        press(")"); ticks(60); release(")"); ticks(2)
        near(cam.pitch, 0, 1e-9)
        follow_opts.on_mouse({ turn = 30, tilt = 45 })
        tick()
        near(cam.pitch, 45, 1e-9)
        near(model.heading, (heading + 64.4 + 30) % 360, 1e-6)
        "#,
    );
}

#[test]
fn the_drone_camera_stands_back_along_its_look_and_steps_down_to_its_own() {
    run_drone(
        r#"
        choose("Drone"); tick()
        -- 12 m back along a look 24 degrees down.
        local north, east = offset(last_follow, model.lon, model.lat)
        near(-north, 12 * math.sin(math.rad(66)), 1e-3)
        near(last_follow.alt - model.alt, 12 * math.cos(math.rad(66)), 1e-6)
        press("a"); tick()
        near(last_follow.lon, model.lon, 1e-9); near(last_follow.alt, model.alt, 1e-9)
        assert(model.removed, "no drone drawn from its own camera")
        "#,
    );
}

#[test]
fn near_the_ground_the_drone_camera_looking_up_swings_down_and_keeps_it_in_view() {
    run_drone(
        r#"
        releases = true
        choose("Drone"); tick()
        press("J"); ticks(400); release("J")
        press("("); ticks(40); release("("); ticks(2)
        near(model.alt, 1001.5, 1e-6)
        local north, east = offset(last_follow, model.lon, model.lat)
        local run, rise = math.sqrt(north * north + east * east), last_follow.alt - model.alt
        assert(last_follow.alt >= 1001 - 1e-9, "over the ground: " .. last_follow.alt)
        near(math.sqrt(run * run + rise * rise), 12, 1e-3)
        near(cam.pitch, math.deg(math.atan(run, rise)), 1e-3)
        "#,
    );
}

#[test]
fn e_steps_the_drone_speed_and_space_stops_it() {
    run_drone(
        r#"
        releases = true
        choose("Drone"); tick()
        press("e")
        local from = at()
        press("k"); ticks(10)
        local north = moved(from)
        near(north, 0.2 * 0.5 * 28 + 0.8 * 28, 0.05)
        press(" "); tick()
        local stopped = moved(from)
        ticks(5)
        near(moved(from), stopped, 1e-9)
        "#,
    );
}

const TOWER: &str = r#"
-- A round tower `r` m across `north`, `east` m from the start, its roof
-- `top` m above the sea, answering as frame:roof and frame:wall do.
function tower(north, east, r, top)
    local lat0 = cam.lat + math.deg(north / 6378137)
    local lon0 = cam.lon + math.deg(east / (6378137 * math.cos(math.rad(cam.lat))))
    local function from(lon, lat)
        return math.rad(lon - lon0) * 6378137 * math.cos(math.rad(lat0)), math.rad(lat - lat0) * 6378137
    end
    view.roof = function(_, lon, lat)
        local x, y = from(lon, lat)
        return x * x + y * y < r * r and top or false
    end
    view.wall = function(_, lon, lat, alt, heading, dist, opts)
        if top <= alt then return false end
        local reach = r + (opts and opts.width or 0) / 2
        local x, y = from(lon, lat)
        local ux, uy = math.sin(math.rad(heading)), math.cos(math.rad(heading))
        local b, c = x * ux + y * uy, x * x + y * y - reach * reach
        if c <= 0 then return 0, top, math.deg(math.atan(x, y)) % 360 end
        if b > 0 or b * b < c then return false end
        local t = -b - math.sqrt(b * b - c)
        if t > dist then return false end
        return t, top, math.deg(math.atan(x + ux * t, y + uy * t)) % 360
    end
    return function()
        local x, y = from(model.lon, model.lat)
        return math.sqrt(x * x + y * y)
    end
end
function ticks(n) for _ = 1, n do tick() end end
"#;

fn run_tower(body: &str) {
    run_plugin(&format!("{DRONE}\n{TOWER}\n{body}"));
}

#[test]
fn a_plane_passing_beside_a_tower_flies_on_as_it_was() {
    run_tower(
        r#"
        tower(1500, 100, 20, 1800)
        press("f")
        for _ = 1, 300 do tick(); assert(model.roll == 0 and model.pitch == 0, model.roll) end
        "#,
    );
}

#[test]
fn the_pilot_turning_clear_of_a_tower_keeps_the_turn() {
    run_tower(
        r#"
        tower(1500, 0, 40, 1800)
        press("f"); tick()
        for _ = 1, 60 do press("h"); tick() end
        assert(model.heading > 180 and model.heading < 350, "turned left: " .. model.heading)
        "#,
    );
}

#[test]
fn the_drone_stops_at_a_wall_and_slides_along_it() {
    run_drone(&format!(
        "{TOWER}\n{}",
        r#"
        releases = true
        local away = tower(60, 5, 30, 2000)
        choose("Drone"); tick()
        local from = at()
        press("e"); press("k")
        for _ = 1, 100 do tick(); assert(away() >= 30 + 1.4, away()) end
        local north, east = moved(from)
        assert(north > 25, "went as far as the wall: " .. north)
        assert(math.abs(east) > 10, "slid round it: " .. east)
        "#
    ));
}

#[test]
fn the_drone_stands_on_a_roof_and_starts_out_of_a_building() {
    run_drone(&format!(
        "{TOWER}\n{}",
        r#"
        releases = true
        tower(0, 0, 100, 1300)
        choose("Drone"); tick()
        near(model.alt, 1301.5, 1e-6)
        tower(0, 0, 100, 1050)
        press("J"); ticks(1000); release("J"); ticks(3)
        near(model.alt, 1051.5, 1e-6)
        "#
    ));
}

/// `deck(top)`: a bridge deck everywhere, its top `top` m above the sea,
/// answering as `ttymap.world.deck` does.
const DECK: &str = r#"
function deck(top)
    view.deck = function(_, _, _, alt) return top <= (alt or math.huge) and top or false end
end
"#;

#[test]
fn the_drone_stands_on_a_deck_and_flies_on_under_one() {
    run_drone(&format!(
        "{DECK}\n{}",
        r#"
        releases = true
        deck(1100)
        choose("Drone"); tick()
        near(model.alt, 1150, 1e-6)
        press("J"); ticks(1000); release("J"); ticks(3)
        near(model.alt, 1101.5, 1e-6)
        deck(1130)
        press("K"); ticks(1000); release("K"); ticks(3)
        near(model.alt, 1130 - 2 - 0.5, 1e-6)
        local from = at()
        press("k"); ticks(20); release("k")
        assert(moved(from) > 10, "flew on under it")
        "#
    ));
}

#[test]
fn a_plane_stays_over_a_deck_below_it_and_under_one_above_it() {
    run_plugin(&format!(
        "{DECK}\n{}",
        r#"
        choose("Airliner")
        for _ = 1, 5 do tick() end
        local alt = model.alt
        deck(alt - 20)
        for _ = 1, 100 do press("J"); tick(); assert(model.alt >= alt - 20 + 2.5 - 1e-6, model.alt) end
        near(model.alt, alt - 20 + 2.5, 1e-6)
        deck(alt + 10)
        for _ = 1, 100 do press("K"); tick(); assert(model.alt <= alt + 10 - 2 - 2.5 + 1e-6, model.alt) end
        near(model.alt, alt + 10 - 4.5, 1e-6)
        "#
    ));
}

#[test]
fn a_deck_too_low_to_skim_under_puts_the_plane_on_it_never_in_the_water() {
    run_plugin(&format!(
        "{DECK}\n{LOWEST}\n{}",
        r#"
        view.elevation = function() return 0 end
        view.water = function() return true end
        choose("Fighter"); tick()
        for _ = 1, 100 do press("J"); tick() end
        assert(model.alt < 3, "skimming: " .. model.alt)
        -- Its slab reaches from 1 m to 3 m: no room under it over the water.
        deck(3)
        for _ = 1, 100 do
            press("J"); tick()
            assert(lowest(model) > 0, "never in the water: " .. lowest(model))
        end
        near(model.alt, 3 + 2.5, 1e-6)
        "#
    ));
}

/// `ramp(top, slope)`: a deck under the aircraft, its top `top` m above
/// the sea, climbing `slope` m a metre south of it, answering as
/// `ttymap.world.deck` and `wall` do.
const RAMP: &str = r#"
function ramp(top, slope)
    local lat0 = model.lat
    local function height(lat) return top + slope * math.max(0, -math.rad(lat - lat0) * 6378137) end
    view.deck = function(_, _, lat, alt)
        local h = height(lat)
        return h <= (alt or math.huge) and h or false
    end
    view.wall = function(_, _, lat, alt, heading, dist, opts)
        local r = (opts and opts.width or 0) / 2
        local north = math.deg(math.cos(math.rad(heading)) / 6378137)
        for t = 0, dist + r, 0.05 do
            local h = height(lat + north * t)
            if h > alt and h < alt + 2 then
                local at = math.max(0, t - r)
                return at, height(lat + north * at), heading
            end
        end
        return false
    end
    return height
end
"#;

/// `behind(top, roof)`: south of the aircraft from 0.4 m on, a deck whose
/// top is `top` m above the sea, its side met 0.5 m on, or a roof `roof`
/// m above the sea there, answering as `ttymap.world` does.
const BEHIND: &str = r#"
function behind(top, roof)
    local lat0 = model.lat
    local function back(lat) return -math.rad(lat - lat0) * 6378137 end
    view.deck = function(_, _, lat, alt)
        return top and back(lat) >= 0.4 and top <= (alt or math.huge) and top or false
    end
    view.roof = function(_, _, lat) return roof and back(lat) >= 0.4 and roof or false end
    view.wall = function(_, _, lat, alt, heading, dist)
        if not top or math.cos(math.rad(heading)) > -0.9 or alt <= top - 2 or alt >= top then return false end
        local at = math.max(0, 0.5 - back(lat))
        return at <= dist and at, top, 0
    end
end
"#;

#[test]
fn the_chase_camera_stays_over_a_deck_rising_steeply_behind() {
    run_drone(&format!(
        "{RAMP}\n{}",
        r#"
        choose("Drone"); tick()
        local height = ramp(model.alt - 1.5, 0.4)
        ticks(50)
        assert(last_follow.alt >= height(last_follow.lat), last_follow.alt - height(last_follow.lat))
        "#
    ));
}

#[test]
fn the_chase_camera_does_not_stand_on_a_roof_over_the_deck_behind() {
    run_drone(&format!(
        "{BEHIND}\n{}",
        r#"
        choose("Drone"); tick()
        behind(model.alt - 1.5, model.alt + 15)
        ticks(50)
        assert(last_follow.alt < model.alt + 10, last_follow.alt - model.alt)
        "#
    ));
}

#[test]
fn the_chase_camera_stays_back_past_a_deck_a_little_higher_behind() {
    run_drone(&format!(
        "{BEHIND}\n{}",
        r#"
        choose("Drone"); tick()
        behind(model.alt + 1)
        ticks(50)
        local north = offset(last_follow, model.lon, model.lat)
        near(-north, 12 * math.sin(math.rad(66)), 0.01)
        assert(last_follow.alt >= model.alt + 1, last_follow.alt - model.alt)
        "#
    ));
}

#[test]
fn the_chase_camera_stays_back_over_the_deck_climbing_behind_its_aircraft() {
    run_drone(&format!(
        "{RAMP}\n{}",
        r#"
        choose("Drone"); tick()
        ramp(model.alt - 1.5, 0.3)
        ticks(50)
        local north = offset(last_follow, model.lon, model.lat)
        near(-north, 12 * math.sin(math.rad(66)), 0.01)
        "#
    ));
}

#[test]
fn under_a_low_deck_the_chase_camera_stays_under_its_slab() {
    run_drone(&format!(
        "{DECK}\n{}",
        r#"
        choose("Drone"); tick()
        deck(model.alt + 4)
        ticks(5)
        assert(last_follow.alt <= model.alt + 4 - 2 - 0.5 + 1e-6, last_follow.alt - model.alt)
        "#
    ));
}

#[test]
fn the_chase_camera_comes_in_short_of_a_tower_behind_and_goes_back_out() {
    run_tower(
        r#"
        tower(-70, 0, 20, 1800)
        press("f"); tick(); tick()
        assert(distance() < 80, distance())
        ticks(100)
        near(distance(), 120, 1)
        "#,
    );
}

#[test]
fn a_plane_meeting_a_wall_slides_along_it_and_turns_with_it() {
    run_tower(
        r#"
        local away = tower(1500, 30, 40, 1800)
        press("f"); tick()
        for _ = 1, 300 do tick(); assert(away() >= 40 + 2 + 2, "in the wall at " .. away()) end
        local h = (model.heading + 180) % 360 - 180
        assert(math.abs(h) > 10, "turned along it: " .. model.heading)
        assert(model.alt < 1800, "went round, not over: " .. model.alt)
        "#,
    );
}

#[test]
fn a_plane_meeting_a_wall_head_on_climbs_its_face_at_its_own_speed() {
    run_tower(
        r#"
        local away = tower(1500, 0, 300, 1700)
        press("f"); tick()
        local last = at()
        for _ = 1, 300 do
            tick()
            assert(away() >= 300 + 2 + 2 or model.alt >= 1700 + 2.5 - 1e-6, "inside at " .. away() .. " " .. model.alt)
            local north, east = moved(last)
            local up = model.alt - last.alt
            assert(math.sqrt(north * north + east * east + up * up) <= 80 * 0.1 + 0.5, "jumped " .. up)
            last = at()
        end
        assert(model.alt > 1510, "climbed its face: " .. model.alt)
        assert(math.abs((model.heading + 180) % 360 - 180) > 30, "turned along it: " .. model.heading)
        "#,
    );
}

#[test]
fn a_plane_keeps_over_a_roof_it_dives_at() {
    run_tower(
        r#"
        tower(0, 0, 3000, 1450)
        press("f"); tick()
        local lowest = math.huge
        for _ = 1, 300 do
            press("J"); tick()
            lowest = math.min(lowest, model.alt)
        end
        near(lowest, 1452.5, 1e-6)
        "#,
    );
}

#[test]
fn a_plane_started_in_a_building_starts_over_it() {
    run_tower(
        r#"
        tower(0, 0, 100, 1600)
        press("f"); tick()
        near(model.alt, 1602.5, 1e-6)
        "#,
    );
}

#[test]
fn a_plane_flies_as_before_where_no_building_is_met() {
    run_tower(
        r#"
        local start = { lon = cam.lon, lat = cam.lat, heading = cam.heading }
        press("f"); tick()
        for _ = 1, 100 do press("l"); press("K"); tick() end
        local free = at()
        press("f"); tick()
        cam.lon, cam.lat, cam.heading = start.lon, start.lat, start.heading
        tower(-3000, -3000, 20, 1800)
        press("f"); tick()
        for _ = 1, 100 do press("l"); press("K"); tick() end
        near(model.lon, free.lon, 1e-9); near(model.lat, free.lat, 1e-9)
        near(model.alt, free.alt, 1e-6); near(model.heading, free.heading, 1e-6)
        "#,
    );
}

/// A map `w` x `h` cells with the UI on, and `look(dt)`: one tick that
/// keeps what it drew: `drawn` by `text_at`, `lines` by `text_anchored`.
const UI: &str = r#"
function ui(w, h)
    view.show_ui = function() return true end
    view.area_width = function() return w end
    view.area_height = function() return h end
    view.text_at = function(_, col, row, text, color)
        drawn[#drawn + 1] = { col = col, row = row, text = text, color = color }
    end
    view.text_anchored = function(_, anchor, rows_in, text, color)
        lines[anchor .. rows_in] = text
        line_colors[anchor .. rows_in] = color
    end
    rows = h
end
function look(dt)
    drawn, lines, line_colors, held = {}, {}, {}, {}
    tick(dt)
end
-- The numbers under the dials, left to right.
function labels()
    local out = {}
    for _, d in ipairs(drawn) do
        if d.row == rows - 2 then out[#out + 1] = d.text end
    end
    return out
end
"#;

fn run_ui(body: &str) {
    run_plugin(&format!("{UI}\n{body}"));
}

#[test]
fn the_dials_take_the_place_of_the_line_the_info_and_the_compass() {
    run_ui(
        r#"
        ui(160, 45)
        choose("Airliner")
        for _ = 1, 40 do look(0.1) end
        local l = labels()
        assert(#l == 4, #l)
        assert(l[1]:find("^ +%d+ km/h +$") and l[2]:find("^ +%d+ m high +$"), l[1] .. "|" .. l[2])
        assert(l[3]:find("°") and l[4]:find("%u+ +%d+°"), l[3] .. "|" .. l[4])
        local colors = {}
        for _, d in ipairs(drawn) do
            if d.row == 45 - 2 then colors[#colors + 1] = d.color end
        end
        assert(table.concat(colors, " ") == "body body muted muted", table.concat(colors, " "))
        assert(held.info and held.compass)
        assert(lines["bottom-left1"] == nil, "the camera's note is gone after a few seconds")
        for _, d in ipairs(drawn) do
            assert(d.row >= 45 - 8 and d.row <= 45 - 2, "above the scale bar: " .. d.row)
            assert(d.col >= 0 and d.col + utf8.len(d.text) <= 160, d.col)
        end
        "#,
    );
}

#[test]
fn the_place_shows_above_the_dials_in_the_numbers_color_on_their_ground() {
    run_ui(
        r#"
        ui(160, 45)
        view.place = function() return "Nishi-Shinjuku, Shinjuku" end
        choose("Airliner")
        look(0.1)
        local at
        for k, v in pairs(lines) do
            if v:find("Nishi") then at = k end
        end
        assert(at and at:find("^bottom%-right"), tostring(at))
        assert(lines[at] == " Nishi-Shinjuku, Shinjuku ", lines[at])
        assert(line_colors[at] == "body", tostring(line_colors[at]))
        "#,
    );
}

#[test]
fn the_camera_shows_for_a_few_seconds_where_the_line_was() {
    run_ui(
        r#"
        ui(160, 45)
        choose("Airliner")
        look(0.1)
        assert(lines["bottom-left1"]:find("^cam %d+ m$"), lines["bottom-left1"])
        for _ = 1, 31 do look(0.1) end
        assert(lines["bottom-left1"] == nil)
        press("a")
        look(0.1)
        assert(lines["bottom-left1"] and not lines["bottom-left1"]:find("km/h"), tostring(lines["bottom-left1"]))
        "#,
    );
}

#[test]
fn the_drone_has_no_attitude_dial_and_notes_its_speed_and_look() {
    run_ui(
        r#"
        ui(160, 45)
        choose("Drone")
        look(0.1)
        assert(lines["bottom-left1"]:find("^town  look [-+]%d+  cam %d+ m$"), lines["bottom-left1"])
        for _ = 1, 31 do look(0.1) end
        assert(#labels() == 3, #labels())
        assert(lines["bottom-left1"] == nil)
        press("e")
        look(0.1)
        assert(lines["bottom-left1"]:find("^fast  look"), tostring(lines["bottom-left1"]))
        "#,
    );
}

/// Stand-ins for aircraft another plugin brings: `kart` and `other.kart`
/// (the same id), each counting its loads in `loads`.
const BROUGHT: &str = r#"
loads = {}
local function stand_in(module, name)
    package.preload[module] = function()
        loads[module] = (loads[module] or 0) + 1
        local a = {}
        for k, v in pairs(require("plugin.tps.aircraft.airliner")) do a[k] = v end
        a.name = name
        return a
    end
end
stand_in("kart", "Kart")
stand_in("other.kart", "Other kart")
said = {}
ttymap.notify = function(msg) said[#said + 1] = msg end
-- The rows of Fly, by name.
function rows()
    commands["Fly"]()
    local out = {}
    for i, row in ipairs(palette.items()) do out[i] = row.label end
    return table.concat(out, ",")
end
"#;

#[test]
fn an_aircraft_brought_before_or_after_setup_follows_the_user_s_and_stays() {
    run_unstarted(&format!(
        r#"
        {BROUGHT}
        tps.bring("kart")
        assert(next(loads) == nil, "bringing loads nothing")
        tps.setup({{ aircraft = {{ "plugin.tps.aircraft.fighter", "plugin.tps.aircraft.airliner" }} }})
        assert(rows() == "Fighter,Airliner,Kart", rows())
        tps.bring("plugin.tps.aircraft.drone")
        assert(rows() == "Fighter,Airliner,Kart,Drone", rows())
        choose("Kart")
        tick()
        assert(model and loads.kart == 1)
        "#
    ));
}

#[test]
fn the_default_fleet_takes_brought_aircraft_after_its_own_and_one_in_both_once() {
    run_unstarted(&format!(
        r#"
        {BROUGHT}
        tps.setup({{}})
        tps.bring("plugin.tps.aircraft.fighter")
        tps.bring("kart")
        tps.bring("kart")
        assert(rows() == "Airliner,Fighter,Drone,Shuttle,Kart", rows())
        "#
    ));
}

#[test]
fn of_two_with_one_id_the_first_stays_and_the_user_is_told_once() {
    run_unstarted(&format!(
        r#"
        {BROUGHT}
        tps.setup({{ aircraft = {{ "plugin.tps.aircraft.airliner" }} }})
        tps.bring("kart")
        tps.bring("other.kart")
        assert(rows() == "Airliner,Kart", rows())
        rows()
        local about = 0
        for _, m in ipairs(said) do
            if m:find("other.kart", 1, true) then about = about + 1 end
        end
        assert(about == 1 and said[1]:find("^Flight: other%.kart: .*kart"), said[1])
        "#
    ));
}

#[test]
fn a_broken_aircraft_brought_is_reported_once_by_its_module() {
    run_unstarted(&format!(
        r#"
        {BROUGHT}
        tps.setup({{ aircraft = {{ "plugin.tps.aircraft.airliner" }} }})
        package.preload["cars.broken"] = function() return {{ name = "Broken" }} end
        tps.bring("cars.broken")
        assert(rows() == "Airliner", rows())
        rows()
        assert(#said == 1 and said[1]:find("^Flight: cars%.broken: "), said[1])
        "#
    ));
}

#[test]
fn leave_out_drops_a_brought_aircraft_by_its_id() {
    run_unstarted(&format!(
        r#"
        {BROUGHT}
        tps.bring("kart")
        tps.bring("plugin.tps.aircraft.drone")
        tps.setup({{ aircraft = {{ "plugin.tps.aircraft.airliner" }}, leave_out = {{ "kart" }} }})
        assert(rows() == "Airliner,Drone", rows())
        assert(not loads.kart, "a left out one is not loaded")
        "#
    ));
}

/// The plugin in the docs, set up before the flight is loaded, with
/// `ttymap.pack` listing `tps` in state `TPS` (nil: not listed).
const KITES: &str = r#"
package.preload["kites.aircraft.red_kite"] = package.preload["kart"]
local kites = load([==[KITES_BLOCK]==])()
pack_tps = TPS
package.loaded["ttymap.pack"] = { list = function()
    local plugins = pack_tps and { { name = "tps", state = pack_tps } } or {}
    return { packages = { { state = "ok", plugins = plugins } }, problems = {} }
end }
package.loaded["plugin.tps"] = nil
kites.setup()
"#;

fn kites(tps: &str) -> String {
    KITES
        .replace(
            "KITES_BLOCK",
            &doc_block("flight-api.md", "lua/plugin/kites.lua"),
        )
        .replace("TPS", tps)
}

#[test]
fn the_plugin_in_the_docs_brings_its_aircraft_whether_the_flight_loads_before_or_after_it() {
    let kites_before = kites("\"loaded\"");
    run_unstarted(&format!(
        r#"
        {BROUGHT}
        {kites_before}
        package.loaded["plugin.tps"] = tps
        tps.setup({{ aircraft = {{ "plugin.tps.aircraft.airliner" }} }})
        tick()
        assert(rows() == "Airliner,Kart", rows())
        "#
    ));
    let kites_after = kites("\"waiting\"");
    run_unstarted(&format!(
        r#"
        {BROUGHT}
        {kites_after}
        tick()
        tick()
        package.loaded["plugin.tps"] = tps
        pack_tps = "loaded"
        tps.setup({{ aircraft = {{ "plugin.tps.aircraft.airliner" }} }})
        tick()
        assert(rows() == "Airliner,Kart", rows())
        "#
    ));
}

#[test]
fn the_plugin_in_the_docs_stops_looking_when_the_flight_is_off() {
    let kites_off = kites("nil");
    run_unstarted(&format!(
        r#"
        {BROUGHT}
        {kites_off}
        local looked = 0
        local coming = require("ttymap.pack").list
        require("ttymap.pack").list = function() looked = looked + 1 return coming() end
        tick()
        tick()
        assert(looked == 1, looked)
        "#
    ));
}

/// A stand-in for an aircraft of another plugin: the airliner, titled
/// "Drive", without the height dial, its step saying `say` and ending
/// when `stop` is set.
const KART: &str = r#"
local kart = {}
for k, v in pairs(require("plugin.tps.aircraft.airliner")) do kart[k] = v end
kart.name, kart.title, kart.height, kart.hint = "Kart", "Drive", false, "go"
local step = kart.step
kart.step = function(craft, ...)
    step(craft, ...)
    if stop_kart then craft.ended = stop_kart end
    local s = say
    say = nil
    return s
end
package.preload["kart"] = function() return kart end
"#;

#[test]
fn an_aircraft_with_a_title_says_it_in_place_of_flight() {
    run_unstarted(&format!(
        r#"
        {KART}
        local said = {{}}
        ttymap.notify = function(msg) said[#said + 1] = msg end
        package.preload["broken"] = function() return {{ name = "Broken" }} end
        tps.setup({{ aircraft = {{ "plugin.tps.aircraft.airliner", "kart", "broken" }} }})
        commands["Fly"]()
        assert(said[1]:find("^Flight: broken: "), said[1])
        said = {{}}
        choose("Kart")
        tick()
        assert(said[1] == "Drive: go", said[1])
        say = "hit a wall"
        tick()
        assert(said[2] == "Drive: hit a wall", tostring(said[2]))
        choose("Airliner")
        assert(said[3] == "Flight: Airliner", said[3])
        tick()
        choose("Kart")
        assert(said[4] == "Drive: Kart", said[4])
        tick()
        choose("Kart")
        assert(said[5] == "Drive: off", said[5])
        choose("Kart")
        tick()
        stop_kart = "crashed"
        tick()
        assert(said[#said] == "Drive: crashed", said[#said])
        stop_kart = nil
        choose("Airliner")
        tick()
        choose("Airliner")
        assert(said[#said] == "Flight: off", said[#said])
        "#
    ));
}

#[test]
fn an_aircraft_without_height_leaves_out_its_dial_and_the_others_close_up() {
    run_unstarted(&format!(
        r#"
        {UI}
        {KART}
        tps.setup({{ aircraft = {{ "kart" }} }})
        ui(160, 45)
        choose("Kart")
        for _ = 1, 40 do look(0.1) end
        local l = labels()
        assert(#l == 3, #l)
        assert(l[1]:find("km/h") and l[2]:find("°") and l[3]:find("%u+ +%d+°"), table.concat(l, "|"))
        for _, d in ipairs(drawn) do assert(not d.text:find("high"), d.text) end
        local cols = {{}}
        for _, d in ipairs(drawn) do
            if d.row == rows - 2 then cols[#cols + 1] = d.col end
        end
        assert(cols[2] - cols[1] == cols[3] - cols[2], "closed up")
        "#
    ));
}

#[test]
fn a_level_aircraft_s_cockpit_looks_along_its_nose_with_the_horizon_in_the_middle() {
    run_unstarted(&format!(
        r#"
        {LOOK}
        {KART}
        kart.level = true
        local pose = kart.pose
        kart.pose = function(craft)
            local p = pose(craft)
            p.pitch = hill
            return p
        end
        local said = {{}}
        ttymap.notify = function(msg) said[#said + 1] = msg end
        package.preload["tilted"] = function()
            local t = {{}}
            for k, v in pairs(kart) do t[k] = v end
            t.name, t.level = "Tilted", "yes"
            return t
        end
        tps.setup({{ aircraft = {{ "kart", "tilted" }} }})
        commands["Fly"]()
        assert(said[1]:find("its level is not a boolean"), said[1])
        releases = true
        view.eye = function() return {{ fov = 45 }} end
        view.area_height = function() return 50 end
        hill = 0
        choose("Kart")
        ticks(5)
        for _ = 1, 8 do press("+") end
        ticks(5)
        assert(last_follow.eye and model.removed, "in the cockpit")
        near(cam.pitch, 90, 1e-9)
        -- Up and down a hill it looks along the nose.
        hill = 6
        ticks(5)
        near(cam.pitch, 96, 1e-9)
        hill = -6
        ticks(5)
        near(cam.pitch, 84, 1e-9)
        hill = 0
        ticks(5)
        press("("); ticks(10); release("(")
        assert(cam.pitch > 95, "looks up: " .. cam.pitch)
        ticks(80)
        near(cam.pitch, 90, 1)
        "#
    ));
}

#[test]
fn an_aircraft_with_its_own_line_keeps_it_beside_the_dials() {
    run_unstarted(&format!(
        r#"
        {UI}
        local tug = {{}}
        for k, v in pairs(require("plugin.tps.aircraft.airliner")) do tug[k] = v end
        tug.name, tug.note = "Tug", nil
        tug.hud = function() return "towing" end
        package.preload["tug"] = function() return tug end
        tps.setup({{ aircraft = {{ "tug" }} }})
        ui(160, 45)
        choose("Tug")
        for _ = 1, 40 do look(0.1) end
        assert(lines["bottom-left1"] == "towing", tostring(lines["bottom-left1"]))
        assert(#labels() == 4)
        "#
    ));
}

#[test]
fn the_attitude_dial_gives_way_first_and_below_three_dials_the_line_comes_back() {
    run_ui(
        r#"
        choose("Airliner")
        for _, c in ipairs({ { 160, 45, 4 }, { 81, 30, 4 }, { 80, 30, 3 }, { 67, 30, 3 }, { 66, 30, 0 }, { 160, 19, 0 } }) do
            ui(c[1], c[2])
            look(0.1)
            local l = labels()
            assert(#l == c[3], c[1] .. "x" .. c[2] .. ": " .. #l)
            if c[3] == 3 then assert(l[1]:find("km/h") and l[2]:find("high") and l[3]:find("%u+ +%d+°"), l[3]) end
            if c[3] == 0 then
                assert(lines["bottom-left1"]:find("km/h") and not held.info and not held.compass, c[1])
            end
        end
        "#,
    );
}

#[test]
fn without_the_ui_or_the_dials_option_the_line_stays() {
    run_ui(
        r#"
        ui(160, 45)
        view.show_ui = function() return false end
        choose("Airliner")
        look(0.1)
        assert(#drawn == 0 and lines["bottom-left1"]:find("km/h") and not held.compass)
        "#,
    );
    run_plugin_with(
        "{ dials = false }",
        &format!(
            "{UI}\n{}",
            r#"
            ui(160, 45)
            choose("Airliner")
            look(0.1)
            assert(#drawn == 0 and lines["bottom-left1"]:find("km/h") and not held.compass)
            "#
        ),
    );
}

#[test]
fn the_numbers_change_four_times_a_second_and_the_needles_every_frame() {
    run_ui(
        r#"
        ui(160, 45)
        choose("Fighter")
        look(0.1)
        for _ = 1, 3 do press("l") end
        local said, art, said_n, art_n = nil, nil, 0, 0
        for _ = 1, 60 do
            look(1 / 60)
            local l = labels()[4]
            local a = {}
            for _, d in ipairs(drawn) do
                if d.col >= 160 - 13 and d.row < 45 - 2 then a[#a + 1] = d.row .. ":" .. d.col .. d.text end
            end
            a = table.concat(a, "|")
            if l ~= said then said, said_n = l, said_n + 1 end
            if a ~= art then art, art_n = a, art_n + 1 end
            assert(utf8.len(l) == 13)
        end
        assert(said_n <= 5, "numbers: " .. said_n)
        assert(art_n > said_n, "needle: " .. art_n .. " numbers: " .. said_n)
        "#,
    );
}

#[test]
fn the_attitude_dial_keeps_the_horizon_inside_and_the_aircraft_apart() {
    run(r#"
        local dial = require "ttymap.dial"
        local function sky(pitch)
            local d = dial.new()
            d:ring()
            d:horizon(0, pitch, "body", "water")
            local n = 0
            for _, row in ipairs(d:cells()) do
                for _, c in ipairs(row) do if c[2] == "water" then n = n + 1 end end
            end
            return n
        end
        local level, climb, steep, dive = sky(0), sky(30), sky(80), sky(-80)
        assert(level < climb and climb < steep, level .. " " .. climb .. " " .. steep)
        assert(dive > 0 and steep < sky(1000) + 1, "held at the edge: " .. dive)
        -- The horizon's line still shows in a 30 degree climb.
        local d = dial.new()
        d:horizon(0, 30, "line", "water")
        local line = 0
        for _, row in ipairs(d:cells()) do
            for _, c in ipairs(row) do if c[2] == "line" then line = line + 1 end end
        end
        assert(line >= 3, line)
        -- A solo colour shows alone in its cells.
        d = dial.new()
        d:horizon(90, 0, "body", "water")
        d:dot(d.ox, d.oy, "accent", true)
        local mid = d:cells()[4]
        local c = math.floor(d.ox + 0.5) // 2 + 1 -- the dot at x 13, y 12
        assert(mid[c][2] == "accent" and mid[c][1] == utf8.char(0x2800 + 0x08), mid[c][1])
        "#);
}

#[test]
fn a_needle_shows_alone_where_it_crosses_a_tick() {
    run(r#"
        local dial = require "ttymap.dial"
        local plain, solo = dial.new(), dial.new()
        -- Height at 70 m: the needle at -10 degrees beside the long tick of 100.
        for _, d in ipairs({ plain, solo }) do d:tick(0, 3) end
        plain:needle(-10, "red")
        solo:needle(-10, "red", { solo = true })
        local function bits(d)
            local n = 0
            for _, row in ipairs(d:cells()) do
                for _, c in ipairs(row) do
                    if c[2] == "red" then n = n + utf8.codepoint(c[1]) - 0x2800 end
                end
            end
            return n
        end
        local needle = dial.new()
        needle:needle(-10, "red")
        assert(bits(solo) == bits(needle) and bits(plain) > bits(needle), bits(solo) .. " " .. bits(plain))
        "#);
}

#[test]
fn the_flight_compass_takes_the_compass_needle_color() {
    run_ui(
        r#"
        require("ttymap.dial").compass_needle = "accent_alt"
        ui(160, 45)
        choose("Airliner")
        look(0.1)
        local found = false
        for _, d in ipairs(drawn) do if d.color == "accent_alt" then found = true end end
        require("ttymap.dial").compass_needle = nil
        assert(found)
        "#,
    );
}

#[test]
fn the_first_frame_shows_the_speed_and_height_it_starts_at() {
    run_ui(
        r#"
        for _, case in ipairs({ { "Airliner", 288, 500 }, { "Fighter", 900, 500 }, { "Drone", 0, 150 } }) do
            ui(160, 45)
            choose(case[1])
            look(1 / 60)
            local l = labels()
            assert(l[1]:find("^ +" .. case[2] .. " km/h +$"), case[1] .. ": " .. l[1])
            assert(l[2]:find("^ +" .. case[3] .. " m high +$"), case[1] .. ": " .. l[2])
            choose(case[1])
        end
        "#,
    );
}

#[test]
fn the_minimap_follows_the_aircraft_and_the_camera_once_it_lands() {
    run_ui(
        r#"
        ui(200, 56)
        view.inset = function(_, spec) asked = spec end
        view.draw_inset = function() return true end
        local keep, minimap_tick = ttymap.on_tick, nil
        ttymap.on_tick = function(fn) minimap_tick = fn end
        require "plugin.minimap"
        ttymap.on_tick = keep
        choose("Airliner")
        for _ = 1, 10 do look(0.1) end
        local f = tps.current()
        minimap_tick(view)
        assert(asked.lon == f.lon and asked.lat == f.lat and asked.heading == f.heading, "the aircraft")
        choose("Airliner")
        assert(tps.current() == nil)
        minimap_tick(view)
        assert(asked.lon == cam.lon and asked.lat == cam.lat and asked.heading == cam.heading, "the camera")
        "#,
    );
}
