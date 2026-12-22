//! Terrain for the 3D view: each tile's ground is a grid raised to its
//! real elevation (AWS Terrain Tiles), rasterized into a depth buffer
//! that hides what lies behind a ridge. Slopes turned away from the
//! light get dots colored by elevation, and big ridges an outline.
//! In a city with the camera close, or wherever the terrain in sight is
//! flat, the dots thin out so a city reads as it does on flat ground.

use crate::theme::Color;
use std::collections::HashMap;
use std::sync::Arc;

use super::camera::{CORNERS, Camera, Dot, Placement, clip, cross_near, hypot};
use super::cover::UNKNOWN;
use super::fog::Bend;
use super::record::{NO_COVER, Out};
use crate::map::terrain::grid::{Grid, N, light, on_mesh};
use crate::theme::ColorPalette;
use crate::theme::palette::mix;

/// Inverse-depth jump a ridge outline needs.
const RIDGE: f32 = 0.15;
/// Ridge outlines shorter than this many braille dots are dropped.
const RIDGE_MIN_LEN: usize = 16;
/// Metres per ramp color.
const RAMP_STEP: u16 = 100;
/// Where the ramp turns to snow; lit ground above it gets sparse dots too.
pub(super) const SNOW: u16 = 3500;
/// Lighting at which lit snow has lost all its dots.
const SNOW_LIT: u8 = 200;
/// Lighting of flat ground, 0 dark to 255 lit.
pub(super) const FLAT: u8 = 180;
/// Dither density, in eighths, of a slope lit less than each bound.
const DOTS: [(u8, u8); 3] = [(77, 3), (128, 2), (166, 1)];
/// Rise per metre (15 degrees) from which near terrain is steep: as steep
/// as the flight camera looks down, so it may fill the view.
const STEEP: f32 = 0.268;

/// Relief in sight, in metres, from which the dots start to show and at
/// which all of them do, with the camera close (buildings stand) and far.
const RELIEF_CLOSE: (f32, f32) = (900.0, 1800.0);
const RELIEF_FAR: (f32, f32) = (250.0, 800.0);
/// Camera distances, in metres, between close and far.
const DIST: (f32, f32) = (6000.0, 20000.0);
/// Relief in sight, in metres, over which countryside gets its dots at
/// any distance.
const RELIEF_COUNTRY: (f32, f32) = (300.0, 600.0);
/// Ways per tile in sight over which the view turns from countryside
/// to city.
const WAYS_CITY: (f32, f32) = (40.0, 160.0);

/// How much of the slope dots and ridge outlines to keep, 0 to 1.
/// `relief` is the span of elevation in sight, `dist` the camera's
/// distance from the map center, both in metres, and `ways` the mean
/// count of ways on a tile in sight. Close up, a city's hills stay a
/// hint and only mountains keep their dots; from afar, hills show too.
/// Countryside, with few ways, keeps the dots of low mountains close up.
pub(super) fn quiet(relief: f32, dist: f32, ways: f32) -> f32 {
    let t = smooth(dist, DIST);
    let lerp = |a: f32, b: f32| a + (b - a) * t;
    let city = smooth(
        relief,
        (
            lerp(RELIEF_CLOSE.0, RELIEF_FAR.0),
            lerp(RELIEF_CLOSE.1, RELIEF_FAR.1),
        ),
    );
    let country = smooth(relief, RELIEF_COUNTRY) * (1.0 - smooth(ways, WAYS_CITY));
    city.max(country)
}

/// Share of braille cells that keep their dots on lit snow, 0 to 1: all
/// of them where it is lit as little as shaded ground with dots, fewer
/// the more it faces the light, so a snowy massif keeps its relief.
pub(super) fn lit_snow(shade: u8) -> f32 {
    let lo = f32::from(DOTS[DOTS.len() - 1].0);
    ((f32::from(SNOW_LIT) - f32::from(shade)) / (f32::from(SNOW_LIT) - lo)).clamp(0.0, 1.0)
}

fn smooth(x: f32, (lo, hi): (f32, f32)) -> f32 {
    let t = ((x - lo) / (hi - lo)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// The ground under one tile in one frame, as it is drawn: its grid
/// raised from the pivot, flat at the pivot while the grid is on its
/// way, dropped with the earth's curve where it lies (`curve`), and past
/// the near tiles (`far`) meshed coarser.
#[derive(Clone, Copy)]
pub(super) struct TileGround<'a> {
    pub(super) grid: Option<&'a Grid>,
    pub(super) pivot: f32,
    /// `None` leaves the curve out, for the ground's height alone.
    pub(super) curve: Option<Curve<'a>>,
    pub(super) far: Option<FarMesh>,
}

/// Where a tile lies on the turned ground, so each corner of its mesh
/// drops with the earth's curve.
#[derive(Clone, Copy)]
pub(super) struct Curve<'a> {
    cam: &'a Camera,
    place: Placement,
    bend: Bend,
}

impl<'a> Curve<'a> {
    pub(super) fn new(cam: &'a Camera, place: Placement) -> Self {
        Curve {
            cam,
            place,
            bend: cam.bend(),
        }
    }
}

/// How a tile past the near tiles is meshed: `cells` across and down.
#[derive(Clone, Copy)]
pub(super) struct FarMesh {
    pub(super) cells: [usize; 2],
}

