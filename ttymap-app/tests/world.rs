//! `ttymap.world` answers at any time, here from the control socket,
//! from the latest frame, as that frame's own `elevation`, `roof`,
//! `wall` and `place` do in its tick; and `deck` and `water`, which have no frame form.

mod common;

use std::sync::Arc;
use std::time::Duration;

use ratatui::layout::Rect;
use ttymap_engine::Config;
use ttymap_engine::geo::LonLat;
use ttymap_engine::map::render::frame::MapFrame;
use ttymap_engine::map::render::overlay::Overlays;
use ttymap_engine::map::{Engine, View3d, Viewport};
use ttymap_engine::theme::ThemeId;
use ttymap_lua::{LuaHandle, MapApi};
use ttymap_tui::grid::Grid;
use ttymap_tui::theme::{DARK, UiTheme};

/// `answers(ask)`: what `ask(name, ...)` says of a few points round the
/// tower and of the way east from it, as one string each.
const ANSWERS: &str = r#"
function answers(ask)
    local out = {}
    for i = -2, 2 do
        for j = -2, 2 do
            local lon, lat = 139.69164 + i * 0.0006, 35.68978 + j * 0.0005
            local d, top, facing = ask("wall", lon, lat, 100, 90, 400, { width = 10 })
            out[#out + 1] = table.concat({
                tostring(ask("elevation", lon, lat)),
                tostring(ask("roof", lon, lat)),
                tostring(d), tostring(top), tostring(facing),
                tostring(ask("place", lon, lat)),
            }, " ")
        end
    end
    return out
end
ttymap.on_tick(function(frame)
    in_tick = answers(function(name, ...) return frame[name](frame, ...) end)
end)
"#;

/// How many points of a grid over the tower's blocks stand under a
/// deck, under none, and have no answer.
const DECKS: &str = r#"
local n = { 0, 0, 0 }
for i = 0, 59 do
    for j = 0, 59 do
        local d = ttymap.world.deck(139.685 + i * 0.0002, 35.684 + j * 0.0002)
        local k = d and 1 or d == false and 2 or 3
        n[k] = n[k] + 1
    end
end
return n
"#;

/// How many points round the tower are water, land, and have no answer.
const WATER: &str = r#"
local n = { 0, 0, 0 }
for i = -10, 10 do
    for j = -10, 10 do
        local w = ttymap.world.water(139.69164 + i * 0.001, 35.68978 + j * 0.001)
        local k = w and 1 or w == false and 2 or 3
        n[k] = n[k] + 1
    end
end
return n
"#;

const FROM_WORLD: &str =
    r#"return answers(function(name, ...) return ttymap.world[name](...) end)"#;

fn tick(handle: &LuaHandle, frame: &MapFrame) {
    let area = Rect::new(0, 0, frame.cols, frame.rows);
    let mut grid = Grid::new(area);
    let theme = UiTheme::from_palette(&DARK);
    let mut sink = Overlays::default();
    handle.tick(&mut MapApi::new(
        &mut grid, area, frame, &theme, None, &mut sink,
    ));
}

#[test]
fn the_world_answers_as_the_frame_does() {
    if common::rerun_offline("the_world_answers_as_the_frame_does") {
        return;
    }
    ttymap_lua::set_runtime_path(vec![
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../runtime"),
    ]);
    let (sub, ..) =
        ttymap_lua::build_subsystem(ttymap_config::Config::default(), None).expect("lua");
    let handle = &sub.handle;
    handle.ctl_eval(ANSWERS).expect("answers");

    // From another line: `place` holds a line's last answer for 0.6 s.
    let nothing = handle
        .ctl_eval(&format!("\n{FROM_WORLD}"))
        .expect("before a frame");
    let nils = serde_json::json!(vec!["nil nil nil nil nil nil"; 25]);
    assert_eq!(nothing, nils, "nothing is loaded before the first frame");
    let decks = handle.ctl_eval(DECKS).expect("decks");
    assert_eq!(decks, serde_json::json!([0, 0, 3600]), "no decks either");
    let water = handle.ctl_eval(WATER).expect("water");
    assert_eq!(water, serde_json::json!([0, 0, 441]), "no water either");

    let tmp = common::home("world");

    let home = tmp.path();
    common::put_tile(home, "http://127.0.0.1:1/b1/{z}/{x}/{y}.pbf");
    let mut config = Config::default();
    config.render.terrain = false;
    let (width, height) = (200, 120);
    let mut engine = Engine::new(
        &config,
        Some(&common::cache(home)),
        None,
        width,
        height,
        ThemeId::Dark,
    )
    .expect("engine");
    let mut viewport = Viewport {
        aspect: 1.0,
        hold: None,
        center: LonLat {
            lon: 139.6915,
            lat: 35.6895,
        },
        zoom: 15.0,
        width,
        height,
        heading: 0.0,
        view3d: None,
    };
    let mut roofs = 0;
    for view3d in [
        None,
        Some(View3d {
            heading: 30.0,
            pitch: 40.0,
            ..View3d::default()
        }),
    ] {
        viewport.view3d = view3d;
        let (frame, _) =
            engine.render_waiting(&viewport, &Default::default(), 0.0, Duration::from_secs(30));
        let frame = Arc::new(frame.expect("the engine draws the view"));
        handle.set_current_frame(frame.clone());
        tick(handle, &frame);
        let in_tick = handle.ctl_eval("return in_tick").expect("in tick");
        let world = handle.ctl_eval(FROM_WORLD).expect("from ctl");
        assert_eq!(world, in_tick, "3D: {}", view3d.is_some());
        let rows: Vec<String> = serde_json::from_value(world).unwrap();
        assert!(
            rows.iter().all(|r| !r.ends_with(" nil")),
            "every point has a place name: {rows:?}"
        );
        roofs = rows
            .iter()
            .filter(|r| {
                r.split(' ')
                    .nth(1)
                    .is_some_and(|roof| roof.parse::<f64>().is_ok())
            })
            .count();
    }
    assert!(roofs > 0, "the 3D frame has roofs");
    let decks = handle.ctl_eval(DECKS).expect("decks");
    let [on, off, unknown]: [u32; 3] = serde_json::from_value(decks).unwrap();
    assert!(on > 0 && off > on, "the 3D frame has decks: {on} {off}");
    assert!(unknown > 0, "and none past what it loaded");
    let water = handle.ctl_eval(WATER).expect("water");
    let [wet, dry, unknown]: [u32; 3] = serde_json::from_value(water).unwrap();
    assert!(dry > wet, "land round the tower: {wet} {dry} {unknown}");
}
