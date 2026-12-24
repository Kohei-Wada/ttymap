//! The earth as a ball, for an eye far out: low-zoom tiles laid on the
//! sphere as the eye sees it, the north pole past the tiles filled, and
//! the limb against space. Climbing through a band of heights, the
//! ground drawn as on the way up gives way to the ball from the far side
//! in: it keeps what lies nearer than a depth that shrinks to nothing,
//! the ball draws the rest.

use std::f64::consts::PI;
use std::sync::Arc;

use super::Painter;
use super::camera::{Anchor, Camera, Dot, STEP_M};
use super::labels::Projected;
use super::look::Colors;
use super::record::{self, Out};
use super::scene::{self, Ground, Label, Scene, Way};
use crate::geo::{self, LonLat};
use crate::map::render::renderer::Renderer;
use crate::map::tile::PropertyValue;
use crate::map::tile::TileKey;
use crate::map::tile::decode::DecodedTile;
use crate::theme::Color;

/// Heights of the eye over the sea, in metres, through which the ground
/// gives way to the ball.
const BAND: (f32, f32) = (700_000.0, 1_500_000.0);
/// The earth's radius.
pub(super) const R: f64 = geo::EARTH_RADIUS_M;
/// The coarsest tiles laid on it: coarser ones span so much of the ball
/// that a ring round the far side would turn inside out at the limb.
const MIN_ZOOM: u32 = 3;
const MAX_ZOOM: u32 = 7;
const MAX_TILES: usize = 64;
/// A tile wider than this on screen, in dots, is split.
const SPLIT_DOTS: f64 = 90.0;
/// Longest piece of an edge laid on the ball, in degrees.
const STEP_DEG: f64 = 1.0;
/// Shortest step on screen, in dots, between the points of an outline
/// that is filled: nearer ones are left out.
const THIN_DOTS: f32 = 1.0;
/// The edge of the tiles toward the poles.
const TILE_LAT: f64 = 85.051_128_8;
/// How dense the sea is drawn, near and on the ball, in eighths.
pub(super) const SEA_DENS: u8 = 4;
/// Dots per earth radius from which the whole ball draws rivers.
const RIVER_DOTS: f64 = 160.0;

/// How far through the band an eye `cam` over ground `pivot` metres up
/// has climbed, 0 to 1; `None` below it. Kept on `cam`, whose ground
/// curves toward the ball's on the way.
pub(super) fn share(cam: &mut Camera, pivot: f32) -> Option<f32> {
    let h = cam.eye_z() + pivot;
    let s = (h >= BAND.0).then(|| ((h - BAND.0) / (BAND.1 - BAND.0)).min(1.0));
    cam.set_ball(s.unwrap_or(0.0));
    s
}

/// Where the ground drawn as on the way up ends in the band, `share`
/// through it, in camera distances: where it ended at the band's foot,
/// `near_end`, coming in to nothing at its top.
pub(super) fn near_end(cam: &Camera, near_end: f32, share: f32) -> f32 {
    (near_end * (1.0 - share)).max(cam.near() / cam.dist)
}

/// A low-zoom tile's water, borders, rivers and labels.
pub(super) struct GlobeTile {
    labels: Vec<Label>,
    /// The water's shapes as rings, and the borders, of points both in
    /// tile units and from the earth's center.
    water: Vec<Vec<Vec<Point>>>,
    borders: Vec<Vec<Point>>,
    /// Rivers: roads from these tiles, motorways even, fill whole
    /// countries.
    rivers: Vec<Vec<Point>>,
    /// Where each label stands, from the earth's center.
    places: Vec<[f32; 3]>,
}

/// A tile point and where it lies from the earth's center, as a unit
/// vector with z to the north pole and x to longitude 0.
type Point = ([f32; 2], [f32; 3]);

impl GlobeTile {
    pub(super) fn new(key: &TileKey, t: &DecodedTile, renderer: &Renderer) -> Self {
        let point = |p: [f32; 2]| -> Point {
            let (lon, lat) = lon_lat(
                key.z,
                f64::from(key.x) + f64::from(p[0]),
                f64::from(key.y) + f64::from(p[1]),
            );
            (p, unit(lon, lat).map(|v| v as f32))
        };
        let mut borders = Vec::new();
        if let Some(layer) = t.layers.get("boundary") {
            let scale = 1.0 / layer.extent as f32;
            for f in layer.tree.iter() {
                let level = f
                    .properties
                    .get("admin_level")
                    .and_then(PropertyValue::as_f64);
                let sea = f.properties.get("maritime").and_then(PropertyValue::as_f64) == Some(1.0);
                if level.is_none_or(|l| l > 2.0) || sea {
                    continue;
                }
                for r in f.points.iter() {
                    borders.push(
                        r.iter()
                            .map(|p| point([p.x as f32 * scale, p.y as f32 * scale]))
                            .collect(),
                    );
                }
            }
        }
        let scene = Scene::new(t, renderer, scene::meters(key));
        let water = scene
            .ground
            .iter()
            .filter(|s| s.what == Ground::Water)
            .map(|s| {
                s.rings
                    .iter()
                    .filter(|r| r.len() >= 3)
                    .map(|r| r.iter().map(|&p| point(p)).collect())
                    .collect()
            })
            .collect();
        let places = scene.labels.iter().map(|l| point(l.p).1).collect();
        let rivers = scene
            .ways
            .iter()
            .filter(|s| s.what.way == Way::River)
            .flat_map(|s| {
                s.rings
                    .iter()
                    .map(|r| r.iter().map(|&p| point(p)).collect())
            })
            .collect();
        GlobeTile {
            labels: scene.labels,
            rivers,
            water,
            borders,
            places,
        }
    }
}

