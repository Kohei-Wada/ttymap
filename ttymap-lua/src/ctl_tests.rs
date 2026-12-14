//! The `camera` and `goto` control methods (`ttymap.ctl`), registered
//! through the real `ttymap.api.ctl.handle`, which checks their specs;
//! the host checks params against them before a handler runs.
//! `ttymap ctl` (ttymap-cli/src/ctl.rs) calls them by these names with
//! these params and reads `found` from the reply. The stub map's
//! `fly` lands at the next tick, or is cancelled with `interrupt()`.

const PRELUDE: &str = r##"
cam = { lon = 0, lat = 0, zoom = 5, heading = 0, pitch = 0, mode = "2d" }
sent = {}
local flight
ttymap.map = {
    camera = function()
        local c = {}
        for k, v in pairs(cam) do c[k] = v end
        return c
    end,
    fly = function(_, target, opts)
        sent[#sent + 1] = { target = target, opts = opts }
        flight = { target = target, opts = opts }
    end,
}
function interrupt()
    local f = flight
    flight = nil
    f.opts.on_cancel()
end
local subs = {}
ttymap.api.frame.on_tick = function(fn)
    local h = { fn = fn }
    function h:remove() h.removed = true end
    subs[#subs + 1] = h
    return h
end
clock = 0
ttymap.api.frame.now = function() return clock end

fetched = nil
body = nil
ttymap.http = {
    url_encode = function(_, s) return s end,
    fetch = function(_, url)
        fetched = url
        return { try_take = function() return body end }
    end,
}

handlers = {}
local handle = ttymap.api.ctl.handle
ttymap.api.ctl.handle = function(method, spec, fn)
    handle(method, spec, fn)
    handlers[method] = fn
end
require("ttymap.ctl").setup()

function ticks(n)
    for _ = 1, n do
        clock = clock + 0.1
        if flight then
            local f = flight
            flight = nil
            for k, v in pairs(f.target) do cam[k] = v end
            if f.target.turn then cam.heading = (cam.heading + f.target.turn) % 360 end
            cam.turn = nil
            f.opts.on_done()
        end
        local snapshot = {}
        for i, h in ipairs(subs) do snapshot[i] = h end
        for _, h in ipairs(snapshot) do
            if not h.removed then h.fn() end
        end
    end
end

-- Call `method`; the returned table gets `result` and `err` once it replies.
function call(method, params)
    local out = {}
    handlers[method](params, function(r, e) out.replied = true; out.result = r; out.err = e end)
    return out
end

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
fn camera_flies_and_replies_once_there() {
    run(r#"
        local out = call("camera", { zoom = 8, turn = 90, mode = "2d", duration = 0.2 })
        assert(not out.replied)
        assert(sent[1].opts.duration == 0.2)
        assert(sent[1].target.turn == 90 and sent[1].target.mode == "2d")
        ticks(1)
        assert(out.replied and out.err == nil, tostring(out.err))
        near(out.result.zoom, 8); near(out.result.heading, 90)
        assert(call("camera", { zoom = 3 }) and sent[2].opts.duration == 1)
        "#);
}

#[test]
fn an_interrupted_flight_replies_with_an_error() {
    run(r#"
        local out = call("camera", { zoom = 8 })
        interrupt()
        assert(out.replied and out.err == "flight interrupted", tostring(out.err))
        "#);
}

#[test]
fn goto_a_coordinate_flies_there() {
    run(r#"
        local out = call("goto", { lon = 10, lat = 20, zoom = 9 })
        assert(sent[1].opts.duration == nil, "goto's flight takes the time its distance takes")
        ticks(1)
        assert(out.replied and out.err == nil, tostring(out.err))
        near(out.result.lon, 10); near(out.result.lat, 20); near(out.result.zoom, 9)
        assert(out.result.found == nil)
        "#);
}

#[test]
fn goto_a_query_says_what_it_found() {
    run(r#"
        local out = call("goto", { query = "Ise", duration = 0.2 })
        assert(fetched:find("q=Ise", 1, true), fetched)
        body = '[{"display_name":"Ise, Mie","lon":"136.7","lat":"34.45"}]'
        ticks(4)
        assert(out.replied and out.err == nil, tostring(out.err))
        near(out.result.lon, 136.7); near(out.result.lat, 34.45)
        assert(out.result.found.name == "Ise, Mie")
        near(out.result.found.lon, 136.7); near(out.result.found.lat, 34.45)
        "#);
}

#[test]
fn goto_without_a_place_replies_with_an_error_and_does_not_move() {
    run(r#"
        for _, params in ipairs({ {}, { lon = 1 }, { query = "" } }) do
            local out = call("goto", params)
            assert(out.replied and out.err, "no error reply")
            ticks(2)
        end
        assert(#sent == 0, "the camera moved")
        assert(fetched == nil, "goto fetched without a query")
        "#);
}
