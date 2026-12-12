//! The `autospin` plugin, driven tick by tick against a stub map that
//! applies every `jump` before the next input, as the host does.

const PRELUDE: &str = r##"
cam = { lon = 0, lat = 0, zoom = 3, heading = 0, pitch = 0, mode = "2d" }
ttymap.map = {
    camera = function()
        local c = {}
        for k, v in pairs(cam) do c[k] = v end
        return c
    end,
    jump = function(_, lon, lat) cam.lon, cam.lat = lon, lat end,
}
local on_tick
ttymap.api.frame.on_tick = function(fn)
    on_tick = fn
    return { remove = function() on_tick = nil end }
end
local toggle
ttymap.register_palette_command = function(spec) toggle = spec.invoke end
notes = {}
ttymap.notify = function(msg) notes[#notes + 1] = msg end

require "plugin.autospin"

function tick() if on_tick then on_tick({}, 0.1) end end
function spinning() return on_tick ~= nil end

toggle()
tick(); tick()
assert(spinning() and cam.lon > 0)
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
fn panning_east_or_west_stops_the_spin() {
    run(r#"
        cam.lon = cam.lon - 1
        tick()
        assert(not spinning())
        assert(notes[#notes] == "Autospin: yielded to manual pan", notes[#notes])
        "#);
}

#[test]
fn panning_north_or_south_stops_the_spin() {
    run(r#"
        cam.lat = cam.lat + 1
        tick()
        assert(not spinning())
        "#);
}

#[test]
fn a_pan_at_street_zoom_stops_the_spin() {
    run(r#"
        cam.lon = cam.lon - 8 / 2 ^ 16
        tick()
        assert(not spinning())
        "#);
}

#[test]
fn zooming_keeps_the_spin() {
    run(r#"
        cam.zoom = 5
        tick()
        assert(spinning())
        "#);
}