/// The ball as one frame's camera sees it. Points are kept from the
/// sphere's center, turned with the camera: x right, y ahead, z up at
/// the ground under the eye.
#[derive(Clone)]
pub(super) struct Globe {
    pub(super) tiles: Vec<(TileKey, Arc<GlobeTile>)>,
    /// The sphere's center is `R` + `pivot` under the camera's ground,
    /// which lies `back` behind the map center under the eye.
    pivot: f64,
    /// The sphere is `rho` round and touches level `base` metres over
    /// the map center's ground, `foot` metres behind it. Laid on it, the
    /// earth keeps its distances from there: angles from that point
    /// shrink by `R / rho`.
    rho: f64,
    base: f64,
    foot: f64,
    shrink: f64,
    /// The eye from the sphere's center.
    eye: [f64; 3],
    /// Sine and cosine of the latitude under the eye, its longitude.
    lat0: (f64, f64),
    lon0: f64,
    turn: (f64, f64),
    /// From the earth's frame of `unit` to the sphere's, scaled by `R`.
    rot: [[f64; 3]; 3],
    /// Depth in metres nearer than which the ground is drawn as on the
    /// way up, not as the ball.
    pub(super) seam: f32,
    /// Whether rivers are drawn.
    rivers: bool,
    /// Points whose sea, filled by its rings alone, would fill the rest
    /// of the ball: the one opposite the point the earth is laid from,
    /// which lies all round the laid earth's edge; and the one right
    /// behind the ball from the eye, round which the hidden part of a
    /// ring is pushed all round the limb.
    opposite: LonLat,
    behind: Option<LonLat>,
}

/// Equal when laid out alike from the same tiles.
impl PartialEq for Globe {
    fn eq(&self, o: &Self) -> bool {
        let Globe {
            tiles,
            pivot,
            rho,
            base,
            foot,
            shrink,
            eye,
            lat0,
            lon0,
            turn,
            rot,
            seam,
            rivers,
            opposite,
            behind,
        } = self;
        tiles.len() == o.tiles.len()
            && (tiles.iter().zip(&o.tiles)).all(|((k, t), (l, u))| k == l && Arc::ptr_eq(t, u))
            && (pivot, rho, base, foot, shrink, eye, lat0, lon0)
                == (
                    &o.pivot, &o.rho, &o.base, &o.foot, &o.shrink, &o.eye, &o.lat0, &o.lon0,
                )
            && (turn, rot, seam, rivers, opposite, behind)
                == (&o.turn, &o.rot, &o.seam, &o.rivers, &o.opposite, &o.behind)
    }
}

/// The unit vector to `lon`, `lat` (radians) from the earth's center.
fn unit(lon: f64, lat: f64) -> [f64; 3] {
    let ((sp, cp), (sl, cl)) = (lat.sin_cos(), lon.sin_cos());
    [cp * cl, cp * sl, sp]
}

fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// Longitude and latitude in radians of a point in tile units.
fn lon_lat(z: u32, x: f64, y: f64) -> (f64, f64) {
    let n = f64::from(1u32 << z);
    (x / n * 2.0 * PI - PI, geo::tile_lat(y, n))
}

