//! A perspective camera circling the map center, and which tiles it sees.

use super::fog::{self, Bend};
use crate::geo::{self, LonLat};
use crate::map::View3d;
use crate::map::camera::{FOV_DEG, LOW_DIST, MAX_EYE_PITCH, MIN_PITCH, UP_PITCH, stand_back};
use crate::map::tile::TileKey;
use std::f64::consts::{PI, TAU};

/// A circle on the ground, in tile units.
#[derive(Clone, Copy, Debug)]
pub(super) struct Bounds {
    pub(super) x: f32,
    pub(super) y: f32,
    pub(super) r: f32,
}

/// Least distance the far terrain reaches from the camera, in metres:
/// farther than the sea's horizon from a low eye, for the mountains
/// beyond it.
pub(super) const HORIZON_M: f32 = 150_000.0;
/// Depths in units of the camera's distance to the map center.
pub(super) const NEAR: f32 = 0.05;
pub(super) const NEAR_BUILDING: f32 = 0.15;
const NEAR_END: f32 = 3.6;
/// Metres short of which the near range never ends, so zoomed in the
/// buildings ahead do not pop up close by.
const NEAR_FLOOR_M: f64 = 2000.0;
/// Taller than anything: how far above the ground to look for roofs.
pub(super) const SKYLINE_M: f32 = 650.0;
/// Most near tiles a frame: enough for all the near range at 200x60.
const MAX_TILES: usize = 40;
/// Far terrain tiles stand at least this many of their own widths from
/// the camera, so each draws at about the same size on screen.
const FAR_LOD: f64 = 3.0;
/// Most far terrain tiles a frame.
const FAR_TILES: usize = 96;
/// Coarsest far terrain, in zooms below the near tiles.
const FAR_LEVELS: u32 = 8;
/// Lowest far terrain zoom; its DEM is read 3 zooms lower.
const FAR_MIN_ZOOM: u32 = 3;
/// How far the mid band reaches, in near ranges.
pub(super) const MID_REACH: f32 = 1.6;
/// Coarsest mid tile, in zooms below the near tiles.
const MID_LEVELS: u32 = 2;
/// Most mid tiles a frame.
pub(super) const MID_TILES: usize = 24;
/// Screen row of the map center, as a fraction of the height, when the
/// camera stands back farthest.
const LOW_ROW: f64 = 0.75;
/// Least height the camera keeps over the ground around it, in camera
/// distances.
const CLEARANCE: f32 = 0.1;
/// How far around the camera the ground lifts it, in camera distances:
/// farther ground lifts it less, so it climbs ahead of a slope.
const CLIMB_REACH: f32 = 0.5;
const CLIMB_RINGS: usize = 4;
const CLIMB_SPOKES: usize = 8;
/// Least metres an eye camera keeps over the ground under it.
pub(super) const EYE_CLEAR: f32 = 0.5;
/// Metres of depth an eye camera starts to draw at.
const EYE_NEAR: f32 = 0.1;
/// Room for f32 rounding, as a share of the sizes a bound is worked out
/// from: a bound and what it bounds are worked out in different orders,
/// each a few ulps (1.2e-7) of those sizes off.
pub(super) const ROUNDING: f32 = 1e-5;
/// An eye camera draws as far as a camera circling the ground this many
/// metres away, or as one at its pitch with its eye as high.
const EYE_RANGE_M: f32 = 300.0;
/// Past this many metres from an eye to the point it faces, the way
/// between them is found a step this long along it.
pub(super) const STEP_M: f32 = 5_000_000.0;
/// Samples of the ground on the way from the camera to the map center.
const SIGHT_STEPS: usize = 48;
/// Most the camera climbs to see the center over a ridge: until it
/// stands this many times farther from the center.
const SIGHT_FARTHEST: f32 = 2.0;
/// Zooms over which a camera circling a point tips over to look straight
/// down: past the band to the ball whatever its pitch.
const TIP_ZOOM: (f64, f64) = (3.5, 1.5);

/// The camera a 3D frame of the map `center` at `zoom` is drawn with
/// from `view`, `width` by `height` dots `aspect` times taller than
/// wide, the point it circles, or the eye, standing `rise` metres over
/// the ground at the center; with the anchor of its tiles and the zoom
/// its ground is drawn at.
pub(super) fn frame(
    center: LonLat,
    zoom: f64,
    view: View3d,
    (width, height, aspect): (usize, usize, f64),
    rise: f32,
) -> (Camera, Anchor, f64) {
    let (mut cam, zoom) = if view.alt.is_some_and(|a| a.eye) {
        let cam = Camera::eye(view, width, height, rise);
        let pitch = view.pitch.max(MIN_PITCH);
        let d = f64::from(cam.dist);
        (
            cam,
            crate::map::camera::zoom_for_distance(center.lat, d, width, pitch),
        )
    } else {
        // Zoomed far out the camera tips over to look straight down, so
        // the whole earth stays in sight, and stands as far off at any
        // latitude, so the ball keeps its size as it is turned.
        let t = ((TIP_ZOOM.0 - zoom) / (TIP_ZOOM.0 - TIP_ZOOM.1)).clamp(0.0, 1.0);
        let t = t * t * (3.0 - 2.0 * t);
        let view = View3d {
            pitch: view.pitch + (90.0 - view.pitch) * t,
            ..view
        };
        let mut cam = Camera::new(
            center.lat * (1.0 - t),
            zoom,
            view,
            width,
            height,
            tile_zoom(zoom, width),
        );
        cam.stand_over(rise);
        let zoom = cam.ground_zoom(zoom);
        (cam, zoom)
    };
    cam.squash(aspect);
    let z = tile_zoom(zoom, width);
    let c = geo::ll2tile(center.lon, center.lat, z);
    let mut at = Anchor::new(c.x, c.y, z);
    if cam.eye {
        let [east, north] = cam.ahead();
        let (cx, cy) = at.tile(east, north);
        // Past half round the earth the shortest way back to the eye is
        // not the way there: take a step back along that way instead.
        let ahead = east.hypot(north);
        let back = (ahead > STEP_M).then(|| {
            let k = 1.0 - STEP_M / ahead;
            at.tile(east * k, north * k)
        });
        at = Anchor::new(cx, cy, z);
        // Far ahead on the ball the way back to the eye bears off the
        // heading by how much the meridians close in: face along it.
        if let Some([e, n]) = back.map_or_else(|| at.place(center), |(x, y)| Some(at.ground(x, y)))
        {
            let h = e.hypot(n);
            if h > 0.0 {
                (cam.sin_h, cam.cos_h) = ((-e / h) as f32, (-n / h) as f32);
            }
        }
    }
    (cam, at, zoom)
}

/// The screen row of the map center, as a fraction of the height, for
/// a camera at `pitch`.
pub(super) fn center_row(pitch: f64) -> f64 {
    let t = (stand_back(pitch) - 1.0) / (LOW_DIST - 1.0);
    0.5 + (LOW_ROW - 0.5) * t
}

/// Only z14 tiles know how tall buildings are, so a small canvas, which
/// sees less ground, keeps using them below zoom 14.
pub(crate) fn tile_zoom(zoom: f64, width: usize) -> u32 {
    let z = geo::base_zoom(zoom);
    let max = geo::MAX_TILE_ZOOM;
    if z + 1 == max && zoom + (400.0 / width as f64).log2() >= f64::from(max) {
        max
    } else {
        z
    }
}

#[derive(Clone, PartialEq)]
pub(super) struct Camera {
    pub(super) w: f32,
    pub(super) h: f32,
    pub(super) f: f32,
    /// The focal length in rows of dots: `f` over how many times taller
    /// than wide a dot is.
    pub(super) fy: f32,
    /// How far through the band of heights where the ground gives way to
    /// the ball the eye has climbed, 0 to 1 (`globe::share`).
    pub(super) ball: f32,
    /// [`Camera::bend`], worked out when what it depends on changes.
    curve: Bend,
    pub(super) sin_h: f32,
    pub(super) cos_h: f32,
    pub(super) sin_p: f32,
    pub(super) cos_p: f32,
    pub(super) dist: f32,
    /// Screen row of the map center.
    pub(super) cy: f32,
    /// Where the near tiles' ground ends, in camera distances; the far
    /// terrain goes on past it.
    pub(super) near_end: f32,
    /// Where the ground starts to fade into the far ground's haze, in
    /// camera distances: where the near range ends short of its floor.
    pub(super) haze: f32,
    /// Lowest and highest terrain in sight, in metres from the pivot
    /// (0 on flat ground).
    pub(super) zlo: f32,
    pub(super) zhi: f32,
    /// Metres the point the camera circles stands over the ground there.
    pub(super) rise: f32,
    /// Metres the point the camera faces, `dist` ahead, stands over the
    /// level the ground is measured from: 0 unless the camera is an eye.
    pub(super) zp: f32,
    /// The camera stands where it was put instead of circling a point.
    pub(super) eye: bool,
    /// Metres the ground the camera turns around lies over the sea.
    pub(super) sea: f32,
    /// The camera's roll: both 0 and 1 unless it is banked.
    sin_r: f32,
    cos_r: f32,
}

/// The distance in dots from the eye to a screen `width` dots across
/// that spans `fov` degrees.
fn focal(width: usize, fov: f64) -> f64 {
    width as f64 / 2.0 / (fov.to_radians() / 2.0).tan()
}

/// A banked camera's screen, to find the row a dot would be on had the
/// camera not banked: the horizon is level there.
#[derive(Clone, Copy, Debug)]
pub(super) struct Rolled {
    sin: f32,
    cos: f32,
    mx: f32,
    my: f32,
    /// How many times taller than wide a dot is.
    tall: f32,
}

impl Rolled {
    /// The row, to a fraction of a dot, of the point `x`, `y` in dots.
    pub(super) fn row(&self, x: f32, y: f32) -> f32 {
        self.my + (x - self.mx) * self.sin / self.tall - (self.my - y) * self.cos
    }
}

impl Camera {
    pub(super) fn new(
        lat: f64,
        zoom: f64,
        view: View3d,
        width: usize,
        height: usize,
        z: u32,
    ) -> Self {
        let tile_m = geo::tile_meters(lat, z);
        let f = focal(width, view.fov);
        let heading = view.heading.to_radians();
        let pitch = view.pitch.to_radians();
        let (sin_r, cos_r) = view.roll.to_radians().sin_cos();
        let back = stand_back(view.pitch);
        // So that straight down matches the flat map's scale; a wider or
        // narrower view is seen from as far.
        let dist = back * focal(width, FOV_DEG) * tile_m / geo::tile_size_at(zoom, z);
        // As far in meters as before the camera stood back: ground costs time.
        let haze = f64::from(NEAR_END) / back;
        let mut cam = Camera {
            cy: (height as f64 * center_row(view.pitch)) as f32,
            near_end: haze.max(NEAR_FLOOR_M / dist) as f32,
            haze: haze as f32,
            w: width as f32,
            h: height as f32,
            f: f as f32,
            fy: f as f32,
            ball: 0.0,
            curve: Bend {
                back: 0.0,
                r: 1.0,
                base: 0.0,
            },
            sin_h: heading.sin() as f32,
            cos_h: heading.cos() as f32,
            sin_p: pitch.sin() as f32,
            cos_p: pitch.cos() as f32,
            dist: dist as f32,
            zlo: 0.0,
            zhi: 0.0,
            rise: 0.0,
            zp: 0.0,
            eye: false,
            sea: 0.0,
            sin_r: sin_r as f32,
            cos_r: cos_r as f32,
        };
        cam.rebend();
        cam
    }

