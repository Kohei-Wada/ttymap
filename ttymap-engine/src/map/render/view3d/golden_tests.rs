//! Whole 3D frames from fixture tiles, compared with the files in
//! `tests/golden/`. `UPDATE_GOLDEN=1` rewrites them.

use std::sync::Arc;

use super::camera::{Camera, tile_zoom};
use super::look::Colors;
use super::roads::way_end;
use super::scene::Way;
use super::{FrameRequest, SkyLook, View3dRenderer};
use crate::config::{Sky, SkyTime, Weather};
use crate::geo::LonLat;
use crate::map::render::frame::{MapCell, MapFrame};
use crate::map::render::objects::{Model, Object, ObjectOp, Objects, Pose};
use crate::map::render::overlay::{Overlays, UserMark, UserPolyline};
use crate::map::render::renderer::Renderer;
use crate::map::styler::{Schema, Styler};
use crate::map::terrain::grid::Grid;
use crate::map::tile::TileKey;
use crate::map::tile::decode;
use crate::map::{View3d, Viewport};
use crate::theme::{Color, ColorOverrides, Indexed, ThemeId};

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

/// One frame to take; `..Shot::default()` fills in Shinjuku at zoom
/// 15.5 from heading 0, pitch 35, dark, with no terrain, marks or models.
struct Shot<'a> {
    fixture: &'a Fixture,
    zoom: f64,
    view: View3d,
    styler: Styler,
    /// The terrain stands at `ground(x, y)` metres, `x` and `y` in tiles
    /// at the fixture's zoom.
    ground: Option<&'a dyn Fn(f64, f64) -> f32>,
    overlays: &'a Overlays,
    objects: &'a Objects,
    /// Hands out every tile but the fixture's.
    others: Option<&'a dyn Fn(&TileKey) -> decode::DecodedTile>,
    /// Columns and rows of cells.
    size: (usize, usize),
}

static NO_OVERLAYS: Overlays = Overlays {
    lines: Vec::new(),
    marks: Vec::new(),
    inset: None,
};
static NO_OBJECTS: std::sync::LazyLock<Objects> = std::sync::LazyLock::new(Objects::default);

impl Default for Shot<'_> {
    fn default() -> Self {
        Shot {
            fixture: &SHINJUKU,
            zoom: 15.5,
            view: look(0.0, 35.0),
            styler: Styler::new(ThemeId::Dark, Schema::OpenMapTiles),
            ground: None,
            overlays: &NO_OVERLAYS,
            objects: &NO_OBJECTS,
            others: None,
            size: (COLS, ROWS),
        }
    }
}

/// The view from `heading` and `pitch` around the ground at the center.
fn look(heading: f64, pitch: f64) -> View3d {
    View3d {
        heading,
        pitch,
        ..View3d::default()
    }
}

impl Shot<'_> {
    fn take(self) -> MapFrame {
        self.take_by(&mut View3dRenderer::new())
    }

    fn take_by(self, r: &mut View3dRenderer) -> MapFrame {
        let Shot {
            fixture,
            zoom,
            view,
            styler,
            ground,
            overlays,
            objects,
            others,
            size: (cols, rows),
        } = self;
        let bytes = std::fs::read(fixture.path).expect("fixture");
        let tile = decode::decode(&bytes);
        let (width, height) = (cols * 2, rows * 4);
        let renderer = Renderer::new(Arc::new(styler), "en".to_string(), width, height);
        let vp = Viewport {
            aspect: 1.0,
            center: fixture.center,
            zoom,
            width,
            height,
            heading: 0.0,
            view3d: None,
            hold: None,
        };
        let frame = r.draw(
            &FrameRequest {
                vp: &vp,
                view,
                renderer: &renderer,
                overlays,
                objects,
                time: 0.0,
            },
            |key, f| {
                if *key == fixture.key {
                    f(&tile);
                } else if let Some(others) = others {
                    f(&others(key));
                }
            },
            None,
            ground
                .map(|ground| {
                    Box::new(move |key: &TileKey| {
                        // Far terrain asks for coarser tiles.
                        let s = (f64::from(fixture.key.z) - f64::from(key.z)).exp2();
                        let (x, y) = (f64::from(key.x) * s, f64::from(key.y) * s);
                        Some(Grid::from_fn(|[u, v]| {
                            ground(x + f64::from(u) * s, y + f64::from(v) * s)
                        }))
                    }) as Box<dyn FnMut(&TileKey) -> Option<Grid>>
                })
                .as_mut()
                .map(|b| b.as_mut() as super::GridSource<'_>),
        );
        assert_eq!(frame.view3d, Some(view));
        assert_eq!((frame.cols as usize, frame.rows as usize), (cols, rows));
        frame
    }
}

fn styler(theme: ThemeId, name: &str, color: u8) -> Styler {
    let mut colors = ColorOverrides::default();
    assert!(colors.set(name, Indexed(color)));
    Styler::with_colors(theme, &colors, Schema::OpenMapTiles)
}

fn check(fixture: &Fixture, heading: f64, pitch: f64) {
    check_with(fixture, heading, pitch, "", &NO_OVERLAYS);
}

fn check_with(fixture: &Fixture, heading: f64, pitch: f64, suffix: &str, overlays: &Overlays) {
    let got = Shot {
        fixture,
        view: look(heading, pitch),
        overlays,
        ..Shot::default()
    }
    .take()
    .to_ansi();
    compare(&format!("{}{suffix}-{heading}-{pitch}", fixture.name), &got);
}

fn compare(name: &str, got: &str) {
    let path = format!("{}/tests/golden/{name}.txt", env!("CARGO_MANIFEST_DIR"));
    if std::env::var_os("UPDATE_GOLDEN").is_some() {
        std::fs::write(&path, got).expect("write golden");
        return;
    }
    let want = std::fs::read_to_string(&path).expect("golden file; run with UPDATE_GOLDEN=1");
    assert!(
        got == want,
        "{path} differs; run with UPDATE_GOLDEN=1 and review the diff\n{}",
        differences(&want, got)
    );
}

/// How many differing cells [`differences`] lists before it only counts.
const SHOWN: usize = 40;

/// Each differing cell of two frames' ANSI: its row, column, and the
/// cell wanted and got.
fn differences(want: &str, got: &str) -> String {
    let (want, got) = (cells(want), cells(got));
    let mut lines = Vec::new();
    for row in 0..want.len().max(got.len()) {
        let (w, g) = (want.get(row), got.get(row));
        for col in 0..w.map_or(0, Vec::len).max(g.map_or(0, Vec::len)) {
            let (w, g) = (w.and_then(|r| r.get(col)), g.and_then(|r| r.get(col)));
            if w != g {
                let show = |c: Option<&String>| c.map_or("-".to_string(), String::clone);
                lines.push(format!("{row:>3} {col:>3}  {:<16} {}", show(w), show(g)));
            }
        }
    }
    let mut out = format!(
        "{} cells differ\nrow col  want             got",
        lines.len()
    );
    for line in lines.iter().take(SHOWN) {
        out += &format!("\n{line}");
    }
    if lines.len() > SHOWN {
        out += &format!("\n... and {} more", lines.len() - SHOWN);
    }
    out
}

/// The rows of [`MapFrame::to_ansi`]'s text, each cell as its
/// character and its colors.
fn cells(ansi: &str) -> Vec<Vec<String>> {
    let color = |code: &str| match code.split_once(';') {
        Some(("2", rgb)) => {
            let rgb: Vec<u8> = rgb.split(';').map(|c| c.parse().unwrap()).collect();
            format!("#{:02x}{:02x}{:02x}", rgb[0], rgb[1], rgb[2])
        }
        _ => code.trim_start_matches("5;").to_string(),
    };
    ansi.lines()
        .map(|mut line| {
            let (mut fg, mut bg) = (String::new(), String::new());
            let mut row = Vec::new();
            while let Some(ch) = line.chars().next() {
                if let Some(sgr) = line.strip_prefix("\x1b[") {
                    let (code, rest) = sgr.split_once('m').expect("an SGR ends in m");
                    if let Some(c) = code.strip_prefix("38;") {
                        fg = color(c);
                    } else if let Some(c) = code.strip_prefix("48;") {
                        bg = color(c);
                    }
                    line = rest;
                } else {
                    row.push(format!("{ch:?} {fg}/{bg}"));
                    line = &line[ch.len_utf8()..];
                }
            }
            row
        })
        .collect()
}