impl Globe {
    /// The ball as `cam` sees it, ground `pivot` metres up under it.
    /// The camera stands back from the map center as on flat ground; on
    /// the ball, over the point that far back along the way it faces.
    pub(super) fn new(cam: &Camera, at: &Anchor, pivot: f32) -> Self {
        // An eye stands over the top of the ball; a camera circling a
        // point, as its ground bends, comes to stand over the point.
        let (back, rho, base) = if cam.eye {
            (cam.dist * cam.cos_p, R, 0.0)
        } else {
            let b = cam.bend();
            // Once the sphere is the earth, f32 misses it by a hair, and
            // that would take every point the slow way.
            let rho = f64::from(b.r);
            let rho = if (rho / R - 1.0).abs() < 1e-5 { R } else { rho };
            (b.back, rho, f64::from(b.base))
        };
        let [east, north] = cam.unturn([0.0, -back]);
        let (x, y) = at.tile(east, north);
        let (lon, lat) = lon_lat(at.z, x, y);
        let eye = [
            0.0,
            f64::from(back - cam.dist * cam.cos_p),
            f64::from(cam.eye_z()) + f64::from(pivot) + rho - base,
        ];
        // The eye faces the map center, whose north turns from that under
        // the eye as the meridians close in: it faces along the great
        // circle from its foot to the center.
        let turn = if back > 1.0 {
            // Far off, a step toward the center: past half round the
            // earth the shortest way there turns back.
            let (lon1, lat1) = if back > STEP_M {
                let [east, north] = cam.unturn([0.0, STEP_M - back]);
                let (x, y) = at.tile(east, north);
                lon_lat(at.z, x, y)
            } else {
                lon_lat(at.z, at.cx, at.cy)
            };
            let (sl, cl) = (lon1 - lon).sin_cos();
            let ((s0, c0), (s1, c1)) = (lat.sin_cos(), lat1.sin_cos());
            let bearing = (sl * c1).atan2(c0 * s1 - s0 * c1 * cl);
            bearing.sin_cos()
        } else {
            (f64::from(cam.sin_h), f64::from(cam.cos_h))
        };
        let ((s0, c0), (sl, cl)) = (lat.sin_cos(), lon.sin_cos());
        let east = [-sl, cl, 0.0];
        let north = [-s0 * cl, -s0 * sl, c0];
        let up = [c0 * cl, c0 * sl, s0];
        let (s, c) = turn;
        let rot = [
            std::array::from_fn(|k| east[k] * c - north[k] * s),
            std::array::from_fn(|k| east[k] * s + north[k] * c),
            up,
        ];
        let mut g = Globe {
            tiles: Vec::new(),
            pivot: f64::from(pivot),
            rho,
            base,
            foot: f64::from(back),
            shrink: R / rho,
            eye,
            lat0: (s0, c0),
            lon0: lon,
            turn,
            rot,
            seam: cam.dist * cam.near_end,
            rivers: true,
            opposite: LonLat {
                lon: (lon.to_degrees() + 360.0).rem_euclid(360.0) - 180.0,
                lat: -lat.to_degrees(),
            },
            behind: None,
        };
        let e = dot(g.eye, g.eye).sqrt();
        let back = g.eye.map(|v| -v / e * g.rho);
        g.behind = (back[0].hypot(back[1]).atan2(back[2]) < PI * g.shrink).then(|| g.lon_lat(back));
        g
    }

    /// Dots per earth radius near the point under the eye: one degree
    /// north of it, on screen.
    fn scale(&self, cam: &Camera) -> f64 {
        let (s0, c0) = self.lat0;
        let lat = s0.atan2(c0);
        let a = self.screen(cam, self.point(self.lon0, lat));
        let b = self.screen(cam, self.point(self.lon0, lat + 1f64.to_radians()));
        match (a, b) {
            (Some(a), Some(b)) => f64::from((a.0 - b.0).hypot(a.1 - b.1)) * 180.0 / PI,
            _ => 0.0,
        }
    }

    /// Draw the whole ball, past the band: rivers only once the ball is
    /// large enough on screen to hold them.
    pub(super) fn whole(&mut self, cam: &Camera) {
        self.rivers = self.scale(cam) >= RIVER_DOTS;
    }

    /// The turn from the earth's frame of `unit` to the camera's: right,
    /// ahead and up at the ground under the eye.
    pub(super) fn rot(&self) -> [[f64; 3]; 3] {
        self.rot
    }

    /// The point at `lon`, `lat` (radians) from the sphere's center.
    fn point(&self, lon: f64, lat: f64) -> [f64; 3] {
        self.lay(unit(lon, lat))
    }

    /// The point at the unit vector `u` from the earth's center.
    fn lay<T: Into<f64> + Copy>(&self, u: [T; 3]) -> [f64; 3] {
        let u = u.map(Into::into);
        let v = self.rot.map(|r| dot(r, u));
        if self.shrink == 1.0 {
            return v.map(|c| c * self.rho);
        }
        let side = v[0].hypot(v[1]);
        let (s, c) = (side.atan2(v[2]) * self.shrink).sin_cos();
        let k = if side > 0.0 { s / side } else { 0.0 };
        [v[0] * k * self.rho, v[1] * k * self.rho, c * self.rho]
    }

    /// The inverse of `lay`, scaled by the point's distance from the
    /// center.
    fn unlay(&self, q: [f64; 3]) -> [f64; 3] {
        if self.shrink == 1.0 {
            return q;
        }
        let side = q[0].hypot(q[1]);
        let (s, c) = (side.atan2(q[2]) / self.shrink).sin_cos();
        let k = if side > 0.0 { s / side } else { 0.0 };
        [q[0] * k, q[1] * k, c]
    }

