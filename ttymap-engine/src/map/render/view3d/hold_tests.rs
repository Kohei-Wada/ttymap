//! A 3D camera held at its height through a pan, drawn frame by frame
//! as the app draws it: `MapState` holds, the renderer lifts, and the
//! camera put back on the ground at the end shows the same picture.

use std::sync::Arc;
use std::time::{Duration, Instant};

use super::lens::Lens;
use super::tests::Rng;
use super::{FrameRequest, GridSource, View3dRenderer};
use crate::geo::{self, LonLat};
use crate::map::render::frame::MapFrame;
use crate::map::render::overlay::Overlays;
use crate::map::render::renderer::Renderer;
use crate::map::styler::{Schema, Styler};
use crate::map::terrain::grid::Grid;
use crate::map::tile::TileKey;
use crate::map::{Alt, CameraChange, MapAction, MapState, MapStateOptions};
use crate::theme::ThemeId;

const W: usize = 160;
const H: usize = 96;
const START: LonLat = LonLat {
    lon: 137.6,
    lat: 36.3,
};

/// Ground in metres at a point in z14 tile units.
type Ground = Box<dyn Fn(f64, f64) -> f32>;

struct World {
    renderer: Renderer,
    view3d: View3dRenderer,
    ground: Ground,
}

impl World {
    fn new(ground: Ground) -> Self {
        let styler = Styler::new(ThemeId::Dark, Schema::OpenMapTiles);
        World {
            renderer: Renderer::new(Arc::new(styler), "en".to_string(), W, H),
            view3d: View3dRenderer::new(),
            ground,
        }
    }

