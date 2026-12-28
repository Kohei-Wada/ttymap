//! The 3D camera: where it looks from and how it eases there.
//!
//! The engine counts pitch as the camera's elevation above the ground
//! (90 looks straight down). Outside the engine — Lua, `snap --3d` —
//! pitch is the tilt away from straight down (0 looks straight down),
//! as web maps count it; [`View3d::user_pitch`] and
//! [`engine_pitch`] convert at that boundary.

use serde::{Deserialize, Serialize};

use super::action::{CameraChange, LookAt};
use crate::geo::{self, LonLat};

/// Snapshot of the visible map region handed to the render pipeline:
/// where the camera is pointing (`center`, `zoom`, `heading`) and the
/// canvas dimensions that frame it. Produced by [`MapState::viewport`](super::MapState::viewport) and
/// wrapped in `EngineCommand::Draw` for the render thread to consume.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct Viewport {
    pub center: LonLat,
    pub zoom: f64,
    pub width: usize,
    pub height: usize,
    /// Degrees clockwise from north the top of the flat map faces. In
    /// 3D the heading of `view3d` is drawn.
    pub heading: f64,
    pub view3d: Option<View3d>,
    /// How many times taller than wide a dot is on screen: 1 when a
    /// cell is twice as tall as wide.
    #[serde(default = "square")]
    pub aspect: f64,
    /// The 3D camera's height held through a pan, which `view3d` does
    /// not show.
    #[serde(default)]
    pub hold: Option<Held>,
}

fn square() -> f64 {
    1.0
}

/// Tilted-camera parameters in degrees. `heading` is the compass
/// direction the camera faces; `pitch` 90 looks straight down.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct View3d {
    pub heading: f64,
    pub pitch: f64,
    /// How high the point the camera circles stands; `None` circles
    /// the ground at the map center.
    pub alt: Option<Alt>,
    /// Horizontal field of view, in degrees.
    pub fov: f64,
    /// Degrees the camera is banked clockwise about the way it looks,
    /// its right side down: the scene turns the other way on screen.
    pub roll: f64,
}

impl Default for View3d {
    fn default() -> Self {
        TOP_DOWN
    }
}

/// A height of the point the 3D camera circles, or with `eye` of the
/// camera itself, standing over the map center.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Alt {
    /// Metres above the ground under the map center, or above the sea
    /// with `sea`.
    pub m: f64,
    pub sea: bool,
    /// The camera stands here and looks along its heading and pitch.
    #[serde(default)]
    pub eye: bool,
}

/// A 3D camera held at its height above the sea while the map pans:
/// the point it circles stands `m` metres above the sea, and the camera
/// climbs `lift` metres over it as it did at rest when the pan began.
/// Where the ground comes near, the renderer lifts the point higher.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Held {
    pub m: f64,
    pub lift: f64,
    /// The move has ended: the frame carries the ground to put the
    /// camera back on.
    #[serde(default)]
    pub settle: bool,
}

impl Alt {
    /// Metres above the sea, over ground that stands `ground` m high.
    pub fn above_sea(self, ground: f64) -> f64 {
        if self.sea { self.m } else { ground + self.m }
    }
}

impl View3d {
    /// The pitch as users count it: 0 looks straight down.
    pub fn user_pitch(&self) -> f64 {
        engine_pitch(self.pitch)
    }

    /// The heading in `0..360`.
    pub fn compass_heading(&self) -> f64 {
        self.heading.rem_euclid(360.0)
    }

    /// The roll in `-180..180`.
    pub fn banked(&self) -> f64 {
        near_heading(0.0, self.roll)
    }

    /// How many times more ground the view spans across a distance than
    /// at the field of view the keys leave it at.
    pub fn wider(&self) -> f64 {
        (self.fov.to_radians() / 2.0).tan() / (FOV_DEG.to_radians() / 2.0).tan()
    }
}

/// Convert a pitch between the user's convention (0 = straight down)
/// and the engine's (90 = straight down). The map is its own inverse.
pub fn engine_pitch(pitch: f64) -> f64 {
    90.0 - pitch
}