    /// Longitude and latitude in degrees of a point from the sphere's
    /// center.
    fn lon_lat(&self, q: [f64; 3]) -> LonLat {
        let q = self.unlay(q);
        let (s, c) = self.turn;
        let (east, north, up) = (q[0] * c + q[1] * s, -q[0] * s + q[1] * c, q[2]);
        let (s0, c0) = self.lat0;
        let (sp, cpcl) = (c0 * north + s0 * up, c0 * up - s0 * north);
        let lon = (self.lon0 + east.atan2(cpcl)).to_degrees();
        LonLat {
            lon: (lon + 540.0).rem_euclid(360.0) - 180.0,
            lat: sp.atan2(east.hypot(cpcl)).to_degrees(),
        }
    }

    fn seen(&self, q: [f64; 3]) -> bool {
        dot(q, self.eye) > self.rho * self.rho
    }

    /// Whether the ball stands between the eye and `q`, above it or on it.
    fn hides(&self, q: [f64; 3]) -> bool {
        let o = self.eye;
        let d = [q[0] - o[0], q[1] - o[1], q[2] - o[2]];
        let (a, b, c) = (dot(d, d), dot(o, d), dot(o, o) - self.rho * self.rho);
        let disc = b * b - a * c;
        disc > 0.0 && b < 0.0 && (-b - disc.sqrt()) / a < 1.0 - 1e-6
    }

    /// `q`, or where the limb is nearest it when the ball hides it.
    fn on_limb(&self, q: [f64; 3]) -> [f64; 3] {
        if self.seen(q) {
            return q;
        }
        let e = dot(self.eye, self.eye).sqrt();
        let n = self.eye.map(|v| v / e);
        let along = dot(q, n);
        let t = [
            q[0] - along * n[0],
            q[1] - along * n[1],
            q[2] - along * n[2],
        ];
        let tl = dot(t, t).sqrt().max(1e-9);
        let r = self.rho;
        let (c, s) = (r / e, (1.0 - (r / e).powi(2)).sqrt());
        std::array::from_fn(|k| r * (c * n[k] + s * t[k] / tl))
    }

    /// In the camera's frame, from the map center.
    fn ground(&self, q: [f64; 3]) -> [f32; 3] {
        [
            q[0] as f32,
            (q[1] - self.foot) as f32,
            (q[2] - self.rho - self.pivot + self.base) as f32,
        ]
    }

    fn screen(&self, cam: &Camera, q: [f64; 3]) -> Option<(f32, f32, f32)> {
        let [x, y, z] = self.ground(q);
        cam.project(x, y, z, f32::MAX)
    }

    /// A point `alt` metres over the sea at `ll` on the camera's frame;
    /// `None` where the ball hides it.
    pub(super) fn place(&self, ll: LonLat, alt: f32) -> Option<[f32; 3]> {
        let q = self
            .point(ll.lon.to_radians(), ll.lat.to_radians())
            .map(|v| v * (1.0 + f64::from(alt) / self.rho));
        (!self.hides(q)).then(|| self.ground(q))
    }

    /// `place`'s point and the ways east, north and up from it on the
    /// camera's frame, or from an eye at `eye` so many metres over the
    /// pivot; `None` where the ball hides it.
    pub(super) fn frame(
        &self,
        ll: LonLat,
        alt: f64,
        eye: Option<(LonLat, f64)>,
    ) -> Option<([f32; 3], [[f32; 3]; 3])> {
        const STEP: f64 = 1e-6;
        let (lon, lat) = (ll.lon.to_radians(), ll.lat.to_radians());
        let up = 1.0 + alt / self.rho;
        let at = |lon: f64, lat: f64| self.point(lon, lat).map(|v| v * up);
        let q = at(lon, lat);
        if self.hides(q) {
            return None;
        }
        let way = |p: [f64; 3]| {
            let d = [p[0] - q[0], p[1] - q[1], p[2] - q[2]];
            let n = dot(d, d).sqrt();
            d.map(|c| c / n)
        };
        let (north, up) = (way(at(lon, lat + STEP)), way(q.map(|v| v * (1.0 + STEP))));
        // North across up, not a step east: at a pole that step goes nowhere.
        let east = [
            north[1] * up[2] - north[2] * up[1],
            north[2] * up[0] - north[0] * up[2],
            north[0] * up[1] - north[1] * up[0],
        ];
        let o = match eye {
            // From where the eye truly stands: far out, the ball's own
            // eye is a few metres off, and that many metres show up close.
            Some((e, high)) => {
                let (r, r_eye) = (self.rho + alt, self.rho + self.pivot - self.base + high);
                let (u, u_eye) = (unit(lon, lat), unit(e.lon.to_radians(), e.lat.to_radians()));
                let d: [f64; 3] = std::array::from_fn(|k| u[k] * r - u_eye[k] * r_eye);
                self.rot.map(|row| dot(row, d) as f32)
            }
            None => self.ground(q),
        };
        Some((o, [east, north, up].map(|v| v.map(|c| c as f32))))
    }

