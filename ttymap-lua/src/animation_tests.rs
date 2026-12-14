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
fn a_tick_that_throws_ends_the_flight() {
    run(r#"
        local cancelled = false
        anim.fly_to({ zoom = "x" }, { duration = 0.3, on_cancel = function() cancelled = true end })
        assert(not pcall(ticks, 1))
        assert(cancelled)
        ticks(3)
        near(cam.zoom, 5)
    "#);
}
