//! A near tile's buildings as solid blocks, for a plugin to ask what
//! stands over a point or in the way of a path: each footprint as drawn,
//! courtyards open, solid from the ground up to its roof. A frame
//! carries them to the parent once per tile (`SentBlocks`, `KeptBlocks`).

use std::hash::{DefaultHasher, Hash, Hasher};
use std::num::NonZeroUsize;
use std::sync::{Arc, OnceLock};

use lru::LruCache;
use serde::{Deserialize, Serialize};

use super::scene::Building;

/// Cells across a tile in the index.
const CELLS: usize = 64;
/// Tiles' blocks the engine remembers having sent, and twice as many
/// the parent keeps: both see the same tiles in the same order, so all
/// the engine leaves out are kept.
const SENT: usize = 64;
/// Most points of new blocks a frame carries, about 3 MB: a frame stays
/// well within what the pipe takes.
pub(super) const FRAME_POINTS: usize = 600_000;

/// One tile's buildings, in the tile's units (`extent` across).
#[derive(Serialize, Deserialize)]
pub struct Blocks {
    extent: i32,
    points: Vec<[i32; 2]>,
    /// Where each ring ends in `points`.
    rings: Vec<u32>,
    /// Where each building's rings end in `rings`, the outer one first,
    /// and its roof in metres over the ground under its middle.
    buildings: Vec<(u32, f32)>,
    /// Stands for the content: equal blocks have equal ids.
    #[serde(skip)]
    id: u64,
    #[serde(skip)]
    index: OnceLock<Index>,
}

impl Default for Blocks {
    fn default() -> Self {
        Blocks::new(&[], 4096)
    }
}

impl std::fmt::Debug for Blocks {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Blocks({} buildings)", self.buildings.len())
    }
}

/// The footprints in tile units as drawn, each building's box and
/// middle, and the buildings over each of `CELLS` × `CELLS` cells.
struct Index {
    points: Vec<[f64; 2]>,
    boxes: Vec<[f64; 4]>,
    middles: Vec<[f32; 2]>,
    starts: Vec<u32>,
    ids: Vec<u32>,
}

/// The first building a path meets: how far along it, in tile units,
/// its roof in metres above sea, and the way its wall faces, in tile
/// units (x east, y south).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Hit {
    pub(super) t: f64,
    pub(super) top: f32,
    pub(super) normal: [f64; 2],
}

type V = [f64; 2];
fn sub(a: V, b: V) -> V {
    [a[0] - b[0], a[1] - b[1]]
}
fn dot(a: V, b: V) -> f64 {
    a[0] * b[0] + a[1] * b[1]
}
fn cross(a: V, b: V) -> f64 {
    a[0] * b[1] - a[1] * b[0]
}
fn unit(a: V) -> V {
    let l = dot(a, a).sqrt();
    if l > 0.0 { [a[0] / l, a[1] / l] } else { a }
}

impl Blocks {
    pub(super) fn new(buildings: &[Building], extent: i32) -> Self {
        let rings = || buildings.iter().flat_map(|b| &b.rings);
        let mut b = Blocks {
            extent,
            points: Vec::with_capacity(rings().map(Vec::len).sum()),
            rings: Vec::with_capacity(rings().count()),
            buildings: Vec::with_capacity(buildings.len()),
            id: 0,
            index: OnceLock::new(),
        };
        let e = extent as f32;
        for building in buildings {
            for ring in &building.rings {
                b.points.extend(
                    ring.iter()
                        .map(|v| [(v.p[0] * e).round() as i32, (v.p[1] * e).round() as i32]),
                );
                b.rings.push(b.points.len() as u32);
            }
            b.buildings.push((b.rings.len() as u32, building.top));
        }
        b.id = b.hash();
        b
    }

    /// Bytes the blocks hold, without the index a question builds.
    pub(super) fn bytes(&self) -> usize {
        size_of::<Self>()
            + self.points.capacity() * size_of::<[i32; 2]>()
            + self.rings.capacity() * size_of::<u32>()
            + self.buildings.capacity() * size_of::<(u32, f32)>()
    }

    fn hash(&self) -> u64 {
        let mut h = DefaultHasher::new();
        self.extent.hash(&mut h);
        self.points.hash(&mut h);
        self.rings.hash(&mut h);
        for (end, top) in &self.buildings {
            (end, top.to_bits()).hash(&mut h);
        }
        h.finish()
    }