    /// Where the ray through screen dot `x`, `y` meets the ball past the
    /// seam.
    pub(super) fn hit(&self, cam: &Camera, x: f32, y: f32) -> Option<LonLat> {
        let d = cam.ray(x, y).map(f64::from);
        let o = self.eye;
        let (a, b, c) = (dot(d, d), dot(o, d), dot(o, o) - self.rho * self.rho);
        let disc = b * b - a * c;
        if disc < 0.0 || b >= 0.0 {
            return None;
        }
        let t = (-b - disc.sqrt()) / a;
        let q = std::array::from_fn(|k| o[k] + t * d[k]);
        let p = self.ground(q);
        (cam.depth(p[1], p[2]) >= self.seam).then(|| self.lon_lat(q))
    }

    /// The way up from the earth's center, a unit vector of `unit`'s
    /// frame, at the ground the ray through screen dot `x`, `y` meets on
    /// the sphere, near the seam or past it; `None` for the sky.
    pub(super) fn up(&self, cam: &Camera, x: f32, y: f32) -> Option<[f64; 3]> {
        let d = cam.ray(x, y).map(f64::from);
        let o = self.eye;
        let (a, b, c) = (dot(d, d), dot(o, d), dot(o, o) - self.rho * self.rho);
        let disc = b * b - a * c;
        if disc < 0.0 || b >= 0.0 {
            return None;
        }
        let t = (-b - disc.sqrt()) / a;
        let v = self.unlay(std::array::from_fn(|k| o[k] + t * d[k]));
        let n = dot(v, v).sqrt();
        Some(std::array::from_fn(|k| {
            (0..3).map(|i| self.rot[i][k] * v[i]).sum::<f64>() / n
        }))
    }

