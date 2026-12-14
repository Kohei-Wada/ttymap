//! `ttymap.animation.fly_to`, driven tick by tick against a stub map
//! that applies every `set_camera` at once, as the host does.

const PRELUDE: &str = r##"
cam = { lon = 0, lat = 0, zoom = 5, heading = 0, pitch = 0, mode = "2d" }
sent = {}
ttymap.map = {
    camera = function()
        local c = {}
        for k, v in pairs(cam) do c[k] = v end
        return c
    end,
    set_camera = function(_, change)
        sent[#sent + 1] = change
        for k, v in pairs(change) do cam[k] = v end
    end,
}
local on_tick
ttymap.api.frame.on_tick = function(fn) on_tick = fn end
-- Each tick is a tenth of a second.
clock = 0
ttymap.api.frame.now = function() return clock end

anim = require "ttymap.animation"

function ticks(n) for _ = 1, n do clock = clock + 0.1; on_tick() end end

function near(a, b)
    assert(math.abs(a - b) < 1e-6, tostring(a) .. " ~= " .. tostring(b))
end
"##;

fn run(body: &str) {
    super::runtimepath::ensure_runtime_path_for_tests();
    let lua = super::new_lua();
    super::api::install(
        &lua,
        super::host::LuaHostShared::empty(),
        super::op::new_ops_buffer(),
        std::rc::Rc::new(ttymap_shared::event::EventBus::default()),
        std::rc::Rc::new(crate::tick::TickRegistry::default()),
        super::new_lua_registry(),
        None,
    )
    .expect("install ttymap");
    lua.load(PRELUDE).exec().expect("prelude");
    if let Err(e) = lua.load(body).exec() {
        panic!("{e}");
    }
}

#[test]
fn flies_to_the_target_and_says_when_done() {
    run(r#"
        local done = false
        anim.fly_to({ lon = 10, lat = 20, zoom = 8 }, {
            duration = 0.4, on_done = function() done = true end,
        })
        ticks(3)
        assert(not done)
        ticks(1)
        assert(done)
        near(cam.lon, 10); near(cam.lat, 20); near(cam.zoom, 8)
        assert(sent[4].heading == nil and sent[4].mode == nil)
        "#);
}

#[test]
fn omitted_fields_keep_their_value() {
    run(r#"
        anim.fly_to({ lat = 20 }, { duration = 0.2 })
        ticks(2)
        near(cam.lon, 0); near(cam.lat, 20); near(cam.zoom, 5)
        "#);
}

#[test]
fn in_3d_heading_takes_the_short_way_and_pitch_glides() {
    run(r#"
        cam.mode, cam.heading, cam.pitch = "3d", 350, 20
        anim.fly_to({ heading = 10, pitch = 60 }, { duration = 0.2 })
        ticks(1)
        near(cam.heading, 0)
        near(cam.pitch, 40)
        ticks(1)
        near(cam.heading, 10)
        near(cam.pitch, 60)
        "#);
}

#[test]
fn on_the_flat_map_heading_glides_and_pitch_stays() {
    run(r#"
        cam.heading = 350
        anim.fly_to({ heading = 10, pitch = 60 }, { duration = 0.2 })
        ticks(1)
        near(cam.heading, 0)
        ticks(1)
        near(cam.heading, 10)
        for _, s in ipairs(sent) do assert(s.pitch == nil) end
        "#);
}

#[test]
fn a_mode_switch_is_sent_once_and_eases_on_its_own() {
    run(r#"
        anim.fly_to({ lon = 1, mode = "3d", heading = 90, pitch = 50 }, { duration = 0.2 })
        eq = function(a, b) assert(a == b, tostring(a) .. " ~= " .. tostring(b)) end
        eq(#sent, 1)
        eq(sent[1].mode, "3d"); eq(sent[1].heading, 90); eq(sent[1].pitch, 50)
        eq(sent[1].lon, nil)
        ticks(2)
        eq(sent[3].heading, nil)
        near(cam.lon, 1)
        "#);
}

#[test]
fn turning_by_hand_in_3d_cancels() {
    run(r#"
        cam.mode = "3d"
        local cancelled = false
        anim.fly_to({ lon = 10, heading = 90 }, { duration = 1.0, on_cancel = function() cancelled = true end })
        ticks(1)
        cam.heading = 45
        ticks(1)
        assert(cancelled)
        "#);
}

#[test]
fn a_pitch_the_host_clamps_does_not_cancel() {
    run(r#"
        cam.mode = "3d"
        ttymap.map.set_camera = function(_, change)
            for k, v in pairs(change) do cam[k] = v end
            if cam.pitch < 10 then cam.pitch = 10 end
        end
        local cancelled = false
        anim.fly_to({ pitch = 0 }, { duration = 0.3, on_cancel = function() cancelled = true end })
        ticks(3)
        assert(not cancelled)
        "#);
}

#[test]
fn in_3d_a_target_without_heading_or_pitch_leaves_them_alone() {
    run(r#"
        cam.mode, cam.heading, cam.pitch = "3d", 30, 40
        anim.fly_to({ lon = 5 }, { duration = 0.2 })
        ticks(2)
        for _, s in ipairs(sent) do
            assert(s.heading == nil and s.pitch == nil and s.mode == nil)
        end
        near(cam.lon, 5)
        "#);
}

#[test]
fn a_3d_target_while_easing_out_goes_back_into_3d() {
    run(r#"
        -- Easing out: mode is already 2d while the view is still tilted.
        cam.heading, cam.pitch = 120, 30
        anim.fly_to({ lon = 5, mode = "3d", heading = 200, pitch = 50 }, { duration = 0.2 })
        assert(sent[1].mode == "3d" and sent[1].heading == 200 and sent[1].pitch == 50)
        ticks(2)
        assert(sent[3].heading == nil)
        near(cam.lon, 5)
        "#);
}

#[test]
fn targets_past_the_mercator_limit_or_the_antimeridian_do_not_cancel() {
    run(r#"
        ttymap.map.set_camera = function(_, change)
            for k, v in pairs(change) do cam[k] = v end
            cam.lat = math.max(-85.0511287, math.min(85.0511287, cam.lat))
            if cam.lon <= -180 then cam.lon = cam.lon + 360 end
        end
        local cancelled = false
        anim.fly_to({ lon = -180, lat = 89 }, { duration = 0.3, on_cancel = function() cancelled = true end })
        ticks(3)
        assert(not cancelled)
        "#);
}

#[test]
fn a_turn_goes_the_way_and_the_amount_asked() {
    run(r#"
        cam.mode, cam.heading = "3d", 10
        local done = false
        anim.fly_to({ turn = 360 }, { duration = 0.2, on_done = function() done = true end })
        ticks(1)
        near(cam.heading, 190)
        ticks(1)
        assert(done)
        near(cam.heading, 10)

        anim.fly_to({ turn = -270 }, { duration = 0.2 })
        ticks(1)
        near(cam.heading, 235)
        ticks(1)
        near(cam.heading, 100)
    "#);
}

#[test]
fn a_long_flight_climbs_high_and_lands_exactly_on_the_target() {
    run(r#"
        cam.lon, cam.lat, cam.zoom = 55.2708, 25.2048, 15
        local done, low = false, 15
        anim.fly_to({ lon = 2.3522, lat = 48.8566, zoom = 15 }, {
            duration = 2, on_done = function() done = true end,
        })
        for _ = 1, 20 do ticks(1); low = math.min(low, cam.zoom) end
        assert(done)
        assert(low < 5, "lowest zoom " .. low)
        assert(cam.lon == 2.3522 and cam.lat == 48.8566 and cam.zoom == 15)
        "#);
}

#[test]
fn a_short_hop_barely_leaves_its_zoom() {
    run(r#"
        cam.zoom = 15
        local done, low = false, 15
        anim.fly_to({ lon = 0.002 }, { on_done = function() done = true end })
        for _ = 1, 4 do ticks(1); low = math.min(low, cam.zoom) end
        assert(not done)
        ticks(1)
        assert(done)
        assert(low > 14.95, "lowest zoom " .. low)
        assert(cam.lon == 0.002 and cam.zoom == 15)
        "#);
}

#[test]
fn without_a_duration_the_farther_the_longer() {
    run(r#"
        cam.zoom = 15
        local done = false
        anim.fly_to({ lon = 100 }, { on_done = function() done = true end })
        ticks(50)
        assert(not done)
        ticks(100)
        assert(done)
        "#);
}

#[test]
fn without_a_duration_a_long_flight_takes_six_seconds_on_the_same_path() {
    run(r#"
        local function fly(opts)
            cam = { lon = 55.2708, lat = 25.2048, zoom = 15, heading = 0, pitch = 0, mode = "2d" }
            local done, path = false, {}
            opts.on_done = function() done = true end
            anim.fly_to({ lon = 2.3522, lat = 48.8566, zoom = 15 }, opts)
            for i = 1, 59 do
                ticks(1)
                path[i] = { cam.lon, cam.lat, cam.zoom }
            end
            assert(not done)
            ticks(2)
            assert(done)
            return path
        end
        local capped, given = fly({}), fly({ duration = 6 })
        for i = 1, 59 do
            for k = 1, 3 do near(capped[i][k], given[i][k]) end
        end
        "#);
}

#[test]
fn a_given_duration_longer_than_six_seconds_is_kept() {
    run(r#"
        cam.zoom = 15
        local done = false
        anim.fly_to({ lon = 100 }, { duration = 10, on_done = function() done = true end })
        ticks(99)
        assert(not done)
        ticks(2)
        assert(done)
        "#);
}

#[test]
fn a_given_duration_holds_for_any_distance() {
    run(r#"
        cam.zoom = 15
        local done = false
        anim.fly_to({ lon = 100, lat = 40 }, { duration = 0.4, on_done = function() done = true end })
        ticks(3)
        assert(not done)
        ticks(1)
        assert(done)
        near(cam.lon, 100); near(cam.lat, 40); near(cam.zoom, 15)
        "#);
}

#[test]
fn even_across_the_world_the_climb_stops_at_zoom_2() {
    run(r#"
        cam.lon, cam.lat, cam.zoom = 139.69, 35.69, 15
        local low = 15
        anim.fly_to({ lon = -40.31, lat = -35.69 }, { duration = 2 })
        for _ = 1, 20 do ticks(1); low = math.min(low, cam.zoom) end
        assert(low >= 1.99 and low < 2.1, "lowest zoom " .. low)
        "#);
}

#[test]
fn zooming_in_by_hand_during_the_climb_cancels() {
    run(r#"
        cam.zoom = 15
        local cancelled = false
        anim.fly_to({ lon = 100 }, { duration = 2, on_cancel = function() cancelled = true end })
        ticks(5)
        cam.zoom = cam.zoom + 0.5
        ticks(1)
        assert(cancelled)
        "#);
}

#[test]
fn a_tick_that_throws_ends_the_flight() {
    run(r#"
        local cancelled = false
        anim.fly_to({ heading = "x" }, { duration = 0.3, on_cancel = function() cancelled = true end })
        assert(not pcall(ticks, 1))
        assert(cancelled)
        ticks(3)
        assert(#sent == 0)
    "#);
}
