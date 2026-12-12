//! The `bookmark` plugin, driven by the keys its window gets.

/// Stubs for what the plugin uses, and helpers for the tests.
const PRELUDE: &str = r##"
local function copy(v)
    if type(v) ~= "table" then return v end
    local out = {}
    for k, x in pairs(v) do out[k] = copy(x) end
    return out
end

saved = {}
ttymap.storage = { open = function(_, ns)
    assert(ns == "bookmark")
    return {
        get = function(_, key, default)
            assert(key == "data")
            return next(saved) and copy(saved) or default
        end,
        set = function(_, _, value)
            if disk_full then error("disk full") end
            saved = copy(value)
        end,
    }
end }

center, zoom, view3d = { 134.5, 34.75 }, 9, nil
ttymap.map = {
    camera = function()
        return {
            lon = center[1], lat = center[2], zoom = zoom,
            heading = view3d and view3d[1] or 0, pitch = view3d and view3d[2] or 0,
            mode = view3d and "3d" or "2d",
        }
    end,
}

answer, failure, url = nil, nil, nil
ttymap.http = { fetch = function(_, u)
    url = u
    return { try_take = function()
        local a, f = answer, failure
        answer, failure = nil, nil
        return a, f
    end }
end }

flown, moved = nil, nil
ttymap.map.set_camera = function(_, cam) moved = cam end
package.loaded["ttymap.animation"] = {
    fly_to = function(cam) flown = cam end,
}