/// The range of 3D pitch the keys and the mouse reach, in degrees
/// (engine convention).
pub const MIN_PITCH: f64 = 12.0;
pub const MAX_PITCH: f64 = 80.0;
/// The range of an eye camera's pitch they reach: from 60 degrees above
/// level to straight down.
pub const MIN_EYE_PITCH: f64 = -60.0;
pub const MAX_EYE_PITCH: f64 = 90.0;
/// The lowest pitch a [`CameraChange`] sets: level for a camera circling
/// a point, straight up for an eye.
pub const LEVEL_PITCH: f64 = 0.0;
pub const UP_PITCH: f64 = -90.0;
/// The range of the field of view, in degrees.
pub const MIN_FOV: f64 = 15.0;
pub const MAX_FOV: f64 = 100.0;

fn is_eye(alt: Option<Alt>) -> bool {
    alt.is_some_and(|a| a.eye)
}

/// The pitch range the keys reach in a view standing at `alt`.
fn key_pitch_range(alt: Option<Alt>) -> (f64, f64) {
    if is_eye(alt) {
        (MIN_EYE_PITCH, MAX_EYE_PITCH)
    } else {
        (MIN_PITCH, MAX_PITCH)
    }
}

/// The pitch range a [`CameraChange`] sets in a view standing at `alt`.
fn pitch_range(alt: Option<Alt>) -> (f64, f64) {
    if is_eye(alt) {
        (UP_PITCH, MAX_EYE_PITCH)
    } else {
        (LEVEL_PITCH, MAX_PITCH)
    }
}

const TOP_DOWN: View3d = View3d {
    heading: 0.0,
    pitch: 90.0,
    alt: None,
    fov: FOV_DEG,
    roll: 0.0,
};
const FIRST_PITCH: f64 = 35.0;
/// Time constant of the camera easing, in seconds.
const EASE: f64 = 0.08;
/// Degrees under which the camera snaps onto its target.
const SNAP: f64 = 0.1;

/// Below this pitch the camera stands back farthest, with the map center
/// low on screen, so that a tall tower ahead fits.
pub(crate) const LOW_PITCH: f64 = 35.0;
pub(crate) const LOW_DIST: f64 = 1.4;

/// How many times farther than straight down the camera stands at `pitch`,
/// so the ground at the center draws this many times smaller.
pub(crate) fn stand_back(pitch: f64) -> f64 {
    let t = ((90.0 - pitch) / (90.0 - LOW_PITCH)).clamp(0.0, 1.0);
    1.0 + (LOW_DIST - 1.0) * t
}

/// Metres of ground one terminal cell spans across the screen at the
/// map center of a frame drawn at `lat` and `zoom`, flat or from `view3d`.
/// A cell is two braille dots wide.
pub fn meters_per_cell(lat: f64, zoom: f64, view3d: Option<View3d>) -> f64 {
    let flat =
        2.0 * geo::EARTH_CIRCUMFERENCE_M * lat.to_radians().cos() / (geo::TILE_SIZE * zoom.exp2());
    flat * view3d.map_or(1.0, |v| stand_back(v.pitch) * v.wider())
}

/// The zoom at which the 3D camera at `pitch` stands `metres` from the
/// point it circles, on a canvas `width` dots wide at `lat`.
pub fn zoom_for_distance(lat: f64, metres: f64, width: usize, pitch: f64) -> f64 {
    let f = width as f64 / 2.0 / (FOV_DEG.to_radians() / 2.0).tan();
    let at_zoom_0 = stand_back(pitch) * f * geo::EARTH_CIRCUMFERENCE_M * lat.to_radians().cos()
        / geo::TILE_SIZE;
    (at_zoom_0 / metres).log2()
}

/// Camera distances the map moves for what a held move lifted the
/// camera by to come down to about a third.
pub(crate) const SINK_DISTANCES: f64 = 3.0;

/// Highest zoom a distance sets: about 15 m at 200 columns.
pub const MAX_DISTANCE_ZOOM: f64 = 22.0;

/// Horizontal field of view of the 3D camera unless a [`CameraChange`]
/// sets it, in degrees.
pub const FOV_DEG: f64 = 45.0;

