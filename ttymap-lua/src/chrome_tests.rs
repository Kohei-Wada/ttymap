//! The chrome — `scalebar`, `compass`, `minimap` and `turn_hint` —
//! drawn over a real `MapApi`, flat and in 3D, at different map sizes.

use ratatui::{layout::Rect, style::Modifier};
use ttymap_engine::geo::LonLat;
use ttymap_engine::map::View3d;
use ttymap_engine::map::render::frame::{MapCell, MapFrame};
use ttymap_engine::map::render::overlay::{Inset, Overlays};
use ttymap_engine::map::render::view3d::Relief;
use ttymap_engine::theme::Indexed;
use ttymap_tui::theme::{DARK, UiTheme};

use crate::map_api::MapApi;
use crate::test_support::Vm;

struct Shot {
    rows: Vec<String>,
    /// The xterm colour of each cell.
    fg: Vec<Vec<u8>>,
    /// Whether each cell is drawn with its colours swapped.
    reversed: Vec<Vec<bool>>,
    /// The inset asked for with the next frame.
    inset: Option<Inset>,
}

fn draw(w: u16, h: u16, view: View, credits: Option<&str>) -> Shot {
    draw_after(w, h, view, credits, "")
}

/// [`draw`], running `init` after the chrome loads.
fn draw_after(w: u16, h: u16, view: View, credits: Option<&str>, init: &str) -> Shot {
    let Vm { lua, ticks, .. } = Vm::new();
    lua.load(
        r#"
        require "plugin.attribution"
        require "plugin.scalebar"
        require "plugin.compass"
        "#,
    )
    .exec()
    .expect("load chrome");
    lua.load(init).exec().expect("init");
    dispatch(&ticks, w, h, view, credits)
}

/// One frame of the chrome on `ticks`, `w` x `h` cells.
fn dispatch(
    ticks: &crate::tick::TickRegistry,
    w: u16,
    h: u16,
    view: View,
    credits: Option<&str>,
) -> Shot {
    let area = Rect::new(0, 0, w, h);
    let mut buf = crate::test_support::Canvas::new(area);
    let blank = MapCell {
        ch: ' ',
        fg: Indexed(0),
        bg: Indexed(0),
    };
    let frame = MapFrame {
        center: LonLat {
            lon: 13.4,
            lat: 52.5,
        },
        zoom: 14.0,
        heading: view.heading,
        view3d: view.view3d,
        relief: view.view3d.map(|_| {
            std::sync::Arc::new(Relief::new(
                usize::from(w) * 2,
                usize::from(h) * 4,
                3.0,
                0.0,
            ))
        }),
        credits: credits.map(str::to_string),
        inset: Some(Box::new(MapFrame::new(vec![blank; 31 * 13], 31, 13))),
        ..MapFrame::new(Vec::new(), w, h)
    };
    let theme = UiTheme::from_palette(&DARK);
    let mut sink = Overlays::default();
    ticks.dispatch(&mut MapApi::new(
        &mut buf.grid,
        area,
        &frame,
        &theme,
        None,
        &mut sink,
    ));
    buf.show();
    let color = |x, y| match buf[(x, y)].fg {
        ratatui::style::Color::Indexed(i) => i,
        _ => 0,
    };
    Shot {
        rows: (0..h)
            .map(|y| (0..w).map(|x| buf[(x, y)].symbol()).collect())
            .collect(),
        fg: (0..h)
            .map(|y| (0..w).map(|x| color(x, y)).collect())
            .collect(),
        reversed: (0..h)
            .map(|y| {
                (0..w)
                    .map(|x| buf[(x, y)].modifier.contains(Modifier::REVERSED))
                    .collect()
            })
            .collect(),
        inset: sink.inset,
    }
}

fn last(shot: &Shot, rows_up: usize) -> &str {
    &shot.rows[shot.rows.len() - 1 - rows_up]
}

#[derive(Clone, Copy, Debug)]
struct View {
    heading: f64,
    view3d: Option<View3d>,
}

fn flat(heading: f64) -> View {
    View {
        heading,
        view3d: None,
    }
}

fn tilted(heading: f64) -> View {
    View {
        heading,
        view3d: Some(View3d {
            heading,
            pitch: 35.0,
            alt: None,
            ..View3d::default()
        }),
    }
}

