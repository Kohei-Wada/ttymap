//! The `say` control method and the caption it shows (`ttymap.caption`),
//! and `ttymap.fmt`'s display width and wrapping.

use std::rc::Rc;

use ratatui::{buffer::Buffer, layout::Rect};
use ttymap_engine::geo::LonLat;
use ttymap_engine::map::View3d;
use ttymap_engine::map::render::frame::MapFrame;
use ttymap_engine::map::render::overlay::Overlays;
use ttymap_tui::theme::{DARK, UiTheme};

use crate::map_api::{MapApi, draw_front};
use crate::tick::TickRegistry;

const PRELUDE: &str = r#"
clock = 0
ttymap.now = function() return clock end
handlers = {}
local handle = ttymap.ctl.handle
ttymap.ctl.handle = function(method, spec, fn)
    handle(method, spec, fn)
    handlers[method] = fn
end
require "plugin.attribution"
require "plugin.scalebar"
require "plugin.compass"
require("ttymap.ctl").setup()

-- `say(params)` -> result, err
function say(params)
    local out
    handlers.say(params, function(r, e) out = { r, e } end)
    return out[1], out[2]
end
"#;

struct Map {
    lua: mlua::Lua,
    ticks: Rc<TickRegistry>,
}

impl Map {
    fn new() -> Self {
        crate::runtimepath::ensure_runtime_path_for_tests();
        let lua = crate::new_lua();
        let ticks = Rc::new(TickRegistry::default());
        crate::api::install(
            &lua,
            crate::host::LuaHostShared::empty(),
            crate::op::new_ops_buffer(),
            Rc::new(ttymap_shared::event::EventBus::default()),
            ticks.clone(),
            crate::new_lua_registry(),
            None,
        )
        .expect("install ttymap");
        lua.load(PRELUDE).exec().expect("prelude");
        Self { lua, ticks }
    }

    fn run(&self, code: &str) {
        if let Err(e) = self.lua.load(code).exec() {
            panic!("{e}");
        }
    }

    /// The screen's rows after one tick.
    fn draw(&self, w: u16, h: u16, view3d: Option<View3d>) -> Vec<String> {
        let area = Rect::new(0, 0, w, h);
        let mut buf = Buffer::empty(area);
        let frame = MapFrame {
            center: LonLat {
                lon: 136.72,
                lat: 34.45,
            },
            zoom: 14.0,
            view3d,
            ..MapFrame::new(Vec::new(), w, h)
        };
        let theme = UiTheme::from_palette(&DARK);
        let mut sink = Overlays::default();
        let mut api = MapApi::new(&mut buf, area, &frame, &theme, None, &mut sink);
        self.ticks.dispatch(&mut api);
        let front = api.into_front();
        draw_front(&front, &mut buf, area, &theme);
        (0..h)
            .map(|y| {
                let mut row = String::new();
                let mut x = 0;
                while x < w {
                    let s = buf[(x, y)].symbol();
                    row.push_str(s);
                    x += u16::try_from(unicode_width::UnicodeWidthStr::width(s).max(1)).unwrap();
                }
                row
            })
            .collect()
    }
}

/// The columns of the caption box's left edge and just past its right.
fn box_cols(row: &str) -> (usize, usize) {
    let w = unicode_width::UnicodeWidthStr::width;
    let left = row.find(['│', '╭', '╰']).unwrap();
    let right = row.rfind(['│', '╮', '╯']).unwrap();
    (w(&row[..left]), w(&row[..right]) + 1)
}

/// The caption's text rows, trimmed of the box, top first.
fn caption(rows: &[String]) -> Vec<String> {
    rows.iter()
        .filter_map(|r| {
            let start = r.find("│ ")?;
            let end = r.rfind(" │")?;
            Some(r[start + "│ ".len()..end].trim().to_string())
        })
        .collect()
}

#[test]
fn say_shows_the_text_centred_above_the_scale_bar() {
    let map = Map::new();
    map.run(
        r#"local r = say({ text = "Ise Grand Shrine" }); assert(r.text == "Ise Grand Shrine")"#,
    );
    let rows = map.draw(120, 30, None);
    assert_eq!(caption(&rows), ["Ise Grand Shrine"]);
    let (left, right) = box_cols(&rows[30 - 3]);
    assert!(left.abs_diff(120 - right) <= 1, "{left} {right}");
    assert!(rows[30 - 2].contains('╰'), "{:?}", rows[30 - 2]);
    assert!(
        rows[30 - 1].contains('├'),
        "the scale bar keeps the last row"
    );
}