#[test]
fn a_golden_that_differs_says_which_cells() {
    let frame = |cells: &[(char, u8)]| {
        let cells = cells
            .iter()
            .map(|&(ch, fg)| MapCell {
                ch,
                fg: Indexed(fg),
                bg: Color::Rgb([0, 0, 255]),
            })
            .collect();
        MapFrame::new(cells, 2, 2).to_ansi()
    };
    let want = frame(&[('a', 1), ('b', 1), ('c', 1), ('d', 1)]);
    let got = frame(&[('a', 1), ('x', 1), ('c', 1), ('d', 2)]);
    assert_eq!(
        differences(&want, &got),
        "2 cells differ\n\
         row col  want             got\n  \
           0   1  'b' 1/#0000ff    'x' 1/#0000ff\n  \
           1   1  'd' 1/#0000ff    'd' 2/#0000ff"
    );
    let many = frame(&[('x', 1); 4]).repeat(SHOWN);
    let lines = differences(&frame(&[('a', 1); 4]).repeat(SHOWN), &many);
    assert!(lines.starts_with(&format!("{} cells differ\n", 4 * SHOWN)));
    assert!(lines.ends_with(&format!("\n... and {} more", 3 * SHOWN)));
    assert_eq!(lines.lines().count(), 2 + SHOWN + 1);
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

#[test]
fn tokyo_station_toward_the_horizon() {
    check(&TOKYO, 250.0, 12.0);
}

/// What a plugin draws: points with labels on the ground and in the
/// air, a ground loop around the station and a line climbing from it.
fn plugin_marks() -> Overlays {
    let at = |dlon: f64, dlat: f64| LonLat {
        lon: SHINJUKU.center.lon + dlon,
        lat: SHINJUKU.center.lat + dlat,
    };
    let mark = |p: LonLat, alt: f32, text: &str, skip: u8| UserMark {
        at: p,
        alt,
        sea: false,
        text: text.to_string(),
        color: Indexed(201),
        skip,
    };
    let mut marks = Vec::new();
    for (p, alt, name) in [
        (at(0.0, 0.0), 0.0, "Shinjuku"),
        (at(-0.004, 0.003), 0.0, "都庁"),
        (at(0.003, 0.002), 150.0, "JA123A 150m"),
    ] {
        marks.push(mark(p, alt, "●", 0));
        marks.push(mark(p, alt, name, 1));
    }
    let around = [
        (-1.0, -1.0),
        (1.0, -1.0),
        (1.0, 1.0),
        (-1.0, 1.0),
        (-1.0, -1.0),
    ];
    let lines = vec![
        UserPolyline {
            coords: around.map(|(x, y)| at(x * 0.002, y * 0.002)).to_vec(),
            color: Indexed(51),
            alts: Vec::new(),
            halo: true,
        },
        UserPolyline {
            coords: vec![at(0.0, 0.0), at(0.003, 0.002)],
            color: Indexed(226),
            alts: vec![0.0, 150.0],
            halo: true,
        },
    ];
    Overlays {
        lines,
        marks,
        inset: None,
    }
}

#[test]
fn shinjuku_with_plugin_marks_heading_0_pitch_35() {
    check_with(&SHINJUKU, 0.0, 35.0, "-marks", &plugin_marks());
}

#[test]
fn shinjuku_with_plugin_marks_heading_120_pitch_50() {
    check_with(&SHINJUKU, 120.0, 50.0, "-marks", &plugin_marks());
}

/// Aircraft over Shinjuku, one long enough to cross many rows.
fn models() -> Objects {
    let mut objects = Objects::default();
    let ops = [(0.0, 0.0, 120.0, 30.0), (0.002, 0.001, 300.0, 200.0)]
        .into_iter()
        .enumerate()
        .map(|(id, (dlon, dlat, alt, scale))| ObjectOp::Put {
            id: id as u32,
            object: Object::Model(Model {
                pose: Pose {
                    at: LonLat {
                        lon: SHINJUKU.center.lon + dlon,
                        lat: SHINJUKU.center.lat + dlat,
                    },
                    alt,
                    sea: false,
                    heading: 40.0,
                    pitch: 10.0,
                    roll: -15.0,
                },
                segments: Arc::from([
                    [0.0, -2.0, 0.0, 0.0, 2.0, 0.0],
                    [-1.5, 0.0, 0.0, 1.5, 0.0, 0.0],
                    [0.0, -2.0, 0.0, 0.0, -2.0, 1.0],
                ]),
                scale,
                color: Indexed(202),
                faces: std::sync::Arc::from([]),
                face_colors: std::sync::Arc::from([]),
                unlit: false,
                shadow: false,
            }),
        });
    objects.apply(ops);
    objects
}

#[test]
fn a_frame_drawn_on_more_threads_is_the_same() {
    let objects = models();
    let overlays = plugin_marks();
    let hills = cone(&SHINJUKU, 900.0, 0.5, 0.6);
    for ground in [None, Some(&hills as &dyn Fn(f64, f64) -> f32)] {
        for view in [(15.5, 0.0, 35.0), (14.0, 120.0, 70.0), (16.0, 250.0, 12.0)] {
            let draw = |threads| {
                let mut r = View3dRenderer::with_threads(threads);
                let (zoom, heading, pitch) = view;
                let mut frame = || {
                    Shot {
                        zoom,
                        view: look(heading, pitch),
                        ground,
                        overlays: &overlays,
                        objects: &objects,
                        ..Shot::default()
                    }
                    .take_by(&mut r)
                    .to_ansi()
                };
                // Again, as the threads keep what they drew last.
                (frame(), frame())
            };
            let (one, again) = draw(1);
            assert_eq!(one, again, "{view:?}");
            assert!(one.contains("38;5;202"), "the models are drawn: {view:?}");
            for threads in [3, 16] {
                assert!(
                    draw(threads) == (one.clone(), one.clone()),
                    "{threads} threads, {view:?}"
                );
            }
        }
    }
}

#[test]
fn a_model_and_its_shadow_are_laid_out_once_a_frame_on_any_threads() {
    let mut objects = models();
    let shadowed = objects.models().map(|m| Model {
        shadow: true,
        ..m.clone()
    });
    let ops: Vec<_> = shadowed
        .enumerate()
        .map(|(id, m)| ObjectOp::Put {
            id: id as u32,
            object: Object::Model(m),
        })
        .collect();
    objects.apply(ops);
    for threads in [1, 2, 4, 16] {
        let mut r = View3dRenderer::with_threads(threads);
        for m in objects.models() {
            super::marks::tests::times_laid(m);
        }
        // The second frame is the same map, repainted from what the strips kept.
        for _ in 0..2 {
            Shot {
                objects: &objects,
                ..Shot::default()
            }
            .take_by(&mut r);
        }
        for m in objects.models() {
            assert_eq!(
                super::marks::tests::times_laid(m),
                (2, 2),
                "faces and lines laid out in two frames, {threads} threads"
            );
        }
    }
}

#[test]
fn no_label_is_placed_on_or_beside_a_model() {
    let objects = models();
    let draw = |objects: &Objects| {
        Shot {
            objects,
            ..Shot::default()
        }
        .take_by(&mut View3dRenderer::with_threads(2))
    };
    let (alone, with) = (draw(&Objects::default()), draw(&objects));
    let cols = usize::from(with.cols);
    let model: Vec<_> = colored(&with, Indexed(202))
        .into_iter()
        .map(|i| (i / cols, i % cols))
        .collect();
    assert!(!model.is_empty());
    for l in &with.labels {
        let (row, col) = (usize::from(l.row), usize::from(l.col));
        let end = col + l.text.chars().count() * 2;
        assert!(
            !model
                .iter()
                .any(|&(r, c)| r.abs_diff(row) <= 1 && c + 3 >= col && c < end + 3),
            "{} at {col},{row}",
            l.text
        );
    }
    assert!(with.labels.len() < alone.labels.len());
}

/// Cells drawn in `color`, by index.
fn colored(frame: &MapFrame, color: Color) -> Vec<usize> {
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
    let tokyo = |styler| {
        Shot {
            fixture: &TOKYO,
            styler,
            ..Shot::default()
        }
        .take()
    };
    let before = tokyo(dark);
    let after = tokyo(styler(ThemeId::Dark, "water", 9));
    assert!(!colored(&before, water).is_empty());
    assert_eq!(colored(&after, Indexed(9)), colored(&before, water));
}

/// Whether the user's `name` color reaches Tokyo's frame as `drawn`,
/// the color the 3D view makes of it.
fn paints(name: &str, heading: f64, drawn: impl Fn(&Colors) -> Color) {
    let after = styler(ThemeId::Dark, name, 9);
    let want = drawn(&Colors::new(&after.palette().in_3d(false)));
    let tokyo = |styler| {
        Shot {
            fixture: &TOKYO,
            view: look(heading, 35.0),
            styler,
            ..Shot::default()
        }
        .take()
    };
    let before = tokyo(Styler::new(ThemeId::Dark, Schema::OpenMapTiles));
    let after = tokyo(after);
    assert!(colored(&before, want).is_empty(), "{name}");
    assert!(!colored(&after, want).is_empty(), "{name}");
}

#[test]
fn the_users_road_main_color_paints_the_main_roads() {
    paints("road_main", 0.0, |c| c.way(Way::Main));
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
    let before = Shot::default().take();
    // On faces of the ground's color a tower's dots take it as it is.
    let mut colors = ColorOverrides::default();
    colors.set("building_tall", Indexed(9));
    colors.set("building_face", Indexed(234));
    let after = Shot {
        styler: Styler::with_colors(ThemeId::Dark, &colors, Schema::OpenMapTiles),
        ..Shot::default()
    }
    .take();
    assert!(colored(&before, Indexed(9)).is_empty());
    assert!(!colored(&after, Indexed(9)).is_empty());
}

#[test]
fn every_cell_lies_on_the_ground_or_a_face() {
    for theme in [ThemeId::Dark, ThemeId::Bright] {
        let styler = Styler::new(theme, Schema::OpenMapTiles);
        let p = styler.palette().in_3d(false);
        let f = Shot {
            styler,
            ..Shot::default()
        }
        .take();
        assert!(
            f.cells
                .iter()
                .all(|c| c.bg == p.ground || c.bg == p.building_face),
            "{theme:?}"
        );
        if theme == ThemeId::Bright {
            assert!(f.cells.iter().any(|c| c.bg == p.building_face));
        }
    }
    // A background of the user's own lies under the ground and the faces.
    let f = Shot {
        styler: styler(ThemeId::Bright, "background", 100),
        ..Shot::default()
    }
    .take();
    assert!(f.cells.iter().all(|c| c.bg == Indexed(100)));
}

#[test]
fn the_users_label_color_reaches_the_labels() {
    let lifted = crate::theme::palette::mix(Indexed(9), ThemeId::Dark.palette().fg, 0.5);
    let before = Shot::default().take();
    let after = Shot {
        styler: styler(ThemeId::Dark, "label_place", 9),
        ..Shot::default()
    }
    .take();
    assert!(colored(&before, lifted).is_empty());
    assert!(!colored(&after, lifted).is_empty());
}

#[test]
fn small_canvases_draw_without_panicking() {
    let bytes = std::fs::read(SHINJUKU.path).expect("fixture");
    let tile = decode::decode(&bytes);
    let styler = Arc::new(Styler::new(ThemeId::Dark, Schema::OpenMapTiles));
    let mut view3d = View3dRenderer::new();
    for cols in [1, 2, 3, 4, 7, 8, 16, 30u16] {
        for rows in [1, 2, 3, 4, 5, 9, 10u16] {
            let (width, height) = crate::map::render::canvas_size(cols, rows);
            let renderer = Renderer::new(styler.clone(), "en".to_string(), width, height);
            for zoom in [0.0, 14.0, 18.0] {
                let vp = Viewport {
                    aspect: 1.0,
                    center: SHINJUKU.center,
                    zoom,
                    width,
                    height,
                    heading: 0.0,
                    view3d: None,
                    hold: None,
                };
                for (heading, pitch) in [(0.0, 12.0), (137.0, 35.0), (0.0, 80.0), (137.0, 90.0)] {
                    let view = View3d {
                        heading,
                        pitch,
                        alt: None,
                        ..View3d::default()
                    };
                    let frame = view3d.draw(
                        &FrameRequest {
                            vp: &vp,
                            view,
                            renderer: &renderer,
                            overlays: &Default::default(),
                            objects: &Default::default(),
                            time: 0.0,
                        },
                        |key, f| {
                            if *key == SHINJUKU.key {
                                f(&tile);
                            }
                        },
                        None,
                        None,
                    );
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

/// A cone `top` metres high, `radius` tiles wide, `north` tiles north of
/// the fixture's center.
fn cone(fixture: &Fixture, top: f32, radius: f64, north: f64) -> impl Fn(f64, f64) -> f32 {
    let c = crate::geo::ll2tile(fixture.center.lon, fixture.center.lat, fixture.key.z);
    move |x, y| {
        let d = (x - c.x).hypot(y - (c.y - north)) / radius;
        100.0 + top * (1.0 - d).max(0.0) as f32
    }
}

fn count(frame: &MapFrame, colors: &[Color]) -> usize {
    frame
        .cells
        .iter()
        .filter(|c| c.ch != '\u{2800}' && c.ch != ' ' && colors.contains(&c.fg))
        .count()
}

/// Bare ground: no tile is ever handed out.
const BARE: Fixture = Fixture {
    name: "bare",
    key: TileKey { z: 14, x: 0, y: 0 },
    ..SHINJUKU
};

#[test]
fn a_mountain_gets_slope_dots_and_a_ridge() {
    // A ridge color nothing else uses.
    let dark = || styler(ThemeId::Dark, "terrain_ridge", 9);
    let p = crate::theme::DARK;
    let ramp = [
        p.terrain_low,
        p.terrain_mid,
        p.terrain_high,
        p.terrain_rock,
        p.terrain_snow,
    ];
    let on = |ground: &dyn Fn(f64, f64) -> f32| {
        Shot {
            fixture: &BARE,
            view: look(0.0, 20.0),
            styler: dark(),
            ground: Some(ground),
            ..Shot::default()
        }
        .take()
    };
    let flat = on(&|_, _| 40.0);
    let peak = cone(&BARE, 2500.0, 0.4, 1.2);
    let mountain = on(&peak);
    assert_eq!(count(&flat, &[Indexed(9)]), 0);
    assert!(
        count(&mountain, &[Indexed(9)]) > 10,
        "{}",
        count(&mountain, &[Indexed(9)])
    );
    assert!(count(&mountain, &ramp) > 50, "{}", count(&mountain, &ramp));
}

#[test]
fn a_far_mountain_shows_past_the_near_ground() {
    let dark = || styler(ThemeId::Dark, "terrain_ridge", 9);
    let low = |ground: &dyn Fn(f64, f64) -> f32| {
        Shot {
            fixture: &BARE,
            view: look(0.0, 12.0),
            styler: dark(),
            ground: Some(ground),
            ..Shot::default()
        }
        .take()
    };
    // 3000 m, some 80 km north: far past the near tiles.
    let peak = cone(&BARE, 3000.0, 8.0, 40.0);
    let far = low(&peak);
    let flat = low(&|_, _| 40.0);
    assert_eq!(count(&flat, &[Indexed(9)]), 0, "a plain gets no outline");
    assert!(
        count(&far, &[Indexed(9)]) > 10,
        "{}",
        count(&far, &[Indexed(9)])
    );
    // Above the farthest flat ground: the mountain stands out of the sky.
    let top = |f: &MapFrame| {
        f.cells
            .iter()
            .position(|c| c.ch != '\u{2800}')
            .unwrap_or(f.cells.len())
            / COLS
    };
    assert!(top(&far) < top(&flat), "{} vs {}", top(&far), top(&flat));
}

/// A tile wholly inside one polygon of `layer` and `class`.
fn inside(layer: &str, class: &str) -> decode::DecodedTile {
    use crate::map::tile::decode::{Feature, TileLayer, TilePoint};
    use crate::map::tile::{PropertyValue, Props};

    const EXTENT: i16 = 4096;
    let ring = [(-1, -1), (2, -1), (2, 2), (-1, 2), (-1, -1)]
        .map(|(x, y)| TilePoint {
            x: x * EXTENT,
            y: y * EXTENT,
        })
        .to_vec();
    let mut p = Props::new();
    p.insert(Arc::from("$type"), PropertyValue::String("Polygon".into()));
    p.insert(Arc::from("class"), PropertyValue::String(class.into()));
    let feature = Feature {
        layer_name: Arc::from(layer),
        properties: Arc::new(p),
        points: Arc::new(vec![ring]),
        min_x: f64::from(-EXTENT),
        max_x: f64::from(2 * EXTENT),
        min_y: f64::from(-EXTENT),
        max_y: f64::from(2 * EXTENT),
    };
    let mut tile = decode::DecodedTile::empty();
    tile.layers.insert(
        layer.to_string(),
        TileLayer {
            extent: EXTENT as u32,
            tree: rstar::RTree::bulk_load(vec![feature]),
        },
    );
    tile
}

#[test]
fn a_national_park_leaves_its_mountains_to_the_terrain() {
    // OpenMapTiles' `park` layer outlines protected areas, not land
    // cover: a national park spans whole ranges and canyons.
    let p = crate::theme::DARK;
    let ramp = [
        p.terrain_low,
        p.terrain_mid,
        p.terrain_high,
        p.terrain_rock,
        p.terrain_snow,
    ];
    let peak = cone(&BARE, 2500.0, 0.4, 1.2);
    let park = |_: &TileKey| inside("park", "national_park");
    let f = Shot {
        fixture: &BARE,
        zoom: 14.0,
        view: look(0.0, 20.0),
        styler: styler(ThemeId::Dark, "park", 9),
        ground: Some(&peak),
        others: Some(&park),
        ..Shot::default()
    }
    .take();
    assert_eq!(count(&f, &[Indexed(9)]), 0);
    assert!(count(&f, &ramp) > 50, "{}", count(&f, &ramp));
}

/// A motorway running north through the bare fixture's center, in the
/// tiles at z14, and with `far` in the lower-zoom tiles too.
fn motorway_tile(key: &TileKey, far: bool) -> decode::DecodedTile {
    use crate::map::tile::decode::{Feature, TileLayer, TilePoint};
    use crate::map::tile::{PropertyValue, Props};

    let c = crate::geo::ll2tile(BARE.center.lon, BARE.center.lat, key.z);
    let u = c.x - f64::from(key.x);
    let mut tile = decode::DecodedTile::empty();
    if !(0.0..1.0).contains(&u) || (!far && key.z != 14) {
        return tile;
    }
    let x = (u * 4096.0) as i16;
    let mut p = Props::new();
    p.insert(
        Arc::from("$type"),
        PropertyValue::String("LineString".into()),
    );
    p.insert(Arc::from("class"), PropertyValue::String("motorway".into()));
    let feature = Feature {
        layer_name: Arc::from("transportation"),
        properties: Arc::new(p),
        points: Arc::new(vec![vec![TilePoint { x, y: 0 }, TilePoint { x, y: 4096 }]]),
        min_x: f64::from(x),
        max_x: f64::from(x),
        min_y: 0.0,
        max_y: 4096.0,
    };
    tile.layers.insert(
        "transportation".to_string(),
        TileLayer {
            extent: 4096,
            tree: rstar::RTree::bulk_load(vec![feature]),
        },
    );
    tile
}

/// A river 60 m wide running north through the bare fixture's center
/// from `from` metres north of it, mapped as an area, in the tiles at z14.
fn river_tile(key: &TileKey, from: f64) -> decode::DecodedTile {
    use crate::map::tile::decode::{Feature, TileLayer, TilePoint};
    use crate::map::tile::{PropertyValue, Props};

    let c = crate::geo::ll2tile(BARE.center.lon, BARE.center.lat, key.z);
    let u = c.x - f64::from(key.x);
    let mut tile = decode::DecodedTile::empty();
    if !(0.0..1.0).contains(&u) || key.z != 14 {
        return tile;
    }
    let tile_m = 40_075_016.686 * BARE.center.lat.to_radians().cos() / 16384.0;
    let (w, e) = (
        ((u - 30.0 / tile_m) * 4096.0) as i16,
        ((u + 30.0 / tile_m) * 4096.0) as i16,
    );
    let s = ((c.y - f64::from(key.y) - from / tile_m) * 4096.0).clamp(-64.0, 4160.0) as i16;
    let ring: Vec<TilePoint> = [(w, -64), (e, -64), (e, s), (w, s), (w, -64)]
        .map(|(x, y)| TilePoint { x, y })
        .to_vec();
    let mut p = Props::new();
    p.insert(Arc::from("$type"), PropertyValue::String("Polygon".into()));
    p.insert(Arc::from("class"), PropertyValue::String("river".into()));
    let feature = Feature {
        layer_name: Arc::from("water"),
        properties: Arc::new(p),
        points: Arc::new(vec![ring]),
        min_x: f64::from(w),
        max_x: f64::from(e),
        min_y: -64.0,
        max_y: f64::from(s),
    };
    tile.layers.insert(
        "water".to_string(),
        TileLayer {
            extent: 4096,
            tree: rstar::RTree::bulk_load(vec![feature]),
        },
    );
    tile
}

/// Of the points `north` metres up the middle of a river from `from`
/// metres north, which show water seen along it from `high` metres up
/// over the ground `ground`.
fn river_shows(high: f64, from: f64, ground: fn(f64) -> f32, north: &[f64]) -> Vec<bool> {
    let river = move |key: &TileKey| river_tile(key, from);
    let ground = move |_: f64, y: f64| ground(north_of(y));
    let f = eye_at(
        &BARE,
        BARE.center,
        (0.0, 4.0, high),
        Some(&ground),
        Some(&river),
        &Overlays::default(),
    );
    let lens = eye_lens(&f);
    let water = Colors::new(&Shot::default().styler.palette().in_3d(false)).water;
    north
        .iter()
        .map(|&n| {
            let ll = LonLat {
                lon: BARE.center.lon,
                lat: BARE.center.lat + n / 111_320.0,
            };
            let (x, y) = lens.screen(ll, 0.0, false).expect("on screen");
            f.cells[(y / 4.0) as usize * COLS + (x / 2.0) as usize].fg == water
        })
        .collect()
}

#[test]
fn a_river_down_a_slope_is_water_all_along_from_low_down() {
    // Ground rising 2 m in 100 north: a level sheet at its shore's mean
    // height floats over the near water and sinks under the far.
    let slope = |n: f64| (40.0 + 0.02 * n) as f32;
    let north = [20.0, 40.0, 80.0, 150.0];
    let shows = river_shows(2.0, -1000.0, slope, &north);
    assert!(shows.iter().all(|&s| s), "{north:?}: {shows:?}");
}

#[test]
fn a_hill_in_front_of_a_river_from_low_down_hides_it() {
    // A hill 15 m high 150 m ahead hides the river from 220 m on from an
    // eye 10 m up; on flat ground the river shows.
    let hill = |n: f64| 40.0 + (15.0 * (-((n - 150.0) / 80.0).powi(2)).exp()) as f32;
    let flat = |_: f64| 40.0;
    let north = [250.0, 275.0, 300.0];
    assert_eq!(river_shows(10.0, 220.0, flat, &north), [true; 3], "flat");
    assert_eq!(river_shows(10.0, 220.0, hill, &north), [false; 3], "hill");
}

/// A motorway due north through `BARE`'s center, on every tile it
/// crosses at any zoom; frames looking north along it, with flat
/// terrain or none, and with the low-zoom tiles of the far ground or
/// only the near tiles' zoom.
fn motorway_north(terrain: bool, far: bool) -> MapFrame {
    let road = |key: &TileKey| motorway_tile(key, far);
    let (width, height) = (COLS * 2, ROWS * 4);
    let styler = Styler::new(ThemeId::Dark, Schema::OpenMapTiles);
    let renderer = Renderer::new(Arc::new(styler), "en".to_string(), width, height);
    let vp = Viewport {
        aspect: 1.0,
        center: BARE.center,
        zoom: 15.5,
        width,
        height,
        heading: 0.0,
        view3d: None,
        hold: None,
    };
    let mut flat = |_: &TileKey| Some(Grid::from_fn(|_| 40.0));
    View3dRenderer::new().draw(
        &FrameRequest {
            vp: &vp,
            view: View3d {
                heading: 0.0,
                pitch: 15.0,
                alt: None,
                ..View3d::default()
            },
            renderer: &renderer,
            overlays: &Overlays::default(),
            objects: &Default::default(),
            time: 0.0,
        },
        |key, f| f(&road(key)),
        None,
        terrain.then_some(&mut flat as super::GridSource<'_>),
    )
}

/// Per row, the columns showing the motorway in any of its fog tints.
fn motorway_cells(frame: &MapFrame) -> Vec<Vec<usize>> {
    let p = crate::theme::DARK;
    let road = Colors::new(&p).way(Way::Motorway);
    let tints: Vec<Color> = (0..8)
        .map(|k| crate::theme::palette::mix(road, p.sky, k as f32 / 7.0))
        .collect();
    (0..ROWS)
        .map(|r| {
            (0..COLS)
                .filter(|&c| {
                    let cell = &frame.cells[r * COLS + c];
                    cell.ch != '\u{2800}' && tints.contains(&cell.fg)
                })
                .collect()
        })
        .collect()
}

/// The topmost row of an unbroken run of motorway from the bottom row.
fn motorway_reach(rows: &[Vec<usize>]) -> usize {
    let mut top = ROWS;
    while top > 0 && !rows[top - 1].is_empty() {
        top -= 1;
    }
    top
}

#[test]
fn a_motorway_carries_on_past_the_near_tiles_without_a_break() {
    let near = motorway_cells(&motorway_north(true, false));
    let far = motorway_cells(&motorway_north(true, true));
    let (near_top, far_top) = (motorway_reach(&near), motorway_reach(&far));
    assert!(near_top < ROWS, "the near tiles draw it");
    assert!(
        far_top < near_top,
        "far roads take over: {far_top} vs {near_top}"
    );
    for (r, cols) in far.iter().enumerate() {
        eprintln!("ROW {r}: {cols:?}");
    }
    // Near the camera a band of its width, narrowing up the screen
    // without a gap, about the middle; one line where the far roads
    // carry it on.
    let span = |cols: &[usize]| cols[cols.len() - 1] - cols[0];
    assert!(span(&far[ROWS - 1]) >= 3, "{:?}", far[ROWS - 1]);
    for (r, cols) in far.iter().enumerate().skip(far_top) {
        assert_eq!(span(cols) + 1, cols.len(), "row {r}: {cols:?}");
        assert!(cols[0] <= COLS / 2 + 2, "row {r}: {cols:?}");
        assert!(cols[cols.len() - 1] + 2 >= COLS / 2, "row {r}: {cols:?}");
        if r + 1 < ROWS {
            assert!(span(cols) <= span(&far[r + 1]), "row {r}: {cols:?}");
        }
    }
    for (r, cols) in far.iter().enumerate().take(near_top).skip(far_top) {
        assert!(span(cols) <= 1, "row {r}: {cols:?}");
    }
    // Below the seam, it is drawn as before.
    assert_eq!(near[near_top + 1..], far[near_top + 1..]);
}

#[test]
fn without_terrain_the_motorway_stops_with_the_near_tiles() {
    let off = motorway_north(false, true);
    assert_eq!(off.to_ansi(), motorway_north(false, false).to_ansi());
    let top = motorway_reach(&motorway_cells(&off));
    assert!(top < ROWS);
    assert!(top > motorway_reach(&motorway_cells(&motorway_north(true, true))));
}

#[test]
fn a_flat_city_gets_no_terrain_dots() {
    let p = crate::theme::DARK;
    let ramp = [
        p.terrain_low,
        p.terrain_mid,
        p.terrain_high,
        p.terrain_rock,
        p.terrain_snow,
    ];
    let off = Shot::default().take();
    // A hill of 300 m just ahead, close up: quiet as flat ground.
    let hills = cone(&SHINJUKU, 300.0, 1.0, 0.5);
    let city = Shot {
        ground: Some(&hills),
        ..Shot::default()
    }
    .take();
    // Past where the streets end the ground is dotted as far ground.
    let (cam, row) = bare_rows(15.5, 35.0);
    let streets = row(&cam, way_end(&cam, Way::Street)) + 1;
    // The horizon, the top of each column, is land colored, not a dot.
    let below = |f: &MapFrame| {
        (0..COLS)
            .map(|x| {
                let col: Vec<_> = (0..ROWS).map(|r| &f.cells[r * COLS + x]).collect();
                let top = col.iter().position(|c| c.ch != '\u{2800}').unwrap_or(ROWS);
                col[(top + 1).max(streets).min(ROWS)..]
                    .iter()
                    .filter(|c| c.ch != ' ' && ramp.contains(&c.fg))
                    .count()
            })
            .sum::<usize>()
    };
    assert!(below(&city) <= count(&off, &ramp), "{}", below(&city));
}

#[test]
fn small_canvases_draw_on_terrain_without_panicking() {
    let peak = cone(&SHINJUKU, 3500.0, 0.5, 0.0);
    for (cols, rows) in [(10, 2), (40, 10), (1, 1)] {
        let renderer = Renderer::new(
            Arc::new(Styler::new(ThemeId::Dark, Schema::OpenMapTiles)),
            "en".to_string(),
            cols * 2,
            rows * 4,
        );
        let vp = Viewport {
            aspect: 1.0,
            center: SHINJUKU.center,
            zoom: 15.5,
            width: cols * 2,
            height: rows * 4,
            heading: 0.0,
            view3d: None,
            hold: None,
        };
        for pitch in [12.0, 50.0, 80.0] {
            let mut grid = |key: &TileKey| {
                let (x, y) = (f64::from(key.x), f64::from(key.y));
                Some(Grid::from_fn(|[u, v]| {
                    peak(x + f64::from(u), y + f64::from(v))
                }))
            };
            View3dRenderer::new().draw(
                &FrameRequest {
                    vp: &vp,
                    view: View3d {
                        heading: 30.0,
                        pitch,
                        alt: None,
                        ..View3d::default()
                    },
                    renderer: &renderer,
                    overlays: &Default::default(),
                    objects: &Default::default(),
                    time: 0.0,
                },
                |_, _| {},
                None,
                Some(&mut grid),
            );
        }
    }
}

#[test]
fn plugin_marks_stand_on_the_terrain() {
    let at = LonLat {
        lon: SHINJUKU.center.lon,
        lat: SHINJUKU.center.lat + 0.0025,
    };
    // A 150 m hill under the mark, a few hundred metres north.
    let t = crate::geo::ll2tile(at.lon, at.lat, SHINJUKU.key.z);
    let hill = move |x: f64, y: f64| {
        100.0 + 150.0 * (1.0 - (x - t.x).hypot(y - t.y) / 0.3).max(0.0) as f32
    };
    let overlays = Overlays {
        inset: None,
        lines: Vec::new(),
        marks: vec![UserMark {
            at,
            alt: 0.0,
            sea: false,
            text: "X".to_string(),
            color: Indexed(201),
            skip: 0,
        }],
    };
    let row = |ground: Option<&dyn Fn(f64, f64) -> f32>| {
        let f = Shot {
            ground,
            overlays: &overlays,
            ..Shot::default()
        }
        .take();
        let i = f
            .cells
            .iter()
            .position(|c| c.ch == 'X' && c.fg == Indexed(201));
        i.expect("mark on screen") / COLS
    };
    let (flat, on_hill) = (row(None), row(Some(&hill)));
    assert!(on_hill + 2 < flat, "{on_hill} vs {flat}");
}

#[test]
fn the_lens_finds_marks_where_they_are_drawn() {
    let peak = cone(&SHINJUKU, 900.0, 0.5, 0.6);
    let spots: Vec<(LonLat, f32)> = [1, 2, 5]
        .into_iter()
        .flat_map(|i| {
            let at = LonLat {
                lon: SHINJUKU.center.lon - 0.004 + 0.0016 * f64::from(i),
                lat: SHINJUKU.center.lat + 0.001 * f64::from(i),
            };
            [(at, 0.0), (at, 400.0)]
        })
        .collect();
    let mut seen_drawn = 0;
    for (heading, pitch) in [(0.0, 35.0), (120.0, 50.0), (250.0, 70.0)] {
        for ground in [None, Some(&peak as &dyn Fn(f64, f64) -> f32)] {
            for (n, &(at, alt)) in spots.iter().enumerate() {
                let overlays = Overlays {
                    inset: None,
                    lines: Vec::new(),
                    marks: vec![UserMark {
                        at,
                        alt,
                        sea: false,
                        text: "X".to_string(),
                        color: Indexed(201),
                        skip: 0,
                    }],
                };
                let f = Shot {
                    view: look(heading, pitch),
                    ground,
                    overlays: &overlays,
                    ..Shot::default()
                }
                .take();
                let drawn = f
                    .cells
                    .iter()
                    .position(|c| c.ch == 'X' && c.fg == Indexed(201))
                    .map(|i| (i % COLS, i / COLS));
                let lens = super::Lens::new(
                    f.center,
                    f.zoom,
                    f.view3d.expect("3d"),
                    f.relief.clone().expect("relief"),
                );
                let seen = lens
                    .screen(at, alt, false)
                    .map(|(x, y)| ((x / 2.0) as usize, (y / 4.0) as usize));
                assert_eq!(seen, drawn, "{heading} {pitch} mark {n}");
                seen_drawn += usize::from(drawn.is_some());
                if alt == 0.0
                    && let Some((col, row)) = seen
                {
                    let x = col as f32 * 2.0 + 1.0;
                    let y = row as f32 * 4.0 + 2.0;
                    let ll = lens.ground(x, y).expect("ground under a mark");
                    let back = lens.screen(ll, 0.0, false).expect("on screen");
                    assert_eq!(
                        ((back.0 / 2.0) as usize, (back.1 / 4.0) as usize),
                        (col, row)
                    );
                }
            }
        }
    }
    assert!(seen_drawn > 9, "{seen_drawn}");
}

#[test]
fn the_camera_climbs_over_a_mountain_behind_the_center() {
    // 2500 m, a tile south: the camera, looking north, stands in it.
    let peak = cone(&BARE, 2500.0, 1.5, -1.0);
    let f = Shot {
        fixture: &BARE,
        view: look(0.0, 12.0),
        ground: Some(&peak),
        ..Shot::default()
    }
    .take();
    let relief = f.relief.clone().expect("relief");
    assert!(relief.lift > 0.0);
    let lens = super::Lens::new(f.center, f.zoom, f.view3d.expect("3d"), relief);
    let (x, y) = lens
        .screen(BARE.center, 0.0, false)
        .expect("center on screen");
    assert!((x - COLS as f32).abs() < 0.5, "{x}");
    let seen = lens.ground(x, y).expect("the ground at the center");
    assert!(
        (seen.lon - BARE.center.lon).abs() < 1e-4 && (seen.lat - BARE.center.lat).abs() < 1e-4,
        "{seen:?}"
    );
}

/// Countryside around `BARE`'s center for any tile: a motorway due
/// north, a wood east of it and a lake twelve z14 tiles north.
fn countryside(key: &TileKey) -> decode::DecodedTile {
    use crate::map::tile::decode::{Feature, TileLayer, TilePoint};
    use crate::map::tile::{PropertyValue, Props};

    const EXTENT: f64 = 4096.0;
    let c = crate::geo::ll2tile(BARE.center.lon, BARE.center.lat, 14);
    // A point given in z14 tiles from the center, in this tile's units,
    // clipped to a tile and its buffer as a served tile is.
    let s = (f64::from(key.z) - 14.0).exp2();
    let unit = |v: f64| (v * EXTENT).clamp(-EXTENT, 2.0 * EXTENT) as i16;
    let local = |dx: f64, dy: f64| TilePoint {
        x: unit((c.x + dx) * s - f64::from(key.x)),
        y: unit((c.y + dy) * s - f64::from(key.y)),
    };
    let mut tile = decode::DecodedTile::empty();
    let mut add = |layer: &str, kind: &str, class: &str, ring: Vec<TilePoint>| {
        let xs = ring.iter().map(|p| f64::from(p.x));
        let ys = ring.iter().map(|p| f64::from(p.y));
        let (min_x, max_x) = (
            xs.clone().fold(f64::MAX, f64::min),
            xs.fold(f64::MIN, f64::max),
        );
        let (min_y, max_y) = (
            ys.clone().fold(f64::MAX, f64::min),
            ys.fold(f64::MIN, f64::max),
        );
        if max_x < 0.0 || max_y < 0.0 || min_x > EXTENT || min_y > EXTENT {
            return;
        }
        let mut p = Props::new();
        p.insert(Arc::from("$type"), PropertyValue::String(kind.into()));
        p.insert(Arc::from("class"), PropertyValue::String(class.into()));
        let feature = Feature {
            layer_name: Arc::from(layer),
            properties: Arc::new(p),
            points: Arc::new(vec![ring]),
            min_x,
            max_x,
            min_y,
            max_y,
        };
        tile.layers.insert(
            layer.to_string(),
            TileLayer {
                extent: EXTENT as u32,
                tree: rstar::RTree::bulk_load(vec![feature]),
            },
        );
    };
    let square = |x: f64, y: f64, r: f64| {
        [(-r, -r), (r, -r), (r, r), (-r, r), (-r, -r)]
            .map(|(dx, dy)| local(x + dx, y + dy))
            .to_vec()
    };
    add(
        "transportation",
        "LineString",
        "motorway",
        vec![local(0.0, 60.0), local(0.0, -60.0)],
    );
    add("landcover", "Polygon", "wood", square(1.5, -1.0, 0.8));
    add("water", "Polygon", "lake", square(0.0, -12.0, 3.0));
    tile
}

/// Rolling hills all around, and a high mountain far north; in tiles at
/// z14. Plain arithmetic, no libm, so every platform draws the same.
fn highlands(fixture: &Fixture) -> impl Fn(f64, f64) -> f32 {
    let c = crate::geo::ll2tile(fixture.center.lon, fixture.center.lat, fixture.key.z);
    let bump = |t: f64| {
        let f = t - t.floor();
        4.0 * f * (1.0 - f)
    };
    move |x, y| {
        let hills = 1000.0 * bump(x / 4.8) * bump(y / 7.0);
        let (dx, dy) = ((x - c.x) / 8.0, (y - c.y + 40.0) / 8.0);
        let peak = 3000.0 * (1.0 - (dx * dx + dy * dy).sqrt()).max(0.0);
        (100.0 + hills.max(peak)) as f32
    }
}

/// A frame of `fixture` at `zoom` on `highlands` among `countryside`
/// tiles, compared with `terrain-<name>-<zoom>-<heading>-<pitch>`.
fn check_terrain(fixture: &Fixture, zoom: f64, heading: f64, pitch: f64) {
    let ground = highlands(fixture);
    let got = Shot {
        fixture,
        zoom,
        view: look(heading, pitch),
        ground: Some(&ground),
        others: Some(&countryside),
        ..Shot::default()
    }
    .take()
    .to_ansi();
    let name = format!("terrain-{}-{zoom}-{heading}-{pitch}", fixture.name);
    compare(&name, &got);
}

#[test]
fn terrain_toward_a_far_mountain() {
    check_terrain(&BARE, 13.0, 0.0, 12.0);
}

#[test]
fn terrain_over_the_hills_from_above() {
    check_terrain(&BARE, 12.0, 200.0, 45.0);
}

#[test]
fn terrain_across_the_hills() {
    check_terrain(&BARE, 14.0, 70.0, 20.0);
}

#[test]
fn terrain_under_a_city() {
    check_terrain(&SHINJUKU, 15.5, 0.0, 20.0);
}

/// 2026-12-16 07:40 UTC: the sun setting in Japan.
const SUNSET: i64 = 1_797_406_800;

/// A frame of `fixture` drawn in `theme` under `sky`, on
/// `highlands` among `countryside` tiles with `terrain`, compared with
/// `sky-<name>`.
fn check_sky(
    name: &str,
    theme: ThemeId,
    fixture: &Fixture,
    view: (f64, f64, f64),
    terrain: bool,
    sky: SkyLook,
) {
    let ground = highlands(fixture);
    let mut r = View3dRenderer::new();
    r.sky = sky;
    let (zoom, heading, pitch) = view;
    let got = Shot {
        fixture,
        zoom,
        view: look(heading, pitch),
        styler: Styler::new(theme, Schema::OpenMapTiles),
        ground: terrain.then_some(&ground as &dyn Fn(f64, f64) -> f32),
        others: terrain.then_some(&countryside as &dyn Fn(&TileKey) -> decode::DecodedTile),
        ..Shot::default()
    }
    .take_by(&mut r)
    .to_ansi();
    compare(&format!("sky-{name}"), &got);
}

#[test]
fn sky_over_the_hills_at_sunset_in_24_bit() {
    let look = SkyLook {
        when: Sky::At(SUNSET),
        blocks: true,
        truecolor: true,
        stars: true,
    };
    check_sky(
        "terrain-sunset-24bit",
        ThemeId::Dark,
        &BARE,
        (13.0, 0.0, 12.0),
        true,
        look,
    );
}

#[test]
fn a_light_sky_over_the_hills_at_sunset_in_the_bright_style() {
    let look = SkyLook {
        when: Sky::At(SUNSET),
        blocks: true,
        truecolor: true,
        stars: true,
    };
    check_sky(
        "terrain-sunset-bright-24bit",
        ThemeId::Bright,
        &BARE,
        (13.0, 0.0, 12.0),
        true,
        look,
    );
}

#[test]
fn cream_faces_under_a_light_sky_over_the_city_in_the_bright_style() {
    let look = SkyLook {
        when: Sky::At(SUNSET - 5 * 3600),
        blocks: true,
        truecolor: true,
        stars: true,
    };
    check_sky(
        "tokyo-day-bright-24bit",
        ThemeId::Bright,
        &TOKYO,
        (15.5, 250.0, 12.0),
        false,
        look,
    );
}

#[test]
fn sky_over_the_city_by_day_in_256_colors_without_blocks() {
    let look = SkyLook {
        when: Sky::At(SUNSET - 5 * 3600),
        blocks: false,
        truecolor: false,
        stars: true,
    };
    check_sky(
        "tokyo-day-256-braille",
        ThemeId::Dark,
        &TOKYO,
        (15.5, 250.0, 12.0),
        false,
        look,
    );
}

/// A renderer whose sky shows `weather`, long since eased in, at
/// `when` in 24-bit colors or not.
fn under(weather: Weather, when: Sky, truecolor: bool) -> View3dRenderer {
    let mut r = View3dRenderer::new();
    r.sky = SkyLook {
        when,
        blocks: true,
        truecolor,
        stars: true,
    };
    r.set_weather(weather);
    r.weather.at(-60.0);
    r
}

const OVERCAST: Weather = Weather {
    cloud: 1.0,
    visibility: None,
    rain: 0.0,
    snow: 0.0,
    thunder: 0.0,
};
const FOGGY: Weather = Weather {
    visibility: Some(600.0),
    ..OVERCAST
};

const RAINY: Weather = Weather {
    visibility: Some(9_000.0),
    rain: 2.5,
    ..OVERCAST
};
const SNOWY: Weather = Weather {
    visibility: Some(6_000.0),
    snow: 1.0,
    ..OVERCAST
};

/// The hills at `zoom` in `theme`, drawn by `r`.
fn hills(r: &mut View3dRenderer, theme: ThemeId) -> MapFrame {
    Shot {
        fixture: &BARE,
        zoom: 13.0,
        view: look(0.0, 12.0),
        styler: Styler::new(theme, Schema::OpenMapTiles),
        ground: Some(&highlands(&BARE)),
        others: Some(&countryside),
        ..Shot::default()
    }
    .take_by(r)
}

#[test]
fn weather_over_the_hills_in_both_styles() {
    let noon = Sky::Look(SkyTime::Noon);
    for (name, weather) in [
        ("overcast", OVERCAST),
        ("fog", FOGGY),
        ("rain", RAINY),
        ("snow", SNOWY),
    ] {
        for (style, theme) in [("dark", ThemeId::Dark), ("bright", ThemeId::Bright)] {
            let got = hills(&mut under(weather, noon, true), theme).to_ansi();
            compare(&format!("weather-{name}-{style}"), &got);
        }
    }
    for (name, weather) in [("overcast", OVERCAST), ("rain", RAINY)] {
        let got = hills(&mut under(weather, noon, false), ThemeId::Dark).to_ansi();
        compare(&format!("weather-{name}-256"), &got);
    }
}

#[test]
fn without_a_sky_there_is_no_weather_and_taken_back_it_leaves_no_trace() {
    let noon = Sky::Look(SkyTime::Noon);
    let clear = |when| hills(&mut under(Weather::default(), when, true), ThemeId::Dark);
    let off = hills(&mut under(FOGGY, Sky::Off, true), ThemeId::Dark);
    assert_eq!(off.to_ansi(), clear(Sky::Off).to_ansi());
    let mut r = under(FOGGY, noon, true);
    assert_ne!(
        hills(&mut r, ThemeId::Dark).to_ansi(),
        clear(noon).to_ansi()
    );
    r.set_weather(Weather::default());
    r.weather.at(-60.0);
    assert_eq!(
        hills(&mut r, ThemeId::Dark).to_ansi(),
        clear(noon).to_ansi()
    );
}

#[test]
fn a_frame_moves_only_while_its_weather_eases_or_falls() {
    let mut r = under(Weather::default(), Sky::Clock, true);
    assert!(!hills(&mut r, ThemeId::Dark).moving);
    r.set_weather(FOGGY);
    assert!(hills(&mut r, ThemeId::Dark).moving);
    r.weather.at(10.0);
    assert!(!hills(&mut r, ThemeId::Dark).moving);
    let mut r = under(Weather::default(), Sky::Off, true);
    r.set_weather(FOGGY);
    assert!(!hills(&mut r, ThemeId::Dark).moving, "nothing to show");
    let falls = |w, when| hills(&mut under(w, when, true), ThemeId::Dark).moving;
    assert!(falls(RAINY, Sky::Clock) && falls(SNOWY, Sky::Clock));
    assert!(!falls(OVERCAST, Sky::Clock) && !falls(RAINY, Sky::Off));
}

#[test]
fn the_weather_is_the_same_on_one_thread_and_on_four() {
    let draw = |threads| {
        let mut r = View3dRenderer::with_threads(threads);
        r.sky = under(FOGGY, Sky::Look(SkyTime::Noon), true).sky;
        r.set_weather(RAINY);
        r.weather.at(-60.0);
        hills(&mut r, ThemeId::Dark).to_ansi()
    };
    assert_eq!(draw(1), draw(4));
}

#[test]
fn no_sky_shows_under_the_horizon_before_the_terrain_is_in() {
    let mut r = View3dRenderer::new();
    r.sky = SkyLook {
        when: Sky::At(SUNSET),
        blocks: true,
        truecolor: true,
        stars: true,
    };
    let bytes = std::fs::read(TOKYO.path).expect("fixture");
    let tile = decode::decode(&bytes);
    let (width, height) = (COLS * 2, ROWS * 4);
    let styler = Styler::new(ThemeId::Dark, Schema::OpenMapTiles);
    let renderer = Renderer::new(Arc::new(styler), "en".to_string(), width, height);
    let vp = Viewport {
        aspect: 1.0,
        center: TOKYO.center,
        zoom: 15.5,
        width,
        height,
        heading: 0.0,
        view3d: None,
        hold: None,
    };
    let view = View3d {
        heading: 0.0,
        pitch: 12.0,
        alt: None,
        ..View3d::default()
    };
    let mut no_grid = |_: &TileKey| None;
    let f = r.draw(
        &FrameRequest {
            vp: &vp,
            view,
            renderer: &renderer,
            overlays: &Overlays::default(),
            objects: &Objects::default(),
            time: 0.0,
        },
        |key, f| {
            if *key == TOKYO.key {
                f(&tile);
            }
        },
        None,
        Some(&mut no_grid),
    );
    let palette = renderer.styler().palette().in_3d(true);
    let (lon, lat) = (TOKYO.center.lon, TOKYO.center.lat);
    let [horizon, _] = super::sky::key(&r.sky, &palette, lon, lat, 0.0).expect("a sky");
    // The sky turns the horizon's color where it meets the horizon, and
    // would keep it under the horizon.
    let rows: Vec<_> = f
        .cells
        .chunks(COLS)
        .enumerate()
        .filter(|(_, row)| row.iter().any(|c| c.bg == horizon))
        .map(|(i, _)| i)
        .collect();
    assert_eq!(rows.len(), 1, "rows {rows:?}");
}

/// The camera of a frame of `BARE` at `zoom` and `pitch` heading north,
/// and the cell row where level ground that many camera distances deep
/// lies.
fn bare_rows(zoom: f64, pitch: f64) -> (Camera, impl Fn(&Camera, f32) -> usize) {
    let (width, height) = (COLS * 2, ROWS * 4);
    let vp = Viewport {
        aspect: 1.0,
        center: BARE.center,
        zoom,
        width,
        height,
        heading: 0.0,
        view3d: None,
        hold: None,
    };
    let view = View3d {
        heading: 0.0,
        pitch,
        alt: None,
        ..View3d::default()
    };
    let cam = Camera::new(
        vp.center.lat,
        vp.zoom,
        view,
        width,
        height,
        tile_zoom(zoom, width),
    );
    let row = |cam: &Camera, ends: f32| {
        let d = cam.dist * ends;
        let y = (d - cam.dist) / cam.cos_p;
        (cam.screen(0.0, y, 0.0, d).1 / 4.0) as usize
    };
    (cam, row)
}

/// A frame of `BARE` on flat ground 40 m up, heading north.
fn bare_on_flat_ground(zoom: f64, pitch: f64) -> MapFrame {
    let ground = |_: f64, _: f64| 40.0;
    Shot {
        fixture: &BARE,
        zoom,
        view: look(0.0, pitch),
        ground: Some(&ground),
        ..Shot::default()
    }
    .take()
}

/// Cells with a dot in `rows` of `frame`.
fn drawn(frame: &MapFrame, rows: std::ops::Range<usize>) -> usize {
    rows.flat_map(|r| &frame.cells[r * COLS..(r + 1) * COLS])
        .filter(|c| c.ch != '\u{2800}' && c.ch != ' ')
        .count()
}

#[test]
fn the_ground_the_floor_adds_to_the_near_range_is_dotted_as_far_ground() {
    let (zoom, pitch) = (18.0, 15.0);
    let f = bare_on_flat_ground(zoom, pitch);
    let (cam, row) = bare_rows(zoom, pitch);
    assert!(cam.haze < cam.near_end);
    let (haze, end) = (row(&cam, cam.haze), row(&cam, cam.near_end));
    assert!(end + 2 < haze, "{end} {haze}");
    assert_eq!(drawn(&f, haze + 1..ROWS), 0);
    assert!(
        drawn(&f, end + 1..haze) > COLS,
        "{}",
        drawn(&f, end + 1..haze)
    );
}

#[test]
fn the_near_ground_past_the_streets_is_dotted_as_far_ground() {
    // Looking along the ground, the near range went blank from where its
    // streets end to the seam, between the streets and the far ground (#523).
    let (zoom, pitch) = (15.5, 12.0);
    let f = bare_on_flat_ground(zoom, pitch);
    let (cam, row) = bare_rows(zoom, pitch);
    assert_eq!(cam.haze, cam.near_end);
    let (seam, streets) = (row(&cam, cam.haze), row(&cam, way_end(&cam, Way::Street)));
    assert!(seam + 3 < streets, "{seam} {streets}");
    for r in seam + 1..streets {
        assert!(
            drawn(&f, r..r + 1) > COLS / 4,
            "row {r}: {}",
            drawn(&f, r..r + 1)
        );
    }
    assert_eq!(drawn(&f, streets + 1..ROWS), 0);
}

/// A frame among `countryside` tiles on flat ground 40 m up, centered on
/// `center` at `zoom`, from `view`.
fn countryside_from(center: LonLat, zoom: f64, view: View3d, overlays: &Overlays) -> MapFrame {
    let (width, height) = (COLS * 2, ROWS * 4);
    let styler = Styler::new(ThemeId::Dark, Schema::OpenMapTiles);
    let renderer = Renderer::new(Arc::new(styler), "en".to_string(), width, height);
    let vp = Viewport {
        aspect: 1.0,
        center,
        zoom,
        width,
        height,
        heading: 0.0,
        view3d: None,
        hold: None,
    };
    let mut flat = |_: &TileKey| Some(Grid::from_fn(|_| 40.0));
    View3dRenderer::new().draw(
        &FrameRequest {
            vp: &vp,
            view,
            renderer: &renderer,
            overlays,
            objects: &Default::default(),
            time: 0.0,
        },
        |key, f| f(&countryside(key)),
        None,
        Some(&mut flat as super::GridSource<'_>),
    )
}

#[test]
fn a_raised_pivot_draws_the_ground_as_the_camera_with_its_eye_there() {
    let (width, height) = (COLS * 2, ROWS * 4);
    let (zoom, pitch) = (13.0, 15.0);
    let view = View3d {
        heading: 0.0,
        pitch,
        alt: None,
        ..View3d::default()
    };
    let vp = Viewport {
        aspect: 1.0,
        center: BARE.center,
        zoom,
        width,
        height,
        heading: 0.0,
        view3d: None,
        hold: None,
    };
    let near = crate::map::camera::zoom_for_distance(BARE.center.lat, 120.0, width, pitch);
    let on_ground = Camera::new(
        vp.center.lat,
        vp.zoom,
        view,
        width,
        height,
        tile_zoom(zoom, width),
    );
    let up_close = Camera::new(
        vp.center.lat,
        near,
        view,
        width,
        height,
        tile_zoom(near, width),
    );
    // Circle a point 120 m ahead of the same eye, high in the air.
    let gap = on_ground.dist - up_close.dist;
    let c = crate::geo::ll2tile(BARE.center.lon, BARE.center.lat, 14);
    let south = f64::from(gap * on_ground.cos_p) / crate::geo::tile_meters(vp.center.lat, 14);
    let center = crate::geo::tile2ll(c.x, c.y + south, 14);
    let raised = View3d {
        alt: Some(crate::map::Alt {
            m: 40.0 + f64::from(gap * on_ground.sin_p),
            sea: true,
            eye: false,
        }),
        ..view
    };
    let overlays = Overlays {
        inset: None,
        lines: Vec::new(),
        marks: vec![UserMark {
            at: BARE.center,
            alt: 0.0,
            sea: false,
            text: "X".to_string(),
            color: Indexed(201),
            skip: 0,
        }],
    };
    let a = countryside_from(BARE.center, zoom, view, &overlays);
    let b = countryside_from(center, near, raised, &overlays);
    let drawn = |f: &MapFrame| {
        f.cells
            .iter()
            .filter(|c| c.ch != '\u{2800}' && c.ch != ' ')
            .count()
    };
    let differ = a
        .cells
        .iter()
        .zip(&b.cells)
        .filter(|(p, q)| (p.ch, p.fg) != (q.ch, q.fg))
        .count();
    assert!(drawn(&a) > 200, "{}", drawn(&a));
    assert!(differ < drawn(&a) / 20, "{differ} of {} cells", drawn(&a));
    let mark = |f: &MapFrame| {
        let i = f
            .cells
            .iter()
            .position(|c| c.ch == 'X' && c.fg == Indexed(201));
        i.map(|i| (i % COLS, i / COLS))
    };
    assert!(mark(&b).is_some());
    let lens = super::Lens::new(b.center, b.zoom, raised, b.relief.clone().expect("relief"));
    let seen = lens
        .screen(BARE.center, 0.0, false)
        .map(|(x, y)| ((x / 2.0) as usize, (y / 4.0) as usize));
    assert_eq!(seen, mark(&b));
}

/// A frame of bare ground rising `rise` per metre toward the south-east,
/// lit from the north-west, from a camera 120 m behind a point 15 m over
/// it, looking 15 degrees down toward the south-east.
fn up_a_lit_slope(rise: f32) -> MapFrame {
    let (width, height) = (COLS * 2, ROWS * 4);
    let c = crate::geo::ll2tile(BARE.center.lon, BARE.center.lat, 14);
    let vp = Viewport {
        aspect: 1.0,
        center: BARE.center,
        zoom: crate::map::camera::zoom_for_distance(BARE.center.lat, 120.0, width, 15.0),
        width,
        height,
        heading: 0.0,
        view3d: None,
        hold: None,
    };
    let tile_m = crate::geo::tile_meters(vp.center.lat, 14) as f32;
    let ground = move |x: f64, y: f64| {
        let toward = ((x - c.x) + (y - c.y)) as f32 * std::f32::consts::FRAC_1_SQRT_2;
        2500.0 + rise * toward * tile_m
    };
    let view = View3d {
        heading: 135.0,
        pitch: 15.0,
        alt: Some(crate::map::Alt {
            m: 2515.0,
            sea: true,
            eye: false,
        }),
        ..View3d::default()
    };
    let styler = Styler::new(ThemeId::Dark, Schema::OpenMapTiles);
    let renderer = Renderer::new(Arc::new(styler), "en".to_string(), width, height);
    let mut grids = |key: &TileKey| {
        let s = (14.0 - f64::from(key.z)).exp2();
        let (x, y) = (f64::from(key.x) * s, f64::from(key.y) * s);
        Some(Grid::from_fn(|[u, v]| {
            ground(x + f64::from(u) * s, y + f64::from(v) * s)
        }))
    };
    View3dRenderer::new().draw(
        &FrameRequest {
            vp: &vp,
            view,
            renderer: &renderer,
            overlays: &Overlays::default(),
            objects: &Default::default(),
            time: 0.0,
        },
        |_, _| {},
        None,
        Some(&mut grids as super::GridSource<'_>),
    )
}

#[test]
fn a_lit_slope_rising_ahead_of_a_low_camera_is_not_blank() {
    // Flying low up the north slope of Mt. Fuji the screen went black:
    // the slope filled it, lit, so it got no dots.
    let f = up_a_lit_slope(0.45);
    for r in 0..ROWS {
        assert!(
            drawn(&f, r..r + 1) > COLS / 4,
            "row {r}: {}",
            drawn(&f, r..r + 1)
        );
    }
}

#[test]
fn a_gentle_lit_slope_stays_blank_close_by() {
    let f = up_a_lit_slope(0.2);
    assert_eq!(drawn(&f, ROWS / 2..ROWS), 0);
}

/// A frame from an eye `high` metres over the ground at `at`, on
/// `ground` as [`Shot`] takes it.
fn eye_at(
    fixture: &Fixture,
    at: LonLat,
    (heading, pitch, high): (f64, f64, f64),
    ground: Option<&dyn Fn(f64, f64) -> f32>,
    others: Option<&dyn Fn(&TileKey) -> decode::DecodedTile>,
    overlays: &Overlays,
) -> MapFrame {
    let view = View3d {
        heading,
        pitch,
        alt: Some(crate::map::Alt {
            m: high,
            sea: false,
            eye: true,
        }),
        ..View3d::default()
    };
    let at = Fixture {
        name: fixture.name,
        path: fixture.path,
        key: fixture.key.clone(),
        center: at,
    };
    Shot {
        fixture: &at,
        view,
        ground,
        overlays,
        others,
        ..Shot::default()
    }
    .take()
}

/// The mid band's towers: from about two tiles south of Shinjuku over
/// empty tiles, looking north at Shinjuku's tile and copies of it
/// beside and past it, on flat ground.
#[test]
fn shinjuku_mid_band() {
    let bytes = std::fs::read(SHINJUKU.path).expect("fixture");
    let k = &SHINJUKU.key;
    let towers = |key: &TileKey| key.z == 14 && key.y <= k.y;
    let others = |key: &TileKey| decode::decode(if towers(key) { &bytes } else { &[] });
    let south = Fixture {
        center: LonLat {
            lat: SHINJUKU.center.lat - 0.03,
            ..SHINJUKU.center
        },
        key: k.clone(),
        ..SHINJUKU
    };
    let got = Shot {
        fixture: &south,
        zoom: 14.0,
        view: look(0.0, 15.0),
        ground: Some(&|_, _| 40.0),
        others: Some(&others),
        size: (80, 20),
        ..Shot::default()
    }
    .take()
    .to_ansi();
    compare("shinjuku-mid-0-15", &got);
}

/// A camera circling `at` from `pitch`, zoomed out to `zoom`, over the
/// world of [`world`].
fn orbit_at(at: LonLat, zoom: f64, pitch: f64) -> MapFrame {
    let view = View3d {
        pitch,
        ..View3d::default()
    };
    let at = Fixture {
        name: TOKYO.name,
        path: TOKYO.path,
        key: TOKYO.key.clone(),
        center: at,
    };
    Shot {
        fixture: &at,
        zoom,
        view,
        others: Some(&world),
        ..Shot::default()
    }
    .take()
}

fn eye_lens(f: &MapFrame) -> super::Lens {
    super::Lens::new(
        f.center,
        f.zoom,
        f.view3d.expect("3d"),
        f.relief.clone().expect("relief"),
    )
}

/// A valley running north and south through the bare fixture's center,
/// its floor 100 m up and 80 m wide, its sides rising to 900 m about a
/// third of a tile east and west.
fn valley(x: f64, _: f64) -> f32 {
    let c = crate::geo::ll2tile(BARE.center.lon, BARE.center.lat, 14);
    let off = ((x - c.x).abs() - 0.016).max(0.0);
    100.0 + (800.0 * (off / 0.3).min(1.0)) as f32
}

/// Where to stand `away` metres out from the middle of the south-most
/// wall of a Shinjuku building at least `tall` metres high, and the
/// heading that faces the wall; with a negative `away`, inside it.
fn by_a_wall(tall: f32, away: f64) -> (LonLat, f64) {
    let (at, heading, _) = wall_of(tall, away);
    (at, heading)
}

/// [`by_a_wall`], with the wall's ends.
fn wall_of(tall: f32, away: f64) -> (LonLat, f64, [LonLat; 2]) {
    let bytes = std::fs::read(SHINJUKU.path).expect("fixture");
    let styler = Arc::new(Styler::new(ThemeId::Dark, Schema::OpenMapTiles));
    let renderer = Renderer::new(styler, "en".to_string(), 200, 120);
    let scene = super::scene::Scene::new(
        &decode::decode(&bytes),
        &renderer,
        super::scene::meters(&SHINJUKU.key),
    );
    let c = crate::geo::ll2tile(SHINJUKU.center.lon, SHINJUKU.center.lat, 14);
    let (cx, cy) = (
        c.x - f64::from(SHINJUKU.key.x),
        c.y - f64::from(SHINJUKU.key.y),
    );
    let b = scene
        .buildings
        .iter()
        .filter(|b| b.top >= tall && b.rings[0].iter().all(|v| !v.cut))
        .min_by(|a, b| {
            let d = |b: &&super::scene::Building| {
                (f64::from(b.bounds.x) - cx).hypot(f64::from(b.bounds.y) - cy)
            };
            d(a).total_cmp(&d(b))
        })
        .expect("a tall building");
    let ring = &b.rings[0];
    let (i, _) = ring
        .iter()
        .zip(ring.iter().cycle().skip(1))
        .enumerate()
        .filter(|(_, (p, q))| (p.p[0] - q.p[0]).hypot(p.p[1] - q.p[1]) > 4e-3)
        .max_by(|(_, (a, b)), (_, (c, d))| (a.p[1] + b.p[1]).total_cmp(&(c.p[1] + d.p[1])))
        .expect("a long wall");
    let (p, q) = (ring[i].p, ring[(i + 1) % ring.len()].p);
    let mid = [f64::from(p[0] + q[0]) / 2.0, f64::from(p[1] + q[1]) / 2.0];
    let (bx, by) = (f64::from(b.bounds.x), f64::from(b.bounds.y));
    let out = [mid[0] - bx, mid[1] - by];
    let len = out[0].hypot(out[1]);
    let m = 40_075_016.686 * SHINJUKU.center.lat.to_radians().cos() / 16384.0;
    let k = away / m / len;
    let (x, y) = (mid[0] + out[0] * k, mid[1] + out[1] * k);
    let at = crate::geo::tile2ll(
        f64::from(SHINJUKU.key.x) + x,
        f64::from(SHINJUKU.key.y) + y,
        14,
    );
    let heading = (-out[0]).atan2(out[1]).to_degrees().rem_euclid(360.0);
    let end = |e: [f32; 2]| {
        crate::geo::tile2ll(
            f64::from(SHINJUKU.key.x) + f64::from(e[0]),
            f64::from(SHINJUKU.key.y) + f64::from(e[1]),
            14,
        )
    };
    (at, heading, [end(p), end(q)])
}

fn drawn_cells(f: &MapFrame) -> usize {
    f.cells
        .iter()
        .filter(|c| c.ch != '\u{2800}' && c.ch != ' ')
        .count()
}

#[test]
fn an_eye_on_the_street_looking_level() {
    let f = eye_at(
        &SHINJUKU,
        SHINJUKU.center,
        (0.0, 0.0, 2.0),
        None,
        None,
        &Overlays::default(),
    );
    compare("eye-shinjuku-0-level-2m", &f.to_ansi());
}

#[test]
fn an_eye_on_the_street_looking_up() {
    let f = eye_at(
        &SHINJUKU,
        SHINJUKU.center,
        (0.0, -30.0, 2.0),
        None,
        None,
        &Overlays::default(),
    );
    compare("eye-shinjuku-0-up30-2m", &f.to_ansi());
}

/// A street of low houses west of the Shinjuku towers.
const LOW_STREET: LonLat = LonLat {
    lon: 139.686830,
    lat: 35.688078,
};

#[test]
fn an_eye_on_a_street_of_low_houses() {
    for (name, high) in [("2m", 2.0), ("10m", 10.0)] {
        let f = eye_at(
            &SHINJUKU,
            LOW_STREET,
            (342.0, 0.0, high),
            None,
            None,
            &Overlays::default(),
        );
        compare(&format!("eye-shinjuku-low-street-{name}"), &f.to_ansi());
    }
}

#[test]
fn an_eye_by_a_wall() {
    let (at, heading) = by_a_wall(30.0, 12.0);
    let f = eye_at(
        &SHINJUKU,
        at,
        (heading + 20.0, -10.0, 1.5),
        None,
        None,
        &Overlays::default(),
    );
    assert!(drawn_cells(&f) > COLS * ROWS / 4, "{}", drawn_cells(&f));
    compare("eye-shinjuku-wall-1.5m", &f.to_ansi());
}

#[test]
fn an_eye_in_a_valley_looking_up_the_mountain() {
    let f = eye_at(
        &BARE,
        BARE.center,
        (15.0, -20.0, 2.0),
        Some(&valley),
        Some(&countryside),
        &Overlays::default(),
    );
    compare("eye-valley-15-up20-2m", &f.to_ansi());
}

#[test]
fn eye_views_draw_without_panicking() {
    let bytes = std::fs::read(SHINJUKU.path).expect("fixture");
    let tile = decode::decode(&bytes);
    let styler = Arc::new(Styler::new(ThemeId::Dark, Schema::OpenMapTiles));
    let mut view3d = View3dRenderer::new();
    let mut flat = |_: &TileKey| Some(Grid::from_fn(|_| 40.0));
    let mut steep = |key: &TileKey| {
        let s = (14.0 - f64::from(key.z)).exp2();
        let (x, y) = (f64::from(key.x) * s, f64::from(key.y) * s);
        let peak = cone(&SHINJUKU, 900.0, 0.5, 0.0);
        Some(Grid::from_fn(|[u, v]| {
            peak(x + f64::from(u) * s, y + f64::from(v) * s)
        }))
    };
    for (cols, rows) in [(1, 1), (3, 2), (12, 4), (30, 10), (250, 35)] {
        let (width, height) = crate::map::render::canvas_size(cols, rows);
        let renderer = Renderer::new(styler.clone(), "en".to_string(), width, height);
        let vp = Viewport {
            aspect: 1.0,
            center: SHINJUKU.center,
            zoom: 15.0,
            width,
            height,
            heading: 0.0,
            view3d: None,
            hold: None,
        };
        for pitch in [-60.0, 0.0, 12.0, 90.0] {
            for high in [0.0, 1.5, 5000.0] {
                for terrain in 0..3 {
                    let view = View3d {
                        heading: 137.0,
                        pitch,
                        alt: Some(crate::map::Alt {
                            m: high,
                            sea: false,
                            eye: true,
                        }),
                        ..View3d::default()
                    };
                    let grids: Option<super::GridSource<'_>> = match terrain {
                        1 => Some(&mut flat),
                        2 => Some(&mut steep),
                        _ => None,
                    };
                    let what = format!("{cols}x{rows} pitch {pitch} high {high} terrain {terrain}");
                    let frame = view3d.draw(
                        &FrameRequest {
                            vp: &vp,
                            view,
                            renderer: &renderer,
                            overlays: &Default::default(),
                            objects: &Default::default(),
                            time: 0.0,
                        },
                        |key, f| {
                            if *key == SHINJUKU.key {
                                f(&tile);
                            }
                        },
                        None,
                        grids,
                    );
                    assert_eq!(
                        (frame.cols as usize, frame.rows as usize),
                        (width / 2, height / 4),
                        "{what}"
                    );
                    let lens = eye_lens(&frame);
                    let eye = lens.eye();
                    assert!(eye.alt.is_finite() && eye.at.lon.is_finite(), "{what}");
                    for (x, y) in [(0.0, 0.0), (width as f32 / 2.0, height as f32 - 1.0)] {
                        if let Some(ll) = lens.ground(x, y) {
                            assert!(ll.lon.is_finite() && ll.lat.is_finite(), "{what}");
                        }
                    }
                    if let Some((x, y)) = lens.screen(SHINJUKU.center, 0.0, false) {
                        assert!(x.is_finite() && y.is_finite(), "{what}");
                    }
                }
            }
        }
    }
}

#[test]
fn the_eye_report_puts_the_eye_where_it_was_set() {
    for ground in [None, Some(&valley as &dyn Fn(f64, f64) -> f32)] {
        for (pitch, high) in [(-60.0, 1.5), (0.0, 2.0), (45.0, 120.0), (90.0, 30.0)] {
            let f = eye_at(
                &BARE,
                BARE.center,
                (30.0, pitch, high),
                ground,
                None,
                &Overlays::default(),
            );
            let lens = eye_lens(&f);
            let base = lens.world().elevation(BARE.center).map_or(0.0, f64::from);
            assert!(ground.is_none() || base > 99.0, "{base}");
            let eye = lens.eye();
            assert!(
                (eye.at.lon - BARE.center.lon).abs() < 1e-6,
                "{pitch} {high}"
            );
            assert!(
                (eye.at.lat - BARE.center.lat).abs() < 1e-6,
                "{pitch} {high}"
            );
            assert!(
                (eye.alt - (base + high)).abs() < 0.01,
                "{} {pitch} {high}",
                eye.alt
            );
            assert_eq!(eye.min_look_down, crate::map::camera::MIN_EYE_PITCH);
            assert_eq!(eye.row, 0.5);
        }
    }
}

/// A mark `north` and `east` metres from the bare fixture's center,
/// `alt` metres up.
fn mark_off(north: f64, east: f64, alt: f32) -> (LonLat, Overlays) {
    let m = 111_320.0;
    let at = LonLat {
        lon: BARE.center.lon + east / (m * BARE.center.lat.to_radians().cos()),
        lat: BARE.center.lat + north / m,
    };
    let overlays = Overlays {
        inset: None,
        lines: Vec::new(),
        marks: vec![UserMark {
            at,
            alt,
            sea: false,
            text: "X".to_string(),
            color: Indexed(201),
            skip: 0,
        }],
    };
    (at, overlays)
}

#[test]
fn the_lens_finds_marks_an_eye_sees() {
    let mut seen = 0;
    for ground in [None, Some(&valley as &dyn Fn(f64, f64) -> f32)] {
        for (pitch, high) in [(0.0, 2.0), (-30.0, 2.0), (45.0, 60.0), (90.0, 200.0)] {
            for (north, east, alt) in [
                (40.0, 5.0, 0.0),
                (120.0, -30.0, 0.0),
                (15.0, 0.0, 0.0),
                (-40.0, 0.0, 0.0),
            ] {
                let (at, overlays) = mark_off(north, east, alt);
                let f = eye_at(
                    &BARE,
                    BARE.center,
                    (0.0, pitch, high),
                    ground,
                    None,
                    &overlays,
                );
                let drawn = f
                    .cells
                    .iter()
                    .position(|c| c.ch == 'X' && c.fg == Indexed(201))
                    .map(|i| (i % COLS, i / COLS));
                let lens = eye_lens(&f);
                let found = lens
                    .screen(at, alt, false)
                    .map(|(x, y)| ((x / 2.0) as usize, (y / 4.0) as usize));
                let what = format!("{pitch} {high} mark {north} {east} {alt}");
                assert_eq!(found, drawn, "{what}");
                if north < 0.0 && pitch < 90.0 {
                    assert_eq!(drawn, None, "behind the eye: {what}");
                }
                seen += usize::from(drawn.is_some());
                if alt == 0.0
                    && ground.is_none()
                    && let Some((col, row)) = found
                {
                    let (x, y) = (col as f32 * 2.0 + 1.0, row as f32 * 4.0 + 2.0);
                    let ll = lens.ground(x, y).expect("ground under a mark");
                    let back = lens.screen(ll, 0.0, false).expect("on screen");
                    assert_eq!(
                        ((back.0 / 2.0) as usize, (back.1 / 4.0) as usize),
                        (col, row),
                        "{what}"
                    );
                }
            }
        }
    }
    assert!(seen > 10, "{seen}");
}

#[test]
fn an_eye_inside_a_building_sees_no_noise() {
    let (at, heading) = by_a_wall(30.0, -6.0);
    for pitch in [0.0, -45.0] {
        let f = eye_at(
            &SHINJUKU,
            at,
            (heading, pitch, 2.0),
            None,
            None,
            &Overlays::default(),
        );
        assert!(
            drawn_cells(&f) < COLS * ROWS / 2,
            "{pitch}: {}",
            drawn_cells(&f)
        );
    }
}

/// A tile of the bare fixture with a block 120 m square and 20 m high
/// 140 m north and 40 m west of the center, and, `podium` metres up, a
/// part 40 m square floating 240 m north and 60 m east.
fn blocks(key: &TileKey, podium: f64) -> decode::DecodedTile {
    use crate::map::tile::decode::{Feature, TileLayer, TilePoint};
    use crate::map::tile::{PropertyValue, Props};

    const EXTENT: f64 = 4096.0;
    let c = crate::geo::ll2tile(BARE.center.lon, BARE.center.lat, 14);
    let m = 40_075_016.686 * BARE.center.lat.to_radians().cos() / 16384.0;
    let s = (f64::from(key.z) - 14.0).exp2();
    let local = |dx: f64, dy: f64| TilePoint {
        x: (((c.x + dx / m) * s - f64::from(key.x)) * EXTENT) as i16,
        y: (((c.y + dy / m) * s - f64::from(key.y)) * EXTENT) as i16,
    };
    let mut features = Vec::new();
    for (east, north, half, base) in [(-40.0, 140.0, 60.0, 0.0), (60.0, 240.0, 20.0, podium)] {
        let ring: Vec<TilePoint> = [
            (-1.0, -1.0),
            (1.0, -1.0),
            (1.0, 1.0),
            (-1.0, 1.0),
            (-1.0, -1.0),
        ]
        .map(|(dx, dy)| local(dx * half + east, dy * half - north))
        .to_vec();
        let xs: Vec<f64> = ring.iter().map(|p| f64::from(p.x)).collect();
        let ys: Vec<f64> = ring.iter().map(|p| f64::from(p.y)).collect();
        let mut p = Props::new();
        p.insert(Arc::from("$type"), PropertyValue::String("Polygon".into()));
        p.insert(
            Arc::from("render_height"),
            PropertyValue::Number(base + 20.0),
        );
        p.insert(Arc::from("render_min_height"), PropertyValue::Number(base));
        features.push(Feature {
            layer_name: Arc::from("building"),
            properties: Arc::new(p),
            points: Arc::new(vec![ring]),
            min_x: xs.iter().copied().fold(f64::MAX, f64::min),
            max_x: xs.iter().copied().fold(f64::MIN, f64::max),
            min_y: ys.iter().copied().fold(f64::MAX, f64::min),
            max_y: ys.iter().copied().fold(f64::MIN, f64::max),
        });
    }
    let mut tile = decode::DecodedTile::empty();
    if features
        .iter()
        .any(|f| f.max_x >= 0.0 && f.max_y >= 0.0 && f.min_x <= EXTENT && f.min_y <= EXTENT)
    {
        tile.layers.insert(
            "building".to_string(),
            TileLayer {
                extent: EXTENT as u32,
                tree: rstar::RTree::bulk_load(features),
            },
        );
    }
    tile
}

/// Whether anything other than the terrain's dots is drawn within a row
/// and three columns of `(col, row)`.
fn drawn_near(f: &MapFrame, col: usize, row: usize) -> bool {
    let dots = f.cells[(ROWS - 1) * COLS + col].fg;
    let cols = col.saturating_sub(3)..=(col + 3).min(COLS - 1);
    (row.saturating_sub(1)..=(row + 1).min(ROWS - 1)).any(|r| {
        cols.clone().any(|k| {
            let c = &f.cells[r * COLS + k];
            c.ch != '\u{2800}' && c.ch != ' ' && c.fg != dots
        })
    })
}

#[test]
fn walls_reach_down_to_the_ground_on_a_slope() {
    let c = crate::geo::ll2tile(BARE.center.lon, BARE.center.lat, 14);
    let m = 40_075_016.686 * BARE.center.lat.to_radians().cos() / 16384.0;
    let at = |east: f64, north: f64| LonLat {
        lon: BARE.center.lon + east / (111_320.0 * BARE.center.lat.to_radians().cos()),
        lat: BARE.center.lat + north / 111_320.0,
    };
    for tilt in [-0.08, 0.08] {
        // Rising east (or west) across the block, level north and south.
        let ramp = move |x: f64, _: f64| 300.0 + (tilt * (x - c.x) * m) as f32;
        let others = |key: &TileKey| blocks(key, 30.0);
        let f = eye_at(
            &BARE,
            BARE.center,
            (0.0, 0.0, 1.5),
            Some(&ramp),
            Some(&others),
            &Overlays::default(),
        );
        let lens = eye_lens(&f);
        for east in [-30.0, 15.0] {
            let (x, y) = lens
                .screen(at(east, 80.0), 0.0, false)
                .expect("the foot of the wall");
            let (col, row) = ((x / 2.0) as usize, (y / 4.0) as usize);
            assert!(
                drawn_near(&f, col, row),
                "tilt {tilt} east {east}: no foot at row {row}"
            );
        }
        // The part on a podium stays up: none of its colors below it.
        let face = at(60.0, 220.0);
        let row_of = |alt: f32| {
            lens.screen(face, alt, false)
                .map_or(0, |(_, y)| (y / 4.0) as usize)
        };
        let col = (lens.screen(face, 30.0, false).expect("the part").0 / 2.0) as usize;
        let cell = |r: usize| &f.cells[r * COLS + col];
        let colors: Vec<Color> = (row_of(50.0)..=row_of(30.0))
            .map(cell)
            .filter(|c| c.ch != '\u{2800}' && c.ch != ' ')
            .map(|c| c.fg)
            .collect();
        assert!(!colors.is_empty(), "tilt {tilt}: no part");
        let below = (row_of(30.0) + 2..=row_of(0.0)).find(|&r| colors.contains(&cell(r).fg));
        assert_eq!(below, None, "tilt {tilt}: the part reaches down");
    }
}

#[test]
fn the_lens_rebuilds_the_camera_the_frame_was_drawn_with() {
    let flat = |_: f64, _: f64| 40.0;
    let peak = cone(&BARE, 2500.0, 1.5, -1.0);
    let grounds: [Option<&dyn Fn(f64, f64) -> f32>; 4] =
        [None, Some(&flat), Some(&peak), Some(&valley)];
    let alt = |m: f64, sea: bool, eye: bool| Some(crate::map::Alt { m, sea, eye });
    let views = [
        (None, 12.0),
        (None, 70.0),
        (alt(30.0, false, false), 35.0),
        (alt(2000.0, false, false), 50.0),
        (alt(3000.0, true, false), 35.0),
        (alt(2.0, false, true), 80.0),
        (alt(300.0, false, true), 30.0),
        (alt(1500.0, false, true), -20.0),
        (alt(1200.0, true, true), 60.0),
    ];
    let spots: Vec<(LonLat, f32)> = (-6..=6)
        .flat_map(|i| (-6..=6).map(move |j| (i, j)))
        .flat_map(|(i, j)| {
            let at = LonLat {
                lon: BARE.center.lon + 0.004 * f64::from(i),
                lat: BARE.center.lat + 0.004 * f64::from(j),
            };
            [(at, 0.0), (at, 300.0)]
        })
        .collect();
    let (mut seen, mut climbed) = (0, 0);
    for (name, ground) in ["none", "flat", "peak", "valley"].into_iter().zip(grounds) {
        for (alt, pitch) in views {
            let view = View3d {
                heading: 30.0,
                pitch,
                alt,
                ..View3d::default()
            };
            let mut r = View3dRenderer::new();
            let f = Shot {
                fixture: &BARE,
                view,
                ground,
                ..Shot::default()
            }
            .take_by(&mut r);
            let relief = f.relief.clone().expect("relief");
            climbed += usize::from(relief.lift > 0.0);
            let (cam, at) = r.drawn.take().expect("drawn");
            let drawn = super::place::Place {
                cam: &cam,
                relief: &relief,
                at,
                globe: None,
            };
            let lens = eye_lens(&f);
            let (mut worst, mut apart) = (0.0_f32, 0);
            for &(ll, up) in &spots {
                match (drawn.at(ll, up, false), lens.screen(ll, up, false)) {
                    (Some(a), Some(b)) => {
                        worst = worst.max((a.0 - b.0).hypot(a.1 - b.1));
                        seen += 1;
                    }
                    (None, None) => {}
                    _ => apart += 1,
                }
            }
            eprintln!("{name} {alt:?} {pitch}: {worst:.3} dots apart, {apart} on one only");
            assert!(worst < 0.01 && apart == 0, "{name} {alt:?} {pitch}");
        }
    }
    assert!(seen > 400 && climbed > 0, "{seen} {climbed}");
}

/// The sky that follows the clock is the sky of the time the frame is
/// drawn for.
#[test]
fn the_clocks_sky_is_the_sky_of_the_draws_time() {
    let bytes = std::fs::read(TOKYO.path).expect("fixture");
    let tile = decode::decode(&bytes);
    let (width, height) = (COLS * 2, ROWS * 4);
    let styler = Styler::new(ThemeId::Dark, Schema::OpenMapTiles);
    let renderer = Renderer::new(Arc::new(styler), "en".to_string(), width, height);
    let vp = Viewport {
        aspect: 1.0,
        center: TOKYO.center,
        zoom: 15.5,
        width,
        height,
        heading: 0.0,
        view3d: None,
        hold: None,
    };
    let view = View3d {
        heading: 0.0,
        pitch: 12.0,
        alt: None,
        ..View3d::default()
    };
    let draw = |when: Sky, time: f64| {
        let mut r = View3dRenderer::new();
        r.sky = SkyLook {
            when,
            blocks: true,
            truecolor: true,
            stars: true,
        };
        let mut no_grid = |_: &TileKey| None;
        r.draw(
            &FrameRequest {
                vp: &vp,
                view,
                renderer: &renderer,
                overlays: &Overlays::default(),
                objects: &Objects::default(),
                time,
            },
            |key, f| {
                if *key == TOKYO.key {
                    f(&tile);
                }
            },
            None,
            Some(&mut no_grid),
        )
        .to_ansi()
    };
    let sunset = SUNSET as f64;
    assert_eq!(draw(Sky::Clock, sunset), draw(Sky::At(SUNSET), 0.0));
    assert_ne!(
        draw(Sky::Clock, sunset),
        draw(Sky::Clock, sunset + 6.0 * 3600.0)
    );
}

#[test]
fn shinjuku_banked_through_a_wide_lens() {
    let view = View3d {
        heading: 120.0,
        pitch: 30.0,
        fov: 90.0,
        roll: -20.0,
        ..View3d::default()
    };
    let f = Shot {
        view,
        ..Shot::default()
    }
    .take();
    compare("shinjuku-120-30-fov90-roll-20", &f.to_ansi());
}

#[test]
fn an_eye_on_the_street_looking_straight_up() {
    let f = eye_at(
        &SHINJUKU,
        SHINJUKU.center,
        (0.0, -90.0, 2.0),
        None,
        None,
        &Overlays::default(),
    );
    compare("eye-shinjuku-0-up90-2m", &f.to_ansi());
}

#[test]
fn a_level_camera_circling_a_point_over_the_towers() {
    let view = View3d {
        heading: 30.0,
        pitch: 0.0,
        alt: Some(crate::map::Alt {
            m: 240.0,
            sea: true,
            eye: false,
        }),
        ..View3d::default()
    };
    let flat = |_: f64, _: f64| 40.0_f32;
    let f = Shot {
        view,
        ground: Some(&flat),
        ..Shot::default()
    }
    .take();
    compare("shinjuku-30-level-200m", &f.to_ansi());
}

#[test]
fn a_banked_camera_tilts_the_horizon() {
    // Flat ground and terrain alike: the sky lies over a line that
    // rises to the right when the camera banks right side down.
    let flat = |_: f64, _: f64| 40.0_f32;
    let grounds: [Option<&dyn Fn(f64, f64) -> f32>; 2] = [None, Some(&flat)];
    for ground in grounds {
        let frame = |roll: f64, when: Sky| {
            let view = View3d {
                heading: 0.0,
                pitch: 12.0,
                roll,
                ..View3d::default()
            };
            let mut r = View3dRenderer::new();
            r.sky = SkyLook {
                when,
                truecolor: true,
                stars: true,
                blocks: false,
            };
            Shot {
                view,
                ground,
                ..Shot::default()
            }
            .take_by(&mut r)
        };
        // Cells of sky in the left and the right third: those a sky colors.
        let sky = |roll: f64| {
            let (on, off) = (
                frame(roll, Sky::At(SUNSET - 5 * 3600)),
                frame(roll, Sky::Off),
            );
            let third = |cols: std::ops::Range<usize>| {
                (0..ROWS)
                    .flat_map(|r| cols.clone().map(move |c| r * COLS + c))
                    .filter(|&i| on.cells[i].bg != off.cells[i].bg)
                    .count()
            };
            (third(0..COLS / 3), third(COLS - COLS / 3..COLS))
        };
        let (left, right) = sky(0.0);
        assert!(left > 30 && right > 30, "{left} {right}");
        let (banked_left, banked_right) = sky(20.0);
        assert!(
            banked_left > left + 60 && banked_right + 20 < right,
            "{banked_left} {banked_right} from {left} {right}"
        );
    }
}

/// Land in boxes of west, south, east and north in degrees, the sea
/// round them, and a border down the 120th meridian across the first:
/// the same world at every zoom.
const LANDS: [[f64; 4]; 4] = [
    [100.0, 25.0, 145.0, 60.0],
    [-130.0, 15.0, -70.0, 55.0],
    [-60.0, 60.0, -20.0, 83.0],
    [115.0, -38.0, 150.0, -15.0],
];

fn world(key: &TileKey) -> decode::DecodedTile {
    use crate::map::tile::decode::{Feature, TileLayer, TilePoint};
    use crate::map::tile::{PropertyValue, Props};

    const EXTENT: f64 = 4096.0;
    let local = |lon: f64, lat: f64| {
        let t = crate::geo::ll2tile(lon, lat, key.z);
        (t.x - f64::from(key.x), t.y - f64::from(key.y))
    };
    let point = |(x, y): (f64, f64)| TilePoint {
        x: (x.clamp(0.0, 1.0) * EXTENT) as i16,
        y: (y.clamp(0.0, 1.0) * EXTENT) as i16,
    };
    let feature =
        |layer: &str, kind: &str, props: &[(&str, PropertyValue)], rings: Vec<Vec<TilePoint>>| {
            let mut p = Props::new();
            p.insert(Arc::from("$type"), PropertyValue::String(kind.into()));
            for (k, v) in props {
                p.insert(Arc::from(*k), v.clone());
            }
            Feature {
                layer_name: Arc::from(layer),
                properties: Arc::new(p),
                points: Arc::new(rings),
                min_x: 0.0,
                max_x: EXTENT,
                min_y: 0.0,
                max_y: EXTENT,
            }
        };
    let corners = |(x0, y0): (f64, f64), (x1, y1): (f64, f64)| {
        [(x0, y0), (x1, y0), (x1, y1), (x0, y1), (x0, y0)]
            .map(point)
            .to_vec()
    };
    let mut rings = vec![corners((0.0, 0.0), (1.0, 1.0))];
    let mut sea = true;
    for [w, s, e, n] in LANDS {
        let ((x0, y1), (x1, y0)) = (local(w, s), local(e, n));
        if x0 >= 1.0 || x1 <= 0.0 || y0 >= 1.0 || y1 <= 0.0 {
            continue;
        }
        if x0 <= 0.0 && x1 >= 1.0 && y0 <= 0.0 && y1 >= 1.0 {
            sea = false;
        }
        let mut hole = corners((x0, y0), (x1, y1));
        hole.reverse();
        rings.push(hole);
    }
    let mut tile = decode::DecodedTile::empty();
    let mut layer = |name: &str, f: Feature| {
        tile.layers.insert(
            name.to_string(),
            TileLayer {
                extent: EXTENT as u32,
                tree: rstar::RTree::bulk_load(vec![f]),
            },
        );
    };
    if sea {
        let class = [("class", PropertyValue::String("ocean".into()))];
        layer("water", feature("water", "Polygon", &class, rings));
    }
    let ((x, y1), (_, y0)) = (local(120.0, 25.0), local(120.0, 60.0));
    if (0.0..1.0).contains(&x) && y0 < 1.0 && y1 > 0.0 {
        let level = [("admin_level", PropertyValue::Number(2.0))];
        let line = vec![point((x, y0)), point((x, y1))];
        layer(
            "boundary",
            feature("boundary", "LineString", &level, vec![line]),
        );
    }
    tile
}

const JAPAN: LonLat = LonLat {
    lon: 138.0,
    lat: 36.0,
};

/// An eye `high` metres over `at` looking at the world of [`world`],
/// compared with its golden file.
fn check_globe(name: &str, at: LonLat, view: (f64, f64, f64), overlays: &Overlays) -> MapFrame {
    let f = eye_at(&TOKYO, at, view, None, Some(&world), overlays);
    compare(&format!("globe-{name}"), &f.to_ansi());
    f
}

#[test]
fn the_earth_from_2000_km_straight_down() {
    check_globe(
        "2000km-down",
        JAPAN,
        (0.0, 90.0, 2_000_000.0),
        &Overlays::default(),
    );
}

#[test]
fn the_earth_from_36000_km_with_marks_and_a_line() {
    let mark = |lon: f64, lat: f64, text: &str| UserMark {
        at: LonLat { lon, lat },
        alt: 0.0,
        sea: true,
        text: text.to_string(),
        color: Indexed(201),
        skip: 0,
    };
    let overlays = Overlays {
        lines: vec![UserPolyline {
            coords: vec![
                LonLat {
                    lon: 90.0,
                    lat: 0.0,
                },
                LonLat {
                    lon: 180.0,
                    lat: 0.0,
                },
                LonLat {
                    lon: -90.0,
                    lat: 0.0,
                },
            ],
            color: Indexed(226),
            alts: Vec::new(),
            halo: true,
        }],
        marks: vec![mark(138.0, 36.0, "X"), mark(-60.0, -30.0, "Y")],
        inset: None,
    };
    let f = check_globe("36000km", JAPAN, (0.0, 83.0, 36_000_000.0), &overlays);
    let drawn = |ch: char| f.cells.iter().any(|c| c.ch == ch && c.fg == Indexed(201));
    // Japan faces the eye, South America is round the back.
    assert!(drawn('X') && !drawn('Y'));
}

#[test]
fn the_north_pole_from_5000_km() {
    let pole = LonLat {
        lon: 0.0,
        lat: 85.0,
    };
    check_globe("pole", pole, (0.0, 90.0, 5_000_000.0), &Overlays::default());
}

/// An aircraft model 80 m long, `ahead` metres in front of an eye `high`
/// metres up over `at`, looking north 30 degrees down, or lying on the
/// ground `ahead` metres north of the eye's foot with `on_ground`.
fn model_by_eye(at: LonLat, high: f64, ahead: f64, on_ground: bool) -> Objects {
    let (north, down) = if on_ground {
        (ahead, high)
    } else {
        (
            ahead * 30f64.to_radians().cos(),
            ahead * 30f64.to_radians().sin(),
        )
    };
    let mut objects = Objects::default();
    objects.apply([ObjectOp::Put {
        id: 0,
        object: Object::Model(Model {
            pose: Pose {
                at: LonLat {
                    lon: at.lon,
                    lat: at.lat + north / 111_195.0,
                },
                alt: high - down,
                sea: false,
                heading: 90.0,
                pitch: 0.0,
                roll: 0.0,
            },
            segments: Arc::from([
                [0.0, -2.0, 0.0, 0.0, 2.0, 0.0],
                [-1.5, 0.0, 0.0, 1.5, 0.0, 0.0],
                [0.0, -2.0, 0.0, 0.0, -2.0, 1.0],
            ]),
            scale: 20.0,
            color: Indexed(202),
            faces: Arc::from([]),
            face_colors: Arc::from([]),
            unlit: false,
            shadow: false,
        }),
    }]);
    objects
}

fn eye_with(at: LonLat, view: (f64, f64, f64), objects: &Objects) -> MapFrame {
    let (heading, pitch, high) = view;
    let view = View3d {
        heading,
        pitch,
        alt: Some(crate::map::Alt {
            m: high,
            sea: false,
            eye: true,
        }),
        ..View3d::default()
    };
    let at = Fixture {
        name: TOKYO.name,
        path: TOKYO.path,
        key: TOKYO.key.clone(),
        center: at,
    };
    Shot {
        fixture: &at,
        view,
        objects,
        others: Some(&world),
        ..Shot::default()
    }
    .take()
}

#[test]
fn a_model_beside_an_eye_high_over_the_ball_is_drawn_whole() {
    for high in [1_100_000.0, 2_500_000.0] {
        let near = eye_with(
            JAPAN,
            (0.0, 30.0, high),
            &model_by_eye(JAPAN, high, 200.0, false),
        );
        let cells = colored(&near, Indexed(202)).len();
        assert!(cells > 20, "{high}: {cells} cells");
        if high > 2_000_000.0 {
            compare("globe-model-2500km", &near.to_ansi());
        }
        // One on the ground a few hundred km off is still a dot on the ball.
        let far = eye_with(
            JAPAN,
            (0.0, 30.0, high),
            &model_by_eye(JAPAN, high, 400_000.0, true),
        );
        assert!(colored(&far, Indexed(202)).len() <= 1, "{high}");
    }
}

/// The zooms of the terrain grids a frame asks for with the camera
/// `high` metres up, looking down at `pitch`.
fn grid_zooms(high: f64, sea: bool, eye: bool, pitch: f64) -> Vec<u32> {
    let (width, height) = (COLS * 2, ROWS * 4);
    let styler = Styler::new(ThemeId::Dark, Schema::OpenMapTiles);
    let renderer = Renderer::new(Arc::new(styler), "en".to_string(), width, height);
    let vp = Viewport {
        aspect: 1.0,
        center: JAPAN,
        zoom: 15.5,
        width,
        height,
        heading: 0.0,
        view3d: None,
        hold: None,
    };
    let mut zooms = Vec::new();
    let mut grid = |key: &TileKey| {
        zooms.push(key.z);
        Some(Grid::from_fn(|_| 3000.0))
    };
    let mut r = View3dRenderer::new();
    for _ in 0..2 {
        r.draw(
            &FrameRequest {
                vp: &vp,
                view: View3d {
                    heading: 0.0,
                    pitch,
                    alt: Some(crate::map::Alt { m: high, sea, eye }),
                    ..View3d::default()
                },
                renderer: &renderer,
                overlays: &Overlays::default(),
                objects: &Default::default(),
                time: 0.0,
            },
            |_, _| {},
            None,
            Some(&mut grid as super::GridSource<'_>),
        );
    }
    zooms
}

#[test]
fn far_above_the_ground_no_z14_grid_is_asked_for() {
    for (sea, eye, pitch) in [(true, true, 80.0), (false, true, 30.0), (true, false, 35.0)] {
        let low = grid_zooms(2000.0, sea, eye, pitch);
        assert!(low.contains(&14), "{sea} {eye}: {low:?}");
        for high in [30_000.0, 422_000.0] {
            let far = grid_zooms(high, sea, eye, pitch);
            assert!(!far.contains(&14), "{high} {sea} {eye}: {far:?}");
        }
    }
}

/// `model_by_eye`'s model `ahead` metres north of the eye's foot, `alt`
/// metres over the sea and `scale` times as big.
fn model_on_ball(at: LonLat, ahead: f64, alt: f64, scale: f32) -> Objects {
    let mut objects = model_by_eye(at, 0.0, ahead, true);
    objects.apply([ObjectOp::Put {
        id: 0,
        object: Object::Model(Model {
            pose: Pose {
                at: LonLat {
                    lon: at.lon,
                    lat: at.lat + ahead / 111_195.0,
                },
                alt,
                sea: true,
                heading: 90.0,
                pitch: 0.0,
                roll: 0.0,
            },
            segments: Arc::from([
                [0.0, -2.0, 0.0, 0.0, 2.0, 0.0],
                [-1.5, 0.0, 0.0, 1.5, 0.0, 0.0],
            ]),
            scale,
            color: Indexed(202),
            faces: Arc::from([]),
            face_colors: Arc::from([]),
            unlit: false,
            shadow: false,
        }),
    }]);
    objects
}

#[test]
fn a_big_model_past_the_seam_stands_on_the_ball_whole() {
    let view = (0.0, 90.0, 8_000_000.0);
    let cells = |ahead: f64, scale: f32| {
        colored(
            &eye_with(JAPAN, view, &model_on_ball(JAPAN, ahead, 400_000.0, scale)),
            Indexed(202),
        )
        .len()
    };
    // A cross 1000 km across, 400 km up, 1000 km off: a shape, not a dot.
    let big = cells(1_000_000.0, 250_000.0);
    assert!(big > 6, "{big} cells");
    assert_eq!(cells(1_000_000.0, 20.0), 1, "true size is a dot");
    // Round the back of the ball it is hidden.
    assert_eq!(cells(15_000_000.0, 250_000.0), 0);
}

#[test]
fn halfway_up_the_band_the_near_ground_meets_the_ball() {
    let off_the_coast = LonLat {
        lon: 146.0,
        lat: 36.0,
    };
    check_globe(
        "band",
        off_the_coast,
        (0.0, 45.0, 1_100_000.0),
        &Overlays::default(),
    );
}

#[test]
fn the_lens_finds_the_ground_where_marks_land_seen_from_far_out() {
    for (pitch, high) in [
        (90.0, 2_000_000.0),
        (45.0, 1_100_000.0),
        (83.0, 36_000_000.0),
    ] {
        let at = LonLat {
            lon: 149.0,
            lat: 33.0,
        };
        let f = eye_at(
            &TOKYO,
            at,
            (300.0, pitch, high),
            None,
            Some(&world),
            &Overlays::default(),
        );
        let lens = eye_lens(&f);
        let mut found = 0;
        for y in (2..ROWS * 4).step_by(9) {
            for x in (2..COLS * 2).step_by(13) {
                let (x, y) = (x as f32, y as f32);
                let Some(ll) = lens.ground(x, y) else {
                    continue;
                };
                assert!(!lens.hidden(ll, 0.0, false), "{high} {x} {y}");
                let back = lens.screen(ll, 0.0, false).expect("on screen");
                assert!(
                    (back.0 - x).hypot(back.1 - y) < 1.0,
                    "{high} {x} {y} {back:?}"
                );
                found += 1;
            }
        }
        assert!(found > 20, "{high} {found}");
        let behind = LonLat {
            lon: -31.0,
            lat: -33.0,
        };
        assert!(lens.hidden(behind, 0.0, false) && lens.screen(behind, 0.0, false).is_none());
    }
}

#[test]
fn zoomed_far_out_the_orbit_camera_sees_the_ball() {
    for (name, zoom) in [("orbit-band", 5.0), ("orbit-out", 0.64)] {
        compare(
            &format!("globe-{name}"),
            &orbit_at(JAPAN, zoom, 35.0).to_ansi(),
        );
    }
}

#[test]
fn the_sea_round_the_point_opposite_leaves_the_land_dry() {
    // Over the American box the ball bends in from a sphere larger than
    // the earth's, and the point opposite lies all round its edge, in a
    // sea tile on screen. Over the south the point right behind the ball
    // lies in the sea round the north pole.
    let water = Colors::new(&Shot::default().styler.palette().in_3d(false)).water;
    let (cols, rows) = (236, 63);
    for (lon, lat, zoom) in [(-85.0, 18.0, 3.2), (130.0, -76.0, 2.2)] {
        let fixture = Fixture {
            center: LonLat { lon, lat },
            ..TOKYO
        };
        let f = Shot {
            fixture: &fixture,
            zoom,
            view: look(0.0, 35.0),
            others: Some(&world),
            size: (cols, rows),
            ..Shot::default()
        }
        .take();
        let lens = eye_lens(&f);
        let land: Vec<usize> = (0..rows * cols)
            .filter(|&i| {
                let (x, y) = ((i % cols) as f32 * 2.0 + 1.0, (i / cols) as f32 * 4.0 + 2.0);
                lens.ground(x, y).is_some_and(|ll| {
                    LANDS.iter().any(|&[w, s, e, n]| {
                        (w + 3.0..e - 3.0).contains(&ll.lon) && (s + 3.0..n - 3.0).contains(&ll.lat)
                    })
                })
            })
            .collect();
        let wet = land.iter().filter(|&&i| f.cells[i].fg == water).count();
        assert!(
            land.len() > 100 && wet * 3 < land.len(),
            "{lon} {lat}: {wet} of {} cells of land wet",
            land.len()
        );
    }
}

/// Tiles of sea all round but for `land`, with a lake on it at `lake`
/// (`[west, south, east, north]`).
fn coast(key: &TileKey, land: [f64; 4], lake: [f64; 4]) -> decode::DecodedTile {
    use crate::map::tile::decode::{Feature, TileLayer, TilePoint};
    use crate::map::tile::{PropertyValue, Props};

    const EXTENT: f64 = 4096.0;
    let box_of = |[w, s, e, n]: [f64; 4]| {
        let (a, b) = (
            crate::geo::ll2tile(w, n, key.z),
            crate::geo::ll2tile(e, s, key.z),
        );
        let (x0, y0) = (a.x - f64::from(key.x), a.y - f64::from(key.y));
        let (x1, y1) = (b.x - f64::from(key.x), b.y - f64::from(key.y));
        [(x0, y0), (x1, y0), (x1, y1), (x0, y1), (x0, y0)]
            .map(|(x, y)| TilePoint {
                x: (x.clamp(-0.1, 1.1) * EXTENT) as i16,
                y: (y.clamp(-0.1, 1.1) * EXTENT) as i16,
            })
            .to_vec()
    };
    let water = |class: &str, rings: Vec<Vec<TilePoint>>| {
        let mut p = Props::new();
        p.insert(Arc::from("$type"), PropertyValue::String("Polygon".into()));
        p.insert(Arc::from("class"), PropertyValue::String(class.into()));
        Feature {
            layer_name: Arc::from("water"),
            properties: Arc::new(p),
            points: Arc::new(rings),
            min_x: 0.0,
            max_x: EXTENT,
            min_y: 0.0,
            max_y: EXTENT,
        }
    };
    let mut hole = box_of(land);
    hole.reverse();
    let sea = water("ocean", vec![box_of([-180.0, -85.0, 180.0, 85.0]), hole]);
    let mut tile = decode::DecodedTile::empty();
    tile.layers.insert(
        "water".to_string(),
        TileLayer {
            extent: EXTENT as u32,
            tree: rstar::RTree::bulk_load(vec![sea, water("lake", vec![box_of(lake)])]),
        },
    );
    tile
}

/// Round 4's view of Kanto (zoom 7.6, heading 20, pitch 58) on terrain
/// `ground` (`lon`, `lat`), with `coast`'s tiles.
fn kanto(land: [f64; 4], lake: [f64; 4], ground: &dyn Fn(f64, f64) -> f32) -> MapFrame {
    let at = Fixture {
        center: LonLat {
            lon: 139.75,
            lat: 35.3,
        },
        ..TOKYO
    };
    let others = move |key: &TileKey| coast(key, land, lake);
    let z = TOKYO.key.z;
    let ground = move |x: f64, y: f64| {
        let ll = crate::geo::tile2ll(x, y, z);
        ground(ll.lon, ll.lat)
    };
    Shot {
        fixture: &at,
        zoom: 7.6,
        view: look(20.0, crate::map::camera::engine_pitch(58.0)),
        ground: Some(&ground),
        others: Some(&others),
        size: (240, 67),
        ..Shot::default()
    }
    .take()
}

/// Of the cells whose ground lies in `[west, south, east, north]`, in the
/// frame's lower `share` of rows, how many the water changed from `dry`,
/// and how many there are. Terrain high up takes the water's colour.
fn wet_in(f: &MapFrame, dry: &MapFrame, area: [f64; 4], share: f32) -> (usize, usize) {
    let (cols, rows) = (f.cols as usize, f.rows as usize);
    let lens = eye_lens(f);
    let [w, s, e, n] = area;
    let cells: Vec<usize> = (0..rows * cols)
        .filter(|&i| (i / cols) as f32 >= rows as f32 * (1.0 - share))
        .filter(|&i| {
            let (x, y) = ((i % cols) as f32 * 2.0, (i / cols) as f32 * 4.0);
            [(0.2, 0.2), (1.8, 0.2), (0.2, 3.8), (1.8, 3.8)]
                .iter()
                .all(|(dx, dy)| {
                    lens.ground(x + dx, y + dy)
                        .is_some_and(|ll| (w..e).contains(&ll.lon) && (s..n).contains(&ll.lat))
                })
        })
        .collect();
    let wet = cells
        .iter()
        .filter(|&&i| (f.cells[i].ch, f.cells[i].fg) != (dry.cells[i].ch, dry.cells[i].fg))
        .count();
    (wet, cells.len())
}

const ALL_LAND: [f64; 4] = [-180.0, -85.0, 180.0, 85.0];
const NO_LAND: [f64; 4] = [0.0, 0.0, 1.0, 1.0];
const NO_LAKE: [f64; 4] = [2.0, 2.0, 3.0, 3.0];

#[test]
fn the_near_sea_on_terrain_is_water_out_to_the_far_ground() {
    let flat = |_: f64, _: f64| 0.0;
    let f = kanto(NO_LAND, NO_LAKE, &flat);
    let dry = kanto(ALL_LAND, NO_LAKE, &flat);
    let (wet, sea) = wet_in(&f, &dry, [100.0, 0.0, 180.0, 60.0], 0.4);
    assert!(
        sea > 2000 && wet * 100 >= sea * 98,
        "{wet} of {sea} cells of near sea are water"
    );
}

#[test]
fn a_hill_in_front_of_the_sea_hides_the_water_behind_it() {
    // Land south of 34.9°N, its shore a ridge 1000 m high; sea past it.
    let land = [100.0, 0.0, 180.0, 34.9];
    let ridge = |_: f64, lat: f64| {
        if (34.6..34.9).contains(&lat) {
            1000.0
        } else {
            0.0
        }
    };
    let f = kanto(land, NO_LAKE, &ridge);
    let dry = kanto(ALL_LAND, NO_LAKE, &ridge);
    // Off the shore's edge, where the stepped ground meets the coast.
    let (wet, hill) = wet_in(&f, &dry, [100.0, 34.62, 180.0, 34.88], 1.0);
    assert!(
        hill > 200 && wet * 100 <= hill,
        "{wet} of {hill} cells of the ridge are wet"
    );
    let (wet, sea) = wet_in(&f, &dry, [100.0, 35.0, 180.0, 36.0], 1.0);
    assert!(
        sea > 200 && wet * 100 >= sea * 98,
        "{wet} of {sea} cells of sea behind are water"
    );
}

#[test]
fn a_lake_up_on_a_plateau_near_the_eye_is_water() {
    let land = [120.0, 20.0, 160.0, 50.0];
    let lake = [139.3, 34.75, 140.2, 35.0];
    let plateau = |lon: f64, lat: f64| {
        if (139.1..140.4).contains(&lon) && (34.65..35.1).contains(&lat) {
            600.0
        } else {
            0.0
        }
    };
    let f = kanto(land, lake, &plateau);
    let dry = kanto(ALL_LAND, NO_LAKE, &plateau);
    let (wet, cells) = wet_in(&f, &dry, [139.35, 34.78, 140.15, 34.97], 1.0);
    assert!(
        cells > 50 && wet * 100 >= cells * 95,
        "{wet} of {cells} cells of the lake are water"
    );
    let (wet, dry) = wet_in(&f, &dry, [139.0, 35.2, 141.0, 36.0], 1.0);
    assert!(
        dry > 200 && wet * 100 <= dry,
        "{wet} of {dry} cells of land are wet"
    );
}

#[test]
fn from_far_out_the_night_side_darkens_by_the_sun_at_each_place() {
    let at = Fixture {
        center: JAPAN,
        ..TOKYO
    };
    let view = View3d {
        heading: 0.0,
        pitch: 90.0,
        alt: Some(crate::map::Alt {
            m: 36_000_000.0,
            sea: false,
            eye: true,
        }),
        ..View3d::default()
    };
    let frame = |when| {
        let mut r = View3dRenderer::new();
        r.sky = SkyLook {
            when,
            blocks: true,
            truecolor: false,
            stars: true,
        };
        Shot {
            fixture: &at,
            view,
            others: Some(&world),
            ..Shot::default()
        }
        .take_by(&mut r)
    };
    // The sky over space is night's either way; only the sun differs.
    let (held, lit) = (frame(Sky::Look(SkyTime::Night)), frame(Sky::At(SUNSET)));
    let lens = eye_lens(&lit);
    let light = |c: Color| c.rgb().iter().sum::<i32>();
    let (mut day, mut night, mut darker) = (0, 0, 0);
    for (i, (a, b)) in held.cells.iter().zip(&lit.cells).enumerate() {
        let (x, y) = ((i % COLS) as f32 * 2.0 + 1.0, (i / COLS) as f32 * 4.0 + 2.0);
        let Some(ll) = lens.ground(x, y) else {
            continue;
        };
        let (el, _) = super::sky::sun(ll.lon, ll.lat, SUNSET as f64);
        if el > 8.0 {
            day += 1;
            assert_eq!((a.ch, a.fg, a.bg), (b.ch, b.fg, b.bg), "day at {ll:?}");
        } else if el < -8.0 {
            night += 1;
            darker += usize::from(light(b.bg) < light(a.bg) || light(b.fg) < light(a.fg));
        }
    }
    assert!(day > 200 && night > 200, "day {day} night {night}");
    assert!(darker * 10 > night * 9, "{darker} of {night}");
}

#[test]
fn the_lens_finds_the_ground_under_an_orbit_camera_zoomed_out() {
    for (zoom, pitch) in [(5.5, 35.0), (4.0, 12.0), (2.5, 35.0), (0.64, 60.0)] {
        let f = orbit_at(JAPAN, zoom, pitch);
        let lens = eye_lens(&f);
        let mut found = 0;
        for y in (2..ROWS * 4).step_by(9) {
            for x in (2..COLS * 2).step_by(13) {
                let (x, y) = (x as f32, y as f32);
                let Some(ll) = lens.ground(x, y) else {
                    continue;
                };
                let back = lens.screen(ll, 0.0, false).expect("on screen");
                assert!(
                    (back.0 - x).hypot(back.1 - y) < 1.0,
                    "{zoom} {pitch} {x} {y} {back:?}"
                );
                found += 1;
            }
        }
        assert!(found > 20, "{zoom} {pitch} {found}");
    }
}

/// A night sky that holds still, with stars or without.
fn night(stars: bool) -> SkyLook {
    SkyLook {
        when: Sky::Look(SkyTime::Night),
        blocks: true,
        truecolor: true,
        stars,
    }
}

/// The frames `shot` takes under `sky` with stars and without, and the
/// cells the first laid a star in.
fn with_and_without_stars(
    shot: &dyn Fn() -> Shot<'static>,
    sky: SkyLook,
) -> (MapFrame, MapFrame, Vec<usize>, View3dRenderer) {
    let mut r = View3dRenderer::new();
    r.sky = SkyLook { stars: true, ..sky };
    let on = shot().take_by(&mut r);
    let laid = std::mem::take(&mut r.laid);
    let mut off_r = View3dRenderer::new();
    off_r.sky = SkyLook {
        stars: false,
        ..sky
    };
    let off = shot().take_by(&mut off_r);
    (on, off, laid, r)
}

/// A cell as text and color, to compare.
fn cell(f: &MapFrame, i: usize) -> (char, Color, Color) {
    let c = &f.cells[i];
    (c.ch, c.fg, c.bg)
}

/// The cells stars changed, and of the cells a star was laid in, those
/// `hides` says something covers, each unchanged.
fn hidden_stars(
    on: &MapFrame,
    off: &MapFrame,
    laid: &[usize],
    hides: impl Fn(usize) -> bool,
) -> (Vec<usize>, usize) {
    let changed: Vec<usize> = (0..on.cells.len())
        .filter(|&i| cell(on, i) != cell(off, i))
        .collect();
    let hidden = laid.iter().filter(|&&i| hides(i)).count();
    for &i in laid.iter().filter(|&&i| hides(i)) {
        assert_eq!(
            cell(on, i),
            cell(off, i),
            "a star shows through at cell {i}"
        );
    }
    (changed, hidden)
}

static HILLS: std::sync::LazyLock<Box<dyn Fn(f64, f64) -> f32 + Send + Sync>> =
    std::sync::LazyLock::new(|| Box::new(highlands(&BARE)));

#[test]
fn stars_stay_behind_the_earths_limb() {
    let shot = || {
        let at = Fixture {
            name: TOKYO.name,
            path: TOKYO.path,
            key: TOKYO.key.clone(),
            center: JAPAN,
        };
        let at: &'static Fixture = Box::leak(Box::new(at));
        Shot {
            fixture: at,
            view: View3d {
                heading: 0.0,
                pitch: 35.0,
                alt: Some(crate::map::Alt {
                    m: 2_000_000.0,
                    sea: false,
                    eye: true,
                }),
                ..View3d::default()
            },
            others: Some(&world),
            ..Shot::default()
        }
    };
    let (on, off, laid, r) = with_and_without_stars(&shot, night(true));
    let (cam, at) = r.drawn.clone().expect("drawn");
    let ball = super::globe::Globe::new(&cam, &at, 0.0);
    let earth = |i: usize| {
        let (row, col) = (i / COLS, i % COLS);
        ball.up(&cam, col as f32 * 2.0 + 1.0, row as f32 * 4.0 + 2.0)
            .is_some()
    };
    let (changed, hidden) = hidden_stars(&on, &off, &laid, earth);
    assert!(!changed.is_empty(), "stars over the limb");
    assert!(changed.iter().all(|&i| !earth(i)), "none on the earth");
    assert!(hidden > 0, "some laid behind the earth: {hidden}");
}

#[test]
fn stars_stay_behind_a_ridge() {
    // On the ground 30 tiles south of the hills' 3000 m peak, looking at it.
    let c = crate::geo::ll2tile(BARE.center.lon, BARE.center.lat, BARE.key.z);
    let foot: &'static Fixture = Box::leak(Box::new(Fixture {
        center: crate::geo::tile2ll(c.x, c.y - 30.0, BARE.key.z),
        ..BARE
    }));
    let shot = || Shot {
        fixture: foot,
        view: View3d {
            heading: 0.0,
            pitch: -8.0,
            alt: Some(crate::map::Alt {
                m: 50.0,
                sea: false,
                eye: true,
            }),
            ..View3d::default()
        },
        ground: Some(&**HILLS as &dyn Fn(f64, f64) -> f32),
        others: Some(&countryside),
        ..Shot::default()
    };
    let (on, off, laid, _) = with_and_without_stars(&shot, night(true));
    // The ground's top in each column: the first cell not all sky.
    let open = |c: &crate::map::render::frame::MapCell| c.ch == '▀' || c.ch == ' ';
    let top: Vec<usize> = (0..COLS)
        .map(|col| {
            (0..ROWS)
                .find(|&row| !open(&off.cells[row * COLS + col]))
                .unwrap_or(ROWS)
        })
        .collect();
    let ground = |i: usize| i / COLS >= top[i % COLS];
    let (changed, hidden) = hidden_stars(&on, &off, &laid, ground);
    assert!(!changed.is_empty(), "stars over the hills");
    assert!(changed.iter().all(|&i| !ground(i)), "none on the ground");
    assert!(hidden > 0, "some laid behind the hills: {hidden}");
}

#[test]
fn stars_stay_behind_a_model_and_a_label() {
    let at = LonLat {
        lon: 139.7671,
        lat: 35.6812,
    };
    // A model 300 m square with its outline, 1 km north of an eye 1 km
    // up, and long labels farther off.
    let mut objects = Objects::default();
    objects.apply([ObjectOp::Put {
        id: 0,
        object: Object::Model(Model {
            pose: Pose {
                at: LonLat {
                    lon: at.lon,
                    lat: at.lat + 1000.0 / 111_195.0,
                },
                alt: 1000.0,
                sea: false,
                heading: 0.0,
                pitch: 0.0,
                roll: 0.0,
            },
            segments: Arc::from([
                [-1.0, 0.0, -1.0, 1.0, 0.0, -1.0],
                [1.0, 0.0, -1.0, 1.0, 0.0, 1.0],
                [1.0, 0.0, 1.0, -1.0, 0.0, 1.0],
                [-1.0, 0.0, 1.0, -1.0, 0.0, -1.0],
            ]),
            scale: 150.0,
            color: Indexed(202),
            faces: Arc::from([vec![
                [-1.0, 0.0, -1.0],
                [1.0, 0.0, -1.0],
                [1.0, 0.0, 1.0],
                [-1.0, 0.0, 1.0],
            ]]),
            face_colors: Arc::from([]),
            unlit: false,
            shadow: false,
        }),
    }]);
    let objects: &'static Objects = Box::leak(Box::new(objects));
    let text = "#".repeat(40);
    let marks = (0..12)
        .map(|k| UserMark {
            at: LonLat {
                lon: at.lon + (f64::from(k % 4) - 1.5) * 0.012,
                lat: at.lat + 0.02,
            },
            alt: 1100.0 + 150.0 * f64::from(k / 4) as f32,
            sea: false,
            text: text.clone(),
            color: Indexed(201),
            skip: 1,
        })
        .collect();
    let overlays: &'static Overlays = Box::leak(Box::new(Overlays {
        lines: Vec::new(),
        marks,
        inset: None,
    }));
    let fixture: &'static Fixture = Box::leak(Box::new(Fixture {
        name: TOKYO.name,
        path: TOKYO.path,
        key: TOKYO.key.clone(),
        center: at,
    }));
    let shot = |objects: &'static Objects, overlays: &'static Overlays| {
        move || Shot {
            fixture,
            view: View3d {
                heading: 0.0,
                pitch: 0.0,
                alt: Some(crate::map::Alt {
                    m: 1000.0,
                    sea: false,
                    eye: true,
                }),
                ..View3d::default()
            },
            objects,
            overlays,
            ..Shot::default()
        }
    };
    let bare = |f: &dyn Fn() -> Shot<'static>| {
        let mut r = View3dRenderer::new();
        r.sky = night(false);
        f().take_by(&mut r)
    };
    let sky = bare(&shot(&NO_OBJECTS, &NO_OVERLAYS));
    let covered = |f: &MapFrame| -> Vec<usize> {
        (0..f.cells.len())
            .filter(|&i| cell(f, i) != cell(&sky, i))
            .collect()
    };
    let model = covered(&bare(&shot(objects, &NO_OVERLAYS)));
    let label = covered(&bare(&shot(&NO_OBJECTS, overlays)));
    assert!(!model.is_empty() && !label.is_empty(), "both on screen");
    let (on, off, laid, _) = with_and_without_stars(&shot(objects, overlays), night(true));
    let (_, behind_model) = hidden_stars(&on, &off, &laid, |i| model.contains(&i));
    let (changed, behind_label) = hidden_stars(&on, &off, &laid, |i| label.contains(&i));
    assert!(!changed.is_empty(), "stars around them");
    assert!(behind_model > 0, "some laid behind the model");
    assert!(behind_label > 0, "some laid under a label");
}

