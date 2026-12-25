//! Trees standing in the near woods: cones on a lattice fixed to the
//! earth, so each stands in the same place from any tile and any frame,
//! thinning out with distance into the woods' dots beyond.

use super::Painter;
use super::camera::Camera;
use super::cover::{Cover, WOOD};
use super::look::Colors;
use super::record::{self, Out};
use super::scene::{Ground, Scene};
use super::terrain::{Curve, TileGround};
use crate::geo;
use crate::map::tile::TileKey;
use crate::theme::palette::mix;
use crate::theme::{Color, Indexed};

/// The lattice holds one tree to a cell, `2^LATTICE` cells around the
/// earth: about 8 m apart in Japan.
const LATTICE: u32 = 22;
/// Coarser tiles than this have no trees: they are drawn from too high.
const MIN_ZOOM: u32 = 13;
/// Every tree stands within `NEAR_M` metres of the eye; past it fewer
/// and fewer, none past `FAR_M`, so one appears only that far out.
const NEAR_M: f32 = 250.0;
const FAR_M: f32 = 700.0;
/// Tallest and lowest tree, in metres, and the cone's radius by its height.
const TALL: (f32, f32) = (10.0, 20.0);
const WIDE: f32 = 0.25;
/// Metres a tree's middle keeps from the edge of a way and of a building:
/// the widest cone's radius and a metre.
const CLEAR_M: f32 = TALL.1 * WIDE + 1.0;
/// Sides of a cone.
const SIDES: usize = 6;
/// Dither of a near tree and of one about to leave, in eighths.
const DENS: (f32, f32) = (8.0, 2.0);
/// As the buildings' walls take the light, from the west-southwest.
const SUN: (f32, f32) = (-0.82, -0.57);

/// Which cells of one tile's part of the lattice hold a tree.
#[derive(Default)]
pub(super) struct Stands {
    /// Cells across the tile, and the tile's first cell on the lattice.
    n: u32,
    origin: [u64; 2],
    bits: Vec<u64>,
}

/// What keeps trees off the woods: ways and buildings, each as a
/// segment or a point and the tile units to keep from it, and water.
#[derive(Default)]
pub(super) struct Clear<'a> {
    pub(super) lines: Vec<([f32; 2], [f32; 2], f32)>,
    pub(super) water: Vec<&'a [Vec<[f32; 2]>]>,
}

impl Stands {
    /// The trees of tile `key`: in `cover`'s woods, off `scene`'s ways,
    /// buildings and water.
    pub(super) fn new(key: &TileKey, scene: &Scene, cover: &Cover) -> Self {
        if key.z < MIN_ZOOM {
            return Stands::default();
        }
        let lat = geo::tile2ll(0.0, f64::from(key.y) + 0.5, key.z).lat;
        let metre = (1.0 / geo::tile_meters(lat, key.z)) as f32;
        let mut clear = Clear::default();
        for w in &scene.ways {
            let keep = (w.what.width / 2.0 + CLEAR_M) * metre;
            for line in &w.rings {
                clear
                    .lines
                    .extend(line.windows(2).map(|p| (p[0], p[1], keep)));
            }
        }
        for b in &scene.buildings {
            let p = [b.bounds.x, b.bounds.y];
            clear.lines.push((p, p, b.bounds.r + CLEAR_M * metre));
        }
        for g in scene.ground.iter().filter(|g| g.what == Ground::Water) {
            clear.water.push(&g.rings);
        }
        Self::of(key, |p| cover.at(p) == WOOD, &clear)
    }

    /// The trees of tile `key` where `wood` says, off what `clear` holds.
    fn of(key: &TileKey, wood: impl Fn([f32; 2]) -> bool, clear: &Clear<'_>) -> Self {
        if key.z < MIN_ZOOM {
            return Stands::default();
        }
        let n: u32 = 1 << (LATTICE - key.z.min(LATTICE));
        let origin = [key.x as u64 * u64::from(n), key.y as u64 * u64::from(n)];
        let mut s = Stands {
            n,
            origin,
            bits: vec![0; (n as usize * n as usize).div_ceil(64)],
        };
        for j in 0..n {
            for i in 0..n {
                let p = s.spot(i, j);
                if wood(p) && !clear.water.iter().any(|rings| inside(rings, p)) {
                    s.set(i, j, true);
                }
            }
        }
        let cell = 1.0 / n.max(1) as f32;
        for &(a, b, keep) in &clear.lines {
            let reach = keep + cell;
            let (lo, hi) = (
                [a[0].min(b[0]) - reach, a[1].min(b[1]) - reach],
                [a[0].max(b[0]) + reach, a[1].max(b[1]) + reach],
            );
            let span = |l: f32, h: f32| {
                let at = |t: f32| (t * n as f32).floor().clamp(0.0, n as f32) as u32;
                at(l)..(at(h) + 1).min(n)
            };
            for j in span(lo[1], hi[1]) {
                for i in span(lo[0], hi[0]) {
                    if s.get(i, j) && off(a, b, s.spot(i, j)) < keep {
                        s.set(i, j, false);
                    }
                }
            }
        }
        s
    }