    /// A camera standing `high` metres over the ground under the map
    /// center, looking along the view's heading and pitch. It faces a
    /// point `dist` ahead, the map center moved there with
    /// [`Camera::ahead`], and draws as far as a camera circling the
    /// ground from that far away.
    pub(super) fn eye(view: View3d, width: usize, height: usize, high: f32) -> Self {
        let f = focal(width, view.fov);
        let heading = view.heading.to_radians();
        let (sin_r, cos_r) = view.roll.to_radians().sin_cos();
        let pitch = view.pitch.clamp(UP_PITCH, MAX_EYE_PITCH);
        let high = high.max(EYE_CLEAR);
        let dist = eye_dist(high, pitch);
        let (sin_p, cos_p) = pitch.to_radians().sin_cos();
        let haze = f64::from(NEAR_END) / stand_back(pitch);
        let mut cam = Camera {
            w: width as f32,
            h: height as f32,
            f: f as f32,
            fy: f as f32,
            ball: 0.0,
            curve: Bend {
                back: 0.0,
                r: 1.0,
                base: 0.0,
            },
            sin_h: heading.sin() as f32,
            cos_h: heading.cos() as f32,
            sin_p: sin_p as f32,
            cos_p: cos_p as f32,
            dist,
            cy: height as f32 / 2.0,
            near_end: haze.max(NEAR_FLOOR_M / f64::from(dist)) as f32,
            haze: haze as f32,
            zlo: 0.0,
            zhi: 0.0,
            rise: 0.0,
            zp: high - dist * sin_p as f32,
            eye: true,
            sea: 0.0,
            sin_r: sin_r as f32,
            cos_r: cos_r as f32,
        };
        cam.rebend();
        cam
    }

    /// The same camera for points given from the eye, on the turned
    /// ground: far out, points near the eye keep their metres in f32.
    pub(super) fn at_eye(&self) -> Self {
        Camera {
            dist: 0.0,
            zp: 0.0,
            ..self.clone()
        }
    }

    /// Metres east and north from where an eye stands to the point it
    /// faces.
    pub(super) fn ahead(&self) -> [f32; 2] {
        self.unturn([0.0, self.dist * self.cos_p])
    }

    /// Screen row where flat ground ends, `near_end` camera distances
    /// of depth away, for a camera that is not banked.
    pub(super) fn ground_end(&self) -> f32 {
        if self.cos_p < 1e-4 {
            return if self.sin_p < 0.0 { f32::INFINITY } else { 0.0 };
        }
        let d = self.dist * self.near_end;
        let y = (d - self.dist - self.zp * self.sin_p) / self.cos_p;
        self.cy - self.offset(0.0, y, 0.0, d).1
    }

    /// The camera's screen, if it is banked.
    pub(super) fn rolled(&self) -> Option<Rolled> {
        (self.sin_r != 0.0).then_some(Rolled {
            sin: self.sin_r,
            cos: self.cos_r,
            mx: self.w / 2.0,
            my: self.cy,
            tall: self.tall(),
        })
    }

    /// How many times taller than wide a dot is.
    fn tall(&self) -> f32 {
        self.f / self.fy
    }

    /// Draw for dots `aspect` times taller than wide.
    pub(super) fn squash(&mut self, aspect: f64) {
        self.fy = (f64::from(self.f) / aspect) as f32;
    }

    /// The rows the screen spans had the camera not banked, in dots.
    pub(super) fn rows(&self) -> (f32, f32) {
        if self.sin_r == 0.0 {
            return (0.0, self.h);
        }
        let tall = self.tall();
        let r = (self.w / 2.0).hypot(self.cy.max(self.h - self.cy) * tall) / tall;
        (self.cy - r, self.cy + r)
    }

    /// How far the view opens to each side, up and down from the point
    /// the camera faces, per unit of depth; for a banked camera, as far
    /// every way as its farthest corner.
    pub(super) fn spread(&self) -> [f32; 3] {
        if self.sin_r == 0.0 {
            return [
                self.w / 2.0 / self.f,
                self.cy / self.fy,
                (self.h - self.cy) / self.fy,
            ];
        }
        let (y0, _) = self.rows();
        [(self.cy - y0) / self.fy; 3]
    }

    /// An inverse depth across the screen of a camera that is not banked,
    /// `[a, b, c]` for `a * x + b * y + c`, across this camera's.
    pub(super) fn roll_plane(&self, [a, b, c]: [f32; 3]) -> [f32; 3] {
        if self.sin_r == 0.0 {
            return [a, b, c];
        }
        let (mx, my, tall) = (self.w / 2.0, self.cy, self.tall());
        let (ra, rb) = (
            a * self.cos_r + b / tall * self.sin_r,
            b * self.cos_r - a * tall * self.sin_r,
        );
        [ra, rb, a * mx + b * my + c - ra * mx - rb * my]
    }

    /// Where a screen point in dots lies right of and above the point
    /// the camera faces, had the camera not banked.
    pub(super) fn unroll(&self, x: f32, y: f32) -> (f32, f32) {
        let (du, dv, tall) = (x - self.w / 2.0, self.cy - y, self.tall());
        (
            du * self.cos_r + dv * tall * self.sin_r,
            dv * self.cos_r - du / tall * self.sin_r,
        )
    }

    /// Height of the eye over the level the ground is measured from.
    pub(super) fn eye_z(&self) -> f32 {
        self.zp + self.dist * self.sin_p
    }

    /// Height of the eye over the ground it was put over.
    fn up(&self) -> f32 {
        if self.eye {
            self.eye_z()
        } else {
            self.ground_dist() * self.sin_p
        }
    }

    /// Depth of the near plane, in metres.
    pub(super) fn near(&self) -> f32 {
        if self.eye { EYE_NEAR } else { self.dist * NEAR }
    }

    /// Buildings with a corner nearer than this are left out; an eye
    /// cuts them at the near plane instead.
    pub(super) fn near_building(&self) -> f32 {
        if self.eye {
            0.0
        } else {
            self.dist * NEAR_BUILDING
        }
    }

    /// Stand the point the camera circles `rise` metres over the ground:
    /// the camera then draws the ground as far as a camera at the same
    /// pitch circling the ground would, with its eye as high.
    pub(super) fn stand_over(&mut self, rise: f32) {
        if rise <= 0.0 {
            return;
        }
        self.rise = rise;
        self.haze = self.seen(self.haze);
        self.near_end = self.haze.max(NEAR_FLOOR_M as f32 / self.dist);
    }

    /// How far from the map center a camera circling the ground stands
    /// with its eye as high as this one's: `dist` unless the pivot
    /// stands over the ground.
    pub(super) fn ground_dist(&self) -> f32 {
        if self.rise == 0.0 {
            return self.dist;
        }
        // A level camera would stand without end far.
        let least = MIN_PITCH.to_radians().sin() as f32;
        self.dist + self.rise / self.sin_p.max(least)
    }

    /// `d` distances of the camera circling the ground, in this one's.
    pub(super) fn seen(&self, d: f32) -> f32 {
        d * (self.ground_dist() / self.dist)
    }

    /// The zoom the camera circling the ground is drawn at, for this
    /// one drawn at `zoom`.
    pub(super) fn ground_zoom(&self, zoom: f64) -> f64 {
        zoom - f64::from(self.ground_dist() / self.dist).log2()
    }

    /// Climb straight up, still facing the map center, by the most
    /// [`Camera::clear_of`] and [`Camera::sight_of`] ask. `ground` gives
    /// the height above the pivot of the ground `east`, `north` metres
    /// from the center, where known. Returns how many metres it climbed.
    pub(super) fn climb(&mut self, mut ground: impl FnMut([f32; 2]) -> Option<f32>) -> f32 {
        let lift = self.clear_of(&mut ground).max(self.sight_of(&mut ground));
        self.raise(lift);
        lift
    }

    /// How many metres straight up the camera would climb to stand
    /// `CLEARANCE` over the ground around it, less for ground farther
    /// away, so that it climbs ahead of a slope.
    pub(super) fn clear_of(&self, mut ground: impl FnMut([f32; 2]) -> Option<f32>) -> f32 {
        let back = self.dist * self.cos_p;
        let eye = self.dist * self.sin_p;
        let reach = CLIMB_REACH * self.dist;
        let clear = CLEARANCE * self.dist;
        let mut lift = 0.0_f32;
        for ring in 0..CLIMB_RINGS {
            let t = ring as f32 / CLIMB_RINGS as f32;
            let weight = 1.0 - t * t * (3.0 - 2.0 * t);
            let spokes = if ring == 0 { 1 } else { CLIMB_SPOKES };
            for k in 0..spokes {
                let (s, c) = (std::f32::consts::TAU * k as f32 / spokes as f32).sin_cos();
                let at = self.unturn([reach * t * s, reach * t * c - back]);
                if let Some(h) = ground(at) {
                    lift = lift.max(weight * (h + clear - eye));
                }
            }
        }
        lift
    }

    /// How many metres straight up the camera would climb to see the
    /// pivot over the ground between them, unless that takes it
    /// `SIGHT_FARTHEST` away.
    pub(super) fn sight_of(&self, mut ground: impl FnMut([f32; 2]) -> Option<f32>) -> f32 {
        let back = self.dist * self.cos_p;
        let eye = self.dist * self.sin_p;
        let clear = CLEARANCE * self.dist;
        let mut sight = 0.0_f32;
        for k in 0..SIGHT_STEPS {
            let s = k as f32 / SIGHT_STEPS as f32;
            // Fades out near the center, or a wall just before it would jerk the camera.
            let t = (2.0 * s - 1.0).max(0.0);
            let weight = 1.0 - t * t * (3.0 - 2.0 * t);
            if let Some(h) = ground(self.unturn([0.0, -back * (1.0 - s)])) {
                sight = sight.max(weight * (h / (1.0 - s) + clear - eye));
            }
        }
        let most = ((SIGHT_FARTHEST * self.dist).powi(2) - back * back).sqrt() - eye;
        sight.min(most)
    }

    /// Move the camera `dz` metres straight up, still facing the map
    /// center, with the near range as far in metres.
    pub(super) fn raise(&mut self, dz: f32) {
        if dz <= 0.0 {
            return;
        }
        let back = self.dist * self.cos_p;
        let up = self.dist * self.sin_p + dz;
        let dist = back.hypot(up);
        self.near_end *= self.dist / dist;
        self.haze *= self.dist / dist;
        (self.dist, self.sin_p, self.cos_p) = (dist, up / dist, back / dist);
        self.rebend();
    }

    /// Stand with the sea `sea` metres under the pivot.
    pub(super) fn set_sea(&mut self, sea: f32) {
        self.sea = sea;
        self.rebend();
    }

    /// End the near tiles `end` camera distances away, and the haze no
    /// farther.
    pub(super) fn end_near(&mut self, end: f32) {
        self.near_end = end;
        self.haze = self.haze.min(end);
    }

    /// Climb `share` of the way through the band to the ball.
    pub(super) fn set_ball(&mut self, share: f32) {
        self.ball = share;
        self.rebend();
    }

    /// Work [`Camera::bend`] out again, after what it depends on changed.
    pub(super) fn rebend(&mut self) {
        self.curve = self.bent();
    }

    /// How far the far terrain reaches, in metres, with the ground
    /// `pivot` metres over the sea at the map center: to the sea's
    /// horizon from the eye's height over it.
    pub(super) fn reach(&self, pivot: f32) -> f32 {
        fog::horizon(pivot.max(0.0) + self.eye_z(), self.earth()).max(HORIZON_M)
    }

    /// The earth's radius in metres as drawn: as the eye sees it, but for
    /// a camera circling a point, never so small that the point lies
    /// past half the way to the horizon; through the band to the ball,
    /// curving more and more as the ball does, as far as that allows.
    pub(super) fn earth(&self) -> f32 {
        let back = self.dist * self.cos_p;
        let r = fog::earth_r(self.sea + self.eye_z());
        if self.eye {
            return r;
        }
        let least = 2.0 * back * back / self.eye_z().max(1.0);
        let r = r.max(least);
        let s = self.ball;
        if s == 0.0 {
            return r;
        }
        (1.0 / ((1.0 - s) / r + s / geo::EARTH_RADIUS_M as f32)).max(least)
    }

    /// How many times farther than its haze the near range reaches.
    pub(super) fn stretch(&self) -> f32 {
        self.near_end / self.haze
    }

    /// Ground coordinates turned so that +y is ahead.
    pub(super) fn turn(&self, east: f32, north: f32) -> [f32; 2] {
        [
            east * self.cos_h - north * self.sin_h,
            east * self.sin_h + north * self.cos_h,
        ]
    }

    /// The inverse of [`Camera::turn`].
    pub(super) fn unturn(&self, [x, y]: [f32; 2]) -> [f32; 2] {
        [
            x * self.cos_h + y * self.sin_h,
            -x * self.sin_h + y * self.cos_h,
        ]
    }

