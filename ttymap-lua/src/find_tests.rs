//! The `find` plugin: `/` over the names the frame shows.

const PRELUDE: &str = r##"
ttymap.http = { fetch = function() error("find must not use the network") end }

flown = nil
ttymap.map.fly = function(cam) flown = cam end

world_keys = { "s" }
ttymap.keymap.list = function()
    return { { id = "zoom_in", keys = { "a" } }, { id = "search", keys = world_keys } }
end

spec, ticks, on_tick = nil, 0, nil
ttymap.on_tick = function(fn)
    ticks, on_tick = ticks + 1, fn
    return { remove = function() ticks, on_tick = ticks - 1, nil end }
end
ttymap.palette.open = function(s) spec = s; s.filter("") end
ttymap.register_palette_command = function(s) assert(s.key == "/"); open = s.invoke end

require "plugin.find"

labels = {
    { text = "新宿", lon = 139.7006, lat = 35.6900, col = 40, row = 10, kind = "station", color = 214 },
    { text = "西新宿一丁目", lon = 139.6950, lat = 35.6920, col = 10, row = 8 },
    { text = "新宿駅9", lon = 139.7010, lat = 35.6890, col = 50, row = 12 },
    { text = "Shinjuku Expressway Bus Terminal", lon = 139.7000, lat = 35.6880, col = 30, row = 20 },
    { text = "Okubo", lon = 139.6990, lat = 35.7010, col = 30, row = 2, kind = "suburb", color = "#aabbcc" },
}
marks = {}
map = {
    labels = function() return labels end,
    camera = function() return { lon = 139.7005, lat = 35.6895, zoom = 16 } end,
    text_at = function(_, col, row, text, color, opts)
        marks[#marks + 1] = { col, row, text, color, opts and opts.reverse }
    end,
}

function tick() marks = {}; if on_tick then on_tick(map) end end

function type_(q) spec.filter(q); tick() end

function rows()
    local out = {}
    for _, i in ipairs(spec.items()) do out[#out + 1] = i.label end
    return table.concat(out, "|")
end

function eq(a, b) assert(a == b, tostring(a) .. " ~= " .. tostring(b)) end
"##;

fn run(body: &str) {
    crate::test_support::run(PRELUDE, body);
}

#[test]
fn typing_keeps_the_names_that_match_those_starting_with_it_first() {
    run(r#"
        open()
        tick()
        eq(rows(), "新宿|新宿駅9|Shinjuku Expressway Bus Terminal|西新宿一丁目|Okubo")
        type_("新宿")
        eq(rows(), "新宿|新宿駅9|西新宿一丁目")
        type_("新宿駅")
        eq(rows(), "新宿駅9")
        type_("shinjuku")
        eq(rows(), "Shinjuku Expressway Bus Terminal")
        eq(spec.items()[1].hint, "170 m S")
        "#);
}

#[test]
fn no_match_names_the_world_search_key_without_searching() {
    run(r#"
        open()
        tick()
        type_("新宿駅西口")
        eq(rows(), "新宿")
        type_("Hefei")
        eq(rows(), "no match in view; s searches the world")
        world_keys = { "S" }
        eq(rows(), "no match in view; S searches the world")
        world_keys = {}
        eq(rows(), "no match in view; the world search is in :")
        "#);
}

#[test]
fn the_selected_name_is_reversed_on_the_map_and_enter_flies_there() {
    run(r#"
        open()
        tick()
        type_("新宿")
        spec.select(2)
        tick()
        eq(#marks, 1)
        eq(table.concat(marks[1], " ", 1, 4), "50 12 新宿駅9 highlight")
        eq(marks[1][5], true)
        spec.select(nil)
        tick()
        eq(#marks, 0)
        spec.select(1)
        spec.execute(1)
        eq(flown.lon, 139.7006)
        eq(flown.lat, 35.6900)
        eq(ticks, 0)
        "#);
}

#[test]
fn esc_stops_reading_the_frame() {
    run(r#"
        open()
        eq(ticks, 1)
        spec.cancel()
        eq(ticks, 0)
        open()
        open()
        eq(ticks, 1)
        "#);
}

#[test]
fn each_name_keeps_its_map_color_and_kind_and_the_kind_is_not_searched() {
    run(r##"
        open()
        tick()
        type_("新宿")
        local first = spec.items()[1]
        eq(first.color, 214)
        eq(first.kind, "station")
        type_("Okubo")
        eq(spec.items()[1].color, "#aabbcc")
        eq(spec.items()[1].kind, "suburb")
        type_("station")
        eq(rows(), "no match in view; s searches the world")
        "##);
}

#[test]
fn a_house_number_names_the_street_it_is_likely_on_and_matches_it() {
    run(r#"
        labels = {
            { text = "1600", lon = -77.0366, lat = 38.8977, col = 10, row = 5, kind = "address", street = "Pennsylvania Avenue Northwest" },
            { text = "1600", lon = -77.0390, lat = 38.9000, col = 20, row = 2, kind = "address", street = "H Street Northwest" },
            { text = "16", lon = -77.0370, lat = 38.8980, col = 30, row = 4, kind = "address" },
        }
        map.camera = function() return { lon = -77.0366, lat = 38.8977, zoom = 17 } end
        open()
        tick()
        type_("1600")
        eq(rows(), "1600 · near Pennsylvania Avenue Northwest|1600 · near H Street Northwest")
        type_("1600 penn")
        eq(rows(), "1600 · near Pennsylvania Avenue Northwest")
        spec.select(1)
        tick()
        eq(table.concat(marks[1], " ", 1, 4), "10 5 1600 highlight")
        type_("h street")
        eq(rows(), "1600 · near H Street Northwest")
        "#);
}