#[test]
fn the_scale_bar_has_the_last_row_flat_and_in_3d() {
    let flat = draw(200, 60, flat(0.0), None);
    assert!(
        last(&flat, 0).trim_end().ends_with("┤ 500m"),
        "{}",
        last(&flat, 0)
    );
    let tilt = draw(200, 60, tilted(0.0), None);
    let bar = last(&tilt, 0).trim();
    assert!(bar.starts_with('├'), "{bar}");
    assert_ne!(bar, last(&flat, 0).trim(), "the pivot is farther away");
}

#[test]
fn marks_drawn_after_the_chrome_stay_under_it() {
    let shot = draw_after(
        80,
        24,
        flat(0.0),
        None,
        r#"
        require "plugin.info"
        ttymap.on_tick(function(frame)
            for row = 0, 23 do
                for col = 0, 79 do
                    local lon, lat = frame:unproject(col, row)
                    frame:point(lon, lat, "·")
                end
            end
        end)
        "#,
    );
    assert!(
        shot.rows[0].ends_with(" center: 52.500, 13.400 "),
        "{}",
        shot.rows[0]
    );
    assert!(
        last(&shot, 0).trim_end().ends_with("┤ 200m"),
        "{}",
        last(&shot, 0)
    );
}

#[test]
fn the_scale_bar_yields_to_the_attribution() {
    let long = "x".repeat(60);
    let shot = draw(80, 24, flat(0.0), Some(&long));
    assert!(last(&shot, 0).starts_with(&long));
    assert!(!last(&shot, 0).contains('├'), "{}", last(&shot, 0));
    let shot = draw(80, 24, flat(0.0), Some("© OSM"));
    assert!(last(&shot, 0).contains('├'), "{}", last(&shot, 0));
}

#[test]
fn the_compass_sits_above_the_scale_bar() {
    let shot = draw(80, 24, flat(0.0), None);
    assert_eq!(last(&shot, 1).trim(), "N    0°");
    let dial: String = (2..8).map(|r| last(&shot, r)).collect();
    assert!(dial.contains('N'), "{dial}");
    assert!(last(&shot, 8).trim().is_empty(), "{}", last(&shot, 8));
    // The needle and its N are drawn in the needle's colour, the rest not.
    let north: usize = (2..8)
        .map(|r| {
            shot.fg[23 - r]
                .iter()
                .filter(|&&c| c == DARK.place_city.indexed())
                .count()
        })
        .sum();
    assert!(north >= 3, "{north}");
}

#[test]
fn the_compass_takes_its_needle_color_from_init() {
    let count = |shot: &Shot, color: u8| -> usize {
        (2..8)
            .map(|r| shot.fg[23 - r].iter().filter(|&&c| c == color).count())
            .sum()
    };
    let shot = draw_after(
        80,
        24,
        flat(0.0),
        None,
        r#"require("plugin.compass").needle = 9"#,
    );
    assert!(count(&shot, 9) >= 3);
    assert_eq!(count(&shot, DARK.place_city.indexed()), 0);
}

#[test]
fn the_compass_names_the_heading() {
    let shot = draw(80, 24, flat(30.0), None);
    assert_eq!(last(&shot, 1).trim(), "NE  30°");
    let shot = draw(80, 24, flat(-90.0), None);
    assert_eq!(last(&shot, 1).trim(), "W  270°");
}

#[test]
fn the_compass_turns_its_needle() {
    let rows = |heading| {
        let shot = draw(80, 24, flat(heading), None);
        (2..8)
            .map(|r| last(&shot, r).to_string())
            .collect::<Vec<_>>()
    };
    let up = rows(0.0);
    let n_row = |rows: &[String]| rows.iter().position(|r| r.contains('N')).unwrap();
    assert_eq!(n_row(&up), 5, "N at the top when facing north: {up:#?}");
    let south = rows(180.0);
    assert_eq!(
        n_row(&south),
        0,
        "N at the bottom when facing south: {south:#?}"
    );
    assert_ne!(rows(10.0), up);
}

