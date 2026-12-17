//! The chrome — `scalebar`, `compass` and `turn_hint` — drawn over a
//! real `MapApi`, flat and in 3D, at different map sizes.

use ratatui::{buffer::Buffer, layout::Rect};
use ttymap_engine::geo::LonLat;
use ttymap_engine::map::View3d;
use ttymap_engine::map::render::frame::MapFrame;
use ttymap_engine::map::render::overlay::Overlays;
use ttymap_tui::theme::{DARK, UiTheme};

use crate::map_api::MapApi;
use crate::test_support::Vm;

struct Shot {
    rows: Vec<String>,
    /// The xterm colour of each cell.
    fg: Vec<Vec<u8>>,
}

fn draw(w: u16, h: u16, view3d: Option<View3d>, credits: Option<&str>) -> Shot {
    draw_after(w, h, view3d, credits, "")
}

/// [`draw`], running `init` after the chrome loads.
fn draw_after(w: u16, h: u16, view3d: Option<View3d>, credits: Option<&str>, init: &str) -> Shot {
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
    dispatch(&ticks, w, h, view3d, credits)
}

/// One frame of the chrome on `ticks`, `w` x `h` cells.
fn dispatch(
    ticks: &crate::tick::TickRegistry,
    w: u16,
    h: u16,
    view3d: Option<View3d>,
    credits: Option<&str>,
) -> Shot {
    let area = Rect::new(0, 0, w, h);
    let mut buf = Buffer::empty(area);
    let frame = MapFrame {
        center: LonLat {
            lon: 13.4,
            lat: 52.5,
        },
        zoom: 14.0,
        heading: view3d.map_or(0.0, |v| v.heading),
        view3d,
        credits: credits.map(str::to_string),
        ..MapFrame::new(Vec::new(), w, h)
    };
    let theme = UiTheme::from_palette(&DARK);
    let mut sink = Overlays::default();
    ticks.dispatch(&mut MapApi::new(
        &mut buf, area, &frame, &theme, None, &mut sink,
    ));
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
    }
}

fn last(shot: &Shot, rows_up: usize) -> &str {
    &shot.rows[shot.rows.len() - 1 - rows_up]
}

fn tilted(heading: f64) -> Option<View3d> {
    Some(View3d {
        heading,
        pitch: 35.0,
        alt: None,
    })
}

#[test]
fn the_scale_bar_has_the_last_row_flat_and_in_3d() {
    let flat = draw(200, 60, None, None);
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
        None,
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
    let shot = draw(80, 24, None, Some(&long));
    assert!(last(&shot, 0).starts_with(&long));
    assert!(!last(&shot, 0).contains('├'), "{}", last(&shot, 0));
    let shot = draw(80, 24, None, Some("© OSM"));
    assert!(last(&shot, 0).contains('├'), "{}", last(&shot, 0));
}

#[test]
fn the_compass_sits_above_the_scale_bar() {
    for view in [None, tilted(0.0)] {
        let shot = draw(80, 24, view, None);
        assert_eq!(last(&shot, 1).trim(), "N    0°", "{view:?}");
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
        None,
        None,
        r#"require("plugin.compass").needle = 9"#,
    );
    assert!(count(&shot, 9) >= 3);
    assert_eq!(count(&shot, DARK.place_city.indexed()), 0);
}

#[test]
fn the_compass_names_the_heading() {
    let shot = draw(80, 24, tilted(30.0), None);
    assert_eq!(last(&shot, 1).trim(), "NE  30°");
    let shot = draw(80, 24, tilted(-90.0), None);
    assert_eq!(last(&shot, 1).trim(), "W  270°");
}

#[test]
fn the_compass_turns_its_needle() {
    let rows = |heading| {
        let shot = draw(80, 24, tilted(heading), None);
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
    let shot = draw(80, 19, None, None);
    assert!(last(&shot, 1).trim().is_empty(), "{}", last(&shot, 1));
    assert!(last(&shot, 0).contains('├'), "the scale bar stays");
    let shot = draw(80, 20, None, None);
    assert!(last(&shot, 1).contains('°'));
}

#[test]
fn the_turn_hint_shows_once_on_the_first_3d_frame() {
    let Vm {
        lua, ticks, ops, ..
    } = Vm::new();
    lua.load(r#"require "plugin.turn_hint""#)
        .exec()
        .expect("load turn_hint");

    let area = Rect::new(0, 0, 80, 24);
    let theme = UiTheme::from_palette(&DARK);
    let hints = |view3d: Option<View3d>| {
        let mut buf = Buffer::empty(area);
        let frame = MapFrame {
            view3d,
            ..MapFrame::new(Vec::new(), 80, 24)
        };
        let mut sink = Overlays::default();
        ticks.dispatch(&mut MapApi::new(
            &mut buf, area, &frame, &theme, None, &mut sink,
        ));
        ops.borrow_mut().drain(..).count()
    };
    assert_eq!(hints(None), 0);
    assert_eq!(hints(tilted(0.0)), 1);
    assert_eq!(hints(tilted(0.0)), 0);
    assert_eq!(ticks.len(), 0);
}

/// The compass's bottom-right corner, its text and which cells take the
/// needle's colour, at a spread of headings.
fn compass_corners() -> String {
    let mut out = String::new();
    for heading in [0.0, 7.3, 33.3, 90.0, 123.4, 181.0, 222.2, 271.7, 359.6] {
        let shot = draw(80, 24, tilted(heading), None);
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
    let shown = || last(&dispatch(&ticks, 80, 24, None, None), 1).contains('°');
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
