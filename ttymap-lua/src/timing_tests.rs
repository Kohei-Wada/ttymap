//! `ttymap.animation` times its work by
//! `ttymap.api.frame.now()`, not by how many ticks they get.

const PRELUDE: &str = r##"
center, zoom = { 0, 0 }, 3
ttymap.map = {
    camera = function()
        return { lon = center[1], lat = center[2], zoom = zoom, heading = 0, pitch = 0, mode = "2d" }
    end,
    set_camera = function(_, c) center, zoom = { c.lon, c.lat }, c.zoom end,
}

clock = 100
ttymap.api.frame.now = function() return clock end

local subs = {}
ttymap.api.frame.on_tick = function(fn)
    subs[#subs + 1] = fn
    return { remove = function() end }
end

anim = require "ttymap.animation"

-- `n` ticks that together last `seconds`.
function run_for(seconds, n)
    for _ = 1, n do
        clock = clock + seconds / n
        for _, fn in ipairs(subs) do fn(nil, seconds / n) end
    end
end

function near(a, b) return math.abs(a - b) < 1e-9 end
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
fn a_fly_takes_its_duration_at_any_tick_rate() {
    for n in [5, 60] {
        run(&format!(
            r#"
            local done = false
            anim.fly_to({{ lon = 10, lat = 20, zoom = 5 }}, {{ duration = 1, on_done = function() done = true end }})
            run_for(0.9, {n})
            assert(not done, "done before 1 s")
            assert(center[1] > 0 and center[1] < 10, center[1])
            run_for(0.2, {n})
            assert(done, "not done after 1.1 s")
            assert(near(center[1], 10) and near(center[2], 20) and near(zoom, 5))
            "#
        ));
    }
}

#[test]
fn a_fly_started_between_ticks_counts_from_its_start() {
    run(r#"
        run_for(0.9, 1)
        local done = false
        clock = clock + 0.9
        anim.fly_to({ lon = 10, lat = 20, zoom = 5 }, { duration = 1, on_done = function() done = true end })
        run_for(0.95, 1)
        assert(not done, "a 1 s fly ended 0.95 s after it started")
        run_for(0.1, 1)
        assert(done)
        "#);
}
