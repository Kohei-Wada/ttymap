//! The `autospin` plugin, driven tick by tick against a stub map whose
//! follower applies every `set` at once. The host decides when a
//! follower is cancelled (`MapState`); `cancel()` stands in for it.

const PRELUDE: &str = r##"
cam = { lon = 0, lat = 0, zoom = 3, heading = 0, pitch = 0, mode = "2d" }
follower = nil
ttymap.map = {
    camera = function()
        local c = {}
        for k, v in pairs(cam) do c[k] = v end
        return c
    end,
    follow = function(_, opts)
        follower = { live = true, on_cancel = opts.on_cancel }
        function follower:set(t)
            if not self.live then return end
            for k, v in pairs(t) do cam[k] = v end
        end
        function follower:stop() self.live = false; self.stopped = true end
        return follower
    end,
}
function cancel()
    follower.live = false
    follower.on_cancel()
end
local on_tick
ttymap.api.frame.on_tick = function(fn)
    on_tick = fn
    return { remove = function() on_tick = nil end }
end
toggle = nil
ttymap.register_palette_command = function(spec) toggle = spec.invoke end
notes = {}
ttymap.notify = function(msg) notes[#notes + 1] = msg end

require "plugin.autospin"

function tick() if on_tick then on_tick({}, 0.1) end end
function spinning() return on_tick ~= nil end

toggle()
tick(); tick()
assert(spinning() and cam.lon > 0)
near = function(a, b) assert(math.abs(a - b) < 1e-9, a .. " ~= " .. b) end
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
fn it_spins_east_at_nine_degrees_a_second() {
    run(r#"
        near(cam.lon, 1.8)
        cam.lon = 179.5
        tick()
        near(cam.lon, -179.6)
        "#);
}

#[test]
fn a_cancelled_follower_stops_the_spin() {
    run(r#"
        cancel()
        assert(not spinning())
        assert(notes[#notes] == "Autospin: yielded to manual pan", notes[#notes])
        "#);
}

#[test]
fn toggling_off_lets_go_of_the_camera() {
    run(r#"
        toggle()
        assert(not spinning() and follower.stopped)
        assert(notes[#notes] == "Autospin: off", notes[#notes])
        toggle()
        tick()
        assert(spinning() and follower.live)
        "#);
}