    /// How the earth curves away under the ground, from under an eye;
    /// for a camera circling a point, raised to keep that point where it
    /// is.
    pub(super) fn bend(&self) -> Bend {
        self.curve
    }

    fn bent(&self) -> Bend {
        let back = self.dist * self.cos_p;
        // Through the band a camera circling a point comes to stand over
        // the top of the ball, as it does past it.
        let back = if self.eye {
            back
        } else {
            back * (1.0 - self.ball)
        };
        let r = self.earth();
        Bend {
            back,
            r,
            base: if self.eye {
                0.0
            } else {
                back * back / (2.0 * r)
            },
        }
    }

    /// Inverse depth across the screen of level ground `z` metres up, as
    /// `[a, b, c]` for `a * x + b * y + c`; `None` unless the camera
    /// stands above it.
    pub(super) fn level(&self, z: f32) -> Option<[f32; 3]> {
        let above = self.eye_z() - z;
        (above > 0.0).then(|| {
            self.roll_plane([
                0.0,
                self.cos_p / (self.fy * above),
                (self.sin_p - self.cy * self.cos_p / self.fy) / above,
            ])
        })
    }

    /// Level water `z` metres up, dropped with the earth's curve as the
    /// ground is; `None` unless the camera stands above it.
    pub(super) fn water(&self, z: f32) -> Option<Water> {
        let Bend { back, r, base } = self.curve;
        let k = 1.0 / (2.0 * f64::from(r));
        // The eye's way ahead of the curve's center, which `back` puts
        // under the eye but for a camera passing to the ball.
        let e = f64::from(back) - f64::from(self.dist) * f64::from(self.cos_p);
        let c = f64::from(self.eye_z()) - f64::from(z) - f64::from(base) + k * e * e;
        (c > 0.0).then(|| Water {
            mx: f64::from(self.w) / 2.0,
            cy: f64::from(self.cy),
            tall: f64::from(self.tall()),
            cos_r: f64::from(self.cos_r),
            sin_r: f64::from(self.sin_r),
            f: f64::from(self.f),
            cos_p: f64::from(self.cos_p),
            sin_p: f64::from(self.sin_p),
            e,
            k,
            c,
        })
    }

    pub(super) fn depth(&self, y: f32, z: f32) -> f32 {
        let z = z - self.zp;
        y * self.cos_p - z * self.sin_p + self.dist
    }

    /// Dots right of and above the point the camera faces, before any
    /// roll.
    fn offset(&self, x: f32, y: f32, z: f32, depth: f32) -> (f32, f32) {
        let z = z - self.zp;
        (
            x * (self.f / depth),
            (y * self.sin_p + z * self.cos_p) * (self.fy / depth),
        )
    }

    pub(super) fn screen(&self, x: f32, y: f32, z: f32, depth: f32) -> (f32, f32) {
        let (u, v) = self.offset(x, y, z, depth);
        if self.sin_r == 0.0 {
            return (self.w / 2.0 + u, self.cy - v);
        }
        let tall = self.tall();
        let v = v * tall;
        (
            self.w / 2.0 + u * self.cos_r - v * self.sin_r,
            self.cy - (u * self.sin_r + v * self.cos_r) / tall,
        )
    }

    /// Screen x, y and depth of a point on the turned ground, or `None`
    /// before the near plane or past `far` camera distances.
    pub(super) fn project(&self, x: f32, y: f32, z: f32, far: f32) -> Option<(f32, f32, f32)> {
        let depth = self.depth(y, z);
        if depth < self.near() || depth > self.dist * far {
            return None;
        }
        let (sx, sy) = self.screen(x, y, z, depth);
        Some((sx, sy, depth))
    }

    /// The way the eye looks through the screen dot `x`, `y`, unscaled:
    /// right, ahead and up on the ground.
    pub(super) fn ray(&self, x: f32, y: f32) -> [f32; 3] {
        let (a, b) = (x - self.w / 2.0, (self.cy - y) * self.tall());
        let (u, v) = (
            a * self.cos_r + b * self.sin_r,
            b * self.cos_r - a * self.sin_r,
        );
        [
            u,
            self.f * self.cos_p + v * self.sin_p,
            v * self.cos_p - self.f * self.sin_p,
        ]
    }

    pub(super) fn on_screen(&self, x: f32, y: f32) -> bool {
        x >= 0.0 && y >= 0.0 && x < self.w && y < self.h
    }

    /// Most metres the earth's curve drops the ground within `r` of the
    /// turned point `x`, `y`.
    fn sag(&self, [x, y]: [f32; 2], r: f32) -> f32 {
        let bend = self.bend();
        let d = hypot(x, y + bend.back) + r;
        d * d / (2.0 * bend.r)
    }

    /// Whether anything standing on a ground circle may be on screen.
    pub(super) fn sees(&self, [x, y]: [f32; 2], r: f32, height: f32, far: f32) -> bool {
        let zlo = self.zlo - self.sag([x, y], r);
        if self.eye || self.sin_r != 0.0 {
            let square = [[-r, -r], [r, -r], [r, r], [-r, r]].map(|[a, b]| [x + a, y + b]);
            return !box_outside(self, &square, zlo, height + self.zhi, self.dist * far);
        }
        let d = self.depth(y, 0.0);
        if d + r < self.dist * NEAR || d - r > self.dist * far {
            return false;
        }
        let d = d + r;
        if x.abs() - r > d * self.w / 2.0 / self.f {
            return false;
        }
        let low = (y - r) * self.sin_p + zlo;
        let high = (y + r) * self.sin_p + height + self.zhi;
        high >= -d * (self.h - self.cy) / self.fy && low <= d * self.cy / self.fy
    }
}

/// Where one tile's units land on the ground: its top left corner
/// `east` and `north` metres from the center, `scale` metres across.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Placement {
    pub(super) east: f32,
    pub(super) north: f32,
    pub(super) scale: f32,
    /// East and north as the tile's units `u`, `v` lay them out from the
    /// top left corner: by `u`, `v`, `uv`, `uu` and `vv`. The earth's
    /// round surface bends a tile off a square.
    pub(super) warp: [[f32; 5]; 2],
}

impl Placement {
    /// A tile laid out square.
    #[cfg(test)]
    pub(super) fn square(east: f32, north: f32, scale: f32) -> Self {
        Placement {
            east,
            north,
            scale,
            warp: [[scale, 0.0, 0.0, 0.0, 0.0], [0.0, -scale, 0.0, 0.0, 0.0]],
        }
    }

    /// Metres east and north of the center of `p` (tile units).
    pub(super) fn at(&self, [u, v]: [f32; 2]) -> [f32; 2] {
        let w =
            |[cu, cv, cuv, cuu, cvv]: [f32; 5]| u * (cu + cuv * v + cuu * u) + v * (cv + cvv * v);
        [self.east + w(self.warp[0]), self.north + w(self.warp[1])]
    }

    /// Most metres a tile unit spans anywhere within `r` tile units of
    /// `c` either way: how far apart the warp may lay two points there.
    pub(super) fn stretch(&self, [u, v]: [f32; 2], r: f32) -> f32 {
        // The slopes along `u` and `v` at `c`, and the most each changes
        // within the square: they are linear in `u` and `v`.
        let [[a, b, da, db], [c, d, dc, dd]] = self.warp.map(|[cu, cv, cuv, cuu, cvv]| {
            [
                cu + cuv * v + 2.0 * cuu * u,
                cv + cuv * u + 2.0 * cvv * v,
                (cuv.abs() + 2.0 * cuu.abs()) * r,
                (cuv.abs() + 2.0 * cvv.abs()) * r,
            ]
        });
        // The largest singular value at `c`, plus a bound on that of the
        // change.
        let at = (hypot(a + d, b - c) + hypot(a - d, b + c)) / 2.0;
        at + (da * da + db * db + dc * dc + dd * dd).sqrt()
    }

    /// Whether anything from `lo` to `hi` metres over the tile may be in
    /// view.
    pub(super) fn shows(&self, cam: &Camera, lo: f32, hi: f32) -> bool {
        let corners = CORNERS.map(|c| self.ground(cam, c));
        quad_test(cam, &corners, f32::MAX, lo, hi)
    }

    /// Tile units of the point `east`, `north` metres from the center.
    pub(super) fn local(&self, east: f32, north: f32) -> [f32; 2] {
        let mut p = [
            (east - self.east) / self.scale,
            (self.north - north) / self.scale,
        ];
        // The warp is small beside the tile: a few steps take it out.
        for _ in 0..3 {
            let [e, n] = self.at(p);
            p = [
                p[0] + (east - e) / self.scale,
                p[1] - (north - n) / self.scale,
            ];
        }
        p
    }

    /// Whether the tile comes within `r` metres of `east`, `north`.
    pub(super) fn near(&self, east: f32, north: f32, r: f32) -> bool {
        let r = r / self.scale;
        (self.local(east, north).iter()).all(|t| (-r..=1.0 + r).contains(t))
    }

    pub(super) fn ground(&self, cam: &Camera, p: [f32; 2]) -> [f32; 2] {
        let [east, north] = self.at(p);
        cam.turn(east, north)
    }

    pub(super) fn sees(&self, cam: &Camera, b: Bounds, height: f32, far: f32) -> bool {
        cam.sees(self.ground(cam, [b.x, b.y]), b.r * self.scale, height, far)
    }
}

/// What a fill on the terrain lies on, as inverse depths across the
/// screen: a plane of them, or water bent with the earth's curve.
#[derive(Clone, Copy)]
pub(super) enum Surface {
    Plane([f32; 3]),
    Water(Water),
}

/// Level water seen through the screen, from [`Camera::water`].
#[derive(Clone, Copy)]
pub(super) struct Water {
    mx: f64,
    cy: f64,
    tall: f64,
    cos_r: f64,
    sin_r: f64,
    f: f64,
    cos_p: f64,
    sin_p: f64,
    e: f64,
    k: f64,
    c: f64,
}

impl Water {
    /// Inverse depth of the water through the screen dot `x`, `y`, as
    /// [`Camera::ray`] finds the way; 0 where the eye looks past it.
    pub(super) fn near(&self, x: f32, y: f32) -> f32 {
        let (a, b) = (f64::from(x) - self.mx, (self.cy - f64::from(y)) * self.tall);
        let (u, v) = (
            a * self.cos_r + b * self.sin_r,
            b * self.cos_r - a * self.sin_r,
        );
        let ahead = self.f * self.cos_p + v * self.sin_p;
        let up = v * self.cos_p - self.f * self.sin_p;
        // The eye plus `t` rays meets the dropped water where
        // `qa t² + qb t + c` is 0, at a depth of `t f`.
        let qa = self.k * (u * u + ahead * ahead);
        let qb = up + 2.0 * self.k * self.e * ahead;
        let disc = qb * qb - 4.0 * qa * self.c;
        if disc < 0.0 {
            return 0.0;
        }
        let q = -0.5 * (qb + disc.sqrt().copysign(qb));
        let t = [self.c / q, q / qa]
            .into_iter()
            .filter(|t| t.is_finite() && *t > 0.0)
            .fold(f64::INFINITY, f64::min);
        if t.is_finite() {
            (1.0 / (t * self.f)) as f32
        } else {
            0.0
        }
    }
}

/// `a.hypot(b)`, bit for bit as glibc works it out, without the call.
#[inline]
pub(super) fn hypot(a: f32, b: f32) -> f32 {
    (f64::from(a) * f64::from(a) + f64::from(b) * f64::from(b)).sqrt() as f32
}

/// Where the segment from `a` (at depth `da`) to `b` (at `db`) crosses
/// depth `near`.
pub(super) fn cross_near<const K: usize>(
    a: [f32; K],
    b: [f32; K],
    da: f32,
    db: f32,
    near: f32,
) -> [f32; K] {
    let t = (near - da) / (db - da);
    std::array::from_fn(|k| a[k] + (b[k] - a[k]) * t)
}

/// Screen x, y and inverse depth.
pub(super) type Dot = (f32, f32, f32);

