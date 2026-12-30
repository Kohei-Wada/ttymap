//! Where trees stand in the near woods: one to a cell of a lattice fixed
//! to the earth, so each stands in the same place from any tile.

use std::hash::{DefaultHasher, Hash, Hasher};

use serde::{Deserialize, Serialize};

use super::cover::{Cover, WOOD};
use super::scene::{Line, Portal, Scene, Shape};
use crate::geo;
use crate::map::tile::TileKey;

/// The lattice holds one tree to a cell, `2^LATTICE` cells around the
/// earth: about 8 m apart in Japan.
const LATTICE: u32 = 22;
/// Coarser tiles than this have no trees: they are drawn from too high.
const MIN_ZOOM: u32 = 13;
/// Tallest and lowest tree, in metres, and the cone's radius by its height.
pub(super) const TALL: (f32, f32) = (10.0, 20.0);
pub(super) const WIDE: f32 = 0.25;
/// Metres over the ground up to which a tree stops things by its trunk
/// alone, as wide as `TRUNK_M` either side of its middle: they pass
/// between the trees of a wood. Higher up its cone stops them.
pub(super) const CROWN_M: f32 = 5.0;
const TRUNK_M: f32 = 0.3;
/// Every tree stands within `NEAR_M` metres of the eye; past it fewer
/// and fewer, none past `FAR_M`, so one appears only that far out.
pub(super) const NEAR_M: f32 = 150.0;
pub(super) const FAR_M: f32 = 400.0;
/// Metres a tree's middle keeps from the edge of a way and of a building:
/// the widest cone's radius and a metre.
const CLEAR_M: f32 = TALL.1 * WIDE + 1.0;
/// Metres more a tree keeps from a tunnel's mouth, on the slope it cuts.
const MOUTH_M: f32 = 10.0;

/// Whether a tree `d` metres from the eye stands, `u` (0 to 1) drawn
/// for it once: all within `NEAR_M`, none past `FAR_M`. One that stands
/// stands nearer too, so as the eye comes closer trees only join, far out.
fn stands(d: f32, u: f32) -> bool {
    d < NEAR_M + (FAR_M - NEAR_M) * (1.0 - u)
}

/// Whether the tree of hash `h` is drawn `d` metres from the eye.
pub(super) fn drawn(d: f32, h: u64) -> bool {
    stands(d, unit(h >> 32))
}

/// Metres the tree of hash `h` is tall.
pub(super) fn tall(h: u64) -> f32 {
    TALL.0 + (TALL.1 - TALL.0) * unit(h >> 48)
}

/// Metres from the middle of a tree `tall` metres high that it stops
/// things `up` metres over its foot, or only its trunk does if `low`.
pub(super) fn girth(tall: f32, up: f32, low: bool) -> f32 {
    let cone = (tall - up) * WIDE;
    if low { cone.min(TRUNK_M) } else { cone }
}

/// Which cells of one tile's part of the lattice hold a tree.
#[derive(Default, Serialize, Deserialize)]
pub(super) struct Stands {
    /// Cells across the tile, and the tile's first cell on the lattice.
    pub(super) n: u32,
    origin: [u64; 2],
    bits: Vec<u64>,
    /// Stands for the content: equal stands have equal ids.
    #[serde(skip)]
    id: u64,
}