    fn index(&self) -> &Index {
        self.index.get_or_init(|| {
            // As the scene reads them, so the ground under the middle is the drawn one's.
            let scale = 1.0 / self.extent as f32;
            let tile = |p: &[i32; 2]| [p[0] as f32 * scale, p[1] as f32 * scale];
            let points = self.points.iter().map(|p| tile(p).map(f64::from)).collect();
            let mut boxes = Vec::with_capacity(self.buildings.len());
            let mut middles = Vec::with_capacity(self.buildings.len());
            let mut cells = vec![Vec::new(); CELLS * CELLS];
            for i in 0..self.buildings.len() {
                let (_, outer) = self.span(i);
                let (mut lo, mut hi) = ([f32::MAX; 2], [f32::MIN; 2]);
                for p in &self.points[outer.clone()] {
                    let p = tile(p);
                    for k in 0..2 {
                        lo[k] = lo[k].min(p[k]);
                        hi[k] = hi[k].max(p[k]);
                    }
                }
                middles.push([(lo[0] + hi[0]) / 2.0, (lo[1] + hi[1]) / 2.0]);
                let bx = [lo[0], lo[1], hi[0], hi[1]].map(f64::from);
                let (x0, y0) = (cell(bx[0]), cell(bx[1]));
                let (x1, y1) = (cell(bx[2]), cell(bx[3]));
                for y in y0..=y1 {
                    for x in x0..=x1 {
                        cells[y * CELLS + x].push(i as u32);
                    }
                }
                boxes.push(bx);
            }
            let mut starts = Vec::with_capacity(CELLS * CELLS + 1);
            let mut ids = Vec::new();
            for c in cells {
                starts.push(ids.len() as u32);
                ids.extend(c);
            }
            starts.push(ids.len() as u32);
            Index {
                points,
                boxes,
                middles,
                starts,
                ids,
            }
        })
    }

    /// Where ring `r` starts in `points`.
    fn ring(&self, r: usize) -> usize {
        if r == 0 {
            0
        } else {
            self.rings[r - 1] as usize
        }
    }

    /// Building `i`'s rings, and its outer ring's points.
    fn span(&self, i: usize) -> (std::ops::Range<usize>, std::ops::Range<usize>) {
        let first = if i == 0 {
            0
        } else {
            self.buildings[i - 1].0 as usize
        };
        let rings = first..self.buildings[i].0 as usize;
        (rings.clone(), self.ring(first)..self.ring(first + 1))
    }