#[test]
fn no_stars_by_day_from_the_ground() {
    let shot = || Shot {
        fixture: &BARE,
        zoom: 13.0,
        view: look(0.0, 5.0),
        ground: Some(&**HILLS as &dyn Fn(f64, f64) -> f32),
        others: Some(&countryside),
        ..Shot::default()
    };
    let noon = SkyLook {
        when: Sky::Look(SkyTime::Noon),
        ..night(true)
    };
    let (on, off, laid, _) = with_and_without_stars(&shot, noon);
    assert!(laid.is_empty());
    assert!((0..on.cells.len()).all(|i| cell(&on, i) == cell(&off, i)));
}

#[test]
fn the_sky_follows_the_world_clock_unless_a_time_or_look_is_held() {
    let shot = |when: Sky, clock: Option<f64>| {
        let mut r = View3dRenderer::new();
        r.sky = SkyLook {
            when,
            ..night(true)
        };
        r.clock = clock;
        Shot {
            fixture: &BARE,
            zoom: 13.0,
            view: look(0.0, 5.0),
            ground: Some(&**HILLS as &dyn Fn(f64, f64) -> f32),
            others: Some(&countryside),
            ..Shot::default()
        }
        .take_by(&mut r)
        .to_ansi()
    };
    let sunset = shot(Sky::At(SUNSET), None);
    assert_eq!(shot(Sky::Clock, Some(SUNSET as f64)), sunset);
    assert_ne!(shot(Sky::Clock, None), sunset, "drawn for the frame's time");
    let day = Sky::At(SUNSET - 5 * 3600);
    assert_eq!(shot(day, Some(SUNSET as f64)), shot(day, None));
    let noon = Sky::Look(SkyTime::Noon);
    assert_eq!(shot(noon, Some(SUNSET as f64)), shot(noon, None));
}