impl TileGround<'_> {
    /// Cells across and down the tile is meshed with.
    pub(super) fn cells(&self) -> [usize; 2] {
        self.far.map_or([N, N], |f| f.cells)
    }

    /// Metres the earth's curve drops the ground at `p` (tile units),
    /// not on the mesh's triangles.
    pub(super) fn drop(&self, p: [f32; 2]) -> f32 {
        self.curve.map_or(0.0, |c| {
            let [x, y] = c.place.ground(c.cam, p);
            c.bend.drop(x, y)
        })
    }

    /// Height above the pivot of the ground drawn at `p` (tile units),
    /// leaving out the earth's curve.
    pub(super) fn lift(&self, p: [f32; 2]) -> f32 {
        let h = |g: &Grid| match self.far {
            Some(f) => g.on(f.cells, p),
            None => g.at(p),
        };
        self.grid.map_or(0.0, |g| h(g) - self.pivot)
    }

    /// Height above the pivot of the ground drawn at `p`, on the
    /// triangles the tile is meshed with, the earth's curve and all.
    pub(super) fn z(&self, p: [f32; 2]) -> f32 {
        match (self.curve, self.far) {
            (Some(c), Some(_)) => on_mesh(self.cells(), p, |k, [i, j]| {
                let uv = [i as f32 / N as f32, j as f32 / N as f32];
                self.corner(k, c.place.ground(c.cam, uv))
            }),
            _ => self.lift(p) - self.drop(p),
        }
    }

    /// Where `p` on a tile placed at `place` lies on the turned ground,
    /// at its height.
    pub(super) fn point(&self, cam: &Camera, place: Placement, p: [f32; 2]) -> [f32; 3] {
        let [x, y] = place.ground(cam, p);
        [x, y, self.z_at(place, p, [x, y])]
    }

    /// [`TileGround::z`] at `p` on the tile placed at `place`, which
    /// lies at `turned` on the camera's ground.
    pub(super) fn z_at(&self, place: Placement, p: [f32; 2], [x, y]: [f32; 2]) -> f32 {
        match (self.curve, self.far) {
            (Some(c), None) => {
                debug_assert!(
                    c.place == place,
                    "a tile's ground laid at another placement"
                );
                self.lift(p) - c.bend.drop(x, y)
            }
            _ => self.z(p),
        }
    }

    /// [`TileGround::point`] at a near tile's stop.
    fn at_stop(&self, cam: &Camera, place: Placement, s: &Stop) -> [f32; 3] {
        debug_assert!(self.grid.is_some() && self.far.is_none());
        let [x, y] = place.ground(cam, s.uv);
        let drop = self.curve.map_or(0.0, |c| c.bend.drop(x, y));
        [x, y, s.h - self.pivot - drop]
    }

    /// As [`TileGround::z`] at the grid's corner `k`, which lies at
    /// `turned` on the camera's ground.
    fn corner(&self, k: usize, [x, y]: [f32; 2]) -> f32 {
        let z = self.grid.map_or(0.0, |g| g.h[k] - self.pivot);
        z - self.curve.map_or(0.0, |c| c.bend.drop(x, y))
    }

    /// Elevation in metres at the grid's corner `k`, for its color.
    fn metres(&self, k: usize) -> f32 {
        self.grid.map_or(self.pivot.max(0.0), |g| g.h[k])
    }
}

/// Where the camera turns: the elevation around the map center (tile
/// units), averaged over about a tile so that a pan does not bob the
/// view over every bump, but no lower than the ground at the center, so
/// that the camera does not face the inside of a summit there; an
/// `eye` stands on the ground right under it. `grid` hands out the grid
/// of a tile, if in. `None` until a grid near the center is in.
pub(super) fn pivot(
    center: (f64, f64),
    eye: bool,
    mut grid: impl FnMut(i32, i32) -> Option<Arc<Grid>>,
) -> Option<f32> {
    const SAMPLES: i32 = 4;
    const SIGMA: f64 = 0.4;
    let reach = if eye { 0.0 } else { 0.75 };
    let (mut sum, mut weight) = (0.0, 0.0);
    let mut floor = f32::MIN;
    let mut grids: HashMap<(i32, i32), Option<Arc<Grid>>> = HashMap::new();
    for j in -SAMPLES..=SAMPLES {
        for i in -SAMPLES..=SAMPLES {
            let dx = reach * f64::from(i) / f64::from(SAMPLES);
            let dy = reach * f64::from(j) / f64::from(SAMPLES);
            let (x, y) = (center.0 + dx, center.1 + dy);
            let (tx, ty) = (x.floor() as i32, y.floor() as i32);
            let g = grids.entry((tx, ty)).or_insert_with(|| grid(tx, ty));
            let Some(g) = g else { continue };
            let w = (-(dx * dx + dy * dy) / (2.0 * SIGMA * SIGMA)).exp();
            let p = [(x - f64::from(tx)) as f32, (y - f64::from(ty)) as f32];
            let h = g.at(p);
            if (i, j) == (0, 0) {
                floor = h;
            }
            sum += f64::from(h) * w;
            weight += w;
        }
    }
    (weight > 0.0).then(|| ((sum / weight) as f32).max(floor))
}

/// The terrain's colors: one per `RAMP_STEP` metres from the sea up, and
/// the ridge outline.
pub(super) struct Colors {
    ramp: Vec<Color>,
    pub(super) ridge: Color,
}

impl Colors {
    pub(super) fn new(p: &ColorPalette) -> Self {
        let stops = [
            (0.0, p.terrain_low),
            (700.0, mix(p.terrain_low, p.terrain_mid, 0.5)),
            (1300.0, p.terrain_mid),
            (2000.0, p.terrain_high),
            (3100.0, p.terrain_rock),
            (f32::from(SNOW), p.terrain_snow),
        ];
        let ramp = (0..=SNOW / RAMP_STEP)
            .map(|i| {
                let m = f32::from(i * RAMP_STEP);
                let k = stops.iter().rposition(|s| s.0 <= m).unwrap_or(0);
                match stops.get(k + 1) {
                    Some(&(m1, c1)) => {
                        let (m0, c0) = stops[k];
                        mix(c0, c1, (m - m0) / (m1 - m0))
                    }
                    None => stops[k].1,
                }
            })
            .collect();
        Colors {
            ramp,
            ridge: p.terrain_ridge,
        }
    }