    /// Draw the camera of `map` and hand it the frame, as the app does.
    fn draw(&mut self, map: &mut MapState) -> Arc<MapFrame> {
        let vp = map.viewport();
        let ground = &self.ground;
        let mut grids = |key: &TileKey| {
            let s = (14.0 - f64::from(key.z)).exp2();
            let (x, y) = (f64::from(key.x) * s, f64::from(key.y) * s);
            Some(Grid::from_fn(|[u, v]| {
                ground(x + f64::from(u) * s, y + f64::from(v) * s)
            }))
        };
        let frame = self.view3d.draw(
            &FrameRequest {
                vp: &vp,
                view: vp.view3d.expect("3D"),
                renderer: &self.renderer,
                overlays: &Overlays::default(),
                objects: &Default::default(),
                time: 0.0,
            },
            |_, _| {},
            None,
            Some(&mut grids as GridSource<'_>),
        );
        let frame = Arc::new(frame);
        map.drawn(frame.clone());
        frame
    }

    /// The ground in metres at `ll`.
    fn at(&self, ll: LonLat) -> f32 {
        let t = geo::ll2tile(ll.lon, ll.lat, 14);
        (self.ground)(t.x, t.y)
    }
}

fn lens(frame: &MapFrame) -> Lens {
    Lens::new(
        frame.center,
        frame.zoom,
        frame.view3d.expect("3D"),
        frame.relief.clone().expect("relief"),
    )
}

/// A map in 3D at `zoom`, looking along `heading` at the user's
/// `pitch` from `at`.
fn map(at: LonLat, zoom: f64, heading: f64, pitch: f64) -> MapState {
    let mut map = MapState::new(
        MapStateOptions {
            initial_lon: at.lon,
            initial_lat: at.lat,
            initial_zoom: Some(zoom),
            zoom_step: 0.5,
            max_zoom: 18.0,
        },
        W,
        H,
    );
    map.process_action(&MapAction::Toggle3d);
    map.step(10.0);
    map.process_action(&MapAction::SetCamera(CameraChange {
        heading: Some(heading),
        pitch: Some(90.0 - pitch),
        ..CameraChange::default()
    }));
    map
}

/// Ground at `base` metres with a ridge `top` metres higher running
/// north–south, `east` z14 tiles east of [`START`], `wide` tiles across.
fn ridge(base: f32, top: f32, east: f64, wide: f64) -> Ground {
    let x0 = geo::ll2tile(START.lon, START.lat, 14).x + east;
    Box::new(move |x, _| base + top * (-((x - x0) / wide).powi(2)).exp() as f32)
}

/// Metres between two eyes.
fn apart(a: &Lens, b: &Lens) -> f64 {
    let (a, b) = (a.eye(), b.eye());
    let k = a.at.lat.to_radians().cos();
    let flat = ((a.at.lon - b.at.lon) * k).hypot(a.at.lat - b.at.lat) * 111_320.0;
    flat.hypot(a.alt - b.alt)
}

/// The most dots ground seen in `a` moved on screen in `b`.
fn moved(world: &World, a: &Lens, b: &Lens) -> f32 {
    let mut most = 0.0_f32;
    for j in 1..8 {
        for i in 1..8 {
            let (x, y) = (W as f32 * i as f32 / 8.0, H as f32 * j as f32 / 8.0);
            let Some(ll) = a.ground(x, y) else { continue };
            let Some((sx, sy)) = b.screen(ll, world.at(ll), true) else {
                continue;
            };
            most = most.max((sx - x).abs().max(sy - y).abs());
        }
    }
    most
}

/// The eye's height above the sea in every frame of `n` pans east,
/// from a frame at rest, and the frames.
fn pan_east(world: &mut World, map: &mut MapState, n: usize) -> Vec<Arc<MapFrame>> {
    let mut frames = vec![world.draw(map)];
    for _ in 0..n {
        map.process_action(&MapAction::PanRightFast);
        frames.push(world.draw(map));
    }
    frames
}

fn later() -> Instant {
    Instant::now() + Duration::from_secs(1)
}

/// End the held move of `map` after its rest, as the app does: a frame
/// with the ground to settle on, then the camera put back.
fn settle(world: &mut World, map: &mut MapState) {
    assert!(map.step_hold(later()), "asks for the ground");
    world.draw(map);
    assert!(map.step_hold(later()), "settles");
}

#[test]
fn a_pan_keeps_the_eye_as_high_over_a_dip_below_it() {
    let mut world = World::new(ridge(800.0, -300.0, 1.0, 0.3));
    let mut map = map(START, 15.5, 0.0, 65.0);
    let frames = pan_east(&mut world, &mut map, 30);
    let alts: Vec<f64> = frames.iter().map(|f| lens(f).eye().alt).collect();
    let lo = alts.iter().copied().fold(f64::MAX, f64::min);
    eprintln!("dip: {:.0} m down of 300", alts[0] - lo);
    // Main falls and climbs the 300 m with the ground.
    assert!(alts[0] - lo < 100.0, "{alts:?}");
    assert!(map.viewport().hold.is_some());
}

/// Pan `map` east, then west, by `n` each, `times` times, resting after
/// each: the zoom and pitch after each rest.
fn there_and_back(
    world: &mut World,
    map: &mut MapState,
    n: usize,
    times: usize,
) -> Vec<(f64, f64)> {
    let mut rests = Vec::new();
    for t in 0..times * 2 {
        world.draw(map);
        let pan = if t % 2 == 0 {
            MapAction::PanRightFast
        } else {
            MapAction::PanLeftFast
        };
        for _ in 0..n {
            map.process_action(&pan);
            world.draw(map);
        }
        settle(world, map);
        let vp = map.viewport();
        rests.push((vp.zoom, vp.view3d.expect("3D").pitch));
    }
    rests
}

#[test]
fn panning_there_and_back_over_a_ridge_ends_as_the_user_chose() {
    let mut world = World::new(ridge(800.0, 400.0, 1.0, 0.3));
    let mut map = map(START, 15.5, 0.0, 65.0);
    let pitch = map.viewport().view3d.expect("3D").pitch;
    let rests = there_and_back(&mut world, &mut map, 20, 6);
    eprintln!("there and back: {rests:?}");
    // What the ground lifted is still there at each rest, but it does
    // not grow from one to the next.
    let off = |r: &[(f64, f64)]| r.iter().map(|(z, _)| (z - 15.5).abs()).fold(0.0, f64::max);
    assert!(off(&rests[6..]) <= off(&rests[..6]) + 0.05, "{rests:?}");
    // Away from the ridge it comes back to what the user chose.
    for _ in 0..80 {
        map.process_action(&MapAction::PanLeftFast);
        world.draw(&mut map);
    }
    settle(&mut world, &mut map);
    let vp = map.viewport();
    let last = vp.view3d.expect("3D").pitch;
    eprintln!("away: zoom {:.3}, pitch {last:.2}", vp.zoom);
    assert!((vp.zoom - 15.5).abs() < 0.05, "{}", vp.zoom);
    assert!((last - pitch).abs() < 0.5, "{last}");
}

#[test]
fn pans_with_rests_between_end_as_one_long_pan() {
    let alt = |bursts: usize| {
        let mut world = World::new(ridge(800.0, 1500.0, 1.5, 0.15));
        let mut map = map(START, 15.5, 0.0, 65.0);
        world.draw(&mut map);
        for _ in 0..bursts {
            for _ in 0..60 / bursts {
                map.process_action(&MapAction::PanRightFast);
                world.draw(&mut map);
            }
            settle(&mut world, &mut map);
        }
        lens(&world.draw(&mut map)).eye().alt
    };
    let (one, four) = (alt(1), alt(4));
    eprintln!("one long pan {one:.0} m, four {four:.0} m");
    assert!((one - four).abs() < 50.0);
}

#[test]
fn the_eye_rises_ahead_of_a_ridge_clears_it_and_sinks_as_the_map_moves_on() {
    let mut world = World::new(ridge(800.0, 1500.0, 1.5, 0.15));
    let mut map = map(START, 15.5, 0.0, 65.0);
    let frames = pan_east(&mut world, &mut map, 60);
    let lenses: Vec<Lens> = frames.iter().map(|f| lens(f)).collect();
    let alts: Vec<f64> = lenses.iter().map(|l| l.eye().alt).collect();
    let under: Vec<f64> = lenses
        .iter()
        .map(|l| f64::from(world.at(l.eye().at)))
        .collect();
    for (k, (a, g)) in alts.iter().zip(&under).enumerate() {
        assert!(a > g, "frame {k}: eye {a:.0} m under the ground {g:.0} m");
    }
    // Up before the crest is under the eye.
    let crest = (0..under.len())
        .max_by(|&a, &b| under[a].total_cmp(&under[b]))
        .expect("frames");
    let top = (0..alts.len())
        .max_by(|&a, &b| alts[a].total_cmp(&alts[b]))
        .expect("frames");
    assert!(alts[crest] > alts[0] + 100.0, "{alts:?}");
    assert!(
        top >= crest.saturating_sub(10),
        "highest at {top}, crest at {crest}"
    );
    // Down again past it, only as the map moves.
    let last = alts.len() - 1;
    assert!(alts[last] < alts[top] - 10.0, "{alts:?}");
    let still = lens(&world.draw(&mut map)).eye().alt;
    assert!((still - alts[last]).abs() < 0.01, "{still} {}", alts[last]);
    // Never back and forth.
    let turns = alts
        .windows(3)
        .filter(|w| (w[1] - w[0]) * (w[2] - w[1]) < -1e-6)
        .count();
    assert!(turns <= 1, "{alts:?}");
}

#[test]
fn a_move_ends_where_the_camera_stands() {
    for (pitch, zoom) in [(65.0, 15.5), (30.0, 14.0), (45.0, 16.0)] {
        let mut world = World::new(ridge(800.0, 1500.0, 1.5, 0.15));
        let mut map = map(START, zoom, 0.0, pitch);
        let frames = pan_east(&mut world, &mut map, 25);
        let held = lens(frames.last().expect("frames"));
        assert!(held.held().is_some());
        assert_eq!(map.hold_due().map(|_| ()), Some(()));
        assert!(!map.step_hold(Instant::now()), "not before the rest");
        // Drawn again as it is, a held camera stays put.
        let again = lens(&world.draw(&mut map));
        assert!(apart(&held, &again) < 0.01, "pitch {pitch} zoom {zoom}");
        settle(&mut world, &mut map);
        // Put back on the ground, or held still where no ground would
        // take it without a jump.
        let settled = lens(&world.draw(&mut map));
        assert_eq!(settled.held().is_none(), map.viewport().hold.is_none());
        let (eye, dots) = (apart(&held, &settled), moved(&world, &held, &settled));
        // Under a cell: below 55° the center's row follows the pitch.
        assert!(
            eye < 1.0 && dots < 2.0,
            "pitch {pitch} zoom {zoom}: eye {eye:.2} m, {dots:.2} dots"
        );
        // At rest: nothing more to do.
        assert_eq!(map.hold_due(), None);
        assert!(!map.step_hold(later()));
    }
}

#[test]
fn a_zoom_turn_or_tilt_right_after_a_pan_starts_from_where_the_camera_stands() {
    for action in [
        MapAction::ZoomBy(1),
        MapAction::Rotate(1),
        MapAction::Pitch(1),
    ] {
        let mut world = World::new(ridge(800.0, 1500.0, 1.5, 0.15));
        let mut quick = map(START, 15.5, 0.0, 65.0);
        pan_east(&mut world, &mut quick, 20);
        quick.process_action(&MapAction::PanRightFast);
        // Before the frame of that pan is in: the move waits for one
        // with the ground to settle on.
        assert!(quick.process_action(&action), "{action:?}");
        assert!(quick.viewport().hold.is_some_and(|h| h.settle));
        world.draw(&mut quick);
        assert!(quick.step_hold(Instant::now()));

        let mut world = World::new(ridge(800.0, 1500.0, 1.5, 0.15));
        let mut slow = map(START, 15.5, 0.0, 65.0);
        pan_east(&mut world, &mut slow, 21);
        settle(&mut world, &mut slow);
        slow.process_action(&action);

        let (a, b) = (quick.viewport(), slow.viewport());
        assert_eq!(
            (a.center, a.zoom, a.view3d),
            (b.center, b.zoom, b.view3d),
            "{action:?}"
        );
    }
}

#[test]
fn a_pan_shows_no_held_height_to_lua() {
    let mut world = World::new(ridge(800.0, 1500.0, 1.5, 0.15));
    let mut map = map(START, 15.5, 0.0, 65.0);
    let frames = pan_east(&mut world, &mut map, 5);
    let vp = map.viewport();
    assert!(vp.hold.is_some());
    assert_eq!(vp.view3d.and_then(|v| v.alt), None);
    let last = frames.last().expect("frames");
    assert_eq!(last.view3d.and_then(|v| v.alt), None);
    // Waiting for the rest is no easing: nothing is drawn meanwhile.
    assert!(!map.easing());
}

#[test]
fn a_camera_put_off_the_ground_keeps_its_own_height() {
    let mut world = World::new(ridge(800.0, 1500.0, 1.5, 0.15));
    let mut map = map(START, 15.5, 0.0, 65.0);
    map.process_action(&MapAction::SetCamera(CameraChange {
        alt: Some(Some(Alt {
            m: 3000.0,
            sea: true,
            eye: false,
        })),
        ..CameraChange::default()
    }));
    pan_east(&mut world, &mut map, 3);
    assert_eq!(map.viewport().hold, None);
}

#[test]
fn a_move_left_past_the_zoom_limit_stays_there() {
    // A bank just short of the center, between it and the eye, meets
    // the line of sight before it: the center comes nearer.
    let mut past = 0;
    for k in 1..12 {
        let c = geo::ll2tile(START.lon, START.lat, 14);
        let south = c.y + 0.03 * f64::from(k);
        let mut world = World::new(Box::new(move |_, y| {
            800.0 + 120.0 * (-((y - south) / 0.01).powi(2)).exp() as f32
        }));
        let mut map = MapState::new(
            MapStateOptions {
                initial_lon: START.lon,
                initial_lat: START.lat,
                initial_zoom: Some(15.0),
                zoom_step: 0.5,
                max_zoom: 15.0,
            },
            W,
            H,
        );
        map.process_action(&MapAction::Toggle3d);
        map.step(10.0);
        map.process_action(&MapAction::SetCamera(CameraChange {
            pitch: Some(25.0),
            ..CameraChange::default()
        }));
        let frames = pan_east(&mut world, &mut map, 1);
        let held = lens(frames.last().expect("frames"));
        settle(&mut world, &mut map);
        let settled = lens(&world.draw(&mut map));
        let zoom = map.viewport().zoom;
        assert!(moved(&world, &held, &settled) < 2.0, "bank {k}");
        if zoom <= 15.0 {
            continue;
        }
        past += 1;
        // Zooming in goes no farther; out comes back toward the range.
        map.process_action(&MapAction::ZoomBy(1));
        assert_eq!(map.viewport().zoom, zoom);
        map.process_action(&MapAction::ZoomBy(-1));
        assert!(map.viewport().zoom < zoom);
    }
    assert!(past > 0);
}

/// Over many grounds, pitches, zooms and headings: the camera put back
/// on the ground stands where the held one stood and shows the same
/// picture; where no camera at rest can stand there, the least jump.
#[test]
fn a_camera_put_back_on_the_ground_shows_the_held_picture() {
    let mut rng = Rng(7);
    let (mut exact, mut cases, mut held_on) = (0, 0, 0);
    let mut jumps: Vec<f64> = Vec::new();
    let mut worst_dots = 0.0_f32;
    for case in 0..48 {
        let hills: Vec<(f64, f64, f32, f64)> = (0..4)
            .map(|_| {
                (
                    f64::from(rng.within(-1.5, 1.5)),
                    f64::from(rng.within(-1.5, 1.5)),
                    rng.within(-600.0, 1800.0),
                    f64::from(rng.within(0.05, 0.6)),
                )
            })
            .collect();
        let c = geo::ll2tile(START.lon, START.lat, 14);
        let ground: Ground = Box::new(move |x, y| {
            hills.iter().fold(1000.0, |h, &(dx, dy, top, wide)| {
                let d2 = (x - c.x - dx).powi(2) + (y - c.y - dy).powi(2);
                h + top * (-d2 / (wide * wide)).exp() as f32
            })
        });
        let mut world = World::new(ground);
        let pitch = f64::from(rng.within(20.0, 75.0));
        let zoom = f64::from(rng.within(13.0, 17.0));
        let heading = f64::from(rng.within(0.0, 360.0));
        let mut map = map(START, zoom, heading, pitch);
        let pans = 1 + (rng.unit() * 30.0) as usize;
        let frames = pan_east(&mut world, &mut map, pans);
        let held = lens(frames.last().expect("frames"));
        if held.held().is_none() {
            continue;
        }
        settle(&mut world, &mut map);
        cases += 1;
        if map.viewport().hold.is_some() {
            // No ground it could stand over without a jump: it stays
            // held, as it is.
            held_on += 1;
            let still = lens(&world.draw(&mut map));
            assert!(apart(&held, &still) < 0.01, "case {case}");
            continue;
        }
        let settled = lens(&world.draw(&mut map));
        let (eye, dots) = (apart(&held, &settled), moved(&world, &held, &settled));
        if eye < 1.0 {
            exact += 1;
            worst_dots = worst_dots.max(dots);
            assert!(dots < 2.0, "case {case}: {dots:.2} dots");
        } else {
            jumps.push(eye);
        }
    }
    jumps.sort_by(f64::total_cmp);
    eprintln!(
        "{cases} ends: {exact} put back in place (worst {worst_dots:.2} dots), {held_on} held on, jumps {jumps:.1?} m"
    );
    assert!(cases >= 30, "{cases}");
    assert!(exact * 10 >= cases * 9, "{exact} of {cases}");
    assert!(jumps.iter().all(|&m| m < 5.0), "{jumps:?}");
    assert!(held_on * 10 <= cases, "{held_on} of {cases}");
}