    /// Building `i`'s walls: each ring's edges, as point index pairs.
    fn edges(&self, i: usize) -> impl Iterator<Item = (usize, usize)> + '_ {
        let (rings, _) = self.span(i);
        rings.flat_map(move |r| {
            let (s, e) = (self.ring(r), self.ring(r + 1));
            (s..e).map(move |k| (k, if k + 1 == e { s } else { k + 1 }))
        })
    }

    fn inside(&self, ix: &Index, i: usize, p: V) -> bool {
        let mut inside = false;
        for (a, b) in self.edges(i) {
            let (a, b) = (ix.points[a], ix.points[b]);
            if (a[1] > p[1]) != (b[1] > p[1])
                && p[0] < a[0] + (p[1] - a[1]) / (b[1] - a[1]) * (b[0] - a[0])
            {
                inside = !inside;
            }
        }
        inside
    }

    /// Metres above sea of the roof of building `i`, the ground under
    /// its middle read by `ground`.
    fn top(&self, ix: &Index, i: usize, ground: &impl Fn([f32; 2]) -> f32) -> f32 {
        ground(ix.middles[i]) + self.buildings[i].1
    }

    /// The highest roof over `p` (tile units), `None` over open ground.
    pub(super) fn roof(&self, p: V, ground: impl Fn([f32; 2]) -> f32) -> Option<f32> {
        let ix = self.index();
        let c = cell(p[1]) * CELLS + cell(p[0]);
        let ids = &ix.ids[ix.starts[c] as usize..ix.starts[c + 1] as usize];
        ids.iter()
            .map(|&i| i as usize)
            .filter(|&i| {
                let b = ix.boxes[i];
                (b[0]..=b[2]).contains(&p[0])
                    && (b[1]..=b[3]).contains(&p[1])
                    && self.inside(ix, i, p)
            })
            .map(|i| self.top(ix, i, &ground))
            .reduce(f32::max)
    }

    /// The first building whose roof stands above `alt` that a disc of
    /// radius `r` meets going `len` from `s` along the unit `u` (tile
    /// units), its ground read by `ground`.
    pub(super) fn wall(
        &self,
        s: V,
        u: V,
        len: f64,
        r: f64,
        alt: f32,
        ground: impl Fn([f32; 2]) -> f32,
    ) -> Option<Hit> {
        let ix = self.index();
        let e = [s[0] + u[0] * len, s[1] + u[1] * len];
        let (x0, x1) = (cell(s[0].min(e[0]) - r), cell(s[0].max(e[0]) + r));
        let (y0, y1) = (cell(s[1].min(e[1]) - r), cell(s[1].max(e[1]) + r));
        let half = 0.5 / CELLS as f64;
        let reach = r + half * std::f64::consts::SQRT_2;
        let mut ids = Vec::new();
        for y in y0..=y1 {
            for x in x0..=x1 {
                let mid = [
                    (x as f64 + 0.5) / CELLS as f64,
                    (y as f64 + 0.5) / CELLS as f64,
                ];
                if segment_distance(s, u, len, mid) > reach {
                    continue;
                }
                let c = y * CELLS + x;
                ids.extend_from_slice(&ix.ids[ix.starts[c] as usize..ix.starts[c + 1] as usize]);
            }
        }
        ids.sort_unstable();
        ids.dedup();
        let (lo, hi) = (
            [s[0].min(e[0]) - r, s[1].min(e[1]) - r],
            [s[0].max(e[0]) + r, s[1].max(e[1]) + r],
        );
        let mut best: Option<Hit> = None;
        for i in ids.into_iter().map(|i| i as usize) {
            let b = ix.boxes[i];
            if b[2] < lo[0] || b[0] > hi[0] || b[3] < lo[1] || b[1] > hi[1] {
                continue;
            }
            let top = self.top(ix, i, &ground);
            if top <= alt {
                continue;
            }
            let limit = best.map_or(len, |h| h.t);
            if let Some((t, normal)) = self.meet(ix, i, s, u, limit, r) {
                best = Some(Hit { t, top, normal });
            }
        }
        best
    }

    /// Where a disc of radius `r` going from `s` along `u` first touches
    /// building `i` within `limit`, and the wall's outward normal there.
    fn meet(&self, ix: &Index, i: usize, s: V, u: V, limit: f64, r: f64) -> Option<(f64, V)> {
        // Starting in it or on it: out through the nearest wall.
        let near = self
            .edges(i)
            .map(|(a, b)| {
                let (a, b) = (ix.points[a], ix.points[b]);
                (point_segment(s, a, b), a, b)
            })
            .min_by(|x, y| x.0.total_cmp(&y.0))?;
        if near.0 <= r || self.inside(ix, i, s) {
            return Some((0.0, outward(near.1, near.2)));
        }
        let mut best: Option<(f64, V)> = None;
        let mut take = |t: f64, n: V| {
            if t <= best.map_or(limit, |b| b.0) {
                best = Some((t, n));
            }
        };
        for (a, b) in self.edges(i) {
            let (a, b) = (ix.points[a], ix.points[b]);
            let n = outward(a, b);
            if r == 0.0 {
                if let Some(t) = ray_segment(s, u, a, b) {
                    take(t, n);
                }
                continue;
            }
            for side in [1.0, -1.0] {
                let off = [n[0] * r * side, n[1] * r * side];
                let (a2, b2) = (
                    [a[0] + off[0], a[1] + off[1]],
                    [b[0] + off[0], b[1] + off[1]],
                );
                if let Some(t) = ray_segment(s, u, a2, b2) {
                    take(t, [n[0] * side, n[1] * side]);
                }
            }
            if let Some(t) = ray_circle(s, u, a, r) {
                let p = [s[0] + u[0] * t, s[1] + u[1] * t];
                take(t, unit(sub(p, a)));
            }
        }
        best
    }
}

/// The tile's index cell of a coordinate, kept within the tile.
fn cell(c: f64) -> usize {
    ((c * CELLS as f64).floor().max(0.0) as usize).min(CELLS - 1)
}

/// The outward normal of the wall from `a` to `b`: rings wind so that
/// it is `(ey, -ex)`, as the scene lights them.
fn outward(a: V, b: V) -> V {
    let e = sub(b, a);
    unit([e[1], -e[0]])
}