    pub(super) fn at(&self, metres: u16) -> Color {
        self.ramp[usize::from(metres / RAMP_STEP).min(self.ramp.len() - 1)]
    }
}

/// Dither density of a dot by its lighting and elevation; lit snow gets
/// dots only with `snow`.
pub(super) fn dots(shade: u8, metres: u16, snow: bool) -> u8 {
    match DOTS.iter().find(|&&(below, _)| shade < below) {
        Some(&(_, d)) => d,
        None if snow && metres >= SNOW => 1,
        None => 0,
    }
}

/// Which depth jumps get an outline.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Ridges {
    /// Inverse-depth jump an outline needs.
    pub(super) jump: f32,
    /// Outlines of fewer connected dots are dropped.
    pub(super) min_len: usize,
    /// So are outlines spanning less elevation, in metres.
    pub(super) relief: f32,
}

/// The ridge outline on far terrain: there at any quiet factor, since a
/// city's quiet holds only for what is close. A plain's or the sea's
/// horizon spans little elevation and gets none.
pub(super) const FAR_RIDGES: Ridges = Ridges {
    jump: 0.06,
    min_len: RIDGE_MIN_LEN,
    relief: 200.0,
};

/// The ridge outline for a quiet factor, or `None` when only a hint of
/// terrain is left.
pub(super) fn ridges(quiet: f32) -> Option<Ridges> {
    (quiet >= 0.5).then(|| Ridges {
        jump: RIDGE,
        min_len: (RIDGE_MIN_LEN as f32 / quiet).round() as usize,
        relief: 0.0,
    })
}

/// A point on the turned ground on screen, or `None` before the near
/// plane.
fn project(cam: &Camera, [x, y, z]: [f32; 3]) -> Option<Dot> {
    let (sx, sy, d) = cam.project(x, y, z, f32::MAX)?;
    Some((sx, sy, 1.0 / d))
}

/// A corner of a terrain triangle: screen x, y and inverse depth, its
/// elevation in metres and where it is on its tile.
#[derive(Clone, Copy)]
pub(super) struct Corner {
    pub(super) p: (f32, f32, f32),
    pub(super) metres: f32,
    pub(super) uv: [f32; 2],
}

/// Record one tile's ground for the layers' terrain buffers, `cover` the
/// place of its patch of land cover in the frame's. Far terrain hangs a
/// skirt from its edges, so the cracks toward coarser or finer
/// neighbours stay shut.
pub(super) fn mesh(
    cam: &Camera,
    place: Placement,
    ground: TileGround<'_>,
    cover: u32,
    rec: &mut impl Out,
    pts: &mut Vec<Option<Dot>>,
) {
    let cells = ground.cells();
    let mesh = Mesh::new(cells);
    pts.clear();
    for j in 0..=mesh.v {
        for i in 0..=mesh.u {
            let [x, y] = place.ground(cam, mesh.uv(i, j));
            pts.push(project(cam, [x, y, ground.corner(mesh.k(i, j), [x, y])]));
        }
    }
    let g = ground.grid;
    let cell = [place.scale / mesh.u as f32, place.scale / mesh.v as f32];
    let lit = g.filter(|_| cells == [N, N]).map(|g| g.lit(cell[0]));
    let none = if ground.far.is_some() { UNKNOWN } else { 0 };
    let row = mesh.u + 1;
    for j in 0..mesh.v {
        for i in 0..mesh.u {
            let q = j * row + i;
            let k = [
                mesh.k(i, j),
                mesh.k(i + 1, j),
                mesh.k(i, j + 1),
                mesh.k(i + 1, j + 1),
            ];
            let (Some(a), Some(b), Some(c), Some(d)) =
                (pts[q], pts[q + 1], pts[q + row], pts[q + row + 1])
            else {
                if cam.eye {
                    let shade = g.map_or(FLAT, |g| light(k.map(|k| g.h[k]), cell));
                    let corner = |i: usize, j: usize, k: usize| {
                        let uv = mesh.uv(i, j);
                        let [x, y] = place.ground(cam, uv);
                        ([x, y, ground.corner(k, [x, y])], ground.metres(k), uv)
                    };
                    let (ca, cb, cc, cd) = (
                        corner(i, j, k[0]),
                        corner(i + 1, j, k[1]),
                        corner(i, j + 1, k[2]),
                        corner(i + 1, j + 1, k[3]),
                    );
                    for t in [[ca, cb, cc], [cb, cd, cc]] {
                        clipped_tri(cam, t, |tri| rec.tri(tri, shade, false, cover, none));
                    }
                }
                continue;
            };
            let shade = match (g, &lit) {
                (_, Some(lit)) => lit[j * N + i],
                (Some(g), None) => light(k.map(|k| g.h[k]), cell),
                (None, None) => FLAT,
            };
            let steep = ground.far.is_none() && g.is_some_and(|g| steep(k.map(|k| g.h[k]), cell));
            let corner = |p, k: usize, i: usize, j: usize| Corner {
                p,
                metres: ground.metres(k),
                uv: mesh.uv(i, j),
            };
            let (ca, cb, cc, cd) = (
                corner(a, k[0], i, j),
                corner(b, k[1], i + 1, j),
                corner(c, k[2], i, j + 1),
                corner(d, k[3], i + 1, j + 1),
            );
            rec.tri([ca, cb, cc], shade, steep, cover, none);
            rec.tri([cb, cd, cc], shade, steep, cover, none);
        }
    }
    if ground.far.is_some() {
        skirt(cam, place, ground, rec, pts, mesh);
    }
}

