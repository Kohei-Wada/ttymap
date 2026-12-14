//! The `camera` and `goto` control methods (`ttymap.ctl`). `ttymap ctl`
//! (ttymap-cli/src/ctl.rs) calls them by these names with these params
//! and reads `found` from the reply. As in the host, a `set_camera`
//! shows in `camera()` only from the next tick on.

const PRELUDE: &str = r##"
cam = { lon = 0, lat = 0, zoom = 5, heading = 0, pitch = 0, mode = "2d" }
sent = {}
pending = {}
ttymap.map = {
    camera = function()
        local c = {}
        for k, v in pairs(cam) do c[k] = v end
        return c
    end,
    set_camera = function(_, change)
        sent[#sent + 1] = change
        pending[#pending + 1] = change
    end,
}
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
ttymap.api.ctl.handle = function(method, fn) handlers[method] = fn end
require("ttymap.ctl").setup()

function ticks(n)
    for _ = 1, n do
        clock = clock + 0.1
        for _, change in ipairs(pending) do
            for k, v in pairs(change) do cam[k] = v end
        end
        pending = {}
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
        ticks(2)
        assert(not out.replied)
        ticks(1)
        assert(out.replied and out.err == nil, tostring(out.err))
        near(out.result.zoom, 8); near(out.result.heading, 90)
        "#);
}

#[test]
fn goto_a_coordinate_flies_there() {
    run(r#"
        local out = call("goto", { lon = 10, lat = 20, zoom = 9, duration = 0.2 })
        ticks(3)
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
fn bad_params_reply_with_an_error_and_do_not_move() {
    run(r#"
        local bad = {
            { "camera", { zoom = "x" } },
            { "camera", { heading = "x" } },
            { "camera", { turn = true } },
            { "camera", { mode = "4d" } },
            { "camera", { duration = "1" } },
            { "goto", { lon = "x", lat = 1 } },
            { "goto", { lon = 1, lat = 2, pitch = {} } },
            { "goto", { query = "Ise", zoom = "x" } },
        }
        for _, case in ipairs(bad) do
            local out = call(case[1], case[2])
            assert(out.replied and out.err, case[1] .. ": no error reply")
            ticks(2)
        end
        assert(#sent == 0, "the camera moved")
        assert(fetched == nil, "goto fetched despite bad params")
        "#);
}