fn point_segment(p: V, a: V, b: V) -> f64 {
    let e = sub(b, a);
    let l = dot(e, e);
    let k = if l > 0.0 {
        (dot(sub(p, a), e) / l).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let q = [a[0] + e[0] * k, a[1] + e[1] * k];
    dot(sub(p, q), sub(p, q)).sqrt()
}

/// How far `p` lies from the segment from `s`, `len` along `u`.
fn segment_distance(s: V, u: V, len: f64, p: V) -> f64 {
    point_segment(p, s, [s[0] + u[0] * len, s[1] + u[1] * len])
}

fn ray_segment(s: V, u: V, a: V, b: V) -> Option<f64> {
    let e = sub(b, a);
    let den = cross(u, e);
    if den.abs() < 1e-18 {
        return None;
    }
    let w = sub(a, s);
    let t = cross(w, e) / den;
    let k = cross(w, u) / den;
    (t >= 0.0 && (0.0..=1.0).contains(&k)).then_some(t)
}

fn ray_circle(s: V, u: V, c: V, r: f64) -> Option<f64> {
    let m = sub(s, c);
    let b = dot(m, u);
    let k = dot(m, m) - r * r;
    if b > 0.0 {
        return None;
    }
    let disc = b * b - k;
    (disc >= 0.0).then(|| (-b - disc.sqrt()).max(0.0))
}

/// A tile's blocks as a frame carries them: left out when the parent
/// has them already.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct Shared {
    id: u64,
    pub(super) blocks: Option<Arc<Blocks>>,
}

impl Shared {
    pub(super) fn new(blocks: Arc<Blocks>) -> Self {
        Shared {
            id: blocks.id,
            blocks: Some(blocks),
        }
    }
}

/// The blocks an engine has sent.
pub struct SentBlocks(LruCache<u64, ()>);

impl Default for SentBlocks {
    fn default() -> Self {
        SentBlocks(LruCache::new(NonZeroUsize::new(SENT).expect("nonzero")))
    }
}

impl SentBlocks {
    /// Leave out of `shared` what was sent before, and what does not fit
    /// in the `budget` of points left for this frame: it goes with a
    /// later one, and is not loaded till then.
    pub(super) fn strip(&mut self, shared: &mut Shared, budget: &mut usize) {
        if self.0.get(&shared.id).is_some() {
            shared.blocks = None;
            return;
        }
        let points = shared.blocks.as_ref().map_or(0, |b| b.points.len());
        if points > *budget {
            shared.blocks = None;
            return;
        }
        *budget -= points;
        self.0.put(shared.id, ());
    }
}

/// The blocks the parent was sent, with their index built.
pub struct KeptBlocks(LruCache<u64, Arc<Blocks>>);

impl Default for KeptBlocks {
    fn default() -> Self {
        KeptBlocks(LruCache::new(NonZeroUsize::new(2 * SENT).expect("nonzero")))
    }
}