#[test]
fn a_world_clock_far_out_of_range_draws_without_panicking() {
    let space = Fixture {
        center: JAPAN,
        ..TOKYO
    };
    let high = View3d {
        heading: 0.0,
        pitch: 90.0,
        alt: Some(crate::map::Alt {
            m: 36_000_000.0,
            sea: false,
            eye: true,
        }),
        ..View3d::default()
    };
    for clock in [1e300, -1e300, f64::MAX, f64::INFINITY, f64::NEG_INFINITY] {
        for when in [Sky::Clock, Sky::SolarTime(18 * 60 + 30)] {
            let mut r = View3dRenderer::new();
            r.sky = SkyLook {
                when,
                ..night(true)
            };
            r.clock = Some(clock);
            Shot {
                fixture: &BARE,
                zoom: 13.0,
                view: look(0.0, 5.0),
                ground: Some(&**HILLS as &dyn Fn(f64, f64) -> f32),
                others: Some(&countryside),
                ..Shot::default()
            }
            .take_by(&mut r);
            Shot {
                fixture: &space,
                view: high,
                others: Some(&world),
                ..Shot::default()
            }
            .take_by(&mut r);
        }
    }
}

/// An eye `away` metres from a model `alt` metres over the sea at `at`,
/// looking at it from `heading` and `pitch` as the chase camera does,
/// a little off it so that it lies inside cells: the cells the model
/// colors.
fn chased(at: LonLat, alt: f64, heading: f64, pitch: f64, away: f64) -> Vec<usize> {
    let (rise, back) = (
        away * pitch.to_radians().sin(),
        away * pitch.to_radians().cos(),
    );
    // Metres along the ground, as the chase camera stands back.
    let arc = back / crate::geo::EARTH_RADIUS_M;
    let (lat, (sh, ch)) = (at.lat.to_radians(), heading.to_radians().sin_cos());
    let lat2 = (lat.sin() * arc.cos() - lat.cos() * arc.sin() * ch).asin();
    let lon2 = at.lon.to_radians()
        - (sh * arc.sin() * lat.cos()).atan2(arc.cos() - lat.sin() * lat2.sin());
    let eye = LonLat {
        lon: lon2.to_degrees(),
        lat: lat2.to_degrees(),
    };
    // The way to the model from the eye, which near a pole bears off.
    let dl = at.lon.to_radians() - lon2;
    let look = (dl.sin() * lat.cos())
        .atan2(lat2.cos() * lat.sin() - lat2.sin() * lat.cos() * dl.cos())
        .to_degrees();
    let mut objects = Objects::default();
    objects.apply([ObjectOp::Put {
        id: 0,
        object: Object::Model(Model {
            pose: Pose {
                at,
                alt,
                sea: true,
                heading: heading as f32,
                pitch: 0.0,
                roll: 0.0,
            },
            segments: Arc::from([
                [0.0, -12.0, 0.0, 0.0, 12.0, 0.0],
                [-12.0, 0.0, 0.0, 12.0, 0.0, 0.0],
                [0.0, 12.0, 0.0, 0.0, 12.0, 4.0],
            ]),
            scale: 1.0,
            color: Indexed(202),
            faces: Arc::from([]),
            face_colors: Arc::from([]),
            unlit: false,
            shadow: false,
        }),
    }]);
    let at = Fixture {
        center: eye,
        ..TOKYO
    };
    let f = Shot {
        fixture: &at,
        view: View3d {
            heading: look + 1.3,
            pitch: pitch - 2.1,
            alt: Some(crate::map::Alt {
                m: alt + rise,
                sea: true,
                eye: true,
            }),
            ..View3d::default()
        },
        objects: &objects,
        others: Some(&world),
        ..Shot::default()
    }
    .take();
    colored(&f, Indexed(202))
}