    /// The tiles to lay on the ball past the seam, coarse where they look
    /// small. No finer than `z`, the zoom the flat view would draw.
    pub(super) fn pick(&self, cam: &Camera, z: u32) -> Vec<TileKey> {
        let most = z.clamp(MIN_ZOOM, MAX_ZOOM);
        let n = 1i32 << MIN_ZOOM;
        let mut open: Vec<(f64, u32, i32, i32)> = Vec::new();
        for y in 0..n {
            for x in 0..n {
                if let Some(size) = self.size(cam, MIN_ZOOM, x, y) {
                    open.push((size, MIN_ZOOM, x, y));
                }
            }
        }
        loop {
            open.sort_by(|a, b| a.0.total_cmp(&b.0));
            let Some(&(size, z, x, y)) = open.last() else {
                break;
            };
            if size < SPLIT_DOTS || z >= most || open.len() + 3 > MAX_TILES {
                break;
            }
            open.pop();
            for (i, j) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                let (cx, cy) = (2 * x + i, 2 * y + j);
                if let Some(s) = self.size(cam, z + 1, cx, cy) {
                    open.push((s, z + 1, cx, cy));
                }
            }
        }
        open.into_iter()
            .map(|(_, z, x, y)| TileKey::new(z, x, y))
            .collect()
    }

    /// How wide tile `x`, `y` at `z` looks, in dots; `None` when the
    /// ball hides it, it is off screen or all nearer than the seam.
    fn size(&self, cam: &Camera, z: u32, x: i32, y: i32) -> Option<f64> {
        let (mut lo, mut hi) = ([f64::MAX; 2], [f64::MIN; 2]);
        let (mut seen, mut past) = (false, false);
        let k = 4;
        let at = |i: usize| f64::from(i as u32) / f64::from(k as u32);
        let lons: [_; 5] =
            std::array::from_fn(|i| lon_lat(z, f64::from(x) + at(i), 0.0).0.sin_cos());
        let lats: [_; 5] =
            std::array::from_fn(|j| lon_lat(z, 0.0, f64::from(y) + at(j)).1.sin_cos());
        for (sl, cl) in lons {
            for (sp, cp) in lats {
                let q = self.lay([cp * cl, cp * sl, sp]);
                if !self.seen(q) {
                    continue;
                }
                let Some((sx, sy, depth)) = self.screen(cam, q) else {
                    continue;
                };
                seen = true;
                past |= depth >= self.seam;
                for (m, s) in [f64::from(sx), f64::from(sy)].into_iter().enumerate() {
                    lo[m] = lo[m].min(s);
                    hi[m] = hi[m].max(s);
                }
            }
        }
        let off =
            hi[0] < 0.0 || hi[1] < 0.0 || lo[0] > f64::from(cam.w) || lo[1] > f64::from(cam.h);
        (seen && past && !off).then(|| (hi[0] - lo[0]).max(hi[1] - lo[1]))
    }

    /// Step `s` of `steps` from tile point `a` to `b` of `key`, on the
    /// ball.
    fn along(&self, key: &TileKey, a: [f32; 2], b: [f32; 2], s: usize) -> [f64; 3] {
        let t = s as f32 / steps(key, a, b) as f32;
        self.at(key, [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t])
    }

    /// The tile point `p` of `key` on the ball.
    fn at(&self, key: &TileKey, p: [f32; 2]) -> [f64; 3] {
        let (lon, lat) = lon_lat(
            key.z,
            f64::from(key.x) + f64::from(p[0]),
            f64::from(key.y) + f64::from(p[1]),
        );
        self.point(lon, lat)
    }

    /// The ring of tile points laid on the ball in short steps, the hidden
    /// part pushed out to the limb, leaving out points less than a dot on
    /// screen from the last one kept.
    fn ring(&self, cam: &Camera, key: &TileKey, ring: &[Point], out: &mut Vec<[f32; 3]>) {
        out.clear();
        let mut last: Option<(f32, f32)> = None;
        for (i, &(a, ua)) in ring.iter().enumerate() {
            let b = ring[(i + 1) % ring.len()].0;
            for s in 0..steps(key, a, b) {
                let q = if s == 0 {
                    self.lay(ua)
                } else {
                    self.along(key, a, b, s)
                };
                let g = self.ground(self.on_limb(q));
                let d = cam.depth(g[1], g[2]);
                if d >= cam.near() {
                    let (x, y) = cam.screen(g[0], g[1], g[2], d);
                    if last.is_some_and(|(lx, ly)| (x - lx).abs().max((y - ly).abs()) < THIN_DOTS) {
                        continue;
                    }
                    last = Some((x, y));
                } else {
                    last = None;
                }
                out.push(g);
            }
        }
    }

    /// A cap past the tiles' edge at the north pole.
    fn cap(&self, out: &mut Vec<[f32; 3]>) {
        out.clear();
        let lat = TILE_LAT.to_radians();
        for i in 0..180 {
            let lon = f64::from(i) * 2.0_f64.to_radians() - PI;
            out.push(self.ground(self.on_limb(self.point(lon, lat))));
        }
    }

    /// Whether the water `shape` of `key`, rings of tile points taken
    /// even-odd, holds `at`.
    fn holds(&self, key: &TileKey, shape: &[Vec<Point>], at: LonLat) -> bool {
        if at.lat.abs() >= TILE_LAT {
            return false;
        }
        let n = f64::from(1u32 << key.z);
        let t = geo::ll2tile(at.lon, at.lat, key.z);
        let x = ((t.x - f64::from(key.x) + n / 2.0).rem_euclid(n) - n / 2.0) as f32;
        let y = (t.y - f64::from(key.y)) as f32;
        let mut inside = false;
        for r in shape {
            for (i, &(a, _)) in r.iter().enumerate() {
                let b = r[(i + 1) % r.len()].0;
                if (a[1] > y) != (b[1] > y) && x < a[0] + (b[0] - a[0]) * (y - a[1]) / (b[1] - a[1])
                {
                    inside = !inside;
                }
            }
        }
        inside
    }

    /// The edge of the earth laid on the sphere, where `opposite` lies,
    /// the hidden part pushed out to the limb.
    fn edge(&self, out: &mut Vec<[f32; 3]>) {
        out.clear();
        let (s, c) = ((PI - 1e-4) * self.shrink).sin_cos();
        for i in 0..180 {
            let (sl, cl) = (f64::from(i) * 2.0_f64.to_radians()).sin_cos();
            out.push(self.ground(self.on_limb([
                s * cl * self.rho,
                s * sl * self.rho,
                c * self.rho,
            ])));
        }
    }

    /// The limb, where all the ball hides round `behind` is pushed out to.
    fn limb(&self, out: &mut Vec<[f32; 3]>) {
        out.clear();
        let e = dot(self.eye, self.eye).sqrt();
        let n = self.eye.map(|v| v / e);
        let a = if n[0].abs() < 0.9 {
            [1.0, 0.0, 0.0]
        } else {
            [0.0, 1.0, 0.0]
        };
        let an = dot(a, n);
        let u: [f64; 3] = std::array::from_fn(|k| a[k] - an * n[k]);
        let u = u.map(|v| v / dot(u, u).sqrt());
        let v = [
            n[1] * u[2] - n[2] * u[1],
            n[2] * u[0] - n[0] * u[2],
            n[0] * u[1] - n[1] * u[0],
        ];
        let (c, s) = (self.rho / e, (1.0 - (self.rho / e).powi(2)).sqrt());
        for i in 0..180 {
            let (sl, cl) = (f64::from(i) * 2.0_f64.to_radians()).sin_cos();
            out.push(self.ground(std::array::from_fn(|k| {
                self.rho * (c * n[k] + s * (cl * u[k] + sl * v[k]))
            })));
        }
    }

    /// Each column of dots' span of the earth's disk, top and bottom row:
    /// where the rays down the column, which change linearly, meet the
    /// sphere on the side facing the eye.
    pub(super) fn disk(&self, cam: &Camera) -> Vec<(f32, f32)> {
        let h = f64::from(cam.h);
        let o = self.eye;
        let c = dot(o, o) - self.rho * self.rho;
        (0..cam.w as usize)
            .map(|x| {
                let x = x as f32 + 0.5;
                let d0 = cam.ray(x, 0.0).map(f64::from);
                let d1: [f64; 3] = std::array::from_fn(|k| f64::from(cam.ray(x, 1.0)[k]) - d0[k]);
                // Along the column `o·d` is `p + q y`, and the ray grazes
                // the sphere where `(o·d)² - |d|² c`, a quadratic in `y`, is 0.
                let (p, q) = (dot(d0, o), dot(d1, o));
                let (aa, ab, bb) = (dot(d0, d0), dot(d0, d1), dot(d1, d1));
                let (qa, qb, qc) = (q * q - c * bb, 2.0 * (p * q - c * ab), p * p - c * aa);
                let hits = |y: f64| p + q * y < 0.0 && (qa * y + qb) * y + qc >= 0.0;
                let mut cuts = vec![0.0, h];
                let disc = qb * qb - 4.0 * qa * qc;
                if qa.abs() > 1e-12 && disc >= 0.0 {
                    let r = disc.sqrt();
                    cuts.extend([(-qb - r) / (2.0 * qa), (-qb + r) / (2.0 * qa)]);
                } else if qa.abs() <= 1e-12 && qb != 0.0 {
                    cuts.push(-qc / qb);
                }
                if q != 0.0 {
                    cuts.push(-p / q);
                }
                cuts.retain(|y| (0.0..=h).contains(y));
                cuts.sort_by(f64::total_cmp);
                let (mut top, mut bottom) = (None, h);
                for w in cuts.windows(2) {
                    if w[1] > w[0] && hits((w[0] + w[1]) / 2.0) {
                        top.get_or_insert(w[0]);
                        bottom = w[1];
                    }
                }
                match top {
                    Some(t) => (t as f32, bottom as f32),
                    None => (cam.h, cam.h),
                }
            })
            .collect()
    }

    /// The labels of the tiles on the near side of the ball past the
    /// seam, added to `out`.
    pub(super) fn labels<'a>(
        &'a self,
        cam: &Camera,
        at: &Anchor,
        zoom: f64,
        out: &mut Vec<Projected<'a>>,
    ) {
        for (key, t) in &self.tiles {
            for (label, &u) in t.labels.iter().zip(&t.places) {
                if zoom < label.min_zoom {
                    continue;
                }
                let q = self.lay(u);
                if !self.seen(q) {
                    continue;
                }
                let Some((sx, sy, depth)) = self.screen(cam, q) else {
                    continue;
                };
                if depth < self.seam || !cam.on_screen(sx, sy) {
                    continue;
                }
                let s = f64::from(1u32 << (at.z.saturating_sub(key.z)));
                let g = at.ground(
                    (f64::from(key.x) + f64::from(label.p[0])) * s,
                    (f64::from(key.y) + f64::from(label.p[1])) * s,
                );
                out.push(Projected::new(
                    label,
                    depth,
                    [g[0] as f32, g[1] as f32],
                    sx,
                    sy,
                ));
            }
        }
    }
}

