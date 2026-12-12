//! Whole 3D frames from fixture tiles, compared with the files in
//! `tests/golden/`. `UPDATE_GOLDEN=1` rewrites them.

use std::sync::Arc;

use super::View3dRenderer;
use super::look::Colors;
use super::scene::Way;
use crate::geo::LonLat;
use crate::map::render::frame::MapFrame;
use crate::map::render::renderer::Renderer;
use crate::map::styler::{Schema, Styler};
use crate::map::tile::TileKey;
use crate::map::tile::decode;
use crate::map::{View3d, Viewport};
use crate::theme::{ColorOverrides, ThemeId};

const COLS: usize = 100;
const ROWS: usize = 30;

struct Fixture {
    name: &'static str,
    path: &'static str,
    key: TileKey,
    center: LonLat,
}

const SHINJUKU: Fixture = Fixture {
    name: "shinjuku",
    path: concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/shinjuku-14-14549-6451.pbf"
    ),
    key: TileKey {
        z: 14,
        x: 14549,
        y: 6451,
    },
    center: LonLat {
        lon: 139.6917,
        lat: 35.6896,
    },
};

const TOKYO: Fixture = Fixture {
    name: "tokyo",
    path: concat!(env!("CARGO_MANIFEST_DIR"), "/benches/fixtures/z14.pbf"),
    key: TileKey {
        z: 14,
        x: 14552,
        y: 6451,
    },
    center: LonLat {
        lon: 139.7671,
        lat: 35.6812,
    },
};

fn frame(fixture: &Fixture, heading: f64, pitch: f64, styler: Styler) -> MapFrame {
    let bytes = std::fs::read(fixture.path).expect("fixture");
    let tile = decode::decode(&bytes);
    let (width, height) = (COLS * 2, ROWS * 4);
    let renderer = Renderer::new(Arc::new(styler), "en".to_string(), width, height);
    let vp = Viewport {
        center: fixture.center,
        zoom: 15.5,
        width,
        height,
        view3d: None,
    };
    let view = View3d { heading, pitch };
    let frame = View3dRenderer::new().draw(&vp, view, &renderer, |key, f| {
        if *key == fixture.key {
            f(&tile);
        }
    });
    assert_eq!(frame.view3d, Some(view));
    assert_eq!((frame.cols as usize, frame.rows as usize), (COLS, ROWS));
    frame
}

fn styler(theme: ThemeId, name: &str, color: u8) -> Styler {
    let mut colors = ColorOverrides::default();
    assert!(colors.set(name, color));
    Styler::with_colors(theme, &colors, Schema::OpenMapTiles)
}

fn check(fixture: &Fixture, heading: f64, pitch: f64) {
    let styler = Styler::new(ThemeId::Dark, Schema::OpenMapTiles);
    let got = frame(fixture, heading, pitch, styler).to_ansi();

    let path = format!(
        "{}/tests/golden/{}-{heading}-{pitch}.txt",
        env!("CARGO_MANIFEST_DIR"),
        fixture.name
    );
    if std::env::var_os("UPDATE_GOLDEN").is_some() {
        std::fs::write(&path, &got).expect("write golden");
        return;
    }
    let want = std::fs::read_to_string(&path).expect("golden file; run with UPDATE_GOLDEN=1");
    assert!(
        got == want,
        "{path} differs; run with UPDATE_GOLDEN=1 and review the diff"
    );
}

#[test]
fn shinjuku_heading_0_pitch_35() {
    check(&SHINJUKU, 0.0, 35.0);
}

#[test]
fn shinjuku_heading_120_pitch_50() {
    check(&SHINJUKU, 120.0, 50.0);
}

#[test]
fn tokyo_station_heading_0_pitch_35() {
    check(&TOKYO, 0.0, 35.0);
}

#[test]
fn tokyo_station_heading_120_pitch_50() {
    check(&TOKYO, 120.0, 50.0);
}

/// Cells drawn in `color`, by index.
fn colored(frame: &MapFrame, color: u8) -> Vec<usize> {
    let cells = frame.cells.iter().enumerate();
    cells
        .filter(|(_, c)| c.fg == color)
        .map(|(i, _)| i)
        .collect()
}

#[test]
fn the_users_water_color_paints_the_water() {
    let dark = Styler::new(ThemeId::Dark, Schema::OpenMapTiles);
    let water = dark.palette().water;
    let before = frame(&TOKYO, 0.0, 35.0, dark);
    let after = frame(&TOKYO, 0.0, 35.0, styler(ThemeId::Dark, "water", 9));
    assert!(!colored(&before, water).is_empty());
    assert_eq!(colored(&after, 9), colored(&before, water));
}