#[test]
fn the_chased_model_is_drawn_alike_however_far_out() {
    const FARTHEST: f64 = 384_400_000.0;
    let highs = [100_000.0, 650_000.0, 750_000.0, 1_500_000.0, 36_000_000.0];
    let highs = highs
        .into_iter()
        .chain([70e6, 80e6, 100e6, 200e6, FARTHEST]);
    let mut k = 0;
    for lon in [-179.9, -120.0, 0.0, 60.0, 150.0, 179.9] {
        for lat in [-89.5, -45.0, 0.0, 35.68, 70.0, 89.5] {
            k += 1;
            let heading = [0.0, 60.0, 135.0, 200.0, 300.0][k % 5];
            let pitch = [80.8, 60.0, 89.0, 40.0][k % 4];
            let at = LonLat { lon, lat };
            let low = chased(at, 10_000.0, heading, pitch, 160.0);
            assert!(low.len() > 10, "{at:?}: {} cells", low.len());
            for high in highs.clone() {
                let got = chased(at, high, heading, pitch, 160.0);
                assert_eq!(
                    got, low,
                    "{at:?} {high} m, heading {heading}, pitch {pitch}"
                );
            }
        }
    }
}

#[test]
fn flying_straight_far_out_the_chased_model_holds_still() {
    // 14,000 km/s outward and along, thirty frames a second.
    let (mut at, mut high) = (
        LonLat {
            lon: 150.0,
            lat: 20.0,
        },
        300_000_000.0,
    );
    let first = chased(at, high, 60.0, 80.8, 160.0);
    assert!(first.len() > 10);
    for _ in 0..30 {
        at.lon += 0.002;
        at.lat += 0.001;
        high += 300_000.0;
        assert_eq!(chased(at, high, 60.0, 80.8, 160.0), first, "{at:?} {high}");
    }
}