/// How many pieces the edge from tile point `a` to `b` of `key` is laid
/// on the ball in.
fn steps(key: &TileKey, a: [f32; 2], b: [f32; 2]) -> usize {
    let deg = 360.0 / f64::from(1u32 << key.z);
    let len = f64::from((b[0] - a[0]).hypot(b[1] - a[1])) * deg;
    (len / STEP_DEG).ceil().clamp(1.0, 64.0) as usize
}

/// The part of the polygon `poly` on the turned ground from `lo` to `hi`
/// metres of depth, on screen in `out`, cut first into `half`.
pub(super) fn clip_depth(
    cam: &Camera,
    poly: &[[f32; 3]],
    (lo, hi): (f32, f32),
    half: &mut Vec<[f32; 3]>,
    out: &mut Vec<Dot>,
) {
    let depth = |p: &[f32; 3]| cam.depth(p[1], p[2]);
    half.clear();
    cut(poly, |p| depth(p) - lo, |p| half.push(p));
    out.clear();
    cut(
        half,
        |p| hi - depth(p),
        |p| {
            let d = depth(&p).clamp(lo, hi);
            let (x, y) = cam.screen(p[0], p[1], p[2], d);
            out.push((x, y, 1.0 / d));
        },
    );
}

/// Hand `out` the part of `poly` where `keep` is 0 or more.
fn cut(poly: &[[f32; 3]], keep: impl Fn(&[f32; 3]) -> f32, mut out: impl FnMut([f32; 3])) {
    let n = poly.len();
    for i in 0..n {
        let (a, b) = (poly[i], poly[(i + 1) % n]);
        let (ka, kb) = (keep(&a), keep(&b));
        if ka >= 0.0 {
            out(a);
        }
        if (ka < 0.0) != (kb < 0.0) {
            let t = ka / (ka - kb);
            out(std::array::from_fn(|k| a[k] + (b[k] - a[k]) * t));
        }
    }
}

