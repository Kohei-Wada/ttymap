//! Whole 3D frames from fixture tiles, compared with the files in
//! `tests/golden/`. `UPDATE_GOLDEN=1` rewrites them.

use std::sync::Arc;

use super::View3dRenderer;
use crate::geo::LonLat;
use crate::map::render::renderer::Renderer;
use crate::map::styler::{Schema, Styler};
use crate::map::tile::TileKey;
use crate::map::tile::decode;
use crate::map::{View3d, Viewport};
use crate::theme::ThemeId;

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

fn check(fixture: &Fixture, heading: f64, pitch: f64) {
    let bytes = std::fs::read(fixture.path).expect("fixture");
    let tile = decode::decode(&bytes);
    let (width, height) = (COLS * 2, ROWS * 4);
    let styler = Arc::new(Styler::new(ThemeId::Dark, Schema::OpenMapTiles));
    let renderer = Renderer::new(styler, "en".to_string(), width, height);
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
    assert!(frame.is_3d);
    assert_eq!((frame.cols as usize, frame.rows as usize), (COLS, ROWS));
    let got = frame.to_ansi();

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
