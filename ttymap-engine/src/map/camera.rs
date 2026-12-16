//! The 3D camera: where it looks from and how it eases there.
//!
//! The engine counts pitch as the camera's elevation above the ground
//! (90 looks straight down). Outside the engine — Lua, `snap --3d` —
//! pitch is the tilt away from straight down (0 looks straight down),
//! as web maps count it; [`View3d::user_pitch`] and
//! [`engine_pitch`] convert at that boundary.

use serde::{Deserialize, Serialize};

use super::action::CameraChange;
use crate::geo;

/// Tilted-camera parameters in degrees. `heading` is the compass
/// direction the camera faces; `pitch` 90 looks straight down.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct View3d {
    pub heading: f64,
    pub pitch: f64,
    /// How high the point the camera circles stands; `None` circles
    /// the ground at the map center.
    pub alt: Option<Alt>,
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
}

/// Convert a pitch between the user's convention (0 = straight down)
/// and the engine's (90 = straight down). The map is its own inverse.
pub fn engine_pitch(pitch: f64) -> f64 {
    90.0 - pitch
}

/// The range of 3D pitch, in degrees (engine convention).
pub const MIN_PITCH: f64 = 12.0;
pub const MAX_PITCH: f64 = 80.0;
/// The range of an eye camera's pitch: from 60 degrees above level to
/// straight down.
pub const MIN_EYE_PITCH: f64 = -60.0;
pub const MAX_EYE_PITCH: f64 = 90.0;

/// The pitch range of a view standing at `alt`.
fn pitch_range(alt: Option<Alt>) -> (f64, f64) {
    if alt.is_some_and(|a| a.eye) {
        (MIN_EYE_PITCH, MAX_EYE_PITCH)
    } else {
        (MIN_PITCH, MAX_PITCH)
    }
}

const TOP_DOWN: View3d = View3d {
    heading: 0.0,
    pitch: 90.0,
    alt: None,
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
    flat * view3d.map_or(1.0, |v| stand_back(v.pitch))
}

/// The zoom at which the 3D camera at `pitch` stands `metres` from the
/// point it circles, on a canvas `width` dots wide at `lat`.
pub fn zoom_for_distance(lat: f64, metres: f64, width: usize, pitch: f64) -> f64 {
    let f = width as f64 / 2.0 / (FOV_DEG.to_radians() / 2.0).tan();
    let at_zoom_0 = stand_back(pitch) * f * geo::EARTH_CIRCUMFERENCE_M * lat.to_radians().cos()
        / geo::TILE_SIZE;
    (at_zoom_0 / metres).log2()
}

/// Highest zoom a distance sets: about 15 m at 200 columns.
pub const MAX_DISTANCE_ZOOM: f64 = 22.0;

/// Horizontal field of view of the 3D camera, in degrees.
pub(crate) const FOV_DEG: f64 = 45.0;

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
            self.enter(None, None, None);
        }
        true
    }

    fn enter(&mut self, heading: Option<f64>, pitch: Option<f64>, alt: Option<Option<Alt>>) {
        self.on = true;
        self.leaving = false;
        let alt = alt.unwrap_or(self.target.alt);
        let (lo, hi) = pitch_range(alt);
        let pitch = match pitch {
            Some(p) => {
                self.kept_pitch = p.clamp(MIN_PITCH, MAX_PITCH);
                p.clamp(lo, hi)
            }
            None => self.kept_pitch,
        };
        if alt.is_some_and(|a| a.eye) {
            self.now.alt = alt;
        }
        self.target = View3d {
            heading: heading.map_or(self.target.heading, |h| near_heading(self.now.heading, h)),
            pitch,
            alt,
        };
    }

    /// Ease down to straight down, keeping the heading (or turning to
    /// the given one): the flat map turns as well, so there is no need
    /// to give up the direction the user chose.
    fn leave(&mut self, heading: Option<f64>) {
        self.leaving = true;
        // An eye eases down where it stands; the orbit could not tilt that far.
        if !self.now.alt.is_some_and(|a| a.eye) {
            self.now.alt = None;
        }
        self.target = View3d {
            heading: heading.map_or(self.target.heading, |h| near_heading(self.now.heading, h)),
            pitch: 90.0,
            alt: None,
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
        if self.on {
            let (lo, hi) = pitch_range(self.target.alt);
            self.target.pitch = (self.target.pitch + pitch).clamp(lo, hi);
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
                self.enter(change.heading, change.pitch, change.alt);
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
                    self.now.alt = alt;
                    self.target.alt = alt;
                    let (lo, hi) = pitch_range(alt);
                    self.now.pitch = self.now.pitch.clamp(lo, hi);
                    self.target.pitch = self.target.pitch.clamp(lo, hi);
                }
                if steering && let Some(p) = change.pitch {
                    let (lo, hi) = pitch_range(self.target.alt);
                    self.now.pitch = p.clamp(lo, hi);
                    self.target.pitch = self.now.pitch;
                    self.kept_pitch = self.now.pitch.clamp(MIN_PITCH, MAX_PITCH);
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
        if (self.target.heading - self.now.heading).abs() < SNAP
            && (self.target.pitch - self.now.pitch).abs() < SNAP
        {
            self.now = self.target;
            if self.leaving {
                self.on = false;
                self.leaving = false;
            }
        }
    }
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
}