impl KeptBlocks {
    /// Keep what `shared` brings, or fill it in from what was kept.
    pub(super) fn fill(&mut self, shared: &mut Shared) {
        match &shared.blocks {
            Some(b) => {
                b.index();
                self.0.put(shared.id, b.clone());
            }
            None => shared.blocks = self.0.get(&shared.id).cloned(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::map::render::view3d::scene::{Bounds, Vertex};

    fn building(rings: &[&[[f32; 2]]], top: f32) -> Building {
        Building {
            rings: rings
                .iter()
                .map(|r| {
                    r.iter()
                        .map(|&p| Vertex {
                            p,
                            light: 0.0,
                            cut: false,
                            corner: true,
                        })
                        .collect()
                })
                .collect(),
            bounds: Bounds {
                x: 0.0,
                y: 0.0,
                r: 0.0,
            },
            base: 0.0,
            top,
        }
    }

    /// A square from 0.25 to 0.75 with a courtyard from 0.4 to 0.6,
    /// wound as tiles wind them (outer positive in x right, y down).
    fn courtyard() -> Blocks {
        let outer: &[[f32; 2]] = &[[0.25, 0.25], [0.75, 0.25], [0.75, 0.75], [0.25, 0.75]];
        let hole: &[[f32; 2]] = &[[0.4, 0.4], [0.4, 0.6], [0.6, 0.6], [0.6, 0.4]];
        Blocks::new(&[building(&[outer, hole], 100.0)], 4096)
    }

    #[test]
    fn a_courtyard_is_open_and_the_roof_stands_on_the_ground() {
        let b = courtyard();
        let ground = |_: [f32; 2]| 40.0;
        assert_eq!(b.roof([0.3, 0.3], ground), Some(140.0));
        assert_eq!(b.roof([0.5, 0.5], ground), None, "courtyard");
        assert_eq!(b.roof([0.1, 0.5], ground), None);
    }

    #[test]
    fn a_path_meets_the_wall_facing_it() {
        let b = courtyard();
        let ground = |_: [f32; 2]| 0.0;
        let hit = b
            .wall([0.0, 0.5], [1.0, 0.0], 1.0, 0.0, 50.0, ground)
            .unwrap();
        assert!((hit.t - 0.25).abs() < 1e-9, "{hit:?}");
        assert_eq!(hit.top, 100.0);
        assert!((hit.normal[0] + 1.0).abs() < 1e-9, "faces west: {hit:?}");
        let wide = b
            .wall([0.0, 0.5], [1.0, 0.0], 1.0, 0.05, 50.0, ground)
            .unwrap();
        assert!((wide.t - 0.2).abs() < 1e-9, "{wide:?}");
        assert_eq!(
            b.wall([0.0, 0.5], [1.0, 0.0], 0.2, 0.0, 50.0, ground),
            None,
            "short"
        );
        assert_eq!(
            b.wall([0.0, 0.5], [1.0, 0.0], 1.0, 0.0, 100.0, ground),
            None,
            "over the roof"
        );
        assert_eq!(
            b.wall([0.0, 0.1], [1.0, 0.0], 1.0, 0.1, 50.0, ground),
            None,
            "passes by"
        );
        let corner = b
            .wall([0.0, 0.1], [1.0, 0.0], 1.0, 0.2, 50.0, ground)
            .unwrap();
        assert!(corner.t > 0.0 && corner.t < 0.25, "{corner:?}");
    }

    #[test]
    fn a_path_out_of_the_courtyard_meets_its_wall_and_one_inside_at_once() {
        let b = courtyard();
        let ground = |_: [f32; 2]| 0.0;
        let hit = b
            .wall([0.5, 0.5], [0.0, -1.0], 1.0, 0.0, 50.0, ground)
            .unwrap();
        assert!((hit.t - 0.1).abs() < 1e-3, "{hit:?}");
        assert!(
            (hit.normal[1] - 1.0).abs() < 1e-9,
            "faces south, into the yard: {hit:?}"
        );
        let inside = b
            .wall([0.3, 0.5], [0.0, 1.0], 1.0, 0.0, 50.0, ground)
            .unwrap();
        assert_eq!(inside.t, 0.0);
        assert!(
            (inside.normal[0] + 1.0).abs() < 1e-9,
            "out the west wall: {inside:?}"
        );
    }

    #[test]
    fn blocks_cross_once_and_come_back_from_the_kept() {
        let shared = Shared::new(Arc::new(courtyard()));
        let (mut sent, mut kept) = (SentBlocks::default(), KeptBlocks::default());
        let mut frames = Vec::new();
        for _ in 0..2 {
            let mut s = shared.clone();
            sent.strip(&mut s, &mut FRAME_POINTS.clone());
            let bytes = postcard::to_allocvec(&s).unwrap();
            frames.push(bytes.len());
            let mut back: Shared = postcard::from_bytes(&bytes).unwrap();
            kept.fill(&mut back);
            let b = back.blocks.expect("filled");
            assert_eq!(b.roof([0.3, 0.3], |_| 0.0), Some(100.0));
        }
        assert!(frames[1] < 16 && frames[0] > 40, "{frames:?}");
    }

    #[test]
    fn blocks_past_the_frame_budget_wait_for_a_later_frame() {
        let shared = Shared::new(Arc::new(courtyard()));
        let (mut sent, mut kept) = (SentBlocks::default(), KeptBlocks::default());
        let mut s = shared.clone();
        sent.strip(&mut s, &mut 3);
        kept.fill(&mut s);
        assert!(s.blocks.is_none(), "not loaded yet");
        let mut s = shared.clone();
        let mut budget = 100;
        sent.strip(&mut s, &mut budget);
        kept.fill(&mut s);
        assert_eq!(budget, 92);
        assert!(s.blocks.is_some(), "sent with the next");
    }
}