/// Whether the user's `name` color reaches Tokyo's frame as `drawn`,
/// the color the 3D view makes of it.
fn paints(name: &str, heading: f64, drawn: impl Fn(&Colors) -> u8) {
    let after = styler(ThemeId::Dark, name, 9);
    let want = drawn(&Colors::new(after.palette()));
    let before = frame(
        &TOKYO,
        heading,
        35.0,
        Styler::new(ThemeId::Dark, Schema::OpenMapTiles),
    );
    let after = frame(&TOKYO, heading, 35.0, after);
    assert!(colored(&before, want).is_empty(), "{name}");
    assert!(!colored(&after, want).is_empty(), "{name}");
}

#[test]
fn the_users_road_main_color_paints_the_main_roads() {
    paints("road_main", 0.0, |c| c.way(Way::Primary));
}

#[test]
fn the_users_road_street_color_paints_the_streets() {
    paints("road_street", 0.0, |c| c.way(Way::Street));
}

#[test]
fn the_users_wood_color_paints_the_woods() {
    paints("wood", 270.0, |c| c.wood);
}

#[test]
fn the_users_river_color_paints_the_rivers() {
    paints("river", 270.0, |c| c.way(Way::River));
}

#[test]
fn the_users_building_tall_color_paints_the_towers() {
    let before = frame(
        &SHINJUKU,
        0.0,
        35.0,
        Styler::new(ThemeId::Dark, Schema::OpenMapTiles),
    );
    let after = frame(
        &SHINJUKU,
        0.0,
        35.0,
        styler(ThemeId::Dark, "building_tall", 9),
    );
    assert!(colored(&before, 9).is_empty());
    assert!(!colored(&after, 9).is_empty());
}

#[test]
fn every_cell_lies_on_the_palette_background() {
    for theme in [ThemeId::Dark, ThemeId::Bright] {
        let styler = Styler::new(theme, Schema::OpenMapTiles);
        let bg = styler.palette().background;
        let f = frame(&SHINJUKU, 0.0, 35.0, styler);
        assert!(f.cells.iter().all(|c| c.bg == bg), "{theme:?}");
    }
    let f = frame(
        &SHINJUKU,
        0.0,
        35.0,
        styler(ThemeId::Bright, "background", 100),
    );
    assert!(f.cells.iter().all(|c| c.bg == 100));
}

#[test]
fn the_users_label_color_reaches_the_labels() {
    let lifted = crate::theme::palette::mix(9, ThemeId::Dark.palette().fg, 0.5);
    let before = frame(
        &SHINJUKU,
        0.0,
        35.0,
        Styler::new(ThemeId::Dark, Schema::OpenMapTiles),
    );
    let after = frame(
        &SHINJUKU,
        0.0,
        35.0,
        styler(ThemeId::Dark, "label_place", 9),
    );
    assert!(colored(&before, lifted).is_empty());
    assert!(!colored(&after, lifted).is_empty());
}

#[test]
fn small_canvases_draw_without_panicking() {
    let bytes = std::fs::read(SHINJUKU.path).expect("fixture");
    let tile = decode::decode(&bytes);
    let styler = Arc::new(Styler::new(ThemeId::Dark, Schema::OpenMapTiles));
    let mut view3d = View3dRenderer::new();
    for cols in 1..=30u16 {
        for rows in 1..=10u16 {
            let (width, height) = crate::map::render::canvas_size(cols, rows);
            let renderer = Renderer::new(styler.clone(), "en".to_string(), width, height);
            for zoom in [0.0, 14.0, 18.0] {
                let vp = Viewport {
                    center: SHINJUKU.center,
                    zoom,
                    width,
                    height,
                    view3d: None,
                };
                for (heading, pitch) in [(0.0, 12.0), (137.0, 35.0), (0.0, 80.0), (137.0, 90.0)] {
                    let view = View3d { heading, pitch };
                    let frame = view3d.draw(&vp, view, &renderer, |key, f| {
                        if *key == SHINJUKU.key {
                            f(&tile);
                        }
                    });
                    assert_eq!(
                        (frame.cols as usize, frame.rows as usize),
                        (width / 2, height / 4),
                        "{cols}x{rows} zoom {zoom} pitch {pitch} heading {heading}"
                    );
                }
            }
        }
    }
}
