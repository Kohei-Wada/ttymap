//! `ttymap.held`: a key's hold from its releases, or from its repeats.

use crate::test_support::Vm;

// `run(keys, holds, to, each)`: a terminal without releases, for keys held
// `{ axis, sign, from, to }`: each key's press, then its repeats after
// 0.5 s every 33 ms while it is held and is the last key pressed;
// `each(t)` every 10 ms up to `to` seconds.
const PRELUDE: &str = r#"
held = require("ttymap.held")
function run(keys, holds, to, each)
    local presses = {}
    for _, h in ipairs(holds) do
        local stop = h[4]
        for _, o in ipairs(holds) do
            if o[3] > h[3] and o[3] < stop then stop = o[3] end
        end
        presses[#presses + 1] = { h[1], h[2], h[3] }
        local t = h[3] + 0.5
        while t < stop do
            presses[#presses + 1] = { h[1], h[2], t }
            t = t + 0.033
        end
    end
    table.sort(presses, function(a, b) return a[3] < b[3] end)
    local i = 1
    for step = 0, math.floor(to * 100) do
        local t = step / 100
        while presses[i] and presses[i][3] <= t do
            keys:press(presses[i][1], presses[i][2], presses[i][3])
            i = i + 1
        end
        each(t)
    end
end
function holds(keys, t, axis, want, from, to)
    if t < from or t > to then return end
    local v = keys:value(axis, t)
    assert(v == want, axis .. " " .. v .. ", not " .. want .. ", at " .. t)
end
"#;

fn run(body: &str) {
    let vm = Vm::new();
    vm.exec(PRELUDE);
    vm.exec(body);
}

#[test]
fn a_held_key_lasts_through_the_repeat_delay_and_stops_with_its_repeats() {
    run(r#"
        local keys = held.new()
        run(keys, { { "fwd", 1, 0, 2 } }, 3, function(t)
            holds(keys, t, "fwd", 1, 0, 2)
            holds(keys, t, "fwd", 0, 2.4, 3)
        end)
        assert(keys:value("side", 0) == 0)
    "#);
}

#[test]
fn a_tap_ends_after_the_repeat_delay_or_its_own_time() {
    run(r#"
        local keys = held.new({ tap = { turn = 0.1 } })
        keys:press("fwd", 1, 0)
        assert(keys:value("fwd", 0.6) == 1 and keys:value("fwd", 0.7) == 0)
        keys:press("turn", -1, 1)
        assert(keys:value("turn", 1.05) == -1 and keys:value("turn", 1.15) == 0)
    "#);
}

#[test]
fn the_repeat_delay_is_learned_from_the_first_repeat() {
    run(r#"
        local keys = held.new()
        keys:press("side", 1, 0)
        assert(keys:value("side", 0.55) == 1, "a first press waits out a delay of 0.55 s")
        keys:press("fwd", 1, 1)
        for t = 1.25, 3, 0.033 do
            keys:press("fwd", 1, t)
        end
        keys:press("side", 1, 5)
        assert(keys:value("side", 5.55) == 0, "and less once a delay of 0.25 s is seen")
    "#);
}

#[test]
fn a_key_held_before_is_carried_while_the_newer_repeats_and_a_second_more() {
    run(r#"
        local keys = held.new({ carry = { turn = 0 } })
        run(keys, { { "fwd", 1, 0, 6 }, { "turn", 1, 2, 3 } }, 6, function(t)
            holds(keys, t, "fwd", 1, 0, 3.9)
            holds(keys, t, "fwd", 0, 4.4, 6)
            holds(keys, t, "turn", 1, 2, 3)
            holds(keys, t, "turn", 0, 3.3, 6)
        end)
        keys = held.new({ carry = { turn = 0 } })
        run(keys, { { "turn", 1, 0, 3 }, { "fwd", 1, 2, 3 } }, 6, function(t)
            holds(keys, t, "turn", 1, 0, 3)
            holds(keys, t, "turn", 0, 3.3, 6)
        end)
    "#);
}

#[test]
fn a_carried_key_ends_when_its_axis_is_forgotten_or_pressed_again() {
    run(r#"
        local keys = held.new()
        run(keys, { { "throttle", 1, 0, 6 }, { "brake", 1, 2, 3 } }, 6, function(t)
            if t == 2 then keys:forget("throttle") end
            holds(keys, t, "throttle", 0, 2, 6)
            holds(keys, t, "brake", 1, 2, 3)
        end)
        keys = held.new()
        run(keys, { { "fwd", 1, 0, 6 }, { "turn", 1, 2, 3 }, { "fwd", 1, 3.3, 5 } }, 6, function(t)
            holds(keys, t, "fwd", 1, 0, 5)
            holds(keys, t, "fwd", 0, 5.35, 6)
        end)
    "#);
}

#[test]
fn a_stall_in_the_repeats_is_ridden_through_the_next_time() {
    run(r#"
        local keys = held.new()
        -- Repeats every 33 ms with one gap of 0.25 s from 1 s on; the value in that gap.
        local function hold(from)
            keys:press("fwd", 1, from)
            local t = from + 0.5
            while t < from + 1 do
                keys:press("fwd", 1, t)
                t = t + 0.033
            end
            local mid = keys:value("fwd", t + 0.2)
            t = t + 0.25
            while t < from + 2 do
                keys:press("fwd", 1, t)
                t = t + 0.033
            end
            return mid
        end
        assert(hold(0) == 0, "the first stall stops it")
        assert(hold(10) == 1, "the next is ridden through")
    "#);
}

#[test]
fn with_releases_the_newest_direction_down_wins_until_let_go() {
    run(r#"
        local keys = held.new()
        assert(keys:down("side", 1) and not keys:down("side", 1), "a repeat is no new press")
        assert(keys:down("side", -1))
        assert(keys:value("side", 0) == -1)
        assert(keys:up("side", -1) and not keys:up("side", -1))
        assert(keys:value("side", 99) == 1, "held until let go")
        keys:up("side", 1)
        assert(keys:value("side", 0) == 0)
    "#);
}

#[test]
fn the_plugins_copy_for_an_older_ttymap_is_the_runtimes_file() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let read = |p: &str| std::fs::read_to_string(root.join(p)).expect(p);
    let lib = read("runtime/lua/ttymap/held.lua");
    let copy = read("plugins/lua/ttymap/held.lua");
    let header = copy
        .strip_suffix(lib.as_str())
        .expect("the copy ends with the runtime's file");
    assert!(header.lines().all(|l| l.starts_with("--")), "{header}");
}