/// A triangle on the turned ground, each corner with its elevation and
/// place on the tile, cut at the near plane and handed to `out` as
/// triangles on screen.
fn clipped_tri(cam: &Camera, t: [([f32; 3], f32, [f32; 2]); 3], mut out: impl FnMut([Corner; 3])) {
    let near = cam.near();
    let depth = |p: [f32; 3]| cam.depth(p[1], p[2]);
    let mut poly: Vec<Corner> = Vec::with_capacity(4);
    for i in 0..3 {
        let (a, b) = (t[i], t[(i + 1) % 3]);
        let (da, db) = (depth(a.0), depth(b.0));
        if da >= near {
            let (x, y) = cam.screen(a.0[0], a.0[1], a.0[2], da);
            poly.push(Corner {
                p: (x, y, 1.0 / da),
                metres: a.1,
                uv: a.2,
            });
        }
        if (da < near) != (db < near) {
            let s = (near - da) / (db - da);
            let at = |u: f32, v: f32| u + (v - u) * s;
            let p: [f32; 3] = std::array::from_fn(|k| at(a.0[k], b.0[k]));
            let (x, y) = cam.screen(p[0], p[1], p[2], near);
            poly.push(Corner {
                p: (x, y, 1.0 / near),
                metres: at(a.1, b.1),
                uv: [at(a.2[0], b.2[0]), at(a.2[1], b.2[1])],
            });
        }
    }
    for i in 1..poly.len().saturating_sub(1) {
        out([poly[0], poly[i], poly[i + 1]]);
    }
}

/// Whether a cell `[east, south]` metres long whose corners stand
/// `[nw, ne, sw, se]` metres high rises `STEEP` or more.
fn steep([nw, ne, sw, se]: [f32; 4], [east, south]: [f32; 2]) -> bool {
    let dx = (ne + se - nw - sw) / (2.0 * east);
    let dy = (sw + se - nw - ne) / (2.0 * south);
    dx * dx + dy * dy >= STEEP * STEEP
}

/// Which grid corners a tile is meshed with: `u` cells across, `v` down,
/// each a power of two up to `N`.
#[derive(Clone, Copy)]
struct Mesh {
    u: usize,
    v: usize,
}

impl Mesh {
    fn new([u, v]: [usize; 2]) -> Self {
        Mesh { u, v }
    }

    /// Index in the grid of the mesh's corner `i` across, `j` down.
    fn k(&self, i: usize, j: usize) -> usize {
        j * (N / self.v) * (N + 1) + i * (N / self.u)
    }

    /// Where the mesh's corner `i` across, `j` down lies on the tile.
    fn uv(&self, i: usize, j: usize) -> [f32; 2] {
        [
            (i * (N / self.u)) as f32 / N as f32,
            (j * (N / self.v)) as f32 / N as f32,
        ]
    }
}

/// Least dots across a far tile's cell on screen.
const CELL_DOTS: f32 = 4.0;

/// Cells across and down that a far tile is meshed with: as few as keep
/// each cell `CELL_DOTS` long on screen along the tile's edges and up
/// its relief, a power of two up to `N`.
pub(super) fn cells(
    cam: &Camera,
    place: Placement,
    g: &Grid,
    pivot: f32,
    bend: Bend,
) -> [usize; 2] {
    let mut p = [[(0.0, 0.0); 2]; 4];
    for (c, p) in CORNERS.into_iter().zip(&mut p) {
        let [x, y] = place.ground(cam, c);
        let drop = bend.drop(x, y);
        for (h, p) in [g.lo, g.hi].into_iter().zip(p) {
            let Some((sx, sy, _)) = project(cam, [x, y, h - pivot - drop]) else {
                return [N, N];
            };
            *p = (sx, sy);
        }
    }
    let len = |a: usize, b: usize| {
        let (pa, pb) = (p[a][0], p[b][0]);
        ((pa.0 - pb.0).powi(2) + (pa.1 - pb.1).powi(2)).sqrt()
    };
    let relief = p
        .iter()
        .map(|[lo, hi]| (hi.1 - lo.1).abs())
        .fold(0.0, f32::max);
    let n = |l: f32| {
        ((l.max(relief) / CELL_DOTS).ceil() as usize)
            .next_power_of_two()
            .min(N)
    };
    [n(len(0, 1).max(len(3, 2))), n(len(0, 3).max(len(1, 2)))]
}

/// Walls hanging one cell deep from the edges of a far tile.
fn skirt(
    cam: &Camera,
    place: Placement,
    ground: TileGround<'_>,
    rec: &mut impl Out,
    pts: &[Option<Dot>],
    mesh: Mesh,
) {
    let deep = place.scale / mesh.u.min(mesh.v) as f32;
    let foot = |i: usize, j: usize| {
        let uv = mesh.uv(i, j);
        let [x, y] = place.ground(cam, uv);
        let k = mesh.k(i, j);
        let p = project(cam, [x, y, ground.corner(k, [x, y]) - deep])?;
        Some(Corner {
            p,
            metres: ground.metres(k),
            uv,
        })
    };
    let top = |i: usize, j: usize| {
        pts[j * (mesh.u + 1) + i].map(|p| Corner {
            p,
            metres: ground.metres(mesh.k(i, j)),
            uv: mesh.uv(i, j),
        })
    };
    let (u, v) = (mesh.u, mesh.v);
    // North, south, west and east edges: corner `s` along each, and how many cells long.
    let edge = |e: usize, s: usize| match e {
        0 => (s, 0),
        1 => (s, v),
        2 => (0, s),
        _ => (u, s),
    };
    for e in 0..4 {
        for s in 0..if e < 2 { u } else { v } {
            let ((i0, j0), (i1, j1)) = (edge(e, s), edge(e, s + 1));
            let (Some(a), Some(b), Some(c), Some(d)) =
                (top(i0, j0), top(i1, j1), foot(i0, j0), foot(i1, j1))
            else {
                continue;
            };
            rec.tri([a, b, c], FLAT, false, NO_COVER, UNKNOWN);
            rec.tri([b, d, c], FLAT, false, NO_COVER, UNKNOWN);
        }
    }
}