/// The camera circling the map center: its heading, shared by the flat
/// map and 3D, and whether 3D is on, where it is and where it eases to.
/// On the flat map the camera looks straight down and only turns.
pub(super) struct Orbit {
    on: bool,
    leaving: bool,
    now: View3d,
    target: View3d,
    // The pitch entering 3D eases to: the last one tilted to.
    kept_pitch: f64,
}

impl Orbit {
    pub(super) fn new() -> Self {
        Orbit {
            on: false,
            leaving: false,
            now: TOP_DOWN,
            target: TOP_DOWN,
            kept_pitch: FIRST_PITCH,
        }
    }

    /// The view to draw, `None` on the flat map. Still `Some` while
    /// easing out of 3D.
    pub(super) fn view(&self) -> Option<View3d> {
        self.on.then_some(self.now)
    }

    /// The heading drawn, on the flat map as in 3D.
    pub(super) fn heading(&self) -> f64 {
        self.now.heading
    }

    /// The view it eases to.
    pub(super) fn target(&self) -> View3d {
        self.target
    }

    /// In 3D and not on the way out: tilting applies.
    pub(super) fn steering(&self) -> bool {
        self.on && !self.leaving
    }

    pub(super) fn easing(&self) -> bool {
        self.leaving || self.now != self.target
    }

    pub(super) fn toggle(&mut self) -> bool {
        if self.steering() {
            self.leave(None);
        } else {
            self.enter(&CameraChange::default());
        }
        true
    }

    /// How high the view being eased to stands.
    pub(super) fn alt(&self) -> Option<Alt> {
        self.target.alt
    }

    fn enter(&mut self, change: &CameraChange) {
        let (heading, pitch) = (change.heading, change.pitch);
        self.on = true;
        self.leaving = false;
        let alt = change.alt.unwrap_or(self.target.alt);
        let (lo, hi) = pitch_range(alt);
        let pitch = match pitch {
            Some(p) => {
                self.kept_pitch = p.clamp(MIN_PITCH, MAX_PITCH);
                p.clamp(lo, hi)
            }
            None => self.kept_pitch,
        };
        if is_eye(alt) {
            self.now.alt = alt;
        }
        self.target = View3d {
            heading: heading.map_or(self.target.heading, |h| near_heading(self.now.heading, h)),
            pitch,
            alt,
            fov: change
                .fov
                .map_or(self.target.fov, |f| f.clamp(MIN_FOV, MAX_FOV)),
            roll: change
                .roll
                .map_or(self.target.roll, |r| near_heading(self.now.roll, r)),
        };
    }

    /// Ease down to straight down, keeping the heading (or turning to
    /// the given one): the flat map turns as well, so there is no need
    /// to give up the direction the user chose.
    fn leave(&mut self, heading: Option<f64>) {
        self.leaving = true;
        // An eye eases down where it stands; the orbit could not tilt that far.
        if !is_eye(self.now.alt) {
            self.now.alt = None;
        }
        self.target = View3d {
            heading: heading.map_or(self.target.heading, |h| near_heading(self.now.heading, h)),
            roll: near_heading(self.now.roll, 0.0),
            ..TOP_DOWN
        };
    }

    /// Turn the target by degrees; pitch is clamped and applies only in
    /// 3D. Nothing happens on the way out of 3D. Returns whether the
    /// target moved.
    pub(super) fn turn(&mut self, heading: f64, pitch: f64) -> bool {
        if self.leaving {
            return false;
        }
        let before = self.target;
        self.target.heading += heading;
        if self.on && pitch != 0.0 {
            // A pitch set past what the keys reach stays until they tilt it back.
            let (lo, hi) = key_pitch_range(self.target.alt);
            let from = self.target.pitch;
            self.target.pitch = (from + pitch).clamp(lo.min(from), hi.max(from));
            self.kept_pitch = self.target.pitch.clamp(MIN_PITCH, MAX_PITCH);
        }
        self.target != before
    }