/// A 3D segment on the turned ground clipped to the near plane, as its
/// ends on screen; `None` when all of it is behind.
#[inline]
pub(super) fn clip(cam: &Camera, p: [f32; 3], q: [f32; 3]) -> Option<(Dot, Dot)> {
    let near = cam.near();
    let (dp, dq) = (cam.depth(p[1], p[2]), cam.depth(q[1], q[2]));
    if dp < near && dq < near {
        return None;
    }
    let cut = |a: [f32; 3], b: [f32; 3], da: f32, db: f32| {
        if da >= near {
            (a, da)
        } else {
            (cross_near(a, b, da, db, near), near)
        }
    };
    let (a, da) = cut(p, q, dp, dq);
    let (b, db) = cut(q, p, dq, dp);
    let (ax, ay) = cam.screen(a[0], a[1], a[2], da);
    let (bx, by) = cam.screen(b[0], b[1], b[2], db);
    Some(((ax, ay, 1.0 / da), (bx, by, 1.0 / db)))
}

/// The map center in tile units at zoom `z`. The ground around it lies
/// flat with every point at its true distance and bearing from the
/// center.
#[derive(Clone, Copy, Debug)]
pub(super) struct Anchor {
    pub(super) cx: f64,
    pub(super) cy: f64,
    pub(super) z: u32,
    /// Sine and cosine of the center's latitude.
    lat: (f64, f64),
}

impl Anchor {
    pub(super) fn new(cx: f64, cy: f64, z: u32) -> Self {
        let lat = geo::tile_lat(cy, f64::from(geo::tile_grid_size(z)));
        Anchor {
            cx,
            cy,
            z,
            lat: lat.sin_cos(),
        }
    }

    /// Metres east and north of the center of the point `x`, `y` in tile
    /// units.
    pub(super) fn ground(&self, x: f64, y: f64) -> [f64; 2] {
        let n = f64::from(geo::tile_grid_size(self.z));
        let dlon = (x - self.cx) / n * TAU;
        let (s, c) = geo::tile_lat(y, n).sin_cos();
        let ((s0, c0), (sd, cd)) = (self.lat, dlon.sin_cos());
        let (east, north) = (sd * c, c0 * s - s0 * c * cd);
        let h = east.hypot(north);
        // Metres per unit of `h`: the arc over the chord's sine.
        let k = if h > 0.0 {
            geo::EARTH_RADIUS_M * h.atan2(s0 * s + c0 * c * cd) / h
        } else {
            geo::EARTH_RADIUS_M
        };
        [east * k, north * k]
    }

    /// Tile units of a point `east`, `north` metres from the center.
    pub(super) fn tile(&self, east: f32, north: f32) -> (f64, f64) {
        let (east, north) = (f64::from(east), f64::from(north));
        let h = east.hypot(north);
        let (sa, ca) = (h / geo::EARTH_RADIUS_M).sin_cos();
        let k = if h > 0.0 {
            sa / h
        } else {
            1.0 / geo::EARTH_RADIUS_M
        };
        let (s0, c0) = self.lat;
        let s = (s0 * ca + c0 * k * north).clamp(-1.0, 1.0);
        let dlon = (east * k * c0).atan2(ca - s0 * s);
        let n = f64::from(geo::tile_grid_size(self.z));
        let y = geo::tile_row(s.asin(), n);
        (self.cx + dlon / TAU * n, y)
    }

    /// Meters east and north of the center.
    pub(super) fn place(&self, ll: LonLat) -> Option<[f64; 2]> {
        let t = geo::ll2tile(ll.lon, ll.lat, self.z);
        (t.x.is_finite() && t.y.is_finite()).then(|| self.ground(t.x, t.y))
    }

    /// Where the tile `x`, `y` at zoom `zt` lands: scaled at its own
    /// latitude, its corners where they truly lie.
    pub(super) fn placement(&self, zt: u32, x: f64, y: f64) -> Placement {
        let s = f64::from(1u32 << (self.z - zt));
        let corner = |i: f64, j: f64| self.ground((x + i) * s, (y + j) * s);
        let o = corner(0.0, 0.0);
        let n = f64::from(geo::tile_grid_size(self.z));
        let scale = s * geo::tile_meters(geo::tile_lat((y + 0.5) * s, n).to_degrees(), self.z);
        let off = |i: f64, j: f64| {
            let c = corner(i, j);
            [
                (c[0] - o[0] - i * scale) as f32,
                (c[1] - o[1] + j * scale) as f32,
            ]
        };
        let [r, d, x, mu, mv] =
            [(1.0, 0.0), (0.0, 1.0), (1.0, 1.0), (0.5, 0.0), (0.0, 0.5)].map(|(i, j)| off(i, j));
        // The corners' offsets, and the top and left edges' bows, as a
        // polynomial in `u` and `v`.
        let square = [scale as f32, -scale as f32];
        let warp = [0, 1].map(|k| {
            let (bu, bv) = (4.0 * mu[k] - 2.0 * r[k], 4.0 * mv[k] - 2.0 * d[k]);
            let (su, sv) = if k == 0 {
                (square[0], 0.0)
            } else {
                (0.0, square[1])
            };
            [r[k] + bu + su, d[k] + bv + sv, x[k] - r[k] - d[k], -bu, -bv]
        });
        Placement {
            east: o[0] as f32,
            north: o[1] as f32,
            scale: scale as f32,
            warp,
        }
    }
}

/// Clip a ground ring to what lies ahead of the camera.
pub(super) fn clip_near(
    cam: &Camera,
    z: f32,
    ring: impl Iterator<Item = [f32; 2]>,
    out: &mut Vec<[f32; 2]>,
) {
    let near = cam.near();
    let mut first: Option<[f32; 2]> = None;
    let mut prev: Option<[f32; 2]> = None;
    let mut step = |a: [f32; 2], b: [f32; 2]| {
        let (da, db) = (cam.depth(a[1], z), cam.depth(b[1], z));
        if (da < near) != (db < near) {
            out.push(cross_near(a, b, da, db, near));
        }
        if db >= near {
            out.push(b);
        }
    };
    for p in ring {
        if let Some(a) = prev {
            step(a, p);
        }
        first.get_or_insert(p);
        prev = Some(p);
    }
    if let (Some(a), Some(b)) = (prev, first) {
        step(a, b);
    }
}

/// A polygon on the turned ground and above it clipped to what lies
/// ahead of the near plane, on screen with inverse depths.
pub(super) fn clip_polygon(cam: &Camera, poly: &[[f32; 3]], out: &mut Vec<Dot>) {
    out.clear();
    let near = cam.near();
    let n = poly.len();
    for i in 0..n {
        let (a, b) = (poly[i], poly[(i + 1) % n]);
        let (da, db) = (cam.depth(a[1], a[2]), cam.depth(b[1], b[2]));
        if da >= near {
            let (x, y) = cam.screen(a[0], a[1], a[2], da);
            out.push((x, y, 1.0 / da));
        }
        if (da < near) != (db < near) {
            let c = cross_near(a, b, da, db, near);
            let (x, y) = cam.screen(c[0], c[1], c[2], near);
            out.push((x, y, 1.0 / near));
        }
    }
}

pub(super) const CORNERS: [[f32; 2]; 4] = [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]];

/// Whether a ground quad nearer than `far` metres of depth reaches into
/// the view, allowing for a skyline.
fn corner_test(cam: &Camera, corners: &[[f32; 2]; 4], far: f32) -> bool {
    let sag = corners.iter().map(|&c| cam.sag(c, 0.0)).fold(0.0, f32::max);
    quad_test(cam, corners, far, cam.zlo - sag, SKYLINE_M + cam.zhi)
}

/// Whether anything from `lo` to `hi` metres over a ground quad nearer
/// than `far` metres of depth may be in view.
fn quad_test(cam: &Camera, corners: &[[f32; 2]; 4], far: f32, lo: f32, hi: f32) -> bool {
    if cam.eye || cam.sin_r != 0.0 {
        return !box_outside(cam, corners, lo, hi, far);
    }
    let side = cam.w / 2.0 / cam.f;
    let up = cam.cy / cam.fy;
    let down = (cam.h - cam.cy) / cam.fy;
    let d = |c: &[f32; 2]| cam.depth(c[1], 0.0);
    let near = cam.dist * NEAR;
    let skyline = hi * (cam.cos_p + cam.sin_p * up);
    let outside = [
        corners.iter().all(|c| d(c) < near),
        corners.iter().all(|c| d(c) > far),
        corners.iter().all(|c| c[0] > d(c) * side),
        corners.iter().all(|c| c[0] < -d(c) * side),
        corners.iter().all(|c| c[1] * cam.sin_p + lo > d(c) * up),
        corners
            .iter()
            .all(|c| c[1] * cam.sin_p + skyline < -d(c) * down),
    ];
    !outside.contains(&true)
}

/// Whether everything from `lo` to `hi` metres over a ground quad lies
/// outside one side of the view, before its near plane or past `far`
/// metres of depth.
pub(super) fn box_outside(
    cam: &Camera,
    corners: &[[f32; 2]; 4],
    lo: f32,
    hi: f32,
    far: f32,
) -> bool {
    let [side, up, down] = cam.spread();
    let near = cam.near();
    let mut out = [true; 6];
    for c in corners {
        for z in [lo, hi] {
            let d = cam.depth(c[1], z);
            let u = c[1] * cam.sin_p + (z - cam.zp) * cam.cos_p;
            let inside = [
                d >= near,
                d <= far,
                c[0] <= d * side,
                c[0] >= -d * side,
                u <= d * up,
                u >= -d * down,
            ];
            for (o, i) in out.iter_mut().zip(inside) {
                *o &= !i;
            }
        }
    }
    out.contains(&true)
}

/// Metres an eye camera `high` metres up at `pitch` stands from the
/// point it faces: as far as the camera circling the ground whose
/// range it draws.
pub(crate) fn eye_dist(high: f32, pitch: f64) -> f32 {
    let down = pitch.max(MIN_PITCH).to_radians().sin() as f32;
    EYE_RANGE_M.max(high / down)
}

/// The tiles the camera sees, from one walk of the tile quadtree.
pub(super) struct Sight {
    /// Full-detail tiles at the near zoom, unwrapped `(tx, ty)`: those
    /// reaching into the near range (`cam.near_end` camera distances of
    /// depth), the `MAX_TILES` nearest the camera, nearest first.
    pub(super) near: Vec<(i32, i32, Placement)>,
    /// Depth in metres where the near tiles end, when `MAX_TILES` cut
    /// the near range short: the ground nearer than this is theirs.
    pub(super) seam: Option<f32>,
    /// Terrain tiles covering the rest of the ground out to the horizon,
    /// coarser with distance, nearest first, at most `FAR_TILES`; each
    /// with its distance from the camera in metres.
    pub(super) far: Vec<(TileKey, Placement, f32)>,
    /// The far tiles in the mid band: those starting within `MID_REACH`
    /// near ranges, at most `MID_LEVELS` zooms coarser than the near
    /// tiles; nearest first, at most `MID_TILES`.
    pub(super) mid: Vec<(TileKey, Placement)>,
}