#[test]
fn the_compass_hides_on_a_short_map() {
    let shot = draw(80, 19, flat(0.0), None);
    assert!(last(&shot, 1).trim().is_empty(), "{}", last(&shot, 1));
    assert!(last(&shot, 0).contains('├'), "the scale bar stays");
    let shot = draw(80, 20, flat(0.0), None);
    assert!(last(&shot, 1).contains('°'));
}

#[test]
fn the_turn_hint_shows_once_on_the_first_3d_frame() {
    let Vm {
        lua,
        ticks,
        ops,
        shared,
        ..
    } = Vm::new();
    // No start hint: a_start_says_which_keys_open_help_and_the_commands_once.
    shared
        .scripted
        .store(true, std::sync::atomic::Ordering::Relaxed);
    lua.load(r#"require "plugin.turn_hint""#)
        .exec()
        .expect("load turn_hint");

    let area = Rect::new(0, 0, 80, 24);
    let theme = UiTheme::from_palette(&DARK);
    let hints = |view: View| {
        let mut buf = crate::test_support::Canvas::new(area);
        let frame = MapFrame {
            view3d: view.view3d,
            ..MapFrame::new(Vec::new(), 80, 24)
        };
        let mut sink = Overlays::default();
        ticks.dispatch(&mut MapApi::new(
            &mut buf.grid,
            area,
            &frame,
            &theme,
            None,
            &mut sink,
        ));
        ops.borrow_mut().drain(..).count()
    };
    assert_eq!(hints(flat(0.0)), 0);
    assert_eq!(hints(tilted(0.0)), 1);
    assert_eq!(hints(tilted(0.0)), 0);
    assert_eq!(ticks.len(), 0);
}

/// The compass's bottom-right corner, its text and which cells take the
/// needle's colour, at a spread of headings.
fn compass_corners() -> String {
    let mut out = String::new();
    for heading in [0.0, 7.3, 33.3, 90.0, 123.4, 181.0, 222.2, 271.7, 359.6] {
        let shot = draw(80, 24, flat(heading), None);
        out.push_str(&format!("{heading}\n"));
        for r in (1..8).rev() {
            let row: Vec<char> = last(&shot, r).chars().collect();
            let text: String = row[row.len() - 13..].iter().collect();
            let fg = &shot.fg[23 - r];
            let mask: String = fg[fg.len() - 13..]
                .iter()
                .map(|&c| {
                    if c == DARK.place_city.indexed() {
                        'n'
                    } else {
                        '.'
                    }
                })
                .collect();
            out.push_str(&format!("{text}|{mask}\n"));
        }
    }
    out
}

#[test]
fn the_compass_is_drawn_as_before() {
    let got = compass_corners();
    assert_eq!(got, include_str!("testdata/compass_corners.txt"), "\n{got}");
}

#[test]
fn a_held_compass_stays_away_and_comes_back_once_no_one_holds_it() {
    let Vm { lua, ticks, .. } = Vm::new();
    lua.load(
        r#"
        require "plugin.compass"
        holding, boom = true, false
        ttymap.on_tick(function()
            if boom then error("the holder broke") end
            if holding then require("ttymap.chrome").hold("compass") end
        end)
        "#,
    )
    .exec()
    .expect("load");
    let shown = || last(&dispatch(&ticks, 80, 24, flat(0.0), None), 1).contains('°');
    shown();
    assert!(!shown() && !shown(), "held");
    lua.load("holding = false").exec().unwrap();
    shown();
    assert!(shown(), "back the second frame without a hold");
    lua.load("holding = true").exec().unwrap();
    shown();
    assert!(!shown());
    lua.load("boom = true").exec().unwrap();
    shown();
    assert!(shown(), "back when the holder fails before it holds");
}

#[test]
fn the_compass_stays_away_in_3d() {
    let shot = draw(80, 24, tilted(30.0), None);
    for r in 1..9 {
        assert!(!last(&shot, r).contains(['N', '°']), "{}", last(&shot, r));
    }
}

/// The chrome and the minimap, after `init`.
fn with_minimap(init: &str) -> Vm {
    let vm = Vm::new();
    vm.exec(
        r#"
        require "plugin.attribution"
        require "plugin.scalebar"
        require "plugin.compass"
        ttymap.register_palette_command = function(spec) minimap_command = spec end
        minimap = require "plugin.minimap"
        "#,
    );
    vm.exec(init);
    vm
}

/// The top left of the minimap's frame on an 80 x 24 map: two rows
/// above the last, 15 rows tall.
const TOP: usize = 24 - 2 - 15;

fn minimap_shown(shot: &Shot) -> bool {
    shot.rows[TOP].starts_with('╭')
}

#[test]
fn the_minimap_shows_in_3d_and_never_on_the_flat_map() {
    let vm = with_minimap("");
    let shot = dispatch(&vm.ticks, 80, 24, tilted(0.0), Some("© OSM"));
    let inset = shot.inset.expect("asked in 3D");
    assert_eq!((inset.zoom, inset.cols, inset.rows), (9.0, 31, 13));
    assert!(minimap_shown(&shot), "{:#?}", shot.rows);
    assert!(shot.rows[TOP + 14].starts_with('╰'), "{:#?}", shot.rows);
    assert_eq!(
        shot.rows[TOP].chars().nth(16),
        Some('N'),
        "north up facing north"
    );
    assert!(
        last(&shot, 0).starts_with("© OSM"),
        "the attribution stays clear"
    );
    assert!(
        last(&shot, 1).trim().is_empty(),
        "the line bottom left stays clear"
    );

    let shot = dispatch(&vm.ticks, 80, 24, flat(0.0), None);
    assert!(shot.inset.is_none());
    assert!(!minimap_shown(&shot));
    assert!(last(&shot, 1).contains('°'), "the compass instead");
}

#[test]
fn the_minimap_s_n_takes_the_compass_needle_color() {
    let n = |shot: &Shot| {
        assert_eq!(shot.rows[TOP].chars().nth(16), Some('N'));
        shot.fg[TOP][16]
    };
    let vm = with_minimap("");
    let shot = dispatch(&vm.ticks, 80, 24, tilted(0.0), None);
    assert_eq!(n(&shot), DARK.place_city.indexed());
    vm.exec(r#"require("plugin.compass").needle = 9"#);
    let shot = dispatch(&vm.ticks, 80, 24, tilted(0.0), None);
    assert_eq!(n(&shot), 9);
}

#[test]
fn m_shows_and_hides_the_minimap() {
    let vm = with_minimap("");
    vm.exec(r#"assert(minimap_command.key == "M", minimap_command.key)"#);
    let shown = || {
        let shot = dispatch(&vm.ticks, 80, 24, tilted(0.0), None);
        assert_eq!(shot.inset.is_some(), minimap_shown(&shot));
        minimap_shown(&shot)
    };
    assert!(shown());
    vm.exec("minimap_command.invoke()");
    assert!(!shown());
    vm.exec("minimap_command.invoke()");
    assert!(shown());

    dispatch(&vm.ticks, 80, 24, flat(0.0), None);
    vm.exec("minimap_command.invoke()");
    assert!(shown(), "M does nothing on the flat map");
}

#[test]
fn the_minimap_option_starts_it_hidden() {
    let vm = with_minimap("minimap.setup({ shown = false })");
    assert!(
        dispatch(&vm.ticks, 80, 24, tilted(0.0), None)
            .inset
            .is_none()
    );
    vm.exec("minimap_command.invoke()");
    assert!(
        dispatch(&vm.ticks, 80, 24, tilted(0.0), None)
            .inset
            .is_some()
    );
    vm.exec(
        r#"
        minimap.setup({})
        local ok, err = pcall(minimap.setup, { minimap = false })
        assert(not ok and err == "unknown option minimap; the options: shown", err)
        "#,
    );
    assert!(
        dispatch(&vm.ticks, 80, 24, tilted(0.0), None)
            .inset
            .is_some()
    );
}

#[test]
fn the_minimap_follows_the_camera_s_eye_when_nothing_flies() {
    let vm = with_minimap("ttymap.on_tick(function(frame) eye = frame:eye() end)");
    let shot = dispatch(&vm.ticks, 80, 24, tilted(30.0), None);
    let inset = shot.inset.expect("asked");
    let (lon, lat): (f64, f64) = vm.lua.load("return eye.lon, eye.lat").eval().unwrap();
    assert_eq!((inset.center.lon, inset.center.lat), (lon, lat));
    assert!(lat < 52.5 - 1e-4, "the eye, south of the pivot: {lat}");
    assert_eq!(inset.heading, 30.0, "the camera's heading up");
    assert_eq!(shot.rows[TOP + 7].chars().nth(16), Some('●'));
    assert!(shot.reversed[TOP + 7][16], "inverted, as the aircraft's");
}

#[test]
fn the_minimap_follows_the_aircraft_while_one_flies() {
    let vm = with_minimap(
        r#"
        package.loaded["plugin.tps"] = {
            current = function() return { lon = 139.7, lat = 35.6, heading = 200 } end,
        }
        "#,
    );
    let shot = dispatch(&vm.ticks, 80, 24, tilted(30.0), None);
    let inset = shot.inset.expect("asked");
    assert_eq!(
        (inset.center.lon, inset.center.lat, inset.heading),
        (139.7, 35.6, 200.0)
    );
    assert_eq!(shot.rows[TOP + 7].chars().nth(16), Some('▲'));
    assert!(shot.reversed[TOP + 7][16]);
    vm.exec(r#"package.loaded["plugin.tps"].current = function() return nil end"#);
    let inset = dispatch(&vm.ticks, 80, 24, tilted(30.0), None)
        .inset
        .expect("asked");
    assert_eq!(inset.heading, 30.0, "the camera's again once it lands");
}

/// The notifications of the first three flat frames of a ttymap over
/// `data` (None: no data directory), started by a script when
/// `scripted`, with `help` and `turn_hint` loaded and then `init` run.
fn start_hints(data: Option<&std::path::Path>, scripted: bool, init: &str) -> Vec<String> {
    use ttymap_shared::event::Event;
    use ttymap_tui::compositor::op::Op;
    let dirs = data.map(crate::test_support::app_dirs);
    let Vm {
        lua,
        ticks,
        ops,
        shared,
        ..
    } = Vm::with_dirs(dirs.as_ref());
    lua.load(
        r#"
        require "plugin.help"
        require "plugin.turn_hint"
        "#,
    )
    .exec()
    .expect("load help and turn_hint");
    lua.load(init).exec().expect("init");
    shared
        .scripted
        .store(scripted, std::sync::atomic::Ordering::Relaxed);

    let area = Rect::new(0, 0, 80, 24);
    let theme = UiTheme::from_palette(&DARK);
    let mut said = Vec::new();
    for _ in 0..3 {
        let mut buf = crate::test_support::Canvas::new(area);
        let frame = MapFrame::new(Vec::new(), 80, 24);
        let mut sink = Overlays::default();
        ticks.dispatch(&mut MapApi::new(
            &mut buf.grid,
            area,
            &frame,
            &theme,
            None,
            &mut sink,
        ));
        said.extend(ops.borrow_mut().drain(..).filter_map(|op| match op {
            Op::Publish(Event::Notify { message, .. }) => Some(message),
            _ => None,
        }));
    }
    said
}

#[test]
fn a_start_says_which_keys_open_help_and_the_commands_once() {
    assert_eq!(start_hints(None, false, ""), ["? help · : commands"]);
}

#[test]
fn the_start_hint_names_the_key_help_is_bound_to() {
    let rebound = r#"
        ttymap.keymap.list = function()
            return { { id = "help", keys = { "H", "F1" }, label = "Toggle help", builtin = false } }
        end"#;
    assert_eq!(start_hints(None, false, rebound), ["H help · : commands"]);
    let unbound = r#"
        ttymap.keymap.list = function()
            return { { id = "help", keys = {}, label = "Toggle help", builtin = false } }
        end"#;
    assert_eq!(start_hints(None, false, unbound), [": commands"]);
}

#[test]
fn a_scripted_start_has_no_hint() {
    assert!(start_hints(None, true, "").is_empty());
}

#[test]
fn the_start_hint_stops_once_help_has_been_opened() {
    let tmp = crate::test_support::temp_dir("start-hint");
    let data = tmp.path();
    assert_eq!(start_hints(Some(data), false, ""), ["? help · : commands"]);
    assert_eq!(start_hints(Some(data), false, ""), ["? help · : commands"]);

    let dirs = crate::test_support::app_dirs(data);
    let vm = Vm::with_dirs(Some(&dirs));
    vm.exec(
        r#"
        ttymap.window.open = function() return { close = function() end } end
        ttymap.register_palette_command = function(spec) toggle = spec.invoke end
        require "plugin.help"
        toggle()
        "#,
    );
    assert!(start_hints(Some(data), false, "").is_empty());
}

/// `init` for [`start_hints`]: ttymap at 9.9.0 with lines for it, help
/// opened before when `opened`, and `seen` the version kept (None: none).
fn at_9_9_0(opened: bool, seen: Option<&str>) -> String {
    let seen = seen.map_or(String::new(), |v| {
        format!(r#"ttymap.storage.open("whats_new"):set("seen", "{v}")"#)
    });
    format!(
        r#"
        ttymap.version = "9.9.0"
        require("ttymap.whats_new").lines["9.9.0"] = {{ {{ "Something new", "Why" }} }}
        if {opened} then ttymap.storage.open("help"):set("opened", true) end
        {seen}
        "#
    )
}

const NOTICE: &str = "ttymap 9.9.0: press ? for what's new";

#[test]
fn a_first_install_keeps_the_version_and_says_only_the_start_hint() {
    let tmp = crate::test_support::temp_dir("whats-new-first");
    let data = tmp.path();
    assert_eq!(
        start_hints(Some(data), false, &at_9_9_0(false, None)),
        ["? help · : commands"]
    );
    // Help opened since: this version was seen at the install.
    let opened = r#"
        ttymap.version = "9.9.0"
        require("ttymap.whats_new").lines["9.9.0"] = { { "Something new", "Why" } }
        ttymap.storage.open("help"):set("opened", true)
        "#;
    assert!(start_hints(Some(data), false, opened).is_empty());
}

#[test]
fn an_update_from_before_the_notice_says_what_is_new_once() {
    let tmp = crate::test_support::temp_dir("whats-new-before");
    let data = tmp.path();
    assert_eq!(
        start_hints(Some(data), false, &at_9_9_0(true, None)),
        [NOTICE]
    );
    let again = r#"
        ttymap.version = "9.9.0"
        require("ttymap.whats_new").lines["9.9.0"] = { { "Something new", "Why" } }
        "#;
    assert!(start_hints(Some(data), false, again).is_empty());
}

#[test]
fn an_update_from_an_older_version_says_what_is_new() {
    for older in ["9.8.3", "9.8.10", "8.99.0"] {
        let tmp = crate::test_support::temp_dir(&format!("whats-new-older-{older}"));
        let data = tmp.path();
        assert_eq!(
            start_hints(Some(data), false, &at_9_9_0(true, Some(older))),
            [NOTICE],
            "{older}"
        );
    }
}

#[test]
fn the_same_or_a_newer_version_says_nothing_new() {
    for seen in ["9.9.0", "9.10.0", "10.0.0"] {
        let tmp = crate::test_support::temp_dir(&format!("whats-new-same-{seen}"));
        let data = tmp.path();
        assert!(
            start_hints(Some(data), false, &at_9_9_0(true, Some(seen))).is_empty(),
            "{seen}"
        );
    }
}

#[test]
fn a_scripted_start_neither_says_nor_keeps_what_is_new() {
    let tmp = crate::test_support::temp_dir("whats-new-scripted");
    let data = tmp.path();
    assert!(start_hints(Some(data), true, &at_9_9_0(true, Some("9.8.0"))).is_empty());
    assert_eq!(
        start_hints(Some(data), false, &at_9_9_0(true, None)),
        [NOTICE]
    );
}

#[test]
fn a_version_without_lines_says_nothing_new() {
    let tmp = crate::test_support::temp_dir("whats-new-no-lines");
    let data = tmp.path();
    let init = r#"
        ttymap.version = "9.9.1"
        require("ttymap.whats_new").lines["9.8.0"] = { { "Something old", "Why" } }
        ttymap.storage.open("help"):set("opened", true)
        ttymap.storage.open("whats_new"):set("seen", "9.8.0")
        "#;
    assert!(start_hints(Some(data), false, init).is_empty());
}

#[test]
fn the_start_hint_goes_first_and_the_notice_waits() {
    let tmp = crate::test_support::temp_dir("whats-new-waits");
    let data = tmp.path();
    assert_eq!(
        start_hints(Some(data), false, &at_9_9_0(false, Some("9.8.0"))),
        ["? help · : commands"]
    );
    assert_eq!(
        start_hints(Some(data), false, &at_9_9_0(true, None)),
        [NOTICE]
    );
}

#[test]
fn the_notice_names_the_key_help_is_bound_to() {
    let tmp = crate::test_support::temp_dir("whats-new-key");
    let data = tmp.path();
    let init = at_9_9_0(true, Some("9.8.0"))
        + r#"
        ttymap.keymap.list = function()
            return { { id = "help", keys = { "H" }, label = "Toggle help", builtin = false } }
        end"#;
    assert_eq!(
        start_hints(Some(data), false, &init),
        ["ttymap 9.9.0: press H for what's new"]
    );
}

#[test]
fn the_notice_can_be_turned_off() {
    let tmp = crate::test_support::temp_dir("whats-new-off");
    let data = tmp.path();
    let init = at_9_9_0(true, Some("9.8.0"))
        + r#"require("plugin.turn_hint").setup({ whats_new = false })"#;
    assert!(start_hints(Some(data), false, &init).is_empty());
}

/// Each new minor version comes with lines to say what is new in it.
#[test]
fn a_new_minor_version_has_lines_for_what_is_new() {
    let version = env!("CARGO_PKG_VERSION");
    if !version.ends_with(".0") {
        return;
    }
    let vm = Vm::new();
    let items: Option<Vec<Vec<String>>> = vm
        .lua
        .load(format!(
            r#"return require("ttymap.whats_new").lines["{version}"]"#
        ))
        .eval()
        .expect("read ttymap.whats_new");
    let items = items.unwrap_or_default();
    assert!(
        (3..=5).contains(&items.len()),
        "write three to five items for {version} in runtime/lua/ttymap/whats_new.lua"
    );
    for item in &items {
        assert!(
            item.len() == 2 && item.iter().all(|s| !s.is_empty()),
            "give {item:?} of {version} an item and a line explaining it"
        );
    }
}

/// `init` for [`start_hints`]: ttymap at `version`, help opened before,
/// `seen` kept, and lines for each of `lines`.
fn at(version: &str, seen: &str, lines: &[&str]) -> String {
    let mut init = format!(
        r#"
        ttymap.version = "{version}"
        ttymap.storage.open("help"):set("opened", true)
        ttymap.storage.open("whats_new"):set("seen", "{seen}")
        "#
    );
    for v in lines {
        init += &format!(
            r#"require("ttymap.whats_new").lines["{v}"] = {{ {{ "New in {v}", "Why" }} }}
"#
        );
    }
    init
}

#[test]
fn a_patch_version_says_what_is_new_in_its_minor_to_one_who_missed_it() {
    let tmp = crate::test_support::temp_dir("whats-new-skip-minor");
    let data = tmp.path();
    assert_eq!(
        start_hints(
            Some(data),
            false,
            &at("0.18.1", "0.17.0", &["0.17.0", "0.18.0"])
        ),
        ["ttymap 0.18.1: press ? for what's new"]
    );
}

#[test]
fn a_patch_version_says_nothing_to_one_who_saw_its_minor() {
    let tmp = crate::test_support::temp_dir("whats-new-patch");
    let data = tmp.path();
    assert!(start_hints(Some(data), false, &at("0.18.1", "0.18.0", &["0.18.0"])).is_empty());
    let tmp = crate::test_support::temp_dir("whats-new-patch-own");
    let data = tmp.path();
    assert_eq!(
        start_hints(
            Some(data),
            false,
            &at("0.18.1", "0.18.0", &["0.18.0", "0.18.1"])
        ),
        ["ttymap 0.18.1: press ? for what's new"]
    );
}

#[test]
fn without_a_key_for_help_the_notice_says_what_is_new_is_in_it() {
    let tmp = crate::test_support::temp_dir("whats-new-unbound");
    let data = tmp.path();
    let init = at_9_9_0(true, Some("9.8.0"))
        + r#"
        ttymap.keymap.list = function()
            return { { id = "help", keys = {}, label = "Toggle help", builtin = false } }
        end"#;
    assert_eq!(
        start_hints(Some(data), false, &init),
        ["ttymap 9.9.0: what's new is in the help"]
    );
}