impl<O: Out> Painter<O> {
    /// This painter's share of the ball's tiles past the seam: their
    /// water and shores, rivers, the countries' borders,
    /// and the sea round the north pole.
    pub(super) fn draw_globe(&mut self, cam: &Camera, g: &Globe, colors: &Colors) {
        self.rec.set_slot(record::GROUND);
        let span = (g.seam.max(cam.near()), f32::MAX);
        let mut ring = Vec::new();
        let mut rings: Vec<Vec<(f32, f32)>> = Vec::new();
        if self.part.0 == 0 {
            g.cap(&mut ring);
            if self.globe_ring(cam, &ring, span, &mut rings) {
                if g.opposite.lat >= TILE_LAT {
                    g.edge(&mut ring);
                    self.globe_ring(cam, &ring, span, &mut rings);
                }
                if g.behind.is_some_and(|b| b.lat >= TILE_LAT) {
                    g.limb(&mut ring);
                    self.globe_ring(cam, &ring, span, &mut rings);
                }
                self.rec.fill(&rings, None, colors.water, SEA_DENS, 0);
            }
        }
        for i in self.mine(g.tiles.len()) {
            let (key, t) = &g.tiles[i];
            for shape in &t.water {
                rings.clear();
                for r in shape {
                    g.ring(cam, key, r, &mut ring);
                    self.globe_ring(cam, &ring, span, &mut rings);
                }
                if rings.is_empty() {
                    continue;
                }
                if g.holds(key, shape, g.opposite) {
                    g.edge(&mut ring);
                    self.globe_ring(cam, &ring, span, &mut rings);
                }
                if g.behind.is_some_and(|b| g.holds(key, shape, b)) {
                    g.limb(&mut ring);
                    self.globe_ring(cam, &ring, span, &mut rings);
                }
                self.rec.fill(&rings, None, colors.water, SEA_DENS, 0);
            }
        }
        self.rec.set_slot(record::SHORES);
        for i in self.mine(g.tiles.len()) {
            let (key, t) = &g.tiles[i];
            if g.rivers {
                for r in &t.rivers {
                    self.globe_line(cam, g, key, r, false, colors.way(Way::River));
                }
            }
            for r in t.water.iter().flatten() {
                self.globe_line(cam, g, key, r, true, colors.water);
            }
            for r in &t.borders {
                self.globe_line(cam, g, key, r, false, colors.border);
            }
        }
    }

    /// The part of `ring` on the ball past `span` on screen, added to
    /// `rings`; whether it was.
    fn globe_ring(
        &mut self,
        cam: &Camera,
        ring: &[[f32; 3]],
        span: (f32, f32),
        rings: &mut Vec<Vec<(f32, f32)>>,
    ) -> bool {
        clip_depth(cam, ring, span, &mut self.foot, &mut self.cuts);
        let seen = self.cuts.len() >= 3;
        if seen {
            rings.push(self.cuts.iter().map(|&(x, y, _)| (x, y)).collect());
        }
        seen
    }

    /// The seen part past the seam of a ring (`closed`) or line of
    /// `key`'s tile points, leaving out the tile's own edge.
    fn globe_line(
        &mut self,
        cam: &Camera,
        g: &Globe,
        key: &TileKey,
        r: &[Point],
        closed: bool,
        color: Color,
    ) {
        let n = if closed {
            r.len()
        } else {
            r.len().saturating_sub(1)
        };
        let seam = g.seam.max(cam.near());
        let depth = |p: [f32; 3]| cam.depth(p[1], p[2]);
        let screen = |p: [f32; 3]| cam.screen(p[0], p[1], p[2], depth(p));
        for i in 0..n {
            let ((a, ua), (b, ub)) = (r[i], r[(i + 1) % r.len()]);
            let cut = |k: usize| (a[k] <= 0.0 && b[k] <= 0.0) || (a[k] >= 1.0 && b[k] >= 1.0);
            if cut(0) || cut(1) {
                continue;
            }
            let k = steps(key, a, b);
            let mut prev: Option<[f32; 3]> = None;
            for s in 0..=k {
                let q = match s {
                    0 => g.lay(ua),
                    _ if s == k => g.lay(ub),
                    _ => g.along(key, a, b, s),
                };
                let here = g.seen(q).then(|| g.ground(q));
                if let (Some(mut p), Some(mut h)) = (prev, here) {
                    let (dp, dh) = (depth(p), depth(h));
                    if dp >= seam || dh >= seam {
                        let mid = || {
                            std::array::from_fn(|k| p[k] + (h[k] - p[k]) * (seam - dp) / (dh - dp))
                        };
                        if dp < seam {
                            p = mid();
                        } else if dh < seam {
                            h = mid();
                        }
                        self.rec.ground_line(screen(p), screen(h), color);
                    }
                }
                prev = here;
            }
        }
    }
}