impl std::fmt::Debug for Stands {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Stands({} cells across)", self.n)
    }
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
        let mut clear = Clear {
            lines: clear_of(&scene.ways, &scene.portals, metre),
            water: Vec::new(),
        };
        for b in &scene.buildings {
            let p = [b.bounds.x, b.bounds.y];
            clear.lines.push((p, p, b.bounds.r + CLEAR_M * metre));
        }
        for g in scene.ground.iter().filter(|g| g.what.wet()) {
            clear.water.push(&g.rings);
        }
        Self::of(key, |p| cover.at(p) == WOOD, &clear)
    }

    /// The trees of tile `key` where `wood` says, off what `clear` holds.
    pub(super) fn of(key: &TileKey, wood: impl Fn([f32; 2]) -> bool, clear: &Clear<'_>) -> Self {
        if key.z < MIN_ZOOM {
            return Stands::default();
        }
        let n: u32 = 1 << (LATTICE - key.z.min(LATTICE));
        let origin = [key.x as u64 * u64::from(n), key.y as u64 * u64::from(n)];
        let mut s = Stands {
            n,
            origin,
            bits: vec![0; (n as usize * n as usize).div_ceil(64)],
            id: 0,
        };
        let mut across: Vec<Vec<Edge>> = vec![Vec::new(); clear.water.len()];
        for j in 0..n {
            // Only the edges across a row's height can count for its spots.
            let (lo, hi) = (j as f32 / n as f32, (j + 1) as f32 / n as f32);
            for (row, rings) in across.iter_mut().zip(&clear.water) {
                row.clear();
                row.extend(
                    (rings.iter().flat_map(|ring| edges(ring)))
                        .filter(|(q, r)| q[1].min(r[1]) <= hi && q[1].max(r[1]) >= lo),
                );
            }
            for i in 0..n {
                let p = s.spot(i, j);
                if wood(p) && !across.iter().any(|row| inside(row, p)) {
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
        let mut hasher = DefaultHasher::new();
        (s.origin, &s.bits).hash(&mut hasher);
        s.id = hasher.finish();
        s
    }

    pub(super) fn id(&self) -> u64 {
        self.id
    }

    /// Whether the tile holds a tree.
    pub(super) fn any(&self) -> bool {
        self.bits.iter().any(|&b| b != 0)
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
    pub(super) fn within(&self, c: [f32; 2], r: f32) -> impl Iterator<Item = ([f32; 2], u64)> + '_ {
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

    /// As [`Stands::within`], the trees within `r` tile units of the way
    /// from `s`, `len` along the unit `u`, and some beside.
    pub(super) fn along(
        &self,
        s: [f64; 2],
        u: [f64; 2],
        len: f64,
        r: f64,
        mut each: impl FnMut([f32; 2], u64),
    ) {
        let n = f64::from(self.n);
        let cells = |a: f64, b: f64| {
            let at = |t: f64| (t * n).floor().clamp(0.0, n) as u32;
            at(a.min(b) - r)..(at(a.max(b) + r) + 1).min(self.n)
        };
        for j in cells(s[1], s[1] + u[1] * len) {
            // The stretch of the way within reach of this row.
            let (lo, hi) = (f64::from(j) / n - r, f64::from(j + 1) / n + r);
            let (a, b) = if u[1].abs() < 1e-9 {
                (0.0, len)
            } else {
                let (a, b) = ((lo - s[1]) / u[1], (hi - s[1]) / u[1]);
                (a.min(b).max(0.0), a.max(b).min(len))
            };
            if a > b {
                continue;
            }
            for i in cells(s[0] + u[0] * a, s[0] + u[0] * b) {
                if self.get(i, j) {
                    each(self.spot(i, j), self.hash(i, j));
                }
            }
        }
    }
}

/// What keeps trees off `ways` (`metre` tile units a metre), each segment
/// with how far: a way on the ground along it, a tunnel only around its
/// mouths, as the wood over its bore stands.
fn clear_of(
    ways: &[Shape<Line>],
    portals: &[Portal],
    metre: f32,
) -> Vec<([f32; 2], [f32; 2], f32)> {
    let mut lines = Vec::new();
    for w in ways.iter().filter(|w| !w.what.tunnel) {
        let keep = (w.what.width / 2.0 + CLEAR_M) * metre;
        for line in &w.rings {
            lines.extend(line.windows(2).map(|p| (p[0], p[1], keep)));
        }
    }
    for m in portals {
        lines.push((m.p, m.p, (m.width / 2.0 + CLEAR_M + MOUTH_M) * metre));
    }
    lines
}

fn hash(x: u64, y: u64) -> u64 {
    let mut h = x.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ y.wrapping_mul(0xC2B2_AE3D_27D4_EB4F);
    h ^= h >> 31;
    h = h.wrapping_mul(0xBF58_476D_1CE4_E5B9);
    h ^ h >> 29
}

/// The low 16 bits of `h` as 0 to 1.
pub(super) fn unit(h: u64) -> f32 {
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

type Edge = ([f32; 2], [f32; 2]);

/// The edges of `ring`, each from the point before.
fn edges(ring: &[[f32; 2]]) -> impl Iterator<Item = Edge> + '_ {
    (ring.last().into_iter()).flat_map(move |&last| {
        ring.iter()
            .scan(last, |q, &r| Some((std::mem::replace(q, r), r)))
    })
}

/// Whether `p` lies inside the shape of `edges`, even-odd.
fn inside(edges: &[Edge], p: [f32; 2]) -> bool {
    let crossed = edges.iter().filter(|(q, r)| {
        (q[1] > p[1]) != (r[1] > p[1])
            && p[0] < q[0] + (p[1] - q[1]) / (r[1] - q[1]) * (r[0] - q[0])
    });
    crossed.count() % 2 == 1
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
    fn a_tunnel_keeps_trees_out_of_its_mouths_only() {
        use super::super::camera::Bounds;
        use super::super::scene::{Line, Portal, Shape, Way};

        let key = TileKey::new(14, 8538, 5594);
        let what = Line {
            way: Way::Main,
            major: false,
            width: 8.0,
            deck: 0.0,
            tunnel: true,
        };
        let line = vec![[0.2, 0.5], [0.8, 0.5]];
        let bounds = Bounds {
            x: 0.5,
            y: 0.5,
            r: 0.3,
        };
        let ways = [Shape {
            what,
            bounds,
            rings: vec![line],
        }];
        let portals = [[0.2, 0.5], [0.8, 0.5]].map(|p| Portal {
            p,
            out: [0.0, 0.0],
            way: Way::Main,
            width: 8.0,
        });
        let metre = 1.0 / 2400.0;
        let clear = Clear {
            lines: clear_of(&ways, &portals, metre),
            water: Vec::new(),
        };
        let all = trees(&Stands::of(&key, |_| true, &clear));
        let off = |p: &[f32; 2], q: [f32; 2]| (p[0] - q[0]).hypot(p[1] - q[1]) / metre;
        assert!(
            all.iter()
                .all(|p| off(p, [0.2, 0.5]) > 10.0 && off(p, [0.8, 0.5]) > 10.0)
        );
        assert!(all.iter().any(|p| off(p, [0.5, 0.5]) < 5.0));
    }

    #[test]
    fn trees_stay_out_of_lakes_but_on_their_islands() {
        let square = |a: f32, b: f32, c: f32, d: f32| vec![[a, c], [b, c], [b, d], [a, d]];
        let lake = vec![square(0.2, 0.8, 0.2, 0.8), square(0.4, 0.6, 0.4, 0.6)];
        let pond = vec![square(0.7, 0.9, 0.1, 0.3)];
        let clear = Clear {
            lines: Vec::new(),
            water: vec![&lake, &pond],
        };
        let all = trees(&Stands::of(&TileKey::new(14, 8538, 5594), |_| true, &clear));
        let within = |p: &[f32; 2], a: f32, b: f32, c: f32, d: f32| {
            (a..b).contains(&p[0]) && (c..d).contains(&p[1])
        };
        let island = |p: &[f32; 2]| within(p, 0.4, 0.6, 0.4, 0.6);
        let wet = |p: &[f32; 2]| {
            within(p, 0.2, 0.8, 0.2, 0.8) && !island(p) || within(p, 0.7, 0.9, 0.1, 0.3)
        };
        assert!(!all.iter().any(wet));
        assert!(all.iter().filter(|p| island(p)).count() > 50 * 50);
        assert!(all.len() > 256 * 256 / 2);
    }

    #[test]
    fn no_tree_stands_on_a_coarse_tile() {
        let s = Stands::of(&TileKey::new(12, 3637, 1612), |_| true, &Clear::default());
        assert_eq!(trees(&s).len(), 0);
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
    fn the_trees_along_a_way_are_all_those_near_it() {
        let s = Stands::of(&TileKey::new(14, 14549, 6451), |_| true, &Clear::default());
        for (from, bearing) in [([0.5, 0.5], 0.0f64), ([0.2, 0.9], 1.1), ([0.99, 0.5], 4.0)] {
            let u = [bearing.sin(), -bearing.cos()];
            let (len, r) = (0.05, 0.003);
            let mut got = Vec::new();
            s.along(from, u, len, r, |p, _| got.push(p));
            let end = [from[0] + u[0] * len, from[1] + u[1] * len];
            let single = |p: [f64; 2]| p.map(|v| v as f32);
            for p in trees(&s) {
                if off(single(from), single(end), p) < r as f32 {
                    assert!(got.contains(&p), "{p:?} from {from:?} at {bearing}");
                }
            }
            assert!((10..400).contains(&got.len()), "{}", got.len());
        }
    }
}
