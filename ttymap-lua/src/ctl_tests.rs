//! The `camera` and `goto` control methods (`ttymap.ctl`), registered
//! through the real `ttymap.ctl.handle`, which checks their specs;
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
    fly = function(target, opts)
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
ttymap.on_tick = function(fn)
    local h = { fn = fn }
    function h:remove() h.removed = true end
    subs[#subs + 1] = h
    return h
end
clock = 0
ttymap.now = function() return clock end

fetched = nil
body = nil
ttymap.http = {
    url_encode = function(s) return s end,
    fetch = function(url)
        fetched = url
        return { try_take = function() return body end }
    end,
}

handlers = {}
local handle = ttymap.ctl.handle
ttymap.ctl.handle = function(method, spec, fn)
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
    crate::test_support::run(PRELUDE, body);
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
ttymap.http.fetch = function(url)
    asked[#asked + 1] = url
    return { try_take = function()
        for prefix, a in pairs(answers) do
            if url:sub(1, #prefix) == prefix then return a[1], a[2] end
        end
    end }
end
NOMINATIM, PHOTON, GSI = "https://nominatim.openstreetmap.org/", "https://photon.komoot.io/", "https://msearch.gsi.go.jp/"
"##;

// Trimmed from the answers of 2026-12-16.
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
fn the_search_urls_ask_for_the_language_given() {
    run(r#"
        local ps = require("ttymap.place_search")
        local url = require("ttymap.nominatim").url("Kyoto", nil, "en")
        assert(url == "https://nominatim.openstreetmap.org/search?q=Kyoto&format=json&limit=10&namedetails=1&accept-language=en", url)
        url = ps.photon_url("Kyoto", "de")
        assert(url == "https://photon.komoot.io/api/?q=Kyoto&limit=10&lang=de", url)
        url = ps.photon_url("Kyoto", "en-GB")
        assert(url == "https://photon.komoot.io/api/?q=Kyoto&limit=10&lang=en", url)
        for _, lang in ipairs({ "ja", "zh-Hant" }) do
            url = ps.photon_url("Kyoto", lang)
            assert(url == "https://photon.komoot.io/api/?q=Kyoto&limit=10", lang .. ": " .. url)
        end
        "#);
}

#[test]
fn a_search_asks_both_services_in_the_maps_language_and_without_one_names_none() {
    run_world(
        r#"
        local ps = require("ttymap.place_search")
        answers[NOMINATIM] = { shinjuku_eki_world }
        answers[PHOTON] = { shinjuku_eki_photon }
        local function search(language)
            ttymap.opt = { render = { language = language } }
            asked = {}
            assert(#ps.start("新宿駅"):try_take() == 4)
            return asked
        end
        local function ends(s, tail) return s:sub(-#tail) == tail end
        local got = search("fr")
        assert(ends(got[1], "&accept-language=fr") and ends(got[2], "&lang=fr"), table.concat(got, " "))
        got = search("ja")
        assert(ends(got[1], "&accept-language=ja") and ends(got[2], "&limit=10"), table.concat(got, " "))
        for _, language in pairs({ "local", "", false }) do
            got = search(language or nil)
            assert(ends(got[1], "&namedetails=1") and ends(got[2], "&limit=10"), table.concat(got, " "))
        end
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

// Trimmed from the answers of 2026-12-17.
const ADDRESSES: &str = r##"
pennsylvania_world = [=[[
{"osm_type":"node","osm_id":6030985808,"lat":"25.7892497","lon":"-80.1345924","class":"place","type":"house","place_rank":30,"importance":7.75e-05,"name":"","display_name":"1600, Pennsylvania Avenue, Lincoln Road Mall, Miami Beach, Miami-Dade County, Florida, 33139, United States"},
{"osm_type":"way","osm_id":465306687,"lat":"32.7595484","lon":"-96.7749223","class":"building","type":"school","place_rank":30,"importance":7.64e-05,"name":"","display_name":"1600, Pennsylvania Avenue, South Dallas-Fair Park PID, Dallas, Dallas County, Texas, 75215, United States"}
]]=]
pennsylvania_photon = [=[{"type":"FeatureCollection","features":[
{"type":"Feature","geometry":{"type":"Point","coordinates":[-77.0365525,38.8976387]},"properties":{"osm_key":"office","osm_value":"government","type":"house","housenumber":"1600","name":"White House","street":"Pennsylvania Avenue Northwest","district":"Ward 2","city":"Washington","state":"DC","country":"United States"}},
{"type":"Feature","geometry":{"type":"Point","coordinates":[-80.1345924,25.7892497]},"properties":{"osm_type":"N","osm_id":6030985808,"osm_key":"place","osm_value":"house","type":"house","housenumber":"1600","street":"Pennsylvania Avenue","locality":"Española Way","city":"Miami Beach","state":"FL","country":"United States"}},
{"type":"Feature","geometry":{"type":"Point","coordinates":[-96.7750149,32.7589914]},"properties":{"osm_type":"W","osm_id":465306078,"osm_key":"building","osm_value":"school","type":"house","housenumber":"1600","street":"Pennsylvania Avenue","locality":"South Dallas","city":"Dallas","state":"Texas","country":"United States"}},
{"type":"Feature","geometry":{"type":"Point","coordinates":[-75.1,40.0]},"properties":{"osm_key":"place","osm_value":"house","type":"house","housenumber":"1700","street":"Pennsylvania Avenue","city":"Philadelphia","country":"United States"}}
]}]=]
marunouchi_photon = [=[{"type":"FeatureCollection","features":[
{"type":"Feature","geometry":{"type":"Point","coordinates":[139.766626,35.6841271]},"properties":{"osm_key":"amenity","osm_value":"cafe","type":"house","housenumber":"1","name":"Coffee machine","street":"東京都千代田区丸の内1-6","locality":"丸の内一丁目","district":"千代田区","city":"東京都","country":"日本"}},
{"type":"Feature","geometry":{"type":"Point","coordinates":[133.0501845,35.4567761]},"properties":{"osm_key":"highway","osm_value":"trunk","type":"street","name":"国道9号","locality":"浜乃木一丁目","city":"松江市","state":"島根県","country":"日本"}},
{"type":"Feature","geometry":{"type":"Point","coordinates":[139.7309983,35.6594756]},"properties":{"osm_key":"office","osm_value":"company","type":"house","housenumber":"1","name":"テレビ朝日;TV Asahi","street":"9","locality":"6","district":"港区","city":"港区","state":"東京都","country":"日本"}},
{"type":"Feature","geometry":{"type":"Point","coordinates":[139.766706,35.6812546]},"properties":{"osm_key":"railway","osm_value":"station","type":"house","housenumber":"1","name":"東京","street":"9","locality":"丸の内一丁目","district":"千代田区","city":"千代田区","state":"東京都","country":"日本"}}
]}]=]
marunouchi_gsi = [=[[{"geometry":{"coordinates":[139.767242,35.681252],"type":"Point"},"type":"Feature","properties":{"addressCode":"","title":"東京都千代田区丸の内一丁目９番"}}]]=]
umeda_gsi = [=[[{"geometry":{"coordinates":[135.496338,34.701881],"type":"Point"},"type":"Feature","properties":{"addressCode":"","title":"大阪府大阪市北区梅田三丁目１番"}}]]=]
downing_world = [=[[
{"osm_type":"relation","osm_id":1879842,"lat":"51.5034878","lon":"-0.1276965","class":"office","type":"government","place_rank":30,"importance":0.55,"name":"10 Downing Street","display_name":"10 Downing Street, 10, Downing Street, Westminster, Covent Garden, City of Westminster, Greater London, England, SW1A 2AA, United Kingdom"}
]]=]
downing_photon = [=[{"type":"FeatureCollection","features":[
{"type":"Feature","geometry":{"type":"Point","coordinates":[-0.1276965,51.5034878]},"properties":{"osm_type":"R","osm_id":1879842,"osm_key":"office","osm_value":"government","type":"house","housenumber":"10","name":"10 Downing Street","street":"Downing Street","locality":"Westminster","district":"Covent Garden","city":"London","state":"England","country":"United Kingdom"}}
]}]=]
"##;

#[test]
fn an_address_takes_photons_hits_at_that_number_on_that_street_first() {
    run(&format!(
        "{BY_URL}\n{ADDRESSES}\n{}",
        r#"
        local ps = require("ttymap.place_search")
        local function names(query)
            local out = {}
            for i, c in ipairs(ps.start(query):try_take()) do out[i] = c.name end
            return table.concat(out, "|")
        end
        answers[NOMINATIM] = { pennsylvania_world }
        answers[PHOTON] = { pennsylvania_photon }
        local got = names("1600 Pennsylvania Avenue")
        assert(got == "White House, 1600, Pennsylvania Avenue Northwest, Washington, DC, United States"
            .. "|1600, Pennsylvania Avenue, Miami Beach, FL, United States"
            .. "|1600, Pennsylvania Avenue, Dallas, Texas, United States"
            .. "|1600, Pennsylvania Avenue, South Dallas-Fair Park PID, Dallas, Dallas County, Texas, 75215, United States", got)
        -- A Japanese address: the block number is Photon's street, so the ward must match too.
        answers[NOMINATIM] = { "[]" }
        answers[PHOTON] = { marunouchi_photon }
        answers[GSI] = { marunouchi_gsi }
        got = names("東京都千代田区丸の内1-9-1")
        assert(got == "東京, 丸の内一丁目9-1, 千代田区, 東京都, 日本|東京都千代田区丸の内一丁目９番", got)
        "#
    ));
}

#[test]
fn an_address_both_services_give_is_listed_once_and_says_its_number_and_street_once() {
    run(&format!(
        "{BY_URL}\n{ADDRESSES}\n{}",
        r#"
        local ps = require("ttymap.place_search")
        local function names(query)
            local out = {}
            for i, c in ipairs(ps.start(query):try_take()) do out[i] = c.name end
            return table.concat(out, "|")
        end
        answers[NOMINATIM] = { downing_world }
        answers[PHOTON] = { downing_photon }
        local got = names("10 Downing Street, London")
        assert(got == "10 Downing Street, London, England, United Kingdom", got)
        answers[PHOTON] = { nil, "timed out" }
        got = names("10 Downing Street, London")
        assert(got == "10 Downing Street, Westminster, Covent Garden, City of Westminster, Greater London, England, SW1A 2AA, United Kingdom", got)
        "#
    ));
}

#[test]
fn a_japanese_address_asks_gsi_too_with_full_width_digits_made_ascii() {
    run(&format!(
        "{BY_URL}\n{ADDRESSES}\n{}",
        r#"
        local ps = require("ttymap.place_search")
        answers[NOMINATIM] = { "[]" }
        answers[PHOTON] = { [=[{"features":[]}]=] }
        answers[GSI] = { umeda_gsi }
        local found = ps.start("大阪市北区梅田３－１－１"):try_take()
        assert(#found == 1 and found[1].name == "大阪府大阪市北区梅田三丁目１番" and found[1].type == "address", found[1] and found[1].name)
        near(found[1].lon, 135.496338)
        assert(asked[1]:find("?q=大阪市北区梅田3-1-1&", 1, true), asked[1])
        assert(asked[2] == "https://msearch.gsi.go.jp/address-search/AddressSearch?q=大阪市北区梅田3-1-1", asked[2])
        answers[GSI] = { nil, "timed out" }
        assert(#ps.start("大阪市北区梅田3-1-1"):try_take() == 0)
        for _, query in ipairs({ "1600 Pennsylvania Avenue", "新宿駅" }) do
            asked = {}
            ps.start(query):try_take()
            for _, url in ipairs(asked) do assert(not url:find(GSI, 1, true), url) end
        end
        "#
    ));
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
        for i, c in ipairs(require("ttymap.nominatim").parse(ttymap.json.parse(body), "新宿駅")) do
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
        local first = parse(ttymap.json.parse(shinjuku_station_from_tokyo), "Shinjuku Station")[1]
        assert(first.name:find("JR新宿駅", 1, true), first.name)
        first = parse(ttymap.json.parse(paris_texas), "Paris, Texas")[1]
        assert(first.name:find("^Paris, Lamar County"), first.name)
        "#,
    );
}

#[test]
fn search_order_stays_when_a_name_is_the_query() {
    run_with_payloads(
        r#"
        local parse = require("ttymap.nominatim").parse
        local first = parse(ttymap.json.parse(london_from_tokyo), "London")[1]
        assert(first.name:find("^Greater London"), first.name)
        first = parse(ttymap.json.parse(shinjuku_station_from_london), "shinjuku station")[1]
        assert(first.name:find("^新宿, 四谷角筈線"), first.name)
        "#,
    );
}

// Nominatim's answers in English on 2026-12-18, trimmed: Napoli from
// the world view, Roma from a view of Rome.
const LOCAL_NAMES: &str = r##"
napoli_en = [=[[
{"name":"Naples","display_name":"Naples, Campania, Italy","lat":"40.8358846","lon":"14.2487679","namedetails":{"name":"Napoli","name:en":"Naples"}},
{"name":"Naples","display_name":"Naples, Collier County, Florida, United States","lat":"26.1421976","lon":"-81.7942944","namedetails":{"name":"Naples","name:en":"Naples"}},
{"name":"Town of Napoli","display_name":"Town of Napoli, Cattaraugus County, New York, United States","lat":"42.1997840","lon":"-78.8919810","namedetails":{"name":"Town of Napoli","name:en":"Town of Napoli"}}
]]=]
roma_en = [=[[
{"name":"Rome","display_name":"Rome, Roma Capitale, Lazio, Italy","lat":"41.8933203","lon":"12.4829321","namedetails":{"name":"Roma","name:en":"Rome"}},
{"name":"Roma Capitale","display_name":"Roma Capitale, Lazio, Italy","lat":"41.8520413","lon":"12.6312117","namedetails":{"name":"Roma Capitale"}}
]]=]
"##;

#[test]
fn a_query_in_the_local_name_keeps_the_place_so_named_when_names_come_translated() {
    run(&format!(
        "{LOCAL_NAMES}\n{}",
        r#"
        local parse = require("ttymap.nominatim").parse
        local first = parse(ttymap.json.parse(napoli_en), "Napoli")[1]
        assert(first.name == "Naples, Campania, Italy", first.name)
        first = parse(ttymap.json.parse(roma_en), "Roma")[1]
        assert(first.name == "Rome, Roma Capitale, Lazio, Italy", first.name)
        first = parse(ttymap.json.parse(napoli_en), "Town of")[1]
        assert(first.name:find("^Town of Napoli"), first.name)
        "#
    ));
}

// Nominatim's answers from New York at zoom 6, with ttymap's view box, on
// 2026-12-16, trimmed.
const NEW_YORK: &str = r##"
springfield_ny = [=[[
{"name":"Springfield","display_name":"Springfield, Hampden County, Massachusetts, United States","lat":"42.1018764","lon":"-72.5886727","importance":0.611,"namedetails":{"name":"Springfield","name:en":"Springfield","_place_name:en":"Springfield"}},
{"name":"Springfield","display_name":"Springfield, Windsor County, Vermont, United States","lat":"43.2988213","lon":"-72.4817747","importance":0.474,"namedetails":{"name":"Springfield","name:en":"Springfield","_place_name:en":"Springfield"}},
{"name":"Springfield","display_name":"Springfield, Union County, New Jersey, 07081, United States","lat":"40.7109107","lon":"-74.3099398","importance":0.421,"namedetails":{"name":"Springfield","name:en":"Springfield"}},
{"name":"Springfield","display_name":"Springfield, Sullivan County, New Hampshire, 03284, United States","lat":"43.4950735","lon":"-72.0334187","importance":0.412,"namedetails":{"name":"Springfield","name:en":"Springfield"}},
{"name":"Springfield Township","display_name":"Springfield Township, Delaware County, Pennsylvania, 19064, United States","lat":"39.9306677","lon":"-75.3201879","importance":0.411,"namedetails":{"name":"Springfield Township","name:en":"Springfield Township","_place_name":"Springfield"}},
{"name":"Springfield Township","display_name":"Springfield Township, Bucks County, Pennsylvania, 18081, United States","lat":"40.5249235","lon":"-75.2875331","importance":0.385,"namedetails":{"name":"Springfield Township","name:en":"Springfield Township","alt_name":"Springfield"}},
{"name":"Town of Springfield","display_name":"Town of Springfield, Otsego County, New York, United States","lat":"42.8361841","lon":"-74.8534838","importance":0.378,"namedetails":{"name":"Town of Springfield","name:en":"Town of Springfield","_place_name":"Springfield"}}
]]=]
london_ny = [=[[
{"name":"New London","display_name":"New London, Southeastern Connecticut Planning Region, Connecticut, 06320, United States","lat":"41.3556187","lon":"-72.0997804","importance":0.57,"namedetails":{"name":"New London","name:en":"New London"}},
{"name":"New London","display_name":"New London, Merrimack County, New Hampshire, United States","lat":"43.4140260","lon":"-71.9851680","importance":0.448,"namedetails":{"name":"New London","name:en":"New London"}},
{"name":"New London Township","display_name":"New London Township, Chester County, Pennsylvania, 19352, United States","lat":"39.7682118","lon":"-75.8851364","importance":0.394,"namedetails":{"name":"New London Township"}},
{"name":"Greater London","display_name":"Greater London, England, United Kingdom","lat":"51.5074456","lon":"-0.1277653","importance":0.892,"namedetails":{"name":"Greater London","name:en":"Greater London","name:hu":"London"}},
{"name":"London Grove Township","display_name":"London Grove Township, Chester County, Pennsylvania, United States","lat":"39.8322046","lon":"-75.8159699","importance":0.39,"namedetails":{"name":"London Grove Township"}},
{"name":"London Britain Township","display_name":"London Britain Township, Chester County, Pennsylvania, 19350, United States","lat":"39.7512119","lon":"-75.7843212","importance":0.389,"namedetails":{"name":"London Britain Township"}},
{"name":"New London","display_name":"New London, Connecticut, 06382, United States","lat":"41.4915013","lon":"-72.1237666","importance":0.24,"namedetails":{"name":"New London"}},
{"name":"City of London","display_name":"City of London, Greater London, England, United Kingdom","lat":"51.5156177","lon":"-0.0919983","importance":0.662,"namedetails":{"name":"City of London","name:en":"City of London","short_name":"London"}}
]]=]
fuji_ny = [=[[
{"name":"Mount Fuji","display_name":"Mount Fuji, 296, New York State Thruway, Village of Hillburn, Town of Ramapo, Rockland County, New York, 10931, United States","lat":"41.1286629","lon":"-74.1687246","importance":0.0,"namedetails":{"name":"Mount Fuji"}},
{"name":"Mount Fuji","display_name":"Mount Fuji, 380, Center Avenue, Schuylkill Haven, Schuylkill County, Pennsylvania, 17972, United States","lat":"40.6378933","lon":"-76.1799670","importance":0.0,"namedetails":{"name":"Mount Fuji"}},
{"name":"Mount Fuji","display_name":"Mount Fuji, State Highway 23, Town of Oneonta, Otsego County, New York, 13820, United States","lat":"42.4475734","lon":"-75.0434743","importance":0.0,"namedetails":{"name":"Mount Fuji"}},
{"name":"富士山","display_name":"富士山, 小山町, 駿東郡, 静岡県, 日本","lat":"35.3628384","lon":"138.7307677","importance":0.608,"namedetails":{"name":"富士山","name:en":"Mount Fuji"}}
]]=]
"##;

fn order_from(view: &str, payload: &str, query: &str) -> String {
    format!(
        r#"
        answers[NOMINATIM] = {{ {payload} }}
        local found = require("ttymap.place_search").start("{query}", {view}):try_take()
        local names = {{}}
        for i, c in ipairs(found) do
            assert(c.fit == nil and c.importance == nil)
            names[i] = c.name:match("^[^,]*, ([^,]*)") or c.name
        end
        order = table.concat(names, "|")
        "#
    )
}

const FROM_NEW_YORK: &str = "{ lon = -74.0060, lat = 40.7128, zoom = 6 }";

#[test]
fn from_new_york_the_nearest_of_places_named_alike_comes_first() {
    run(&format!(
        "{BY_URL}\n{NEW_YORK}\n{}\n{}",
        order_from(FROM_NEW_YORK, "springfield_ny", "Springfield"),
        r#"assert(order == "Union County|Bucks County|Hampden County|Delaware County|Otsego County|Windsor County|Sullivan County", order)"#,
    ));
}

#[test]
fn a_famous_place_stays_ahead_of_near_ones_named_alike() {
    run(&format!(
        "{BY_URL}\n{NEW_YORK}\n{}\n{}\n{}\n{}",
        order_from(FROM_NEW_YORK, "london_ny", "London"),
        r#"assert(order == "England|Southeastern Connecticut Planning Region|Chester County|Chester County|Chester County|Connecticut|Merrimack County|Greater London", order)"#,
        order_from(FROM_NEW_YORK, "fuji_ny", "Mount Fuji"),
        r#"assert(order:find("^小山町|296|380|State Highway 23$"), order)"#,
    ));
}

#[test]
fn from_the_world_view_the_order_is_nominatims() {
    run(&format!(
        "{BY_URL}\n{NEW_YORK}\n{}\n{}",
        order_from(
            "{ lon = -74.0060, lat = 40.7128, zoom = 0.3 }",
            "springfield_ny",
            "Springfield"
        ),
        r#"assert(order:find("^Hampden County|Windsor County|Union County"), order)"#,
    ));
}

#[test]
fn world_results_show_how_far_and_which_way_they_are() {
    run(&format!(
        "{BY_URL}\n{NEW_YORK}\n{}",
        r#"
        cam.lon, cam.lat, cam.zoom = -74.0060, 40.7128, 6
        local spec
        ttymap.palette.open = function(s) spec = s end
        ttymap.register_palette_command = function(s) open = s.invoke end
        require "plugin.search"
        answers[NOMINATIM] = { london_ny }
        open()
        spec.filter("London")
        ticks(1)
        local items = spec.items()
        assert(items[1].label:find("^Greater London") and items[1].hint == "5576 km E", items[1].hint)
        assert(items[2].hint == "175 km NE", items[2].hint)
        "#,
    ));
}

#[test]
fn a_photon_hit_carries_its_extent_and_kind() {
    run(r#"
        local ps = require("ttymap.place_search")
        local hits = ps.parse_photon(ttymap.json.parse([=[{"features":[
            {"geometry":{"coordinates":[139.70,35.69]},"properties":{"name":"新宿駅東口駅前広場","type":"locality","extent":[139.7014,35.6912,139.7016,35.6909]}},
            {"geometry":{"coordinates":[139.69,35.68]},"properties":{"name":"新宿駅","type":"house"}},
            {"geometry":{"coordinates":[139.76,35.68]},"properties":{"name":"東京都","type":"state","extent":[138.9,35.9,139.9,35.5]}}
        ]}]=]), "新宿駅")
        assert(#hits == 2)
        local b = hits[1].box
        assert(b[1] == 139.7014 and b[2] == 35.6909 and b[3] == 139.7016 and b[4] == 35.6912)
        assert(hits[2].box == nil and hits[2].kind == nil)
        local tokyo = ps.parse_photon(ttymap.json.parse([=[{"features":[
            {"geometry":{"coordinates":[139.76,35.68]},"properties":{"name":"東京都","type":"state","extent":[138.9,35.9,139.9,35.5]}}
        ]}]=]), "東京")[1]
        assert(tokyo.kind == "state" and tokyo.box[2] == 35.5)
        local fuji = ps.parse_photon(ttymap.json.parse([=[{"features":[
            {"geometry":{"coordinates":[138.73,35.36]},"properties":{"name":"富士山","osm_key":"natural","osm_value":"volcano","type":"other"}}
        ]}]=]), "富士山")[1]
        assert(fuji.kind == "natural" and fuji.box == nil)
        "#);
}