    pub(super) fn bytes(&self) -> usize {
        self.bits.len() * 8
    }

    fn hash(&self, i: u32, j: u32) -> u64 {
        hash(self.origin[0] + u64::from(i), self.origin[1] + u64::from(j))
    }

    /// Where the tree of cell `i`, `j` would stand, in tile units.
    fn spot(&self, i: u32, j: u32) -> [f32; 2] {
        let h = self.hash(i, j);
        let n = self.n as f32;
        [
            (i as f32 + 0.15 + 0.7 * unit(h)) / n,
            (j as f32 + 0.15 + 0.7 * unit(h >> 16)) / n,
        ]
    }

    fn get(&self, i: u32, j: u32) -> bool {
        let k = j as usize * self.n as usize + i as usize;
        self.bits[k / 64] >> (k % 64) & 1 == 1
    }

    fn set(&mut self, i: u32, j: u32, on: bool) {
        let k = j as usize * self.n as usize + i as usize;
        if on {
            self.bits[k / 64] |= 1 << (k % 64);
        } else {
            self.bits[k / 64] &= !(1 << (k % 64));
        }
    }

    /// The trees standing within `r` tile units of `c`: where, and the
    /// cell's hash.
    fn within(&self, c: [f32; 2], r: f32) -> impl Iterator<Item = ([f32; 2], u64)> + '_ {
        let n = self.n as f32;
        let span = |t: f32| {
            let at = |t: f32| (t * n).floor().clamp(0.0, n) as u32;
            at(t - r)..(at(t + r) + 1).min(self.n)
        };
        let (cols, rows) = (span(c[0]), span(c[1]));
        rows.flat_map(move |j| cols.clone().map(move |i| (i, j)))
            .filter(|&(i, j)| self.get(i, j))
            .map(|(i, j)| (self.spot(i, j), self.hash(i, j)))
    }
}

/// Whether a tree `d` metres from the eye stands, `u` (0 to 1) drawn
/// for it once: all within `NEAR_M`, none past `FAR_M`. One that stands
/// stands nearer too, so as the eye comes closer trees only join, far out.
fn stands(d: f32, u: f32) -> bool {
    d < NEAR_M + (FAR_M - NEAR_M) * (1.0 - u)
}

fn hash(x: u64, y: u64) -> u64 {
    let mut h = x.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ y.wrapping_mul(0xC2B2_AE3D_27D4_EB4F);
    h ^= h >> 31;
    h = h.wrapping_mul(0xBF58_476D_1CE4_E5B9);
    h ^ h >> 29
}

/// The low 16 bits of `h` as 0 to 1.
fn unit(h: u64) -> f32 {
    (h & 0xFFFF) as f32 / 65536.0
}