#[test]
fn say_shows_in_3d_too() {
    let map = Map::new();
    map.run(r#"say({ text = "伊勢神宮 内宮" })"#);
    let rows = map.draw(
        120,
        30,
        Some(View3d {
            heading: 0.0,
            pitch: 55.0,
            alt: None,
        }),
    );
    assert_eq!(caption(&rows), ["伊勢神宮 内宮"]);
}

#[test]
fn a_new_caption_replaces_the_old() {
    let map = Map::new();
    map.run(r#"say({ text = "one" }); say({ text = "two" })"#);
    assert_eq!(caption(&map.draw(120, 30, None)), ["two"]);
}

#[test]
fn a_caption_goes_after_its_seconds_and_a_replacement_keeps_its_own() {
    let map = Map::new();
    map.run(r#"say({ text = "short", seconds = 2 })"#);
    map.run("clock = 1.9");
    assert_eq!(caption(&map.draw(120, 30, None)), ["short"]);
    map.run("clock = 2");
    assert!(caption(&map.draw(120, 30, None)).is_empty());

    map.run(r#"say({ text = "first", seconds = 1 }); say({ text = "stays" })"#);
    map.run("clock = 100");
    assert_eq!(caption(&map.draw(120, 30, None)), ["stays"]);
}

#[test]
fn empty_or_no_text_clears_the_caption() {
    let map = Map::new();
    map.run(r#"say({ text = "x" }); say({ text = "" })"#);
    assert!(caption(&map.draw(120, 30, None)).is_empty());
    map.run(r#"say({ text = "x" }); say({})"#);
    assert!(caption(&map.draw(120, 30, None)).is_empty());
}

#[test]
fn say_rejects_bad_params() {
    let map = Map::new();
    map.run(
        r#"
        local r, e = say({ text = "x", seconds = 0 })
        assert(r == nil and e:find("seconds"), e)
        "#,
    );
}

#[test]
fn long_text_wraps_to_two_lines_clear_of_the_compass() {
    let map = Map::new();
    let long = "The Inner Shrine is dedicated to Amaterasu, the sun goddess, \
                and has been rebuilt every twenty years for thirteen centuries";
    map.run(&format!(r#"say({{ text = "{long}" }})"#));
    let rows = map.draw(80, 30, None);
    let lines = caption(&rows);
    assert_eq!(lines.len(), 2, "{rows:#?}");
    assert!(lines[1].ends_with("..."), "{lines:?}");
    for r in &rows[30 - 5..30 - 1] {
        assert!(box_cols(r).1 < 80 - 13, "{r:?} runs into the compass");
    }
}

#[test]
fn fmt_width_counts_cjk_as_two_columns() {
    let map = Map::new();
    map.run(
        r#"
        local fmt = require "ttymap.fmt"
        assert(fmt.width("abc") == 3)
        assert(fmt.width("伊勢神宮") == 8)
        assert(fmt.width("e\u{301}") == 1)
        local w, fits = fmt.width("伊勢神宮", 5)
        assert(w == 8 and fits == 6, fits)
        "#,
    );
}

#[test]
fn fmt_wrap_breaks_at_spaces_else_between_characters() {
    let map = Map::new();
    map.run(
        r#"
        local fmt = require "ttymap.fmt"
        local function eq(got, want)
            assert(#got == #want, table.concat(got, "|"))
            for i = 1, #want do assert(got[i] == want[i], table.concat(got, "|")) end
        end
        eq(fmt.wrap("one two three", 7), { "one two", "three" })
        eq(fmt.wrap("abcdefghij", 4), { "abcd", "efgh", "ij" })
        eq(fmt.wrap("伊勢神宮内宮", 5), { "伊勢", "神宮", "内宮" })
        eq(fmt.wrap("伊勢神宮 内宮", 10), { "伊勢神宮", "内宮" })
        eq(fmt.wrap("a\nb", 10), { "a", "b" })
        eq(fmt.wrap("a\tb", 10), { "a b" })
        eq(fmt.wrap("one two three four", 7, 2), { "one two", "thre..." })
        eq(fmt.wrap("short", 7, 2), { "short" })
        "#,
    );
}

#[test]
fn a_plugin_credit_shows_on_the_attribution_line_until_removed() {
    let map = Map::new();
    map.run(
        r#"local attribution = require("ttymap.attribution")
           quakes = attribution.add("Earthquakes: USGS")
           attribution.add("Earthquakes: USGS")
           planes = attribution.add("Aircraft: OpenSky")"#,
    );
    let last = |rows: Vec<String>| rows.last().unwrap().clone();
    let row = last(map.draw(120, 30, None));
    assert!(
        row.starts_with("Earthquakes: USGS · Aircraft: OpenSky "),
        "{row:?}"
    );
    map.run("quakes:remove()");
    let row = last(map.draw(120, 30, None));
    assert!(
        row.starts_with("Earthquakes: USGS · Aircraft"),
        "the other copy stays: {row:?}"
    );
    map.run("planes:remove()");
    assert!(!last(map.draw(120, 30, None)).contains("OpenSky"));
}