    /// Ease the heading to the nearest north. Returns whether the
    /// target moved.
    pub(super) fn face_north(&mut self) -> bool {
        let before = self.target.heading;
        self.target.heading = (before / 360.0).round() * 360.0;
        self.target.heading != before
    }

    /// Apply the heading, pitch and 3D part of a [`CameraChange`]:
    /// switching 3D on or off eases like [`Self::toggle`] toward the
    /// given heading and pitch; otherwise heading applies at once, and
    /// pitch too in 3D. Returns whether anything changed.
    pub(super) fn set(&mut self, change: &CameraChange) -> bool {
        let want = change.view3d.unwrap_or(self.steering());
        match (self.steering(), want) {
            (false, true) => {
                self.enter(change);
                true
            }
            (true, false) => {
                self.leave(change.heading);
                true
            }
            (steering, _) => {
                let before = (self.now, self.target);
                if let Some(h) = change.heading {
                    self.now.heading = near_heading(self.now.heading, h);
                    self.target.heading = self.now.heading;
                }
                if steering && let Some(alt) = change.alt {
                    // An eye turned back into a camera circling a point
                    // looks down as far as the keys leave it.
                    if is_eye(alt) != is_eye(self.target.alt) {
                        let (lo, hi) = key_pitch_range(alt);
                        self.now.pitch = self.now.pitch.clamp(lo, hi);
                        self.target.pitch = self.target.pitch.clamp(lo, hi);
                    }
                    self.now.alt = alt;
                    self.target.alt = alt;
                }
                if steering && let Some(p) = change.pitch {
                    let (lo, hi) = pitch_range(self.target.alt);
                    self.now.pitch = p.clamp(lo, hi);
                    self.target.pitch = self.now.pitch;
                    self.kept_pitch = self.now.pitch.clamp(MIN_PITCH, MAX_PITCH);
                }
                if steering && let Some(f) = change.fov {
                    self.now.fov = f.clamp(MIN_FOV, MAX_FOV);
                    self.target.fov = self.now.fov;
                }
                if steering && let Some(r) = change.roll {
                    self.now.roll = near_heading(0.0, r);
                    self.target.roll = self.now.roll;
                }
                (self.now, self.target) != before
            }
        }
    }

    /// Ease toward the target by `dt` seconds.
    pub(super) fn step(&mut self, dt: f64) {
        let k = 1.0 - (-dt / EASE).exp();
        self.now.heading += (self.target.heading - self.now.heading) * k;
        self.now.pitch += (self.target.pitch - self.now.pitch) * k;
        self.now.fov += (self.target.fov - self.now.fov) * k;
        self.now.roll += (self.target.roll - self.now.roll) * k;
        if (self.target.heading - self.now.heading).abs() < SNAP
            && (self.target.pitch - self.now.pitch).abs() < SNAP
            && (self.target.fov - self.now.fov).abs() < SNAP
            && (self.target.roll - self.now.roll).abs() < SNAP
        {
            self.target.roll = near_heading(0.0, self.target.roll);
            self.now = self.target;
            if self.leaving {
                self.on = false;
                self.leaving = false;
            }
        }
    }
}

/// The heading and the pitch (engine convention) at which a camera at
/// `from`, `up` metres high, faces `at`, on the ground as a 3D frame
/// around `from` lays it out; no heading for a point straight above or
/// below.
pub(super) fn aim(from: LonLat, up: f64, at: &LookAt) -> (Option<f64>, f64) {
    let m = geo::EARTH_RADIUS_M * from.lat.to_radians().cos();
    let mercator = |lat: f64| geo::mercator_north(lat.to_radians());
    let east = near_heading(0.0, at.lon - from.lon).to_radians() * m;
    let north = (mercator(at.lat) - mercator(from.lat)) * m;
    let run = east.hypot(north);
    let heading = (run > 1e-6).then(|| east.atan2(north).to_degrees());
    (heading, (up - at.alt).atan2(run).to_degrees())
}