/// A segment on the turned ground clipped to the near plane, as its ends
/// on screen; `None` when all of it lies behind or past `end` camera
/// distances.
pub(super) fn reach(cam: &Camera, p: [f32; 3], q: [f32; 3], end: f32) -> Option<(Dot, Dot)> {
    let (dp, dq) = (cam.depth(p[1], p[2]), cam.depth(q[1], q[2]));
    if dp.min(dq) > cam.dist * end {
        return None;
    }
    clip(cam, p, q)
}

/// A piece of a segment on the turned ground.
pub(super) type Piece = ([f32; 3], [f32; 3]);

/// Longest piece of a line on flat ground kept straight on the curved
/// earth: the curve sags under a metre between its ends.
pub(super) const CURVE_STEP_M: f32 = 7_500.0;

/// Height above the pivot of flat ground at `p` (tile units): lowered
/// by the earth's curve.
pub(super) fn flat_z(cam: &Camera, place: Placement, p: [f32; 2]) -> f32 {
    let [x, y] = place.ground(cam, p);
    -cam.bend().drop(x, y)
}

/// Height above the pivot of `p` (tile units) on a tile placed at
/// `place`, which lies at `turned` on the camera's ground: on `lift`'s
/// ground, else flat ground lowered by the earth's curve.
pub(super) fn z_at(
    cam: &Camera,
    place: Placement,
    lift: Option<TileGround<'_>>,
    p: [f32; 2],
    turned: [f32; 2],
) -> f32 {
    match lift {
        Some(g) => g.z_at(place, p, turned),
        None => -cam.bend().drop(turned[0], turned[1]),
    }
}

/// The segment from `a` to `b` (tile units) on flat ground, in pieces
/// that follow the earth's curve.
pub(super) fn bent(
    cam: &Camera,
    place: Placement,
    a: [f32; 2],
    b: [f32; 2],
) -> impl Iterator<Item = Piece> {
    let [pa, pb] = [a, b].map(|p| place.ground(cam, p));
    let k = (hypot(pb[0] - pa[0], pb[1] - pa[1]) / CURVE_STEP_M)
        .ceil()
        .clamp(1.0, 64.0) as usize;
    let bend = cam.bend();
    let at = move |i: usize| {
        let t = i as f32 / k as f32;
        let (x, y) = (pa[0] + (pb[0] - pa[0]) * t, pa[1] + (pb[1] - pa[1]) * t);
        [x, y, -bend.drop(x, y)]
    };
    (0..k).map(move |i| (at(i), at(i + 1)))
}

/// A segment on the turned ground cut where its depth crosses `end`
/// camera distances: the part up to it and the part past it.
pub(super) fn split(
    cam: &Camera,
    p: [f32; 3],
    q: [f32; 3],
    end: f32,
) -> (Option<Piece>, Option<Piece>) {
    let e = cam.dist * end;
    let (dp, dq) = (cam.depth(p[1], p[2]), cam.depth(q[1], q[2]));
    match (dp <= e, dq <= e) {
        (true, true) => (Some((p, q)), None),
        (false, false) => (None, Some((p, q))),
        (true, false) => {
            let m = cross_near(p, q, dp, dq, e);
            (Some((p, m)), Some((m, q)))
        }
        (false, true) => {
            let m = cross_near(p, q, dp, dq, e);
            (Some((m, q)), Some((p, m)))
        }
    }
}

/// The part of the segment from `a` to `b` (tile units) that lies on the
/// tile, or `None`.
pub(super) fn on_tile(a: [f32; 2], b: [f32; 2]) -> Option<([f32; 2], [f32; 2])> {
    let (mut t0, mut t1) = (0.0_f32, 1.0_f32);
    for k in 0..2 {
        let d = b[k] - a[k];
        if d == 0.0 {
            if !(0.0..=1.0).contains(&a[k]) {
                return None;
            }
            continue;
        }
        let (u, v) = (-a[k] / d, (1.0 - a[k]) / d);
        t0 = t0.max(u.min(v));
        t1 = t1.min(u.max(v));
    }
    if t0 >= t1 {
        return None;
    }
    let at = |t: f32| [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t];
    Some((at(t0), at(t1)))
}

/// The segment from `a` to `b` (tile units) of a tile placed at `place`,
/// cut into pieces that lie on its ground as drawn, each piece's ends on
/// the turned ground.
pub(super) fn pieces<'a>(
    cam: &'a Camera,
    place: Placement,
    ground: TileGround<'a>,
    a: [f32; 2],
    b: [f32; 2],
) -> impl Iterator<Item = ([f32; 3], [f32; 3])> + 'a {
    let at = move |t: f32| {
        ground.point(
            cam,
            place,
            [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t],
        )
    };
    let mut stops = Vec::new();
    grid_stops(a, b, ground.cells(), &mut stops);
    let mut from = at(0.0);
    stops.into_iter().map(move |t| {
        let to = at(t);
        (std::mem::replace(&mut from, to), to)
    })
}

/// A point where [`pieces`] cuts a segment of a near tile, in tile
/// units, and the height of the tile's grid there: what of a piece does
/// not hang on the camera.
#[derive(Clone, Copy)]
pub(super) struct Stop {
    uv: [f32; 2],
    h: f32,
}

/// Push onto `out` the stops [`pieces`] cuts the segment from `a` to
/// `b` (tile units) at on a near tile's `grid`, its start first;
/// `scratch` holds where along it.
pub(super) fn stops(
    grid: &Grid,
    a: [f32; 2],
    b: [f32; 2],
    scratch: &mut Vec<f32>,
    out: &mut Vec<Stop>,
) {
    let at = |t: f32| {
        let uv = [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t];
        Stop { uv, h: grid.at(uv) }
    };
    grid_stops(a, b, [N, N], scratch);
    out.push(at(0.0));
    out.extend(scratch.iter().map(|&t| at(t)));
}