-- A camera table as "lon lat zoom mode heading pitch", nil as "-".
function cam(c)
    local out = {}
    for _, k in ipairs({ "lon", "lat", "zoom", "mode", "heading", "pitch" }) do
        out[#out + 1] = c[k] == nil and "-" or tostring(c[k])
    end
    return table.concat(out, " ")
end

card, ticks = nil, 0
local on_tick
ttymap.api.frame.on_tick = function(fn)
    ticks, on_tick = ticks + 1, fn
    return { remove = function() ticks, on_tick = ticks - 1, nil end }
end
ttymap.api.window.open = function(spec)
    card = spec
    return { close = function() card = nil end, show = function() return false end }
end
ttymap.register_palette_command = function(spec) assert(spec.key == "m"); toggle = spec.invoke end

notices = {}
ttymap.notify = function(msg) notices[#notices + 1] = msg end

bookmark = require "plugin.bookmark"

function tick() if on_tick then on_tick() end end

-- `"a"` is a key, `"<C-u>"` and `"<Enter>"` are too. Returns whether the
-- last one was left to the map.
function keys(...)
    local ret
    for _, k in ipairs({ ... }) do
        local key = { ctrl = false, shift = false, alt = false }
        local name = k:match("^<(.+)>$")
        if name and name:match("^C%-") then
            key.code, key.char, key.ctrl = "Char", name:sub(3), true
        elseif name then
            key.code = name
        else
            key.code, key.char = "Char", k
        end
        ret = card.handle_key(key)
    end
    return ret ~= nil and ret.ignore == true
end

function write(text)
    for _, c in utf8.codes(text) do keys(utf8.char(c)) end
end

-- What the window shows, one line per row.
function shown()
    local items = card.items()
    local out = {}
    local function add(line)
        local text = ""
        for _, span in ipairs(line) do text = text .. span.text end
        out[#out + 1] = text
    end
    if #items == 0 then
        for _, line in ipairs(card.render()) do add(line) end
    end
    for _, item in ipairs(items) do
        for _, line in ipairs(item) do add(line) end
    end
    return table.concat(out, "\n")
end

function shows(text)
    assert(shown():find(text, 1, true), text .. " not in:\n" .. shown())
end

function typing() return shown():find("Esc cancel", 1, true) ~= nil end

function eq(a, b)
    assert(a == b, tostring(a) .. " ~= " .. tostring(b))
end

function names()
    local out = {}
    for n in pairs(saved) do out[#out + 1] = n end
    table.sort(out)
    return table.concat(out, "|")
end

function at(name, lon, lat)
    local b = saved[name]
    assert(b, name .. " is not saved, only " .. names())
    eq(b.lon, lon)
    eq(b.lat, lat)
end

-- As ttymap 0.5.0 wrote them.
function old_data()
    saved = {
        Himeji = { lon = 134.69, lat = 34.84, zoom = 12, desc = "castle" },
        Akashi = { lon = 135.00, lat = 34.65, zoom = 11.5 },
    }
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
fn add_saves_the_place_where_a_was_pressed() {
    run(r#"
        toggle()
        keys("a")
        center = { 0, 0 }
        keys("<Enter>")
        eq(names(), "34.750, 134.500")
        at("34.750, 134.500", 134.5, 34.75)
        eq(cam(saved["34.750, 134.500"]), "134.5 34.75 9 2d - -")
        assert(not typing())
        "#);
}

#[test]
fn add_in_3d_keeps_heading_and_pitch_and_flies_back_with_them() {
    run(r#"
        view3d = { 30, 45 }
        toggle()
        keys("a", "x", "<Enter>")
        eq(cam(saved.x), "134.5 34.75 9 3d 30 45")
        keys("<Enter>")
        eq(cam(flown), "134.5 34.75 9 3d 30 45")
        bookmark.open("x")
        eq(cam(moved), "134.5 34.75 9 3d 30 45")
        "#);
}

#[test]
fn add_suggests_the_name_of_the_place() {
    run(r#"
        toggle()
        keys("a")
        assert(url:find("lat=34.75", 1, true) and url:find("lon=134.5", 1, true), url)
        assert(url:find("zoom=10", 1, true), url)
        tick()
        shows("34.750, 134.500")
        answer = '{"name":"高砂市","place_rank":14}'
        tick()
        shows("高砂市")
        keys("<Enter>")
        eq(names(), "高砂市")
        at("高砂市", 134.5, 34.75)
        "#);
}

#[test]
fn lookup_is_at_city_level_or_finer() {
    run(r#"
        for z, expected in pairs({ [3] = 10, [12.6] = 13, [20] = 18 }) do
            zoom = z
            toggle()
            keys("a")
            assert(url:find("zoom=" .. expected .. "$"), url)
            toggle()
        end
        for body, name in pairs({
            ['{"name":"日本","place_rank":4,"address":{"country":"日本"}}'] = "34.750, 134.500",
            ['{"error":"Unable to geocode"}'] = "34.750, 134.500",
            ['not json'] = "34.750, 134.500",
            ['{"name":"","address":{"city":"姫路市"}}'] = "姫路市",
        }) do
            toggle()
            keys("a")
            answer = body
            tick()
            shows(name)
            toggle()
        end
        "#);
}

#[test]
fn late_answer_leaves_typed_text_alone() {
    run(r#"
        toggle()
        keys("a", "x")
        answer = '{"name":"高砂市"}'
        tick()
        keys("<Enter>")
        eq(names(), "x")

        keys("a", "<C-u>")
        answer = '{"name":"高砂市"}'
        tick()
        keys("y", "<Enter>")
        eq(names(), "x|y")
        "#);
}

#[test]
fn failed_lookup_leaves_the_coordinates() {
    run(r#"
        toggle()
        keys("a")
        failure = "offline"
        tick()
        keys("<Enter>")
        eq(names(), "34.750, 134.500")
        "#);
}

#[test]
fn backspace_removes_a_whole_character() {
    run(r#"
        toggle()
        keys("a")
        write("書写山x")
        keys("<Backspace>", "<Enter>")
        eq(names(), "書写山")
        keys("a", "あ", "<Backspace>", "<Backspace>", "z", "<Enter>")
        eq(names(), "z|書写山")
        "#);
}

#[test]
fn empty_name_is_not_saved() {
    run(r#"
        toggle()
        keys("a", "<C-u>", "<Enter>")
        eq(names(), "")
        assert(typing())
        keys(" ", "<Enter>")
        eq(names(), "")
        assert(typing())
        "#);
}

#[test]
fn name_in_use_needs_a_second_enter() {
    run(r#"
        old_data()
        toggle()
        keys("a")
        write("Himeji")
        keys("<Enter>")
        at("Himeji", 134.69, 34.84)
        shows("in use")
        keys("x", "<Backspace>", "<Enter>")
        at("Himeji", 134.69, 34.84)
        keys("<Enter>")
        at("Himeji", 134.5, 34.75)
        eq(names(), "Akashi|Himeji")
        assert(not typing())
        "#);
}

#[test]
fn answer_after_the_warning_changes_nothing() {
    run(r#"
        saved = { ["34.750, 134.500"] = { lon = 1, lat = 2, zoom = 3 } }
        toggle()
        keys("a", "<Enter>")
        shows("in use")
        answer = '{"name":"高砂市"}'
        tick()
        keys("<Enter>")
        eq(names(), "34.750, 134.500")
        at("34.750, 134.500", 134.5, 34.75)
        "#);
}

#[test]
fn rename_keeps_everything_else() {
    run(r#"
        old_data()
        toggle()
        keys("<C-n>", "r")
        write("-jo")
        keys("<Enter>")
        eq(names(), "Akashi|Himeji-jo")
        at("Himeji-jo", 134.69, 34.84)
        eq(saved["Himeji-jo"].zoom, 12)
        eq(saved["Himeji-jo"].desc, "castle")
        "#);
}

#[test]
fn rename_to_a_name_in_use_needs_a_second_enter() {
    run(r#"
        old_data()
        toggle()
        keys("r", "<C-u>")
        write("Himeji")
        keys("<Enter>")
        eq(names(), "Akashi|Himeji")
        shows("in use")
        keys("<Enter>")
        eq(names(), "Himeji")
        at("Himeji", 135.00, 34.65)
        eq(saved.Himeji.desc, nil)
        "#);
}

#[test]
fn rename_to_the_same_name_loses_nothing() {
    run(r#"
        old_data()
        toggle()
        keys("<Down>", "r", "<Enter>")
        eq(names(), "Akashi|Himeji")
        eq(saved.Himeji.desc, "castle")
        assert(not typing())
        "#);
}

#[test]
fn delete_needs_d_twice() {
    for keep in ["<C-n>", "x", "<Esc>", "h"] {
        run(&format!(
            r#"
            old_data()
            toggle()
            keys("d")
            shows("d again")
            keys("{keep}")
            assert(not shown():find("d again", 1, true))
            keys("d")
            eq(names(), "Akashi|Himeji")
            "#
        ));
    }
    run(r#"
        old_data()
        toggle()
        keys("<C-n>", "d", "d")
        eq(names(), "Akashi")
        eq(card.selected(), 1)
        keys("d", "d")
        eq(names(), "")
        shows("No bookmarks")
        "#);
}

#[test]
fn esc_cancels_typing_first() {
    run(r#"
        toggle()
        keys("a", "x", "<Esc>")
        assert(card and not typing())
        eq(names(), "")
        "#);
}

#[test]
fn closing_while_typing_cancels() {
    run(r#"
        toggle()
        keys("a", "x")
        toggle()
        eq(card, nil)
        toggle()
        assert(not typing())
        eq(names(), "")
        eq(ticks, 1)
        "#);
}

#[test]
fn close_keys_leave_nothing_behind() {
    for key in ["q", "<Esc>", "m"] {
        run(&format!(
            r#"
            toggle()
            eq(ticks, 1)
            keys("{key}")
            eq(card, nil)
            eq(ticks, 0)
            "#
        ));
    }
}

#[test]
fn other_keys_are_for_the_map_unless_typing() {
    run(r#"
        toggle()
        eq(keys("h"), true)
        eq(keys("<C-d>"), true)
        eq(keys("a"), false)
        eq(keys("h"), false)
        eq(keys("q"), false)
        eq(keys("<C-d>"), false)
        eq(keys("<Left>"), false)
        keys("<Enter>")
        eq(names(), "hq")
        "#);
}

#[test]
fn no_key_fails_on_an_empty_list() {
    run(r#"
        for _, k in ipairs({ "<C-n>", "<C-p>", "<Up>", "<Down>", "<Enter>", "r", "d", "d",
                             "h", "<Backspace>", "<C-u>" }) do
            toggle()
            keys(k)
            shows("No bookmarks")
            shows("a ")
            assert(not typing())
            toggle()
        end
        "#);
}

#[test]
fn list_is_sorted_with_distance_and_description() {
    run(r#"
        old_data()
        center = { 134.69, 34.84 }
        toggle()
        local a, h = shown():find("Akashi  35.4km", 1, true), shown():find("Himeji  0m", 1, true)
        assert(a and h and a < h, shown())
        shows("castle")
        keys("<C-n>", "<Enter>")
        eq(cam(flown), "134.69 34.84 12 - - -")
        eq(table.concat({ card.selected() }), "2")
        "#);
}

#[test]
fn what_another_ttymap_saved_meanwhile_is_kept() {
    run(r#"
        old_data()
        toggle()
        saved.Kobe = { lon = 135.2, lat = 34.69, zoom = 10 }
        keys("a", "x", "<Enter>")
        eq(names(), "Akashi|Himeji|Kobe|x")
        saved.Osaka = { lon = 135.5, lat = 34.69, zoom = 10 }
        keys("d", "d")
        eq(names(), "Akashi|Himeji|Kobe|Osaka")
        "#);
}

#[test]
fn what_another_ttymap_deleted_meanwhile_is_gone() {
    run(r#"
        old_data()
        toggle()
        saved.Akashi = nil
        keys("a")
        write("Himeji")
        keys("<Enter>")
        shows("in use")
        assert(not shown():find("Akashi", 1, true))
        keys("<Esc>", "<Up>", "r", "x", "<Enter>")
        eq(names(), "Himejix")
        "#);
}

#[test]
fn failed_save_says_so() {
    run(r#"
        old_data()
        toggle()
        disk_full = true
        keys("a", "x", "<Enter>")
        eq(names(), "Akashi|Himeji")
        assert(notices[1]:find("disk full", 1, true))
        shows("Akashi")
        assert(not shown():find("x  ", 1, true), shown())
        "#);
}

#[test]
fn open_moves_straight_to_a_bookmark() {
    run(r#"
        old_data()
        bookmark.open("Akashi")
        eq(cam(moved), "135.0 34.65 11.5 - - -")
        eq(flown, nil)
        eq(card, nil)
        eq(#notices, 0)
        "#);
}

#[test]
fn open_without_a_saved_zoom_keeps_the_maps() {
    run(r#"
        saved = { Kobe = { lon = 135.19, lat = 34.69 } }
        bookmark.open("Kobe")
        eq(cam(moved), "135.19 34.69 - - - -")
        eq(flown, nil)
        "#);
}

#[test]
fn open_of_an_unknown_name_says_so() {
    run(r#"
        old_data()
        bookmark.open("Osaka")
        eq(table.concat(notices, "|"), 'No bookmark named "Osaka"')
        eq(moved, nil)
        "#);
}