/// `heading` moved by whole turns to lie within half a turn of `from`,
/// so easing there takes the short way round.
fn near_heading(from: f64, heading: f64) -> f64 {
    from + (heading - from + 180.0).rem_euclid(360.0) - 180.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn user_pitch_counts_from_straight_down() {
        let v = |pitch| View3d {
            heading: 0.0,
            pitch,
            alt: None,
            ..View3d::default()
        };
        assert_eq!(v(90.0).user_pitch(), 0.0);
        assert_eq!(v(MIN_PITCH).user_pitch(), 78.0);
        assert_eq!(engine_pitch(v(35.0).user_pitch()), 35.0);
    }

    #[test]
    fn near_heading_takes_the_short_way() {
        assert_eq!(near_heading(0.0, 350.0), -10.0);
        assert_eq!(near_heading(720.0, 10.0), 730.0);
        assert_eq!(near_heading(-5.0, 90.0), 90.0);
    }

    #[test]
    fn flat_meters_per_cell_is_the_scale_bars() {
        // The maths the scale bar plugin used before this API.
        let scalebar = |lat: f64, zoom: f64| {
            6378137.0 * 2.0 * std::f64::consts::PI * lat.to_radians().cos() / (256.0 * zoom.exp2())
                * 2.0
        };
        for lat in [0.0, 35.68, 52.51, -70.0] {
            for zoom in [0.0, 3.4, 10.0, 15.25, 18.0] {
                let got = meters_per_cell(lat, zoom, None);
                let want = scalebar(lat, zoom);
                assert!((got / want - 1.0).abs() < 1e-12, "{lat} {zoom}");
            }
        }
        let top_down = Some(TOP_DOWN);
        assert_eq!(
            meters_per_cell(10.0, 5.0, top_down),
            meters_per_cell(10.0, 5.0, None)
        );
        let low = Some(View3d {
            heading: 30.0,
            pitch: LOW_PITCH,
            alt: None,
            ..View3d::default()
        });
        let ratio = meters_per_cell(10.0, 5.0, low) / meters_per_cell(10.0, 5.0, None);
        assert!((ratio - LOW_DIST).abs() < 1e-12);
    }

    #[test]
    fn stand_back_grows_toward_the_horizon() {
        assert_eq!(stand_back(90.0), 1.0);
        assert!((stand_back(LOW_PITCH) - LOW_DIST).abs() < 1e-9);
        assert!((stand_back(MIN_PITCH) - LOW_DIST).abs() < 1e-9);
    }

    fn entered() -> Orbit {
        let mut o = Orbit::new();
        o.toggle();
        o.step(10.0);
        o
    }

    fn change() -> CameraChange {
        CameraChange::default()
    }

    #[test]
    fn a_change_tilts_past_what_the_keys_reach() {
        let mut o = entered();
        let pitch = |o: &Orbit| o.view().expect("3D").pitch;
        o.set(&CameraChange {
            pitch: Some(-20.0),
            ..change()
        });
        assert_eq!(pitch(&o), LEVEL_PITCH, "a camera circling a point: level");
        // Turning leaves the pitch; the keys tilt it back up but no lower.
        assert!(o.turn(5.0, 0.0));
        assert!(!o.turn(0.0, -3.0));
        o.step(10.0);
        assert_eq!(pitch(&o), LEVEL_PITCH);
        assert!(o.turn(0.0, 3.0));
        o.step(10.0);
        assert_eq!(pitch(&o), 3.0);
        let eye = Alt {
            m: 2.0,
            sea: false,
            eye: true,
        };
        o.set(&CameraChange {
            alt: Some(Some(eye)),
            pitch: Some(-200.0),
            ..change()
        });
        assert_eq!(pitch(&o), UP_PITCH, "an eye: straight up");
        o.set(&CameraChange {
            alt: Some(None),
            ..change()
        });
        assert_eq!(
            pitch(&o),
            MIN_PITCH,
            "back to circling: as the keys leave it"
        );
        // Moving the point it circles keeps a pitch set below theirs.
        o.set(&CameraChange {
            pitch: Some(4.0),
            ..change()
        });
        o.set(&CameraChange {
            alt: Some(Some(Alt { eye: false, ..eye })),
            ..change()
        });
        assert_eq!(pitch(&o), 4.0);
    }

    #[test]
    fn fov_and_roll_ease_with_the_mode_and_apply_at_once_in_3d() {
        let lens = |o: &Orbit| o.view().map(|v| (v.fov, v.roll));
        let wide = CameraChange {
            fov: Some(80.0),
            roll: Some(30.0),
            ..change()
        };
        let mut o = Orbit::new();
        assert!(!o.set(&wide), "the flat map has neither");
        o.set(&CameraChange {
            view3d: Some(true),
            ..wide.clone()
        });
        assert_eq!(lens(&o), Some((FOV_DEG, 0.0)));
        o.step(0.05);
        let (fov, roll) = lens(&o).expect("3D");
        assert!(FOV_DEG < fov && fov < 80.0 && 0.0 < roll && roll < 30.0);
        o.step(10.0);
        assert_eq!(lens(&o), Some((80.0, 30.0)));
        assert!(o.set(&CameraChange {
            fov: Some(500.0),
            roll: Some(190.0),
            ..change()
        }));
        assert_eq!(lens(&o), Some((MAX_FOV, -170.0)));
        assert!(!o.easing());
        o.set(&CameraChange {
            fov: Some(1.0),
            ..change()
        });
        assert_eq!(lens(&o), Some((MIN_FOV, -170.0)));
        // Leaving eases both back.
        o.toggle();
        o.step(0.05);
        let (fov, roll) = lens(&o).expect("still easing out");
        assert!(MIN_FOV < fov && fov < FOV_DEG && -170.0 < roll && roll < 0.0);
        o.step(10.0);
        assert_eq!(lens(&o), None);
        o.toggle();
        o.step(10.0);
        assert_eq!(lens(&o), Some((FOV_DEG, 0.0)));
    }

    #[test]
    fn aim_faces_a_point_by_its_bearing_and_its_height() {
        let from = LonLat {
            lon: 139.0,
            lat: 35.0,
        };
        let to = |lon: f64, lat: f64, alt: f64| aim(from, 10.0, &LookAt { lon, lat, alt });
        let near = |got: f64, want: f64| (got - want).abs() < 1e-6;
        let (heading, pitch) = to(139.01, 35.0, 10.0);
        assert!(near(heading.expect("east"), 90.0) && near(pitch, 0.0));
        let (heading, _) = to(138.99, 35.0, 10.0);
        assert!(near(heading.expect("west"), -90.0));
        let (heading, _) = to(139.0, 35.01, 10.0);
        assert!(near(heading.expect("north"), 0.0));
        // As far up as away: 45 degrees up.
        let run = 0.01_f64.to_radians() * 6_378_137.0 * 35.0_f64.to_radians().cos();
        let (_, pitch) = to(139.01, 35.0, 10.0 + run);
        assert!(near(pitch, -45.0), "{pitch}");
        let (_, pitch) = to(139.01, 35.0, 10.0 - run);
        assert!(near(pitch, 45.0), "{pitch}");
        assert_eq!(to(139.0, 35.0, 500.0), (None, -90.0));
        assert_eq!(to(139.0, 35.0, 0.0), (None, 90.0));
        let date_line = LonLat {
            lon: 179.995,
            lat: 0.0,
        };
        let (heading, _) = aim(
            date_line,
            0.0,
            &LookAt {
                lon: -179.995,
                lat: 0.0,
                alt: 0.0,
            },
        );
        assert!(near(heading.expect("east"), 90.0));
    }

    #[test]
    fn a_wider_view_spans_more_ground_a_cell() {
        let view = |fov| {
            Some(View3d {
                pitch: 50.0,
                fov,
                ..TOP_DOWN
            })
        };
        let at = |fov| meters_per_cell(35.0, 14.0, view(fov));
        assert_eq!(at(FOV_DEG), meters_per_cell(35.0, 14.0, view(FOV_DEG)));
        let ratio = at(90.0) / at(FOV_DEG);
        let want = 1.0 / (FOV_DEG.to_radians() / 2.0).tan();
        assert!((ratio - want).abs() < 1e-12, "{ratio}");
        assert!(at(15.0) < at(FOV_DEG));
    }
}