/// [`pieces`] of a near tile's segment from its `stops`, read from the
/// grid of its `ground`.
pub(super) fn laid<'a>(
    cam: &'a Camera,
    place: Placement,
    ground: TileGround<'a>,
    stops: &'a [Stop],
) -> impl Iterator<Item = Piece> + 'a {
    let mut points = stops.iter().map(move |s| ground.at_stop(cam, place, s));
    let mut from = points.next().unwrap_or_default();
    points.map(move |to| (std::mem::replace(&mut from, to), to))
}

/// Where along the segment from `a` to `b`, from 0 to 1, the ground
/// under it is read so it follows the ground meshed with `cells` across
/// and down: every crossing of a cell's edge or of the diagonal that
/// splits it, in order, and 1.
pub(super) fn grid_stops(a: [f32; 2], b: [f32; 2], [cu, cv]: [usize; 2], out: &mut Vec<f32>) {
    out.clear();
    out.push(1.0);
    let (nu, nv) = (cu as f32, cv as f32);
    let lines = [
        (a[0] * nu, b[0] * nu),
        (a[1] * nv, b[1] * nv),
        (a[0] * nu + a[1] * nv, b[0] * nu + b[1] * nv),
    ];
    for (p, q) in lines {
        let (lo, hi) = (p.min(q), p.max(q));
        let mut line = lo.floor() + 1.0;
        while line < hi {
            out.push((line - p) / (q - p));
            line += 1.0;
        }
    }
    out.sort_unstable_by(f32::total_cmp);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::Indexed;
    use crate::theme::{BRIGHT, DARK};

    #[test]
    fn a_segment_is_split_where_its_depth_crosses_the_end() {
        let view = crate::map::View3d {
            pitch: 60.0,
            ..crate::map::View3d::default()
        };
        let cam = Camera::new(35.0, 15.0, view, 200, 60, 15);
        let e = cam.dist * cam.near_end;
        let (p, q) = ([0.0, 0.0, 0.0], [10.0, 3.0 * e, 50.0]);
        let (Some((a, m)), Some((m2, b))) = split(&cam, p, q, cam.near_end) else {
            panic!("both parts");
        };
        assert_eq!((a, m, b), (p, m2, q));
        assert!((cam.depth(m[1], m[2]) - e).abs() < e * 1e-4);
        let (Some((m, a)), Some((b, m2))) = split(&cam, q, p, cam.near_end) else {
            panic!("both parts, walked back");
        };
        assert_eq!((a, m, b), (p, m2, q));
        assert!(split(&cam, p, p, cam.near_end).1.is_none());
        assert!(split(&cam, q, q, cam.near_end).0.is_none());
    }

    #[test]
    fn a_wall_reads_the_ground_where_it_crosses_a_cell_or_its_diagonal() {
        let n = N as f32;
        let (a, b) = ([0.2 / n, 0.5 / n], [1.6 / n, 0.5 / n]);
        let mut stops = Vec::new();
        grid_stops(a, b, [N, N], &mut stops);
        let at = |u: f32| (u - 0.2) / 1.4;
        for t in [at(0.5), at(1.0), at(1.5), 1.0] {
            assert!(stops.iter().any(|s| (s - t).abs() < 1e-5), "{t}: {stops:?}");
        }
        assert!(stops.is_sorted() && stops[0] > 0.0);
    }

    /// The terrain triangles a tile is meshed into, on screen.
    #[derive(Default)]
    struct Tris(Vec<[Corner; 3]>);

    impl Out for Tris {
        fn set_slot(&mut self, _: usize) {}
        fn tri(&mut self, k: [Corner; 3], _: u8, _: bool, _: u32, _: u8) {
            self.0.push(k);
        }
        fn terrain_line(&mut self, _: Dot, _: Dot, _: Color) {}
        fn ground_line(&mut self, _: (f32, f32), _: (f32, f32), _: Color) {}
        fn fill(&mut self, _: &[Vec<(f32, f32)>], _: Option<[f32; 3]>, _: Color, _: u8, _: u32) {}
        fn fill_on_terrain(&mut self, _: &[Vec<(f32, f32)>], _: [f32; 3], _: Color, _: u8) {}
        fn road(
            &mut self,
            _: usize,
            _: super::super::record::Segment,
            _: super::super::fog::Fog,
            _: f32,
        ) {
        }
        fn edge(&mut self, _: usize, _: super::super::record::Edge) {}
    }

    /// Inverse depth of the triangle drawn at `uv` on the tile, at
    /// screen point `s`: `None` where no triangle drawn there covers it.
    fn drawn(tris: &Tris, uv: [f32; 2], s: (f32, f32)) -> Option<f32> {
        tris.0.iter().find_map(|[a, b, c]| {
            let (ax, ay) = (a.p.0, a.p.1);
            let det = (b.p.0 - ax) * (c.p.1 - ay) - (c.p.0 - ax) * (b.p.1 - ay);
            let wb = ((s.0 - ax) * (c.p.1 - ay) - (c.p.0 - ax) * (s.1 - ay)) / det;
            let wc = ((b.p.0 - ax) * (s.1 - ay) - (s.0 - ax) * (b.p.1 - ay)) / det;
            let wa = 1.0 - wb - wc;
            let at = |f: fn(&Corner) -> f32| wa * f(a) + wb * f(b) + wc * f(c);
            let inv = at(|k| k.p.2);
            // Perspective-correct: a place on the tile goes as it over depth.
            let u = at(|k| k.uv[0] * k.p.2) / inv;
            let v = at(|k| k.uv[1] * k.p.2) / inv;
            let on = [wa, wb, wc].iter().all(|&w| w > -1e-4)
                && (u - uv[0]).abs() < 1e-3
                && (v - uv[1]).abs() < 1e-3;
            on.then_some(inv)
        })
    }

    #[test]
    fn far_ground_is_read_on_the_triangles_it_is_drawn_with() {
        let cam = super::super::tests::camera(200, 120);
        // A tile of bumps 8 km across, 20 km ahead, meshed coarse.
        let place = Placement::square(-4000.0, 20_000.0, 8000.0);
        let grid = Grid::from_fn(|[u, v]| {
            300.0 + 250.0 * (u * 17.0).sin() * (v * 13.0).cos() + 200.0 * (u * 41.0 + v).sin()
        });
        let ground = TileGround {
            grid: Some(&grid),
            pivot: 40.0,
            curve: Some(Curve::new(&cam, place)),
            far: Some(FarMesh { cells: [4, 2] }),
        };
        let mut tris = Tris::default();
        mesh(&cam, place, ground, 0, &mut tris, &mut Vec::new());
        let (mut on, mut off) = (0, 0.0_f32);
        for j in 0..20 {
            for i in 0..20 {
                let uv = [(i as f32 + 0.5) / 20.0, (j as f32 + 0.5) / 20.0];
                let [x, y, z] = ground.point(&cam, place, uv);
                let (sx, sy, d) = cam.project(x, y, z, f32::MAX).expect("in front");
                let inv = drawn(&tris, uv, (sx, sy)).expect("drawn");
                assert!((inv * d - 1.0).abs() < 1e-4, "{uv:?}: {}", inv * d);
                on += 1;
                // The grid's own triangles stray from the coarse mesh.
                let bend = cam.bend();
                let fine = grid.at(uv) - 40.0 - bend.drop(x, y);
                let (_, fy, _) = cam.project(x, y, fine, f32::MAX).expect("in front");
                off = off.max((fy - sy).abs());
            }
        }
        assert_eq!(on, 400);
        assert!(off > 1.0, "{off}");
    }

    #[test]
    fn on_tile_keeps_the_part_of_a_segment_on_the_tile() {
        assert_eq!(
            on_tile([-1.0, 0.5], [2.0, 0.5]),
            Some(([0.0, 0.5], [1.0, 0.5]))
        );
        assert_eq!(
            on_tile([0.25, 0.25], [0.75, 0.75]),
            Some(([0.25, 0.25], [0.75, 0.75]))
        );
        assert_eq!(on_tile([1.5, 0.0], [1.5, 1.0]), None);
        assert_eq!(on_tile([-1.0, 2.0], [2.0, 2.5]), None);
        // Neighbours share the cut, so the halves meet without overlap.
        let (_, end) = on_tile([0.5, 0.5], [1.5, 0.5]).unwrap();
        let (start, _) = on_tile([-0.5, 0.5], [0.5, 0.5]).unwrap();
        assert_eq!((end[0], start[0] + 1.0), (1.0, 1.0));
    }

    #[test]
    fn pivot_averages_around_the_center_and_waits_for_grids() {
        let flat = Arc::new(Grid::from_fn(|_| 500.0));
        let p = pivot((3.5, 3.5), false, |_, _| Some(flat.clone())).expect("pivot");
        assert!((p - 500.0).abs() < 1e-3, "{p}");
        assert_eq!(pivot((3.5, 3.5), false, |_, _| None), None);
        // A pit under the very center barely moves it, nor does a
        // spike beside the center.
        let pit = Arc::new(Grid::from_fn(|[u, v]| {
            if (u - 0.5).abs() < 0.04 && (v - 0.5).abs() < 0.04 {
                -2000.0
            } else {
                500.0
            }
        }));
        let p = pivot((3.5, 3.5), false, |_, _| Some(pit.clone())).expect("pivot");
        assert!(p > 200.0, "{p}");
        let spike = Arc::new(Grid::from_fn(|[u, v]| {
            if (u - 0.7).abs() < 0.04 && (v - 0.5).abs() < 0.04 {
                3000.0
            } else {
                500.0
            }
        }));
        let p = pivot((3.5, 3.5), false, |_, _| Some(spike.clone())).expect("pivot");
        assert!(p < 800.0, "{p}");
    }

    #[test]
    fn the_pivot_stands_on_a_summit_at_the_center() {
        let spike = Arc::new(Grid::from_fn(|[u, v]| {
            if (u - 0.5).abs() < 0.04 && (v - 0.5).abs() < 0.04 {
                3000.0
            } else {
                500.0
            }
        }));
        let p = pivot((3.5, 3.5), false, |_, _| Some(spike.clone())).expect("pivot");
        assert!((p - 3000.0).abs() < 1e-3, "{p}");
    }

    #[test]
    fn the_pivot_does_not_jump_across_a_peak() {
        // 3000 m over 0.2 tiles: the ground climbs 75 m per step.
        let peak = Arc::new(Grid::from_fn(|[u, v]| {
            500.0 + 3000.0 * (1.0 - (u - 0.5).hypot(v - 0.5) / 0.2).max(0.0)
        }));
        let at = |cx: f64| pivot((cx, 3.5), false, |_, _| Some(peak.clone())).expect("pivot");
        let pivots: Vec<f32> = (0..=200).map(|i| at(2.5 + f64::from(i) / 200.0)).collect();
        let top = pivots.iter().copied().fold(f32::MIN, f32::max);
        assert!((top - 3500.0).abs() < 1.0, "{top}");
        for w in pivots.windows(2) {
            assert!((w[1] - w[0]).abs() < 80.0, "{pivots:?}");
        }
    }

    #[test]
    fn pivot_moves_smoothly_across_a_slope() {
        let slope = |x: i32| Arc::new(Grid::from_fn(move |[u, _]| 1000.0 * (x as f32 + u)));
        let at = |cx: f64| pivot((cx, 0.5), false, |x, _| Some(slope(x))).expect("pivot");
        let (a, b) = (at(2.50), at(2.55));
        assert!((b - a - 50.0).abs() < 5.0, "{a} {b}");
    }

    #[test]
    fn quiet_keeps_mountains_and_hushes_flat_or_close_views() {
        // Measured (relief, camera distance, ways per tile).
        // Matterhorn from Zermatt z13.5, Fuji north z13.5, Grand Canyon z12.5.
        assert!(quiet(2778.0, 6345.0, 36.0) > 0.99);
        assert!(quiet(3176.0, 7442.0, 25.0) > 0.99);
        assert!(quiet(2084.0, 14764.0, 11.0) > 0.99);
        // Kumano z12–z14 and Shingu z14 in Kii, Hakone z13–z14.
        assert!(quiet(1428.0, 21481.0, 61.0) > 0.99);
        assert!(quiet(926.0, 10740.0, 38.0) > 0.99);
        assert!(quiet(909.0, 5370.0, 14.0) > 0.99);
        assert!(quiet(672.0, 5372.0, 23.0) > 0.99);
        assert!(quiet(1376.0, 10552.0, 85.0) > 0.8);
        assert!(quiet(1100.0, 5276.0, 30.0) > 0.99);
        // SF z14, Shinjuku z14 and z15: quiet. Kobe z14: a hint; z13 as before.
        assert_eq!(quiet(271.0, 5106.0, 355.0), 0.0);
        assert_eq!(quiet(69.0, 5246.0, 364.0), 0.0);
        assert_eq!(quiet(66.0, 2623.0, 388.0), 0.0);
        let kobe = quiet(797.0, 5311.0, 130.0);
        assert!(kobe < 0.25, "{kobe}");
        assert!(quiet(897.0, 10623.0, 199.0) < 0.3);
        // Hills seen from afar, even in a city.
        assert!(quiet(700.0, 30000.0, 400.0) > 0.8);
        for ways in [0.0, 100.0, 400.0] {
            let mut last = 0.0;
            for relief in (0..3000).step_by(100) {
                let q = quiet(relief as f32, 8000.0, ways);
                assert!(q >= last, "{relief}");
                last = q;
            }
            let mut last = 0.0;
            for dist in (0..30_000).step_by(500) {
                let q = quiet(1000.0, dist as f32, ways);
                assert!(q >= last, "{dist}");
                last = q;
            }
        }
        let mut last = 1.0;
        for ways in (0..500).step_by(10) {
            let q = quiet(800.0, 5000.0, ways as f32);
            assert!(q <= last, "{ways}");
            last = q;
        }
    }

    #[test]
    fn slopes_away_from_the_light_get_more_dots() {
        assert_eq!(dots(FLAT, 500, true), 0);
        assert_eq!(dots(FLAT, 3600, true), 1, "lit snow still shows");
        assert_eq!(dots(FLAT, 3600, false), 0);
        assert_eq!(dots(40, 3600, false), dots(40, 3600, true));
        assert!(dots(40, 500, true) > dots(100, 500, true));
        assert!(dots(100, 500, true) > dots(150, 500, true));
    }

    #[test]
    fn lit_snow_keeps_fewer_dots_the_more_it_faces_the_light() {
        assert_eq!(
            lit_snow(DOTS[DOTS.len() - 1].0),
            1.0,
            "meets the shaded ground's dots"
        );
        assert_eq!(lit_snow(SNOW_LIT), 0.0);
        assert_eq!(lit_snow(255), 0.0);
        assert!(
            (0.4..0.75).contains(&lit_snow(FLAT)),
            "flat snow keeps about half"
        );
        for s in DOTS[DOTS.len() - 1].0..255 {
            assert!(lit_snow(s + 1) <= lit_snow(s), "{s}");
        }
    }

    #[test]
    fn ridges_need_a_loud_terrain_and_get_longer_as_it_quiets() {
        let full = ridges(1.0).expect("ridges");
        assert_eq!(
            (full.jump, full.min_len, full.relief),
            (RIDGE, RIDGE_MIN_LEN, 0.0)
        );
        assert_eq!(ridges(0.3), None);
        assert!(ridges(0.6).expect("ridges").min_len > RIDGE_MIN_LEN);
    }

    #[test]
    fn ramp_climbs_from_low_to_snow_in_both_styles() {
        for p in [DARK, BRIGHT] {
            let c = Colors::new(&p);
            assert_eq!(c.at(0), p.terrain_low);
            assert_eq!(c.at(1300), p.terrain_mid);
            assert_eq!(c.at(2000), p.terrain_high);
            assert_eq!(c.at(3100), p.terrain_rock);
            assert_eq!(c.at(3500), p.terrain_snow);
            assert_eq!(c.at(8000), p.terrain_snow);
            assert_eq!(c.ridge, p.terrain_ridge);
        }
    }

    #[test]
    fn the_users_colors_paint_the_terrain() {
        let p = ColorPalette {
            terrain_snow: Indexed(9),
            terrain_ridge: Indexed(10),
            ..DARK
        };
        let c = Colors::new(&p);
        assert_eq!((c.at(4000), c.ridge), (Indexed(9), Indexed(10)));
    }

    #[test]
    fn a_24_bit_ramp_shades_in_24_bit() {
        let p = ColorPalette {
            terrain_low: Color::Rgb([0, 100, 0]),
            terrain_mid: Color::Rgb([200, 100, 0]),
            ..DARK
        };
        let c = Colors::new(&p);
        assert_eq!(c.at(0), Color::Rgb([0, 100, 0]));
        assert_eq!(c.at(700), Color::Rgb([100, 100, 0]));
        assert_eq!(c.at(1300), Color::Rgb([200, 100, 0]));
    }
}