/// A tile of the bare fixture with a tertiary bridge (layer 1) running
/// east and west 100 m north of the center, joined at its ends to the
/// road on the ground 300 m out, over a motorway on the ground running
/// north.
fn crossing(key: &TileKey) -> decode::DecodedTile {
    use crate::map::tile::PropertyValue;

    let tertiary: &[(&str, PropertyValue)] = &[("class", PropertyValue::String("tertiary".into()))];
    let bridge: &[(&str, PropertyValue)] = &[
        ("class", PropertyValue::String("tertiary".into())),
        ("brunnel", PropertyValue::String("bridge".into())),
        ("layer", PropertyValue::Number(1.0)),
    ];
    let motorway: &[(&str, PropertyValue)] = &[("class", PropertyValue::String("motorway".into()))];
    roads_tile(
        key,
        &[
            (tertiary, [(-400.0, 100.0), (-300.0, 100.0)]),
            (bridge, [(-300.0, 100.0), (300.0, 100.0)]),
            (tertiary, [(300.0, 100.0), (400.0, 100.0)]),
            (motorway, [(0.0, -200.0), (0.0, 400.0)]),
        ],
    )
}

type Tags<'a> = &'a [(&'a str, crate::map::tile::PropertyValue)];

/// A tile of the bare fixture with `lines` tagged as roads, their ends in
/// metres east and north of the center.
fn roads_tile(key: &TileKey, lines: &[(Tags<'_>, [(f64, f64); 2])]) -> decode::DecodedTile {
    use crate::map::tile::decode::{Feature, TileLayer, TilePoint};
    use crate::map::tile::{PropertyValue, Props};

    const EXTENT: f64 = 4096.0;
    let c = crate::geo::ll2tile(BARE.center.lon, BARE.center.lat, 14);
    let m = 40_075_016.686 * BARE.center.lat.to_radians().cos() / 16384.0;
    let s = (f64::from(key.z) - 14.0).exp2();
    let local = |(east, north): (f64, f64)| TilePoint {
        x: (((c.x + east / m) * s - f64::from(key.x)) * EXTENT) as i16,
        y: (((c.y - north / m) * s - f64::from(key.y)) * EXTENT) as i16,
    };
    let features: Vec<Feature> = lines
        .iter()
        .map(|(props, ends)| {
            let mut p = Props::new();
            p.insert(
                Arc::from("$type"),
                PropertyValue::String("LineString".into()),
            );
            for (k, v) in *props {
                p.insert(Arc::from(*k), v.clone());
            }
            let line: Vec<TilePoint> = ends.iter().map(|&e| local(e)).collect();
            let (xs, ys) = (
                line.iter().map(|p| f64::from(p.x)),
                line.iter().map(|p| f64::from(p.y)),
            );
            Feature {
                layer_name: Arc::from("transportation"),
                properties: Arc::new(p),
                min_x: xs.clone().fold(f64::MAX, f64::min),
                max_x: xs.fold(f64::MIN, f64::max),
                min_y: ys.clone().fold(f64::MAX, f64::min),
                max_y: ys.fold(f64::MIN, f64::max),
                points: Arc::new(vec![line]),
            }
        })
        .collect();
    let mut tile = decode::DecodedTile::empty();
    if features
        .iter()
        .any(|f| f.max_x >= 0.0 && f.max_y >= 0.0 && f.min_x <= EXTENT && f.min_y <= EXTENT)
    {
        tile.layers.insert(
            "transportation".to_string(),
            TileLayer {
                extent: EXTENT as u32,
                tree: rstar::RTree::bulk_load(features),
            },
        );
    }
    tile
}

#[test]
fn a_road_under_a_deck_shows_from_low_down_and_is_hidden_from_above() {
    let colors = Colors::new(&Shot::default().styler.palette().in_3d(false));
    let (deck, road) = (colors.way(Way::Tertiary), colors.way(Way::Motorway));
    let at = |north: f64| LonLat {
        lon: BARE.center.lon,
        lat: BARE.center.lat + north / 111_320.0,
    };
    // The colors drawn on the motorway's column, from `alt` metres up
    // `from` metres north to `to`.
    let seen = |f: &MapFrame, alt: f32, from: f64, to: f64| {
        let lens = eye_lens(f);
        let dot = |north: f64| lens.screen(at(north), alt, false).expect("on screen");
        let ((x, y0), (_, y1)) = (dot(from), dot(to));
        let col = (x / 2.0) as usize;
        let rows = (y0.min(y1) / 4.0) as usize..=(y0.max(y1) / 4.0) as usize;
        rows.map(|r| &f.cells[r * COLS + col])
            .filter(|c| c.ch != '\u{2800}' && c.ch != ' ')
            .map(|c| c.fg)
            .collect::<Vec<Color>>()
    };
    let others = |key: &TileKey| crossing(key);
    let shot = |north: f64, pitch: f64, high: f64| {
        eye_at(
            &BARE,
            at(north),
            (0.0, pitch, high),
            None,
            Some(&others),
            &Overlays::default(),
        )
    };
    // From 150 m up, looking down on it, the deck covers the motorway.
    let above = shot(40.0, 68.0, 150.0);
    let over = seen(&above, 6.0, 98.0, 102.0);
    assert!(over.contains(&deck) && !over.contains(&road), "{over:?}");
    // From 2 m up 25 m south, the motorway runs on under the deck.
    let low = shot(75.0, 0.0, 2.0);
    let deck_seen = seen(&low, 6.0, 96.0, 104.0);
    assert!(deck_seen.contains(&deck), "{deck_seen:?}");
    let under = seen(&low, 0.0, 96.0, 104.0);
    assert!(under.contains(&road) && !under.contains(&deck), "{under:?}");
}

#[test]
fn ways_and_decks_of_several_kinds_draw_the_same_on_more_threads() {
    use crate::map::tile::PropertyValue;

    let bridge = |class: &str| {
        vec![
            ("class", PropertyValue::String(class.into())),
            ("brunnel", PropertyValue::String("bridge".into())),
            ("layer", PropertyValue::Number(1.0)),
        ]
    };
    let (minor, major) = (bridge("tertiary"), bridge("motorway"));
    let road = [("class", PropertyValue::String("primary".into()))];
    let tunnel = |class: &str| {
        vec![
            ("class", PropertyValue::String(class.into())),
            ("brunnel", PropertyValue::String("tunnel".into())),
        ]
    };
    let (rail, rail_tunnel) = (
        [("class", PropertyValue::String("rail".into()))],
        tunnel("rail"),
    );
    let road_tunnel = tunnel("primary");
    // Bridges of two kinds crossing each other, roads over tiles of their
    // own, and tunnels of two kinds coming out onto them.
    let mut lines = Vec::new();
    for k in -6..=6 {
        let d = f64::from(k) * 300.0;
        lines.push((&minor[..], [(-2000.0, d), (2000.0, d)]));
        lines.push((&major[..], [(d + 100.0, -2000.0), (d + 100.0, 2000.0)]));
        lines.push((&road[..], [(-2000.0, d + 150.0), (2000.0, d + 150.0)]));
        lines.push((&road[..], [(d + 250.0, -2000.0), (d + 250.0, 2000.0)]));
        lines.push((&road_tunnel[..], [(d + 200.0, -2000.0), (d + 200.0, d)]));
        lines.push((&road[..], [(d + 200.0, d), (d + 200.0, 2000.0)]));
        lines.push((&rail_tunnel[..], [(-2000.0, d + 50.0), (d, d + 50.0)]));
        lines.push((&rail[..], [(d, d + 50.0), (2000.0, d + 50.0)]));
    }
    let others = |key: &TileKey| roads_tile(key, &lines);
    // Low down, ways and decks of other tiles cross each other on screen.
    for (heading, pitch) in [(150.0, 5.0), (0.0, 15.0), (45.0, 50.0)] {
        let draw = |threads| {
            Shot {
                fixture: &BARE,
                zoom: 15.0,
                view: look(heading, pitch),
                others: Some(&others),
                ..Shot::default()
            }
            .take_by(&mut View3dRenderer::with_threads(threads))
            .to_ansi()
        };
        let one = draw(1);
        for threads in [2, 3, 8] {
            assert!(draw(threads) == one, "{threads} threads, heading {heading}");
        }
    }
}

/// Metres north of the bare fixture's center of `y`, in tiles at z14.
fn north_of(y: f64) -> f64 {
    let c = crate::geo::ll2tile(BARE.center.lon, BARE.center.lat, 14);
    (c.y - y) * 40_075_016.686 * BARE.center.lat.to_radians().cos() / 16384.0
}

/// The bare fixture's motorway seen along from `high` metres up on its
/// middle, tilted `pitch` down, over the ground `ground` of metres north.
fn along_the_motorway(high: f64, pitch: f64, ground: fn(f64) -> f32) -> MapFrame {
    let road = |key: &TileKey| motorway_tile(key, false);
    let ground = move |_: f64, y: f64| ground(north_of(y));
    eye_at(
        &BARE,
        BARE.center,
        (0.0, pitch, high),
        Some(&ground),
        Some(&road),
        &Overlays::default(),
    )
}

#[test]
fn a_road_seen_along_from_low_down_is_filled_from_kerb_to_kerb() {
    // A tenth of a metre of ripple, as the terrain has under a straight
    // road, is enough to hide the fill of a band seen along from low down.
    let ripple = |n: f64| 40.0 + (0.1 * (n / 100.0 * std::f64::consts::TAU).sin()) as f32;
    for high in [1.5, 4.0] {
        let rows = motorway_cells(&along_the_motorway(high, 4.0, ripple));
        let low = &rows[ROWS / 2..];
        assert!(low.iter().all(|r| !r.is_empty()), "{high} m: {low:?}");
        for r in low {
            let (lo, hi) = (r[0], r[r.len() - 1]);
            assert!(r.len() * 10 >= (hi - lo + 1) * 9, "{high} m: {r:?}");
        }
    }
}

#[test]
fn a_road_behind_a_hill_is_hidden() {
    // A hill 15 m high 150 m ahead hides the road past it from an eye
    // 10 m up.
    let hill = |n: f64| 40.0 + (15.0 * (-((n - 150.0) / 80.0).powi(2)).exp()) as f32;
    let f = along_the_motorway(10.0, 4.0, hill);
    let lens = eye_lens(&f);
    let tints = {
        let p = crate::theme::DARK;
        let road = Colors::new(&p).way(Way::Motorway);
        (0..8)
            .map(|k| crate::theme::palette::mix(road, p.sky, k as f32 / 7.0))
            .collect::<Vec<Color>>()
    };
    let shows = |north: f64| {
        let ll = LonLat {
            lon: BARE.center.lon,
            lat: BARE.center.lat + north / 111_320.0,
        };
        let (x, y) = lens.screen(ll, 0.0, false).expect("on screen");
        let cell = &f.cells[(y / 4.0) as usize * COLS + (x / 2.0) as usize];
        cell.ch != '\u{2800}' && tints.contains(&cell.fg)
    };
    assert!(shows(30.0), "the road short of the hill shows");
    for north in (200..=300).step_by(25) {
        assert!(!shows(f64::from(north)), "{north} m north shows");
    }
}

/// What a frame is drawn from, changed one thing at a time below.
#[derive(Clone)]
struct Inputs<'a> {
    tile: Arc<decode::DecodedTile>,
    /// The hill's height on terrain, `None` without terrain.
    hill: Option<f32>,
    view: View3d,
    zoom: f64,
    center: LonLat,
    size: (usize, usize),
    theme: ThemeId,
    overlays: &'a Overlays,
    objects: &'a Objects,
    time: f64,
    sky: SkyLook,
    clock: Option<f64>,
}

impl Inputs<'_> {
    fn draw(&self, r: &mut View3dRenderer) -> String {
        let (width, height) = (self.size.0 * 2, self.size.1 * 4);
        let styler = Styler::new(self.theme, Schema::OpenMapTiles);
        let renderer = Renderer::new(Arc::new(styler), "en".to_string(), width, height);
        let vp = Viewport {
            aspect: 1.0,
            center: self.center,
            zoom: self.zoom,
            width,
            height,
            heading: 0.0,
            view3d: None,
            hold: None,
        };
        (r.sky, r.clock) = (self.sky, self.clock);
        let hills = self.hill.map(|top| cone(&SHINJUKU, top, 0.5, 0.6));
        let mut grids = |key: &TileKey| {
            let hills = hills.as_ref()?;
            let s = (f64::from(SHINJUKU.key.z) - f64::from(key.z)).exp2();
            let (x, y) = (f64::from(key.x) * s, f64::from(key.y) * s);
            Some(Grid::from_fn(|[u, v]| {
                hills(x + f64::from(u) * s, y + f64::from(v) * s)
            }))
        };
        r.draw(
            &FrameRequest {
                vp: &vp,
                view: self.view,
                renderer: &renderer,
                overlays: self.overlays,
                objects: self.objects,
                time: self.time,
            },
            |key, f| {
                if *key == SHINJUKU.key {
                    f(&self.tile);
                }
            },
            None,
            self.hill
                .is_some()
                .then_some(&mut grids as super::GridSource<'_>),
        )
        .to_ansi()
    }
}

#[test]
fn a_kept_map_draws_as_a_fresh_one_whatever_changes() {
    let (marks, with) = (plugin_marks(), models());
    let read = |f: &Fixture| Arc::new(decode::decode(&std::fs::read(f.path).expect("fixture")));
    for threads in [1, 3] {
        let mut inputs = Inputs {
            tile: read(&SHINJUKU),
            hill: Some(900.0),
            view: look(120.0, 15.0),
            zoom: 15.5,
            center: SHINJUKU.center,
            size: (COLS, ROWS),
            theme: ThemeId::Dark,
            overlays: &NO_OVERLAYS,
            objects: &NO_OBJECTS,
            time: (SUNSET - 5 * 3600) as f64,
            sky: SkyLook {
                when: Sky::Clock,
                blocks: true,
                truecolor: false,
                stars: true,
            },
            clock: None,
        };
        // The first keeps its map; the second draws every frame anew.
        let mut rs = (
            View3dRenderer::with_threads(threads),
            View3dRenderer::with_threads(threads),
        );
        let mut last = String::new();
        // Three frames of `inputs`: the map is kept from the second on,
        // or straight away if `same_map`.
        let mut step = |name: &str,
                        inputs: &Inputs<'_>,
                        rs: &mut (View3dRenderer, View3dRenderer),
                        same_map: bool| {
            let (r, fresh) = rs;
            for n in 0..3 {
                let got = inputs.draw(r);
                fresh.still = None;
                let want = inputs.draw(fresh);
                assert!(got == want, "{name}, frame {n}, {threads} threads");
                let repainted = r.kept && r.repaints > 0;
                assert_eq!(repainted, same_map || n == 2, "{name}, frame {n}");
                if n == 0 && name != "first" {
                    assert!(got != last, "{name} changes the frame");
                }
                last = got;
            }
        };
        step("first", &inputs, &mut rs, false);
        inputs.overlays = &marks;
        step("plugin marks and lines", &inputs, &mut rs, true);
        inputs.objects = &with;
        step("models", &inputs, &mut rs, true);
        inputs.time += 7.0 * 3600.0;
        step("time", &inputs, &mut rs, true);
        inputs.clock = Some(inputs.time + 30_000.0);
        step("the world's clock", &inputs, &mut rs, true);
        inputs.view.heading += 1.0;
        step("heading", &inputs, &mut rs, false);
        inputs.view.pitch += 1.0;
        step("pitch", &inputs, &mut rs, false);
        inputs.view.fov += 5.0;
        step("field of view", &inputs, &mut rs, false);
        inputs.zoom += 0.1;
        step("zoom", &inputs, &mut rs, false);
        inputs.center.lon += 0.0005;
        step("center", &inputs, &mut rs, false);
        inputs.size = (COLS - 10, ROWS + 2);
        step("size", &inputs, &mut rs, false);
        inputs.sky.truecolor = true;
        step("24-bit colors", &inputs, &mut rs, false);
        inputs.theme = ThemeId::Bright;
        // As the pipeline does on a new style.
        rs.0.forget();
        rs.1.forget();
        step("style", &inputs, &mut rs, false);
        // A new copy of the tile, as on a new build of the tiles.
        inputs.tile = read(&TOKYO);
        rs.0.forget_tile(&SHINJUKU.key);
        rs.1.forget_tile(&SHINJUKU.key);
        step("a tile refreshed in place", &inputs, &mut rs, false);
        inputs.hill = Some(1500.0);
        rs.0.forget_grids();
        rs.1.forget_grids();
        step("a grid", &inputs, &mut rs, false);
        inputs.hill = None;
        step("no terrain", &inputs, &mut rs, false);
    }
}

#[test]
fn a_wood_on_terrain_stands_trees_near_the_eye() {
    let trees = Colors::new(&Shot::default().styler.palette().in_3d(false)).trees;
    let flat = |_: f64, _: f64| 300.0;
    let woods = |_: &TileKey| inside("landcover", "wood");
    // On one thread too, where the frame is drawn without recording it.
    for threads in [1, 2] {
        let f = Shot {
            fixture: &BARE,
            zoom: 18.0,
            view: look(0.0, 75.0),
            ground: Some(&flat),
            others: Some(&woods),
            ..Shot::default()
        }
        .take_by(&mut View3dRenderer::with_threads(threads));
        let solid = (f.cells.iter())
            .filter(|c| {
                trees.as_flattened().contains(&c.fg) && (c.ch as u32 - 0x2800).count_ones() >= 6
            })
            .count();
        assert!(solid > COLS * ROWS / 10, "{threads} threads: {solid}");
    }
}