/// How far `p` lies from the segment `a` to `b`.
fn off(a: [f32; 2], b: [f32; 2], p: [f32; 2]) -> f32 {
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let len = dx * dx + dy * dy;
    let t = if len > 0.0 {
        (((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / len).clamp(0.0, 1.0)
    } else {
        0.0
    };
    (p[0] - a[0] - t * dx).hypot(p[1] - a[1] - t * dy)
}

/// Whether `p` lies inside `rings`, even-odd.
fn inside(rings: &[Vec<[f32; 2]>], p: [f32; 2]) -> bool {
    let mut odd = false;
    for ring in rings {
        let Some(&last) = ring.last() else { continue };
        let mut q = last;
        for &r in ring {
            if (q[1] > p[1]) != (r[1] > p[1])
                && p[0] < q[0] + (p[1] - q[1]) / (r[1] - q[1]) * (r[0] - q[0])
            {
                odd = !odd;
            }
            q = r;
        }
    }
    odd
}

/// The inverse depths across the screen of the plane through three
/// projected points, or `None` for one seen edge on.
fn plane(k: [(f32, f32, f32); 3]) -> Option<[f32; 3]> {
    let [p, q, r] = k;
    let (ux, uy, uw) = (q.0 - p.0, q.1 - p.1, q.2 - p.2);
    let (vx, vy, vw) = (r.0 - p.0, r.1 - p.1, r.2 - p.2);
    let det = ux * vy - uy * vx;
    if det.abs() < 1e-6 {
        return None;
    }
    let a = (uw * vy - uy * vw) / det;
    let b = (ux * vw - uw * vx) / det;
    Some([a, b, p.2 - a * p.0 - b * p.1])
}

impl<O: Out> Painter<O> {
    /// This painter's share of the trees in the near woods on terrain.
    pub(super) fn draw_trees(&mut self, cam: &Camera, bands: &super::Bands, colors: &Colors) {
        self.rec.set_slot(record::BUILDINGS);
        let back = -cam.dist * cam.cos_p;
        let [east, north] = cam.unturn([0.0, back]);
        let sun = cam.turn(SUN.0, SUN.1);
        let lit = colors.wood;
        // Toward dark green, not black, which turns gray in xterm's cube.
        let dark = mix(colors.wood, Indexed(22), 0.6);
        let eye = [0.0, back, cam.eye_z()];
        let mut drawn = 0;
        for (i, t) in bands.ground.iter().enumerate() {
            if i % self.part.1 != self.part.0 {
                continue;
            }
            let Some(lattice) = t.cover.as_deref().map(|c| &c.trees) else {
                continue;
            };
            if lattice.n == 0 {
                continue;
            }
            let ground = TileGround {
                grid: t.grid.as_deref(),
                pivot: bands.pivot,
                curve: Some(Curve::new(cam, t.place)),
                far: None,
            };
            let c = t.place.local(east, north);
            for (p, h) in lattice.within(c, FAR_M / t.place.scale) {
                let [x, y] = t.place.ground(cam, p);
                let z = ground.z_at(t.place, p, [x, y]);
                let d = (x - eye[0]).hypot(y - eye[1]).hypot(z - eye[2]);
                if !stands(d, unit(h >> 32)) {
                    continue;
                }
                let tall = TALL.0 + (TALL.1 - TALL.0) * unit(h >> 48);
                let fade = ((d - NEAR_M) / (FAR_M - NEAR_M)).clamp(0.0, 1.0);
                let dens = (DENS.0 + (DENS.1 - DENS.0) * fade).round() as u8;
                if self.tree(cam, [x, y, z], tall, eye, sun, [lit, dark], dens) {
                    drawn += 1;
                }
            }
        }
        log::debug!("trees: {drawn}");
    }

    /// A cone `tall` metres high standing at `at` on the turned ground,
    /// its sides facing `eye` lit or dark by the `sun`; whether it shows.
    #[allow(clippy::too_many_arguments)]
    fn tree(
        &mut self,
        cam: &Camera,
        at: [f32; 3],
        tall: f32,
        eye: [f32; 3],
        sun: [f32; 2],
        [lit, dark]: [Color; 2],
        dens: u8,
    ) -> bool {
        let top = [at[0], at[1], at[2] + tall];
        let r = tall * WIDE;
        let project = |p: [f32; 3]| {
            let depth = cam.depth(p[1], p[2]);
            (depth > cam.near()).then(|| {
                let (sx, sy) = cam.screen(p[0], p[1], p[2], depth);
                (sx, sy, 1.0 / depth)
            })
        };
        let Some(apex) = project(top) else {
            return false;
        };
        let rim: [[f32; 3]; SIDES] = std::array::from_fn(|k| {
            let a = k as f32 * std::f32::consts::TAU / SIDES as f32;
            [at[0] + r * a.cos(), at[1] + r * a.sin(), at[2]]
        });
        let mut base = [(0.0, 0.0, 0.0); SIDES];
        for (b, p) in base.iter_mut().zip(&rim) {
            let Some(s) = project(*p) else { return false };
            *b = s;
        }
        let (x0, x1) = base
            .iter()
            .fold((apex.0, apex.0), |(lo, hi), b| (lo.min(b.0), hi.max(b.0)));
        let (y0, y1) = base
            .iter()
            .fold((apex.1, apex.1), |(lo, hi), b| (lo.min(b.1), hi.max(b.1)));
        if x1 < 0.0 || y1 < 0.0 || x0 > cam.w || y0 > cam.h {
            return false;
        }
        if self.rings.is_empty() {
            self.rings.push(Vec::new());
        }
        for k in 0..SIDES {
            let (p, q) = (rim[k], rim[(k + 1) % SIDES]);
            // Outward across the side: from the axis to its middle, and up.
            let mid = [(p[0] + q[0]) / 2.0 - at[0], (p[1] + q[1]) / 2.0 - at[1]];
            let out = [mid[0] * tall, mid[1] * tall, r * r];
            let to_eye = [eye[0] - p[0], eye[1] - p[1], eye[2] - p[2]];
            if out[0] * to_eye[0] + out[1] * to_eye[1] + out[2] * to_eye[2] <= 0.0 {
                continue;
            }
            let k3 = [apex, base[k], base[(k + 1) % SIDES]];
            let Some(plane) = plane(k3) else { continue };
            let color = if mid[0] * sun[0] + mid[1] * sun[1] > 0.0 {
                lit
            } else {
                dark
            };
            let tri = &mut self.rings[0];
            tri.clear();
            tri.extend(k3.iter().map(|&(x, y, _)| (x, y)));
            self.rec.fill(&self.rings[..1], Some(plane), color, dens, 0);
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wood_cut_by_a_road(key: &TileKey) -> Stands {
        // A road across the middle, 0.01 tile units either side kept clear.
        let clear = Clear {
            lines: vec![([0.0, 0.5], [1.0, 0.5], 0.01)],
            water: Vec::new(),
        };
        Stands::of(key, |_| true, &clear)
    }

    fn trees(s: &Stands) -> Vec<[f32; 2]> {
        s.within([0.5, 0.5], 1.0).map(|(p, _)| p).collect()
    }

    #[test]
    fn trees_stand_in_the_wood_and_off_its_road() {
        let s = wood_cut_by_a_road(&TileKey::new(14, 14549, 6451));
        let all = trees(&s);
        assert!(all.len() > 256 * 240, "{}", all.len());
        assert!(all.iter().all(|p| (p[1] - 0.5).abs() >= 0.01));
    }

    #[test]
    fn a_tree_stands_where_it_did_seen_from_a_coarser_tile() {
        let fine = TileKey::new(14, 14549, 6451);
        let coarse = fine.ancestor(1);
        let wood = |_: [f32; 2]| true;
        let on_earth = |k: &TileKey, p: [f32; 2]| {
            let s = 1u64 << (LATTICE - k.z);
            let n = 1u64 << LATTICE;
            [
                ((k.x as u64 * s) as f64 + f64::from(p[0]) * s as f64) / n as f64,
                ((k.y as u64 * s) as f64 + f64::from(p[1]) * s as f64) / n as f64,
            ]
        };
        let a: Vec<_> = trees(&Stands::of(&fine, wood, &Clear::default()))
            .into_iter()
            .map(|p| on_earth(&fine, p))
            .collect();
        let b: Vec<_> = trees(&Stands::of(&coarse, wood, &Clear::default()))
            .into_iter()
            .map(|p| on_earth(&coarse, p))
            .collect();
        let near = |p: &[f64; 2]| {
            b.iter()
                .any(|q| (p[0] - q[0]).abs() + (p[1] - q[1]).abs() < 1e-9)
        };
        assert!(a.iter().all(near));
    }

    #[test]
    fn a_tree_joins_only_far_out_and_stays_as_the_eye_comes_closer() {
        for k in 0..1000 {
            let u = k as f32 / 1000.0;
            let first = (0..2000)
                .map(|m| FAR_M + 100.0 - m as f32)
                .find(|&d| stands(d, u))
                .expect("stands near the eye");
            assert!(first >= NEAR_M - 1.0, "{u}: appears at {first} m");
            assert!((0..first as i32).all(|d| stands(d as f32, u)), "{u}");
        }
    }

    #[test]
    fn no_tree_stands_on_a_coarse_tile() {
        let s = Stands::of(&TileKey::new(12, 3637, 1612), |_| true, &Clear::default());
        assert_eq!(trees(&s).len(), 0);
    }
}
