//! Where trees stand in the near woods: one to a cell of a lattice fixed
//! to the earth, so each stands in the same place from any tile.

use super::cover::{Cover, WOOD};
use super::scene::{Ground, Line, Portal, Scene, Shape};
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
/// Metres a tree's middle keeps from the edge of a way and of a building:
/// the widest cone's radius and a metre.
const CLEAR_M: f32 = TALL.1 * WIDE + 1.0;
/// Metres more a tree keeps from a tunnel's mouth, on the slope it cuts.
const MOUTH_M: f32 = 10.0;

/// Which cells of one tile's part of the lattice hold a tree.
#[derive(Default)]
pub(super) struct Stands {
    /// Cells across the tile, and the tile's first cell on the lattice.
    pub(super) n: u32,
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
        let mut clear = Clear {
            lines: clear_of(&scene.ways, &scene.portals, metre),
            water: Vec::new(),
        };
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
}
