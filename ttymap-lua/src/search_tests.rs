//! The `search` plugin: the world search lands close enough to see the place.

const PRELUDE: &str = r##"
flown = nil
ttymap.map.fly = function(cam) flown = cam end

spec, on_ticks = nil, {}
ttymap.on_tick = function(fn)
    on_ticks[fn] = true
    return { remove = function() on_ticks[fn] = nil end }
end
ttymap.palette.open = function(s) spec = s end
ttymap.register_palette_command = function(s) open = s.invoke end

camera = { lon = 0, lat = 0, zoom = 0.3 }
ttymap.map = { camera = function() return camera end, fly = ttymap.map.fly }
local map = {
    area_width = function() return 160 end,
    area_height = function() return 46 end,
}
function tick() for fn in pairs(on_ticks) do fn(map) end end

body = nil
ttymap.http = {
    url_encode = function(s) return s end,
    fetch = function() return { try_take = function() return body end } end,
}

require "plugin.search"

-- `boundingbox` is south, north, west, east, as Nominatim sends it.
function arrive(name, lat, lon, bbox, from, rank, class)
    camera.zoom = from or 0.3
    body = ttymap.json.stringify({
        { display_name = name, name = name, lat = tostring(lat), lon = tostring(lon), boundingbox = bbox,
          place_rank = rank, class = class },
    })
    flown = nil
    open()
    spec.filter(name)
    tick()
    spec.execute(1)
    tick()
    return flown.zoom
end

function near(a, b) assert(math.abs(a - b) < 0.05, tostring(a) .. " ~= " .. tostring(b)) end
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
fn a_world_result_zooms_in_to_fit_its_extent() {
    run(r#"
        local tokyo = { "35.5014", "35.8984", "138.9428", "139.9218" }
        local z = arrive("Tokyo", 35.68, 139.76, tokyo)
        assert(z > 7 and z < 9, z)
        local fit = z
        -- A closer view over the place stays when the place fits.
        camera.lon, camera.lat = 139.76, 35.68
        near(arrive("Tokyo", 35.68, 139.76, tokyo, 8.6), 8.6)
        -- One it does not fit in zooms out to fit it.
        near(arrive("Tokyo", 35.68, 139.76, tokyo, 14), fit)
        "#);
}

#[test]
fn a_country_or_state_is_not_shrunk_by_its_far_islands() {
    run(r#"
        local tokyo = { "20.2145811", "35.8984245", "135.8536855", "154.2055410" }
        near(arrive("東京都", 35.676, 139.763, tokyo, 0.3, 7), 6)
        local france = { "-50.2187169", "51.3055721", "-178.3873749", "172.3057152" }
        near(arrive("France", 46.6, 1.9, france, 0.3, 4), 4)
        near(arrive("France", 46.6, 1.9, france, 12, 4), 4)
        "#);
}

#[test]
fn a_small_place_or_one_without_extent_lands_at_street_level() {
    run(r#"
        near(arrive("新宿駅", 35.69, 139.70, { "35.6890", "35.6891", "139.7000", "139.7001" }), 16)
        near(arrive("Somewhere", 1, 2, nil), 16)
        camera.lon, camera.lat = 2, 1
        near(arrive("Somewhere", 1, 2, nil, 18), 18)
        "#);
}

#[test]
fn a_mountain_lands_wide_enough_to_see_its_shape() {
    run(r#"
        local fuji = { "35.3627884", "35.3628884", "138.7307177", "138.7308177" }
        near(arrive("富士山", 35.3628, 138.7308, fuji, 0.3, 18, "natural"), 10)
        camera.lon, camera.lat = 138.73, 35.36
        near(arrive("富士山", 35.3628, 138.7308, fuji, 14, 18, "natural"), 14)
        camera.lon, camera.lat = 0, 0
        local tower = { "35.6581782", "35.6589495", "139.7449463", "139.7459337" }
        near(arrive("東京タワー", 35.6586, 139.7454, tower, 0.3, 30, "man_made"), 16)
        "#);
}

#[test]
fn a_closer_view_stays_only_when_the_place_is_in_or_next_to_it() {
    run(r#"
        camera.lon, camera.lat = 139.7006, 35.6896  -- Shinjuku
        local fuji = { "35.3627884", "35.3628884", "138.7307177", "138.7308177" }
        near(arrive("富士山", 35.3628, 138.7308, fuji, 15, 18, "natural"), 10)
        near(arrive("富士山", 35.3628, 138.7308, fuji, 18, 18, "natural"), 10)
        local haneda = { "35.5267", "35.5683", "139.7495", "139.8232" }
        local z = arrive("羽田空港", 35.5494, 139.7798, haneda, 18, 30)
        assert(z > 11 and z < 13, z)
        near(arrive("大阪駅", 34.7025, 135.4959, nil, 18, 30), 16)
        -- On screen at z18: 新宿駅 a few cells from the centre.
        near(arrive("新宿駅", 35.6898, 139.7008, nil, 18, 30), 18)
        near(arrive("新宿駅", 35.6898, 139.7008, nil, 15, 30), 16)
        "#);
}

#[test]
fn geo_destination_and_wrap_lon_agree_with_distance_and_bearing() {
    run(r#"
        local geo = require("ttymap.geo")
        assert(geo.wrap_lon(190) == -170 and geo.wrap_lon(-180) == -180 and geo.wrap_lon(45) == 45)
        local a = { lon = 139.76, lat = 35.68 }
        for _, b in ipairs({ 0, 45, 135, 270 }) do
            local p = geo.destination(a, b, 100000)
            near(geo.distance(a, p) / 1000, 100)
            near(geo.bearing(a, p), b)
        end
        local east = geo.destination({ lon = 179.9, lat = 0 }, 90, 50000)
        assert(east.lon < -179 and math.abs(east.lat) < 1e-9, east.lon)
    "#);
}

#[test]
fn a_world_result_says_what_it_is_and_takes_the_maps_color_for_it() {
    run(r#"
        local nom = require("ttymap.nominatim")
        local function is(want_type, want_color, ...)
            local t, c = nom.place_type(...)
            assert(t == want_type and c == want_color, tostring(t) .. " " .. tostring(c))
        end
        is("city", "label_city", "boundary", "administrative", "city")
        is("province", nil, "boundary", "administrative", "province")
        is("station", "label_station", "railway", "station", "railway")
        is("stop", nil, "railway", "stop", "railway")
        is("airport", nil, "aeroway", "aerodrome", "aeroway")
        is("lake", "label_water", "water", "lake", "lake")
        is("road", "label_road", "highway", "primary", "road")
        is("bus stop", nil, "highway", "bus_stop", "highway")
        is("quarter", "label_place", "place", "quarter", "locality")
        is(nil, nil, "building", "yes", "building")

        camera.zoom = 10
        body = ttymap.json.stringify({
            { display_name = "新宿, 東京都", name = "新宿", lat = "35.69", lon = "139.70",
              class = "railway", type = "station", addresstype = "railway" },
        })
        open()
        spec.filter("新宿")
        tick()
        local row = spec.items()[1]
        assert(row.kind == "station" and row.color == "label_station", row.kind)
    "#);
}
