//! The `camera` and `goto` control methods (`ttymap.ctl`), registered
//! through the real `ttymap.api.ctl.handle`, which checks their specs;
//! the host checks params against them before a handler runs.
//! `ttymap ctl` (ttymap-cli/src/ctl.rs) calls them by these names with
//! these params and reads `found` from the reply. The stub map's
//! `fly` lands at the next tick, or is cancelled with `interrupt()`.
//! Also the search `goto` and the world search share (`ttymap.place_search`).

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

#[test]
fn goto_a_query_ranks_toward_the_view() {
    run(r#"
        cam.lon, cam.lat, cam.zoom = 139.7, 35.69, 15
        call("goto", { query = "Shinjuku Station" })
        assert(fetched:find("&limit=10&namedetails=1&viewbox=139.0000,34.9900,140.4000,36.3900", 1, true), fetched)
        "#);
}

#[test]
fn the_search_url_asks_for_ten_results_and_a_box_around_the_view() {
    run(r#"
        local nominatim = require("ttymap.nominatim")
        local url = nominatim.url("Paris")
        assert(url == "https://nominatim.openstreetmap.org/search?q=Paris&format=json&limit=10&namedetails=1", url)
        url = nominatim.url("Paris", { lon = -0.1, lat = 51.5, zoom = 6 })
        assert(url == "https://nominatim.openstreetmap.org/search?q=Paris&format=json&limit=10&namedetails=1&viewbox=-2.9125,48.6875,2.7125,54.3125", url)
        "#);
}

#[test]
fn the_search_box_keeps_a_minimum_size_and_drops_out_for_the_world() {
    run(r#"
        local viewbox = require("ttymap.nominatim").viewbox
        local function box(lon, lat, zoom)
            return { viewbox({ lon = lon, lat = lat, zoom = zoom }) }
        end
        local b = box(139.7, 35.69, 18)
        near(b[3] - b[1], 1.4); near(b[4] - b[2], 1.4)
        b = box(0, 0, 4)
        near(b[1], -11.25); near(b[3], 11.25)
        assert(#box(0, 0, 1) == 0, "a view of half the world is not biased")
        assert(#box(0, 0, -0.7) == 0, "the world view is not biased")
        assert(viewbox(nil) == nil and viewbox({ lon = 1, lat = 2 }) == nil)
        "#);
}

#[test]
fn the_search_box_stays_on_the_map_at_the_antimeridian_and_the_poles() {
    run(r#"
        local viewbox = require("ttymap.nominatim").viewbox
        local function box(lon, lat, zoom)
            return { viewbox({ lon = lon, lat = lat, zoom = zoom }) }
        end
        local b = box(179.8, -16.5, 12)
        near(b[1], 178.6); near(b[3], 180)
        b = box(-179.8, -16.5, 12)
        near(b[1], -180); near(b[3], -178.6)
        b = box(180.2, -16.5, 12)
        near(b[1], -180); near(b[3], -178.6)
        b = box(0, 85, 12)
        near(b[2], 84.3); near(b[4], 85.7)
        b = box(0, 89.9, 12)
        near(b[2], 88.6); near(b[4], 90)
        b = box(0, -80, 2)
        near(b[2], -90); near(b[4], 0)
        "#);
}

/// Answer each fetch by the start of its URL, in `answers`.
const BY_URL: &str = r##"
answers, asked = {}, {}
ttymap.http.fetch = function(_, url)
    asked[#asked + 1] = url
    return { try_take = function()
        for prefix, a in pairs(answers) do
            if url:sub(1, #prefix) == prefix then return a[1], a[2] end
        end
    end }
end
NOMINATIM, PHOTON = "https://nominatim.openstreetmap.org/", "https://photon.komoot.io/"
"##;

// Trimmed from the answers of 2026-12-16 with `Accept-Encoding: gzip`, as ttymap asks.
const WORLD: &str = r##"
shinjuku_eki_world = [=[[
{"name":"合肥市","display_name":"合肥市, 安徽省, 中国","lat":"31.8665676","lon":"117.2814280","namedetails":{"name":"合肥市","name:en":"Hefei","name:ja":"合肥市"}},
{"name":"新余市","display_name":"新余市, 江西省, 中国","lat":"27.8535720","lon":"114.8867147","namedetails":{"name":"新余市","name:en":"Xinyu","name:ja":"新余市"}}
]]=]
shinjuku_eki_photon = [=[{"type":"FeatureCollection","features":[
{"type":"Feature","geometry":{"type":"Point","coordinates":[139.6967483,35.6874862]},"properties":{"name":"新宿駅","city":"東京都","country":"日本"}},
{"type":"Feature","geometry":{"type":"Point","coordinates":[139.7,35.6]},"properties":{"city":"東京都","country":"日本"}},
{"type":"Feature","geometry":{"type":"Point","coordinates":[139.6995959,35.6881787]},"properties":{"name":"新宿駅西南口地区開発事業 南街区","city":"東京都","country":"日本"}}
]}]=]
eiffel_world = [=[[
{"name":"Tour Eiffel","display_name":"Tour Eiffel, 5, Avenue Anatole France, Paris, France","lat":"48.8582599","lon":"2.2945006","namedetails":{"name":"Tour Eiffel","name:en":"Eiffel Tower","name:fr":"Tour Eiffel"}}
]]=]
"##;

fn run_world(body: &str) {
    run(&format!("{BY_URL}\n{WORLD}\n{body}"));
}

#[test]
fn goto_asks_photon_when_no_nominatim_hit_is_named_like_the_query() {
    run_world(
        r#"
        cam.zoom = 0.3
        local out = call("goto", { query = "新宿駅" })
        answers[NOMINATIM] = { shinjuku_eki_world }
        ticks(1)
        assert(not out.replied and #asked == 2 and asked[2]:find("^https://photon.komoot.io/api/%?q=新宿駅&limit=10$"), asked[2])
        answers[PHOTON] = { shinjuku_eki_photon }
        ticks(2)
        assert(out.replied and out.err == nil, tostring(out.err))
        assert(out.result.found.name == "新宿駅, 東京都, 日本", out.result.found.name)
        near(out.result.found.lon, 139.6967483)
        "#,
    );
}

#[test]
fn a_name_in_another_language_keeps_photon_out() {
    run_world(
        r#"
        local out = call("goto", { query = "Eiffel Tower" })
        answers[NOMINATIM] = { eiffel_world }
        ticks(2)
        assert(#asked == 1, asked[2])
        assert(out.result.found.name:find("^Tour Eiffel"), out.result.found.name)
        "#,
    );
}

#[test]
fn the_world_search_lists_photon_first_then_nominatim_and_survives_photon_failing() {
    run_world(
        r#"
        local ps = require("ttymap.place_search")
        answers[NOMINATIM] = { shinjuku_eki_world }
        answers[PHOTON] = { shinjuku_eki_photon }
        local names = {}
        for i, c in ipairs(ps.start("新宿駅"):try_take()) do names[i] = c.name end
        assert(table.concat(names, "|") == "新宿駅, 東京都, 日本|新宿駅西南口地区開発事業 南街区, 東京都, 日本|合肥市, 安徽省, 中国|新余市, 江西省, 中国",
            table.concat(names, "|"))
        answers[PHOTON] = { nil, "timed out" }
        local job = ps.start("新宿駅")
        local found, err = job:try_take()
        assert(err == nil and #found == 2 and found[1].name == "合肥市, 安徽省, 中国")
        assert(job:try_take() == nil, "a job answers once")
        answers[NOMINATIM] = { eiffel_world }
        job = ps.start("Eiffel Tower")
        assert(#job:try_take() == 1 and job:try_take() == nil, "a job answers once")
        answers[NOMINATIM] = { shinjuku_eki_world }
        answers[NOMINATIM] = { "<html>" }
        found, err = ps.start("新宿駅"):try_take()
        assert(found == nil and err == "Nominatim response unparseable", tostring(err))
        "#,
    );
}

// Trimmed from Nominatim's answers on 2026-12-15 (limit=10, view box as `url` builds it).
const PAYLOADS: &str = r##"
shinjuku_eki_from_tokyo = [=[[
{"name":"新宿区役所","display_name":"新宿区役所, 1, 歌舞伎町一丁目, 歌舞伎町, 新宿区, 東京都, 160-8484, 日本","lat":"35.6938","lon":"139.7034"},
{"name":"小田急 新宿駅;地下1階","display_name":"小田急 新宿駅;地下1階, 西新宿一丁目, 西新宿, 新宿区, 東京都, 160-0023, 日本","lat":"35.6905","lon":"139.6995"},
{"name":"タリーズコーヒー","display_name":"タリーズコーヒー, 2, 千駄ヶ谷五丁目, 千駄ヶ谷, 渋谷区, 東京都, 151-0051, 日本","lat":"35.6866","lon":"139.7024"},
{"name":"新宿駅東口駅前広場","display_name":"新宿駅東口駅前広場, 新宿三丁目, 新宿, 新宿区, 東京都, 160-0022, 日本","lat":"35.6913","lon":"139.7010"}
]]=]
shinjuku_station_from_tokyo = [=[[
{"name":"新宿","display_name":"新宿, JR新宿駅, 新宿三丁目, 新宿, 新宿区, 東京都, 160-0022, 日本","lat":"35.6896","lon":"139.7006"},
{"name":"新宿","display_name":"新宿, 小田急 新宿駅;地下1階, 西新宿一丁目, 西新宿, 新宿区, 東京都, 160-0023, 日本","lat":"35.6905","lon":"139.6995"}
]]=]
shinjuku_station_from_london = [=[[
{"name":"新宿","display_name":"新宿, 四谷角筈線, 代々木二丁目, 代々木, 渋谷区, 東京都, 151-0053, 日本","lat":"35.6886","lon":"139.7005"},
{"name":"新宿","display_name":"新宿, JR新宿駅, 新宿三丁目, 新宿, 新宿区, 東京都, 160-0022, 日本","lat":"35.6896","lon":"139.7006"},
{"name":"Shinjuku Station","display_name":"Shinjuku Station, 4263, Union Deposit Road, Lakeview Heights, Colonial Park, Harrisburg, Dauphin County, Pennsylvania, 17109, United States","lat":"40.2902","lon":"-76.8197"}
]]=]
london_from_tokyo = [=[[
{"name":"Greater London","display_name":"Greater London, England, United Kingdom","lat":"51.4893","lon":"-0.1441"},
{"name":"City of London","display_name":"City of London, Greater London, England, United Kingdom","lat":"51.5156","lon":"-0.0920"},
{"name":"London","display_name":"London, Southwestern Ontario, Ontario, Canada","lat":"42.9837","lon":"-81.2497"}
]]=]
paris_texas = [=[[
{"name":"Paris","display_name":"Paris, Lamar County, Texas, United States","lat":"33.6609","lon":"-95.5555"}
]]=]
"##;

fn run_with_payloads(body: &str) {
    run(&format!("{PAYLOADS}\n{body}"));
}

#[test]
fn goto_takes_a_place_named_like_the_query_over_one_ranked_above_it() {
    run_with_payloads(
        r#"
        cam.lon, cam.lat, cam.zoom = 139.76, 35.68, 12
        local out = call("goto", { query = " 新宿駅 " })
        body = shinjuku_eki_from_tokyo
        ticks(2)
        assert(out.replied and out.err == nil, tostring(out.err))
        assert(out.result.found.name:find("^小田急 新宿駅"), out.result.found.name)
        local names = {}
        for i, c in ipairs(require("ttymap.nominatim").parse(ttymap.json:parse(body), "新宿駅")) do
            names[i] = c.name:match("^[^,]*")
        end
        assert(table.concat(names, "|") == "小田急 新宿駅;地下1階|新宿駅東口駅前広場|新宿区役所|タリーズコーヒー",
            table.concat(names, "|"))
        "#,
    );
}

#[test]
fn search_order_stays_when_no_name_contains_the_query() {
    run_with_payloads(
        r#"
        local parse = require("ttymap.nominatim").parse
        local first = parse(ttymap.json:parse(shinjuku_station_from_tokyo), "Shinjuku Station")[1]
        assert(first.name:find("JR新宿駅", 1, true), first.name)
        first = parse(ttymap.json:parse(paris_texas), "Paris, Texas")[1]
        assert(first.name:find("^Paris, Lamar County"), first.name)
        "#,
    );
}

#[test]
fn search_order_stays_when_a_name_is_the_query() {
    run_with_payloads(
        r#"
        local parse = require("ttymap.nominatim").parse
        local first = parse(ttymap.json:parse(london_from_tokyo), "London")[1]
        assert(first.name:find("^Greater London"), first.name)
        first = parse(ttymap.json:parse(shinjuku_station_from_london), "shinjuku station")[1]
        assert(first.name:find("^新宿, 四谷角筈線"), first.name)
        "#,
    );
}