/// Choose the tiles in sight of `cam` around the map center `(cx, cy)`
/// in tile units at zoom `z`. A tile is split while it may reach into
/// the near range or is nearer than `FAR_LOD` of its widths, so tiles
/// get coarser with distance and the near and far tiles never overlap
/// or leave a gap. Near tiles go by the depth of their nearest corner.
/// With no `horizon`, only the near tiles are chosen.
pub(super) fn sight(cam: &Camera, at: &Anchor, horizon: Option<f32>) -> Sight {
    let (cx, cy, z) = (at.cx, at.cy, at.z);
    let mut sight = Sight {
        near: Vec::new(),
        seam: None,
        far: Vec::new(),
        mid: Vec::new(),
    };
    if !(cx.is_finite() && cy.is_finite()) {
        return sight;
    }
    let near_m = cam.dist * cam.near_end;
    let horizon = horizon.filter(|_| z >= FAR_MIN_ZOOM);
    let zr = match horizon {
        Some(_) => z.saturating_sub(FAR_LEVELS).max(FAR_MIN_ZOOM),
        None => z,
    };
    let back = cam.dist * cam.cos_p;
    let foot = [-back * cam.sin_h, -back * cam.cos_h];
    let up = cam.up();
    let s = f64::from(1u32 << (z - zr));
    let reach_m = f64::from(horizon.unwrap_or(0.0).max(near_m));
    // Tiles shrink toward the poles: as many as fit the reach where
    // they are smallest, but only one world round.
    let n = f64::from(geo::tile_grid_size(z));
    let lat = geo::tile_lat(cy, n);
    let arc = (reach_m / geo::EARTH_RADIUS_M).min(PI);
    let narrow = (lat.abs() + arc).min(89.0_f64.to_radians());
    let row = |lat: f64| geo::tile_row(lat, n) / s;
    let rows = geo::tile_grid_size(zr);
    let top = (row((lat + arc).min(narrow)).floor() as i32 - 1).max(0);
    let bottom = (row((lat - arc).max(-narrow)).floor() as i32 + 1).min(rows - 1);
    let reach = (reach_m / (geo::tile_meters(narrow.to_degrees(), z) * s)).ceil() + 1.0;
    let reach = reach.min(f64::from(rows)) as i32;
    let bx = (cx / s).floor() as i32;
    let (from, across) = if 2 * reach < rows {
        (bx - reach, 2 * reach + 1)
    } else {
        (bx - rows / 2, rows)
    };
    let mut stack = Vec::new();
    for ty in top..=bottom {
        for tx in from..from + across {
            stack.push((zr, tx, ty));
        }
    }
    let mid_m = near_m * MID_REACH;
    let mut mid = Vec::new();
    let mut near = Vec::new();
    while let Some((zt, x, y)) = stack.pop() {
        let place = at.placement(zt, f64::from(x), f64::from(y));
        let gap = |k: usize| {
            let v = CORNERS.map(|c| place.at(c)[k]);
            let (lo, hi) = (
                v.into_iter().fold(f32::MAX, f32::min),
                v.into_iter().fold(f32::MIN, f32::max),
            );
            (lo - foot[k]).max(foot[k] - hi).max(0.0)
        };
        let d = gap(0).hypot(gap(1)).hypot(up);
        let corners = CORNERS.map(|c| place.ground(cam, c));
        let in_near = corner_test(cam, &corners, near_m);
        let in_far = horizon.is_some_and(|h| d <= h && corner_test(cam, &corners, h));
        if !(in_near || in_far) {
            continue;
        }
        let nearest = || {
            corners
                .iter()
                .map(|c| cam.depth(c[1], 0.0))
                .fold(f32::MAX, f32::min)
        };
        if zt < z && (in_near || f64::from(d) < FAR_LOD * f64::from(place.scale)) {
            for (i, j) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                stack.push((zt + 1, 2 * x + i, 2 * y + j));
            }
        } else if in_near {
            near.push((nearest(), d, x, y, place));
        } else {
            let key = TileKey::new(zt, x.rem_euclid(geo::tile_grid_size(zt)), y);
            if zt + MID_LEVELS >= z && nearest() < mid_m {
                mid.push(key.clone());
            }
            sight.far.push((key, place, d));
        }
    }
    near.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)));
    let grid = geo::tile_grid_size(z);
    for (i, (nearest, d, x, y, place)) in near.into_iter().enumerate() {
        if i < MAX_TILES {
            sight.near.push((x, y, place));
            continue;
        }
        sight.seam.get_or_insert(nearest);
        if horizon.is_some() {
            // Past the cap, terrain still covers the ground.
            let key = TileKey::new(z, x.rem_euclid(grid), y);
            if nearest < mid_m {
                mid.push(key.clone());
            }
            sight.far.push((key, place, d));
        }
    }
    sight.far.sort_by(|a, b| a.2.total_cmp(&b.2));
    sight.far.truncate(FAR_TILES);
    sight.mid = sight
        .far
        .iter()
        .filter(|t| mid.contains(&t.0))
        .take(MID_TILES)
        .map(|t| (t.0.clone(), t.1))
        .collect();
    sight
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geo::LonLat;
    use crate::map::Viewport;

    const W: usize = 200;
    const H: usize = 120;

    fn viewport(lat: f64, zoom: f64) -> Viewport {
        Viewport {
            aspect: 1.0,
            center: LonLat { lon: 139.69, lat },
            zoom,
            width: W,
            height: H,
            heading: 0.0,
            view3d: None,
            hold: None,
        }
    }

    fn camera(lat: f64, zoom: f64, heading: f64, pitch: f64) -> (Camera, u32) {
        let vp = viewport(lat, zoom);
        let z = tile_zoom(zoom, W);
        (
            Camera::new(
                vp.center.lat,
                vp.zoom,
                View3d {
                    heading,
                    pitch,
                    alt: None,
                    ..View3d::default()
                },
                W,
                H,
                z,
            ),
            z,
        )
    }

    #[test]
    fn a_camera_circling_a_point_keeps_it_short_of_the_horizon() {
        for zoom in [16.0, 8.0, 0.6] {
            let (cam, _) = camera(35.7, zoom, 0.0, 12.0);
            let back = cam.dist * cam.cos_p;
            let sea = fog::horizon(cam.eye_z(), cam.earth());
            assert!(sea >= 2.0 * back * 0.999, "{zoom}: {sea} {back}");
            assert!(cam.earth() >= fog::earth_r(cam.eye_z()), "{zoom}");
        }
        let (near, _) = camera(35.7, 16.0, 0.0, 12.0);
        assert_eq!(
            near.earth(),
            fog::earth_r(near.eye_z()),
            "the earth as it is"
        );
    }

    #[test]
    fn the_far_terrain_reaches_the_sea_horizon_or_its_floor() {
        let (low, _) = camera(35.7, 16.0, 0.0, 12.0);
        assert_eq!(low.reach(0.0), HORIZON_M);
        let (high, _) = camera(35.7, 10.0, 0.0, 12.0);
        let sea = fog::horizon(high.dist * high.sin_p, high.earth());
        assert!(sea > 2.0 * HORIZON_M, "{sea}");
        assert_eq!(high.reach(0.0), sea);
        assert_eq!(high.reach(-50.0), sea, "under the sea: from sea level");
        assert!(high.reach(2000.0) > sea, "a high pivot sees farther");
    }

    fn project(cam: &Camera, east: f32, north: f32) -> (f32, f32) {
        let [x, y] = cam.turn(east, north);
        cam.screen(x, y, 0.0, cam.depth(y, 0.0))
    }

    #[test]
    fn zoom_for_distance_stands_the_camera_that_far() {
        for pitch in [12.0, 35.0, 60.0, 90.0] {
            for (lat, metres) in [(35.69, 120.0), (60.0, 15.0), (-33.9, 4000.0)] {
                let zoom = crate::map::camera::zoom_for_distance(lat, metres, W, pitch);
                let (cam, _) = camera(lat, zoom, 0.0, pitch);
                assert!(
                    (f64::from(cam.dist) / metres - 1.0).abs() < 1e-4,
                    "{pitch} {lat}"
                );
            }
        }
    }

    #[test]
    fn meters_per_cell_is_the_ground_scale_at_the_pivot() {
        for heading in [0.0, 37.0, 200.0] {
            for pitch in [12.0, 35.0, 60.0, 90.0] {
                for (lat, zoom) in [(35.69, 15.3), (60.0, 9.0), (-33.9, 17.7)] {
                    let (cam, _) = camera(lat, zoom, heading, pitch);
                    let view = Some(View3d {
                        heading,
                        pitch,
                        alt: None,
                        ..View3d::default()
                    });
                    let expected = crate::map::camera::meters_per_cell(lat, zoom, view);
                    let d = 10.0;
                    let (x0, _) = cam.screen(0.0, 0.0, 0.0, cam.depth(0.0, 0.0));
                    let (x1, _) = cam.screen(d, 0.0, 0.0, cam.depth(0.0, 0.0));
                    // Two dots to a cell.
                    let got = f64::from(2.0 * d / (x1 - x0));
                    assert!(
                        (got / expected - 1.0).abs() < 1e-4,
                        "{heading} {pitch} {lat} {zoom}: {got} vs {expected}"
                    );
                }
            }
        }
    }

    #[test]
    fn map_center_lands_on_the_center_row() {
        for heading in [0.0, 37.0, 90.0, 200.0, 359.0] {
            for pitch in [12.0, 35.0, 60.0, 80.0, 90.0] {
                let (cam, _) = camera(35.69, 15.3, heading, pitch);
                let (sx, sy) = project(&cam, 0.0, 0.0);
                assert!(
                    (sx - W as f32 / 2.0).abs() < 1e-3,
                    "{heading} {pitch}: {sx}"
                );
                assert!((sy - cam.cy).abs() < 1e-3, "{heading} {pitch}: {sy}");
                assert!(cam.cy >= H as f32 / 2.0 && cam.cy < H as f32, "{pitch}");
            }
        }
    }

    #[test]
    fn the_center_row_drops_as_the_camera_tilts() {
        let row = |pitch| camera(35.69, 15.3, 0.0, pitch).0.cy;
        assert_eq!(row(90.0), H as f32 / 2.0);
        assert_eq!(row(35.0), H as f32 * 0.75);
        assert_eq!(row(12.0), H as f32 * 0.75);
        assert!(row(60.0) > row(90.0) && row(60.0) < row(35.0));
    }

    #[test]
    fn leaving_straight_down_does_not_jump() {
        let a = camera(35.69, 15.3, 30.0, 90.0).0;
        let b = camera(35.69, 15.3, 30.0, 89.9).0;
        for (east, north) in [(0.0, 0.0), (300.0, 200.0), (-150.0, -400.0)] {
            let (ax, ay) = project(&a, east, north);
            let (bx, by) = project(&b, east, north);
            assert!(
                (ax - bx).abs() < 1.0 && (ay - by).abs() < 1.0,
                "{east} {north}: ({ax}, {ay}) vs ({bx}, {by})"
            );
        }
    }

    #[test]
    fn a_634_m_tower_1_km_ahead_fits() {
        let (w, h) = crate::map::render::canvas_size(200, 60);
        let zoom = 15.0;
        let vp = Viewport {
            aspect: 1.0,
            center: LonLat {
                lon: 139.8107,
                lat: 35.70,
            },
            zoom,
            width: w,
            height: h,
            heading: 0.0,
            view3d: None,
            hold: None,
        };
        let view = View3d {
            heading: 0.0,
            pitch: 35.0,
            alt: None,
            ..View3d::default()
        };
        let cam = Camera::new(vp.center.lat, vp.zoom, view, w, h, tile_zoom(zoom, w));
        let [x, y] = cam.turn(0.0, 1000.0);
        for z in [0.0, 634.0] {
            let (sx, sy) = cam.screen(x, y, z, cam.depth(y, z));
            assert!(
                (0.0..w as f32).contains(&sx) && (0.0..h as f32).contains(&sy),
                "{z} m: ({sx}, {sy})"
            );
        }
    }

    #[test]
    fn straight_down_matches_the_flat_scale() {
        let zoom = 15.3;
        let vp = viewport(35.69, zoom);
        let (cam, z) = camera(35.69, zoom, 0.0, 90.0);
        let (sx, sy) = project(&cam, geo::tile_meters(vp.center.lat, z) as f32, 0.0);
        let dots = 256.0 * (zoom - f64::from(z)).exp2();
        assert!(
            (f64::from(sx) - (W as f64 / 2.0 + dots)).abs() < 0.01,
            "{sx} vs {dots}"
        );
        assert!((sy - H as f32 / 2.0).abs() < 0.01);
    }

    #[test]
    fn stretch_bounds_how_far_the_warp_lays_two_points_apart() {
        // The warp worked out exactly, to check the bound against.
        let at = |p: &Placement, [u, v]: [f64; 2]| {
            p.warp.map(|w| {
                let [cu, cv, cuv, cuu, cvv] = w.map(f64::from);
                u * (cu + cuv * v + cuu * u) + v * (cv + cvv * v)
            })
        };
        let mut worst = 0.0_f64;
        let mut k = 0_u32;
        let mut unit = || {
            k += 1;
            (f64::from(k) * 0.618_033_988_75).fract()
        };
        for lat in [0.0, 35.7, 60.0, 68.0, 70.0, 80.0, 85.0] {
            for z in [10, 14, 16] {
                let c = geo::ll2tile(139.7, lat, z);
                let anchor = Anchor::new(c.x, c.y, z);
                for (i, j) in [(0.0, 0.0), (-3.0, 2.0), (4.0, -4.0)] {
                    let p = anchor.placement(z, c.x.floor() + i, c.y.floor() + j);
                    for _ in 0..400 {
                        let m = [unit() * 1.2 - 0.1, unit() * 1.2 - 0.1];
                        let r = unit() * 0.3;
                        let q = [
                            m[0] + (unit() * 2.0 - 1.0) * r,
                            m[1] + (unit() * 2.0 - 1.0) * r,
                        ];
                        let d = (q[0] - m[0]).hypot(q[1] - m[1]);
                        if d == 0.0 {
                            continue;
                        }
                        let ([a, b], [e, n]) = (at(&p, m), at(&p, q));
                        let bound = f64::from(p.stretch(m.map(|v| v as f32), r as f32)) * d;
                        let apart = (e - a).hypot(n - b);
                        assert!(apart <= bound * (1.0 + 1e-6), "{lat} {z}: {apart} {bound}");
                        worst = worst.max(apart / bound);
                    }
                }
            }
        }
        assert!(worst > 0.99, "a loose bound: {worst}");
    }

    #[test]
    fn a_raised_pivot_draws_as_far_as_the_camera_with_its_eye_as_high() {
        for pitch in [12.0, 15.0, 35.0, 60.0, 90.0] {
            for (lat, zoom) in [(35.4, 13.4), (35.4, 10.0), (60.0, 15.0)] {
                let (ground, _) = camera(lat, zoom, 0.0, pitch);
                let near =
                    crate::map::camera::zoom_for_distance(lat, 120.0, W, pitch).max(zoom + 1.0);
                let (mut raised, _) = camera(lat, near, 0.0, pitch);
                let rise = (ground.dist - raised.dist) * raised.sin_p;
                raised.stand_over(rise);
                let close = |a: f32, b: f32| (a / b - 1.0).abs() < 1e-4;
                let what = format!("{pitch} {lat} {zoom}");
                assert!(close(raised.ground_dist(), ground.dist), "{what}");
                assert!((raised.ground_zoom(near) - zoom).abs() < 1e-4, "{what}");
                assert!(
                    close(raised.dist * raised.near_end, ground.dist * ground.near_end),
                    "{what}"
                );
                assert!(
                    close(raised.dist * raised.haze, ground.dist * ground.haze),
                    "{what}"
                );
                assert!(
                    close(raised.dist * raised.seen(1.6), ground.dist * 1.6),
                    "{what}"
                );
                assert!(close(raised.stretch(), ground.stretch()), "{what}");
            }
        }
    }

    #[test]
    fn a_pivot_on_or_under_the_ground_changes_nothing() {
        let (before, _) = camera(35.69, 18.0, 30.0, 15.0);
        for rise in [0.0, -50.0] {
            let (mut cam, _) = camera(35.69, 18.0, 30.0, 15.0);
            cam.stand_over(rise);
            assert_eq!(cam.ground_dist(), before.dist);
            assert_eq!(cam.ground_zoom(18.0), 18.0);
            assert_eq!(cam.seen(1.6), 1.6);
            assert_eq!(
                (cam.near_end, cam.haze),
                (before.near_end, before.haze),
                "{rise}"
            );
        }
    }

    #[test]
    fn zoomed_in_the_near_range_ends_no_closer_than_its_floor() {
        for pitch in [12.0, 35.0, 60.0, 90.0] {
            let (close, _) = camera(35.69, 18.0, 0.0, pitch);
            let near_m = close.dist * close.near_end;
            assert!(
                (near_m / NEAR_FLOOR_M as f32 - 1.0).abs() < 1e-4,
                "{pitch}: {near_m}"
            );
            assert!(close.dist * close.haze < 0.5 * near_m, "{pitch}");
            assert!(close.stretch() > 2.0, "{pitch}");
            let (far, _) = camera(35.69, 15.0, 0.0, pitch);
            assert!(far.dist * far.near_end > NEAR_FLOOR_M as f32, "{pitch}");
            assert_eq!(far.near_end, far.haze, "{pitch}");
            assert_eq!(far.haze, close.haze, "{pitch}");
        }
    }

    #[test]
    fn heading_east_puts_east_up_the_screen() {
        let (cam, _) = camera(35.69, 15.0, 90.0, 90.0);
        let (sx, sy) = project(&cam, 100.0, 0.0);
        assert!((sx - W as f32 / 2.0).abs() < 1e-3, "{sx}");
        assert!(sy < H as f32 / 2.0 - 1.0, "{sy}");
    }

    /// Where the camera stands, in metres east and north of the center,
    /// and how high above the pivot.
    fn eye(cam: &Camera) -> ([f32; 2], f32) {
        (
            cam.unturn([0.0, -cam.dist * cam.cos_p]),
            cam.dist * cam.sin_p,
        )
    }

    #[test]
    fn the_camera_climbs_over_a_cone_behind_the_center() {
        for heading in [0.0, 37.0, 200.0] {
            for pitch in [12.0, 35.0] {
                let (mut cam, _) = camera(35.69, 15.0, heading, pitch);
                let (foot, high) = eye(&cam);
                let dist = cam.dist;
                // Twice as high as the camera, its top right under it.
                let cone = |[e, n]: [f32; 2]| {
                    2.0 * high * (1.0 - (e - foot[0]).hypot(n - foot[1]) / dist).max(0.0)
                };
                assert!(cam.climb(|p| Some(cone(p))) > 0.0);
                let (now, up) = eye(&cam);
                assert!(
                    (now[0] - foot[0]).hypot(now[1] - foot[1]) < 0.5,
                    "{heading} {pitch}: moved from {foot:?} to {now:?}"
                );
                assert!(
                    up >= cone(foot) + CLEARANCE * dist - 0.5,
                    "{heading} {pitch}: {up} m over {} m",
                    cone(foot)
                );
                let (sx, sy) = project(&cam, 0.0, 0.0);
                assert!(
                    (sx - W as f32 / 2.0).abs() < 1e-2 && (sy - cam.cy).abs() < 1e-2,
                    "{heading} {pitch}: center at ({sx}, {sy})"
                );
            }
        }
    }

    #[test]
    fn the_camera_rises_ahead_of_a_ridge_and_comes_back_down() {
        let (cam, _) = camera(35.69, 15.0, 0.0, 12.0);
        let ([_, foot], high) = eye(&cam);
        let dist = cam.dist;
        // A ridge running east to west, twice as high as the camera,
        // passing from behind the camera to past the center.
        let lifts: Vec<f32> = (-100..=130)
            .map(|i| {
                let ridge = foot + dist * i as f32 / 100.0;
                let mut cam = camera(35.69, 15.0, 0.0, 12.0).0;
                cam.climb(|[_, n]| {
                    Some(2.0 * high * (1.0 - (n - ridge).abs() / (0.2 * dist)).max(0.0))
                })
            })
            .collect();
        let top = lifts.iter().copied().fold(0.0, f32::max);
        assert!(top >= high + CLEARANCE * dist - 0.5, "{top}");
        assert_eq!((lifts[0], lifts[230]), (0.0, 0.0));
        // A third of a camera distance away, it already climbs.
        assert!(lifts[70] > 0.0 && lifts[130] > 0.0, "{lifts:?}");
        for w in lifts.windows(2) {
            assert!((w[1] - w[0]).abs() < 0.1 * top, "{lifts:?}");
        }
    }

    #[test]
    fn low_ground_leaves_the_camera_where_it_is() {
        let (mut cam, _) = camera(35.69, 15.0, 37.0, 12.0);
        let (dist, sin_p, near_end) = (cam.dist, cam.sin_p, cam.near_end);
        let (_, high) = eye(&cam);
        assert_eq!(cam.climb(|_| Some(0.0)), 0.0);
        assert_eq!(cam.climb(|_| None), 0.0);
        // A hill as high as the camera beside the way to the center.
        let hill =
            |[e, n]: [f32; 2]| high * (1.0 - (e - 0.4 * dist).hypot(n) / (0.2 * dist)).max(0.0);
        assert_eq!(cam.climb(|p| Some(hill(p))), 0.0);
        assert_eq!((cam.dist, cam.sin_p, cam.near_end), (dist, sin_p, near_end));
    }

    /// A ridge `top` metres high across the way from the camera to the
    /// center, `at` of the way there.
    fn ridge(cam: &Camera, at: f32, top: f32) -> impl Fn([f32; 2]) -> f32 + use<> {
        let (foot, _) = eye(cam);
        let back = foot[0].hypot(foot[1]);
        let dir = [foot[0] / back, foot[1] / back];
        let (mid, half) = ((1.0 - at) * back, 0.2 * cam.dist);
        move |[e, n]| top * (1.0 - ((e * dir[0] + n * dir[1]) - mid).abs() / half).max(0.0)
    }

    #[test]
    fn the_camera_climbs_to_see_the_center_over_a_ridge() {
        for heading in [0.0, 37.0, 200.0] {
            for pitch in [12.0, 35.0] {
                let (mut cam, _) = camera(35.69, 15.0, heading, pitch);
                let (_, high) = eye(&cam);
                let ridge = ridge(&cam, 0.4, 1.5 * high);
                let (foot, _) = eye(&cam);
                let hidden = |up: f32| {
                    (1..100).any(|i| {
                        let s = i as f32 / 100.0;
                        up * (1.0 - s) < ridge([foot[0] * (1.0 - s), foot[1] * (1.0 - s)])
                    })
                };
                assert!(hidden(high), "{heading} {pitch}");
                assert!(cam.climb(|p| Some(ridge(p))) > 0.0);
                let (now, up) = eye(&cam);
                assert!((now[0] - foot[0]).hypot(now[1] - foot[1]) < 0.5);
                assert!(!hidden(up), "{heading} {pitch}: {up} m");
            }
        }
    }

    #[test]
    fn a_huge_ridge_lifts_the_camera_only_twice_as_far() {
        let (mut cam, _) = camera(35.69, 15.0, 37.0, 12.0);
        let dist = cam.dist;
        let ridge = ridge(&cam, 0.7, 50.0 * dist);
        assert!(cam.climb(|p| Some(ridge(p))) > 0.0);
        assert!(
            (cam.dist / dist - SIGHT_FARTHEST).abs() < 1e-3,
            "{}",
            cam.dist / dist
        );
    }

    #[test]
    fn the_lift_to_see_over_a_ridge_changes_smoothly() {
        let (cam, _) = camera(35.69, 15.0, 0.0, 12.0);
        let (_, high) = eye(&cam);
        let dist = cam.dist;
        // A ridge passing from behind the camera to past the center.
        let lifts: Vec<f32> = (-80..=130)
            .map(|i| {
                let mut cam = camera(35.69, 15.0, 0.0, 12.0).0;
                let ridge = ridge(&cam, i as f32 / 100.0, 3.0 * high);
                cam.climb(|p| Some(ridge(p)))
            })
            .collect();
        let top = lifts.iter().copied().fold(0.0, f32::max);
        assert!(top > 3.0 * high, "{top}");
        assert_eq!((lifts[0], lifts[210]), (0.0, 0.0));
        for w in lifts.windows(2) {
            assert!((w[1] - w[0]).abs() < 0.1 * top, "{lifts:?}");
        }
        // Turning past a hill halfway to the center.
        let hill =
            |[e, n]: [f32; 2]| 3.0 * high * (1.0 - e.hypot(n - 0.5 * dist) / (0.2 * dist)).max(0.0);
        let lifts: Vec<f32> = (0..360)
            .map(|h| {
                camera(35.69, 15.0, f64::from(h), 12.0)
                    .0
                    .climb(|p| Some(hill(p)))
            })
            .collect();
        let top = lifts.iter().copied().fold(0.0, f32::max);
        assert!(top > 0.0 && lifts[0] == 0.0, "{lifts:?}");
        for w in lifts.windows(2) {
            assert!((w[1] - w[0]).abs() < 0.1 * top, "{lifts:?}");
        }
    }

    #[test]
    fn clip_near_cuts_a_ring_crossing_the_near_plane() {
        let (cam, _) = camera(35.69, 15.0, 0.0, 35.0);
        let near = cam.dist * NEAR;
        // Ground y where depth equals `near`.
        let y_near = (near - cam.dist) / cam.cos_p;
        let ring = [
            [-10.0, y_near - 50.0],
            [10.0, y_near - 50.0],
            [10.0, y_near + 50.0],
            [-10.0, y_near + 50.0],
        ];
        let mut out = Vec::new();
        clip_near(&cam, 0.0, ring.into_iter(), &mut out);
        assert_eq!(out.len(), 4, "{out:?}");
        for p in &out {
            assert!(cam.depth(p[1], 0.0) >= near - 1e-2, "{p:?}");
        }
        assert!(out.iter().any(|p| (p[1] - y_near).abs() < 1e-2));

        let behind = ring.map(|[x, y]| [x, y - 100.0]);
        let mut out = Vec::new();
        clip_near(&cam, 0.0, behind.into_iter(), &mut out);
        assert!(out.is_empty(), "{out:?}");
    }

    fn near(cam: &Camera, vp: &Viewport, z: u32) -> Vec<(i32, i32, Placement)> {
        let c = geo::ll2tile(vp.center.lon, vp.center.lat, z);
        sight(cam, &Anchor::new(c.x, c.y, z), None).near
    }

    #[test]
    fn near_tiles_stay_on_the_grid_and_within_budget() {
        for zoom in [0.0, 13.0, 18.0] {
            for lat in [-85.0, 0.0, 35.69, 85.0] {
                for (heading, pitch) in [(0.0, 12.0), (180.0, 12.0), (45.0, 35.0), (0.0, 90.0)] {
                    let vp = viewport(lat, zoom);
                    let z = tile_zoom(zoom, W);
                    let cam = Camera::new(
                        vp.center.lat,
                        vp.zoom,
                        View3d {
                            heading,
                            pitch,
                            alt: None,
                            ..View3d::default()
                        },
                        W,
                        H,
                        z,
                    );
                    let grid = geo::tile_grid_size(z);
                    let tiles = near(&cam, &vp, z);
                    let at = format!("zoom {zoom} lat {lat} heading {heading} pitch {pitch}");
                    assert!(!tiles.is_empty(), "{at}");
                    assert!(tiles.len() <= MAX_TILES, "{at}: {}", tiles.len());
                    assert!(tiles.iter().all(|t| (0..grid).contains(&t.1)), "{at}");
                }
            }
        }
    }

    #[test]
    fn sight_survives_the_pole_and_absurd_zooms() {
        for (lat, zoom) in [
            (-90.0, 15.0),
            (90.0, 15.0),
            (35.69, -1000.0),
            (-90.0, -1000.0),
        ] {
            let vp = viewport(lat, zoom);
            let z = tile_zoom(zoom, W);
            let view = View3d {
                heading: 0.0,
                pitch: 35.0,
                alt: None,
                ..View3d::default()
            };
            let cam = Camera::new(vp.center.lat, vp.zoom, view, W, H, z);
            let c = geo::ll2tile(vp.center.lon, vp.center.lat, z);
            let tiles = sight(&cam, &Anchor::new(c.x, c.y, z), Some(150_000.0));
            assert!(tiles.near.len() <= MAX_TILES, "{lat} {zoom}");
            assert!(tiles.far.len() <= FAR_TILES, "{lat} {zoom}");
        }
    }

    /// Distance from the camera to the middle of a near tile, in tiles.
    fn from_camera(cam: &Camera, vp: &Viewport, z: u32, t: &(i32, i32, Placement)) -> f64 {
        let back = cam.dist * cam.cos_p;
        let foot = [-back * cam.sin_h, -back * cam.cos_h];
        let mid = [t.2.east + t.2.scale / 2.0, t.2.north - t.2.scale / 2.0];
        f64::from((mid[0] - foot[0]).hypot(mid[1] - foot[1])) / geo::tile_meters(vp.center.lat, z)
    }

    #[test]
    fn straight_down_lists_the_center_tile_first() {
        let vp = viewport(35.69, 15.0);
        let (cam, z) = camera(35.69, 15.0, 30.0, 90.0);
        let c = geo::ll2tile(vp.center.lon, vp.center.lat, z);
        let tiles = near(&cam, &vp, z);
        assert_eq!(
            (tiles[0].0, tiles[0].1),
            (c.x.floor() as i32, c.y.floor() as i32)
        );
    }

    #[test]
    fn near_tiles_are_chosen_from_the_camera() {
        for heading in [0.0, 90.0, 200.0] {
            let vp = viewport(35.69, 15.5);
            let (cam, z) = camera(35.69, 15.5, heading, 12.0);
            let tiles = near(&cam, &vp, z);
            let d: Vec<_> = tiles.iter().map(|t| from_camera(&cam, &vp, z, t)).collect();
            // Nearest the camera first, not the map center.
            assert!(d[0] < d[d.len() - 1], "{heading}: {d:?}");
            // On the whole they lie ahead of the camera, whichever way it looks.
            let ahead = tiles
                .iter()
                .map(|t| {
                    let mid = [t.2.east + t.2.scale / 2.0, t.2.north - t.2.scale / 2.0];
                    cam.turn(mid[0], mid[1])[1] + cam.dist * cam.cos_p
                })
                .sum::<f32>();
            assert!(ahead > 0.0, "{heading}: {ahead}");
        }
    }

    #[test]
    fn past_the_cap_the_near_tiles_end_at_a_seam() {
        // A wide canvas sees more near ground than `MAX_TILES` tiles.
        let (w, h) = (2400, 800);
        let vp = Viewport {
            width: w,
            height: h,
            ..viewport(35.69, 15.5)
        };
        let z = tile_zoom(vp.zoom, w);
        let view = View3d {
            heading: 20.0,
            pitch: 12.0,
            alt: None,
            ..View3d::default()
        };
        let cam = Camera::new(vp.center.lat, vp.zoom, view, w, h, z);
        let c = geo::ll2tile(vp.center.lon, vp.center.lat, z);
        let tiles = sight(&cam, &Anchor::new(c.x, c.y, z), Some(150_000.0));
        assert_eq!(tiles.near.len(), MAX_TILES);
        let seam = tiles.seam.expect("cut short");
        assert!(seam < cam.dist * cam.near_end, "{seam}");
        let nearest = |p: &Placement| {
            CORNERS
                .map(|k| cam.depth(p.ground(&cam, k)[1], 0.0))
                .into_iter()
                .fold(f32::MAX, f32::min)
        };
        for (_, _, p) in &tiles.near {
            assert!(nearest(p) <= seam, "{} > {seam}", nearest(p));
        }
        // The rest of the near range is terrain, no nearer than the seam.
        let cut: Vec<_> = tiles.far.iter().filter(|t| t.0.z == z).collect();
        assert!(!cut.is_empty());
        for (k, p, _) in &tiles.far {
            assert!(nearest(p) >= seam, "{k}: {} < {seam}", nearest(p));
        }
    }

    #[test]
    fn placement_sees_what_is_in_front_and_not_behind() {
        let (cam, _) = camera(35.69, 15.0, 0.0, 35.0);
        let place = Placement::square(0.0, 0.0, 1000.0);
        let center = Bounds {
            x: 0.0,
            y: 0.0,
            r: 0.01,
        };
        assert!(place.sees(&cam, center, 0.0, cam.near_end));
        let behind = Bounds {
            x: 0.0,
            y: 50.0,
            r: 0.01,
        };
        assert!(!place.sees(&cam, behind, SKYLINE_M, cam.near_end));
    }

    /// The near tiles' zoom, the near tiles, and the far ones with their
    /// distances.
    type Sight3 = (u32, Vec<(i32, i32)>, Vec<(TileKey, f32)>);

    /// Far tiles for a camera near the horizon, with the near tiles.
    fn far(zoom: f64, heading: f64, horizon: f32) -> Sight3 {
        let vp = viewport(35.69, zoom);
        let (cam, z) = camera(35.69, zoom, heading, 14.0);
        let c = geo::ll2tile(vp.center.lon, vp.center.lat, z);
        let tiles = sight(&cam, &Anchor::new(c.x, c.y, z), Some(horizon));
        (
            z,
            tiles.near.into_iter().map(|(x, y, _)| (x, y)).collect(),
            tiles.far.into_iter().map(|(k, _, d)| (k, d)).collect(),
        )
    }

    /// Whether tile `a` lies inside tile `b` or is it.
    fn within(a: &TileKey, b: &TileKey) -> bool {
        a.z >= b.z && (a.x >> (a.z - b.z), a.y >> (a.z - b.z)) == (b.x, b.y)
    }

    #[test]
    fn far_tiles_coarsen_with_distance() {
        for zoom in [11.0, 12.5, 14.0, 16.0] {
            for heading in [0.0, 100.0, 247.0] {
                let (z, _, tiles) = far(zoom, heading, 150_000.0);
                let at = format!("zoom {zoom} heading {heading}");
                assert!(!tiles.is_empty(), "{at}");
                assert!(tiles.len() <= FAR_TILES, "{at}: {}", tiles.len());
                assert!(
                    tiles.windows(2).all(|w| w[0].1 <= w[1].1),
                    "{at}: nearest first"
                );
                let tm = geo::EARTH_CIRCUMFERENCE_M * 35.69_f64.to_radians().cos();
                for (k, d) in &tiles {
                    let size = tm / f64::from(geo::tile_grid_size(k.z));
                    if k.z < z {
                        // Split while nearer than FAR_LOD widths.
                        assert!(f64::from(*d) >= FAR_LOD * size * 0.99, "{at}: {k} at {d}");
                    }
                }
                // The nearest is among the finest, the farthest among the
                // coarsest, and there is more than one level.
                let zooms = || tiles.iter().map(|(k, _)| k.z);
                let (lo, hi) = (zooms().min().unwrap_or(0), zooms().max().unwrap_or(0));
                assert_eq!(tiles[0].0.z, hi, "{at}");
                assert_eq!(tiles[tiles.len() - 1].0.z, lo, "{at}");
                assert!(lo < hi, "{at}");
            }
        }
    }

    #[test]
    fn far_tiles_stop_at_the_horizon() {
        let (_, _, short) = far(13.0, 30.0, 40_000.0);
        let (_, _, long) = far(13.0, 30.0, 150_000.0);
        let reach = |t: &[(TileKey, f32)]| t.iter().map(|t| t.1).fold(0.0, f32::max);
        assert!(reach(&short) <= 40_000.0, "{}", reach(&short));
        assert!(reach(&long) <= 150_000.0, "{}", reach(&long));
        assert!(reach(&long) > 100_000.0, "{}", reach(&long));
        assert!(short.len() < long.len());
    }

    #[test]
    fn far_tiles_leave_the_near_tiles_and_each_other_alone() {
        for zoom in [12.0, 15.0] {
            let (z, near, tiles) = far(zoom, 60.0, 150_000.0);
            let grid = geo::tile_grid_size(z);
            for (x, y) in near {
                let n = TileKey::new(z, x.rem_euclid(grid), y);
                for (k, _) in &tiles {
                    assert!(!within(&n, k) && !within(k, &n), "{k} overlaps near {n}");
                }
            }
            for (i, (a, _)) in tiles.iter().enumerate() {
                for (b, _) in &tiles[i + 1..] {
                    assert!(!within(a, b) && !within(b, a), "{a} overlaps {b}");
                }
            }
        }
    }

    #[test]
    fn the_near_range_is_covered_once() {
        for (w, h) in [(W, H), (1200, 400)] {
            for (heading, pitch) in [(0.0, 12.0), (140.0, 30.0), (300.0, 60.0), (10.0, 90.0)] {
                let vp = Viewport {
                    width: w,
                    height: h,
                    ..viewport(35.69, 14.6)
                };
                let z = tile_zoom(vp.zoom, w);
                let cam = Camera::new(
                    vp.center.lat,
                    vp.zoom,
                    View3d {
                        heading,
                        pitch,
                        alt: None,
                        ..View3d::default()
                    },
                    w,
                    h,
                    z,
                );
                let c = geo::ll2tile(vp.center.lon, vp.center.lat, z);
                let tm = geo::tile_meters(vp.center.lat, z);
                let tiles = sight(&cam, &Anchor::new(c.x, c.y, z), Some(150_000.0));
                let grid = geo::tile_grid_size(z);
                let leaves: Vec<TileKey> = tiles
                    .near
                    .iter()
                    .map(|&(x, y, _)| TileKey::new(z, x.rem_euclid(grid), y))
                    .chain(tiles.far.iter().map(|t| t.0.clone()))
                    .collect();
                let (bx, by) = (c.x.floor() as i32, c.y.floor() as i32);
                let mut seen = 0;
                for ty in by - 12..=by + 12 {
                    for tx in bx - 12..=bx + 12 {
                        let place = Placement::square(
                            ((f64::from(tx) - c.x) * tm) as f32,
                            ((c.y - f64::from(ty)) * tm) as f32,
                            tm as f32,
                        );
                        let corners = CORNERS.map(|k| place.ground(&cam, k));
                        if !corner_test(&cam, &corners, cam.dist * cam.near_end) {
                            continue;
                        }
                        seen += 1;
                        let k = TileKey::new(z, tx.rem_euclid(grid), ty);
                        let n = leaves
                            .iter()
                            .filter(|l| within(&k, l) || within(l, &k))
                            .count();
                        assert_eq!(n, 1, "{w} {heading} {pitch}: {k} covered {n} times");
                    }
                }
                assert!(seen > 0);
            }
        }
    }

    #[test]
    fn mid_tiles_are_the_nearest_far_tiles_past_the_near_range() {
        for zoom in [12.5, 14.0, 15.3] {
            for (heading, pitch) in [(0.0, 12.0), (140.0, 30.0), (300.0, 60.0)] {
                let vp = viewport(35.69, zoom);
                let (cam, z) = camera(35.69, zoom, heading, pitch);
                let c = geo::ll2tile(vp.center.lon, vp.center.lat, z);
                let tiles = sight(&cam, &Anchor::new(c.x, c.y, z), Some(150_000.0));
                let at = format!("zoom {zoom} heading {heading} pitch {pitch}");
                // Near the horizon there is ground past the near range.
                assert!(pitch > 12.0 || !tiles.mid.is_empty(), "{at}");
                assert!(tiles.mid.len() <= MID_TILES, "{at}");
                // Far tiles, so they leave the near ones and each other alone,
                // in the far tiles' order: nearest first.
                let mut far = tiles.far.iter().map(|t| &t.0);
                for (k, p) in &tiles.mid {
                    assert!(far.any(|f| f == k), "{at}: {k} not far, or out of order");
                    assert!(k.z + MID_LEVELS >= z && k.z <= z, "{at}: {k}");
                    let nearest = CORNERS
                        .map(|c| cam.depth(p.ground(&cam, c)[1], 0.0))
                        .into_iter()
                        .fold(f32::MAX, f32::min);
                    let reach = cam.dist * cam.near_end * MID_REACH;
                    assert!(nearest < reach, "{at}: {k} at {nearest} past {reach}");
                }
                let without = sight(&cam, &Anchor::new(c.x, c.y, z), None);
                assert!(without.mid.is_empty(), "{at}");
            }
        }
    }

    #[test]
    fn a_tile_shows_what_stands_on_it() {
        let (cam, _) = camera(35.69, 15.0, 0.0, 12.0);
        // Far ahead and off to the side: only what is tall enough shows.
        let ahead = cam.dist * 3.0;
        let place = Placement::square(0.0, ahead + cam.dist * 2.0, 10.0);
        assert!(place.shows(&cam, 0.0, 0.0));
        let behind = Placement {
            north: -ahead,
            ..place
        };
        assert!(!behind.shows(&cam, 0.0, SKYLINE_M));
        // Looking down, ground far ahead is past the top of the view
        // unless it lies low, and ground under the camera below its bottom
        // unless something there stands tall.
        let (down, _) = camera(35.69, 15.0, 0.0, 70.0);
        let top = Placement::square(0.0, down.dist * 6.0, 10.0);
        assert!(!top.shows(&down, 0.0, 0.0));
        assert!(top.shows(&down, -20_000.0, 0.0));
        let foot = Placement {
            north: -down.dist * down.cos_p,
            ..top
        };
        assert!(!foot.shows(&down, 0.0, 0.0));
        assert!(foot.shows(&down, 0.0, 20_000.0));
    }

    #[test]
    fn far_tiles_survive_the_pole_and_low_zooms() {
        for (lat, zoom) in [(85.0, 12.0), (-85.0, 3.0), (0.0, 1.0)] {
            let vp = viewport(lat, zoom);
            let (cam, z) = camera(lat, zoom, 0.0, 14.0);
            let c = geo::ll2tile(vp.center.lon, vp.center.lat, z);
            let tiles = sight(&cam, &Anchor::new(c.x, c.y, z), Some(150_000.0)).far;
            assert!(tiles.len() <= FAR_TILES, "{lat} {zoom}");
            for (k, _, _) in &tiles {
                assert!((0..geo::tile_grid_size(k.z)).contains(&k.y), "{k}");
            }
        }
    }

    #[test]
    fn small_canvases_keep_z14_tiles_at_zoom_13() {
        assert_eq!(tile_zoom(13.5, 200), 14);
        assert_eq!(tile_zoom(13.5, 1000), 13);
        assert_eq!(tile_zoom(18.0, 400), 14);
        assert_eq!(tile_zoom(12.9, 100), 12);
    }

    fn lensed(pitch: f64, fov: f64, roll: f64) -> Camera {
        let view = View3d {
            heading: 20.0,
            pitch,
            fov,
            roll,
            ..View3d::default()
        };
        Camera::new(35.0, 15.0, view, W, H, 14)
    }

    fn at(cam: &Camera, p: [f32; 3]) -> (f32, f32) {
        cam.screen(p[0], p[1], p[2], cam.depth(p[1], p[2]))
    }

    #[test]
    fn a_circle_on_the_ground_draws_round_on_tall_dots() {
        let view = View3d {
            pitch: 90.0,
            ..View3d::default()
        };
        for aspect in [1.0, 1.1, 1.25] {
            let mut cam = Camera::new(35.0, 15.0, view, W, H, 14);
            cam.squash(aspect);
            let (cx, cy) = at(&cam, [0.0; 3]);
            let (ex, _) = at(&cam, [100.0, 0.0, 0.0]);
            let (_, ny) = at(&cam, [0.0, 100.0, 0.0]);
            let (across, down) = (ex - cx, (cy - ny) * aspect as f32);
            assert!(
                (across / down - 1.0).abs() < 1e-4,
                "{aspect}: {across} {down}"
            );
        }
    }

    #[test]
    fn water_on_a_flat_earth_lies_on_the_level_plane() {
        for (roll, aspect) in [(0.0, 1.0), (30.0, 1.15), (-50.0, 1.0)] {
            let mut cam = lensed(40.0, FOV_DEG, roll);
            cam.squash(aspect);
            cam.curve = Bend {
                r: 1e15,
                base: 0.0,
                ..cam.curve
            };
            let [a, b, c] = cam.level(12.0).expect("above the water");
            let water = cam.water(12.0).expect("above the water");
            for (x, y) in [(0.5, 119.5), (100.0, 60.0), (199.5, 80.0), (30.0, 100.0)] {
                let (flat, bent) = (a * x + b * y + c, water.near(x, y));
                assert!(
                    (bent / flat - 1.0).abs() < 1e-4,
                    "{roll} {aspect} {x} {y}: {bent} {flat}"
                );
            }
        }
    }

    #[test]
    fn a_banked_camera_turns_the_screen_about_the_point_it_faces() {
        for aspect in [1.0, 1.15] {
            banked_on(aspect);
        }
    }

    fn banked_on(aspect: f64) {
        let (mut level, mut banked) = (lensed(40.0, FOV_DEG, 0.0), lensed(40.0, FOV_DEG, 30.0));
        level.squash(aspect);
        banked.squash(aspect);
        assert!(level.rolled().is_none());
        let rolled = banked.rolled().expect("banked");
        assert_eq!(at(&banked, [0.0; 3]), at(&level, [0.0; 3]));
        // Banked right side down, what lies to the right comes up.
        let right = [100.0, 0.0, 0.0];
        assert!(at(&banked, right).1 < at(&level, right).1);
        assert!(at(&banked, right).0 < at(&level, right).0);
        let near = |a: f32, b: f32| (a - b).abs() < 1e-3;
        let plane = banked.level(0.0).expect("above the ground");
        for p in [
            right,
            [-250.0, 400.0, 0.0],
            [30.0, -200.0, 0.0],
            [80.0, 900.0, 60.0],
        ] {
            let ((x, y), (lx, ly)) = (at(&banked, p), at(&level, p));
            let (u, v) = banked.unroll(x, y);
            assert!(
                near(W as f32 / 2.0 + u, lx) && near(banked.cy - v, ly),
                "{p:?}"
            );
            assert!(near(rolled.row(x, y), ly), "{p:?}");
            if p[2] == 0.0 {
                let inverse = 1.0 / banked.depth(p[1], 0.0);
                let got = plane[0] * x + plane[1] * y + plane[2];
                assert!((got / inverse - 1.0).abs() < 1e-4, "{p:?}: {got} {inverse}");
            }
        }
        // Whatever shows on the banked screen is within its spread.
        let [side, up, down] = banked.spread();
        assert!(side == up && up == down);
        let tall = aspect as f32;
        let far = [banked.w / 2.0, banked.cy.max(banked.h - banked.cy) * tall];
        assert!(near(far[0].hypot(far[1]) / banked.f, side));
        assert_eq!(banked.roll_plane([0.0, 0.0, 2.0]), [0.0, 0.0, 2.0]);
    }

    #[test]
    fn a_wider_view_is_seen_from_as_far_and_opens_wider() {
        let (normal, wide, tele) = (
            lensed(40.0, FOV_DEG, 0.0),
            lensed(40.0, 90.0, 0.0),
            lensed(40.0, 15.0, 0.0),
        );
        assert_eq!((wide.dist, tele.dist), (normal.dist, normal.dist));
        assert!((wide.f - W as f32 / 2.0).abs() < 1e-3, "{}", wide.f);
        assert!(tele.f > normal.f && normal.f > wide.f);
        // The ground at the pivot spans what `meters_per_cell` says.
        for cam in [&normal, &wide, &tele] {
            let fov = 2.0 * f64::from(cam.w / 2.0 / cam.f).atan().to_degrees();
            let view = View3d {
                pitch: 40.0,
                fov,
                ..View3d::default()
            };
            let want = crate::map::camera::meters_per_cell(35.0, 15.0, Some(view));
            let got = f64::from(2.0 * cam.dist / cam.f);
            assert!((got / want - 1.0).abs() < 1e-4, "{fov}: {got} {want}");
        }
    }

    #[test]
    fn an_eye_looks_straight_up() {
        for pitch in [-90.0, -200.0] {
            let view = View3d {
                pitch,
                alt: Some(crate::map::Alt {
                    m: 2.0,
                    sea: false,
                    eye: true,
                }),
                ..View3d::default()
            };
            let cam = Camera::eye(view, W, H, 2.0);
            assert_eq!(cam.sin_p, -1.0);
            assert_eq!(cam.ground_end(), f32::INFINITY, "no ground on screen");
            let (x, y, depth) = cam.project(0.0, 0.0, 102.0, f32::MAX).expect("overhead");
            assert!((x - 100.0).abs() < 1e-3 && (y - 60.0).abs() < 1e-3);
            assert!((depth - 100.0).abs() < 1e-3, "{depth}");
            assert_eq!(cam.project(0.0, 50.0, 0.0, f32::MAX), None);
        }
    }

    #[test]
    fn a_level_camera_keeps_over_flat_ground() {
        let mut cam = lensed(0.0, FOV_DEG, 0.0);
        let dist = cam.dist;
        assert_eq!(cam.sin_p, 0.0);
        let lift = cam.climb(|_| Some(0.0));
        assert!((lift / (CLEARANCE * dist) - 1.0).abs() < 1e-4, "{lift}");
        assert!((cam.eye_z() / lift - 1.0).abs() < 1e-4);
        // As low as the keys tilt it, the camera is where it was.
        for pitch in [MIN_PITCH, 35.0, 60.0, 90.0] {
            assert_eq!(lensed(pitch, FOV_DEG, 0.0).climb(|_| Some(0.0)), 0.0);
        }
        // Over a raised pivot it still draws only so far.
        let mut raised = lensed(0.0, FOV_DEG, 0.0);
        raised.stand_over(200.0);
        assert!(raised.ground_dist().is_finite() && raised.near_end.is_finite());
    }
}
