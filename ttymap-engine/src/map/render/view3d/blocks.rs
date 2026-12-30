//! A near tile's buildings as solid blocks, for a plugin to ask what
//! stands over a point or in the way of a path: each footprint as drawn,
//! courtyards open, solid from the ground up to its roof; and its raised
//! ways' decks as slabs in the air. A frame carries them to the parent
//! once per tile (`SentBlocks`, `KeptBlocks`).

use std::hash::{DefaultHasher, Hash, Hasher};
use std::num::NonZeroUsize;
use std::sync::{Arc, OnceLock};

use lru::LruCache;
use serde::{Deserialize, Serialize};

use super::deck::{Deck, Laid, band, mitres};
use super::scene::Building;
use super::stream::{Afloat, Stream};
use super::tunnel::Bore;

/// Cells across a tile in the index.
const CELLS: usize = 64;
/// Tiles' blocks the engine remembers having sent, and twice as many
/// the parent keeps: both see the same tiles in the same order, so all
/// the engine leaves out are kept.
const SENT: usize = 64;
/// Most points of new blocks a frame carries, about 3 MB: a frame stays
/// well within what the pipe takes.
pub(super) const FRAME_POINTS: usize = 600_000;

/// Metres a deck's slab reaches down under its top.
pub(super) const DECK_DEPTH: f32 = 2.0;

/// Metres over a deck's top within which what is on it passes through
/// the buildings standing on it.
const ON_DECK: f32 = 5.0;

/// Metres under a deck within which a way that joins it is the same
/// road: no car fits between them, so there only the joining way counts.
const JOINED: f32 = 4.5;

/// A raised way's deck as drawn: its line in tile units, metres from
/// kerb to kerb and over the ground, how it comes down, and the decks
/// that join it, each by its place among the tile's.
#[derive(Serialize, Deserialize)]
pub(super) struct Slab {
    pub(super) line: Vec<[f32; 2]>,
    pub(super) width: f32,
    pub(super) high: f32,
    pub(super) deck: Deck,
    pub(super) joined: Vec<u32>,
}

/// One tile's buildings, in the tile's units (`extent` across), and its
/// decks.
#[derive(Serialize, Deserialize)]
pub struct Blocks {
    extent: i32,
    points: Vec<[i32; 2]>,
    /// Where each ring ends in `points`.
    rings: Vec<u32>,
    /// Where each building's rings end in `rings`, the outer one first,
    /// and its roof in metres over the ground under its middle.
    buildings: Vec<(u32, f32)>,
    slabs: Vec<Slab>,
    bores: Vec<Bore>,
    #[serde(default)]
    streams: Vec<Stream>,
    /// Stands for the content: equal blocks have equal ids.
    #[serde(skip)]
    id: u64,
    #[serde(skip)]
    index: OnceLock<Index>,
    /// Each stream's line's box, once asked about.
    #[serde(skip)]
    stream_boxes: OnceLock<Vec<[f64; 4]>>,
}

impl Default for Blocks {
    fn default() -> Self {
        Blocks::new(&[], Vec::new(), Vec::new(), 4096)
    }
}

impl std::fmt::Debug for Blocks {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let (b, d) = (self.buildings.len(), self.slabs.len());
        write!(f, "Blocks({b} buildings, {d} decks)")
    }
}

/// Each building's box and middle in tile units as drawn, and the
/// buildings over each of `CELLS` × `CELLS` cells.
struct Index {
    boxes: Vec<[f64; 4]>,
    middles: Vec<[f32; 2]>,
    starts: Vec<u32>,
    ids: Vec<u32>,
    /// Each deck's line's box.
    slabs: Vec<[f64; 4]>,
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
    pub(super) fn new(
        buildings: &[Building],
        slabs: Vec<Slab>,
        bores: Vec<Bore>,
        extent: i32,
    ) -> Self {
        let rings = || buildings.iter().flat_map(|b| &b.rings);
        let mut b = Blocks {
            extent,
            points: Vec::with_capacity(rings().map(Vec::len).sum()),
            rings: Vec::with_capacity(rings().count()),
            buildings: Vec::with_capacity(buildings.len()),
            slabs,
            bores,
            streams: Vec::new(),
            id: 0,
            index: OnceLock::new(),
            stream_boxes: OnceLock::new(),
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

    /// With the waterways a boat floats on, as drawn.
    pub(super) fn with_streams(mut self, streams: Vec<Stream>) -> Self {
        self.streams = streams;
        self.id = self.hash();
        self
    }

    /// Bytes the blocks hold, without the index a question builds.
    pub(super) fn bytes(&self) -> usize {
        size_of::<Self>()
            + self.points.capacity() * size_of::<[i32; 2]>()
            + self.rings.capacity() * size_of::<u32>()
            + self.buildings.capacity() * size_of::<(u32, f32)>()
            + self
                .slabs
                .iter()
                .map(|d| {
                    size_of::<Slab>()
                        + (d.line.capacity() + d.deck.along.capacity()) * 8
                        + d.joined.capacity() * 4
                })
                .sum::<usize>()
            + self
                .bores
                .iter()
                .map(|b| size_of::<Bore>() + b.line.capacity() * 8)
                .sum::<usize>()
            + self
                .streams
                .iter()
                .map(|s| size_of::<Stream>() + s.line.capacity() * 8)
                .sum::<usize>()
    }

    /// Its road tunnels.
    pub(super) fn bores(&self) -> &[Bore] {
        &self.bores
    }

    /// Points it carries, to share a frame's room.
    fn len(&self) -> usize {
        let lines = self.slabs.iter().map(|d| d.line.len());
        self.points.len()
            + lines
                .chain(self.bores.iter().map(|b| b.line.len()))
                .chain(self.streams.iter().map(|s| s.line.len()))
                .sum::<usize>()
    }

    fn hash(&self) -> u64 {
        let mut h = DefaultHasher::new();
        self.extent.hash(&mut h);
        self.points.hash(&mut h);
        self.rings.hash(&mut h);
        for (end, top) in &self.buildings {
            (end, top.to_bits()).hash(&mut h);
        }
        for d in &self.slabs {
            let k = &d.deck;
            let f = d.line.iter().flatten().chain(&k.along);
            let f = f
                .chain(&k.ends)
                .chain(&k.within)
                .chain(k.lift.iter().flatten());
            let f = f.chain([&d.width, &d.high]);
            f.for_each(|v| v.to_bits().hash(&mut h));
            d.joined.hash(&mut h);
        }
        for b in &self.bores {
            let f = b.line.iter().flatten().chain([&b.width]);
            f.for_each(|v| v.to_bits().hash(&mut h));
            b.mouth.hash(&mut h);
            b.way.hash(&mut h);
        }
        for s in &self.streams {
            let f = s.line.iter().flatten().chain([&s.width]);
            f.for_each(|v| v.to_bits().hash(&mut h));
        }
        h.finish()
    }

    fn index(&self) -> &Index {
        self.index.get_or_init(|| {
            let mut boxes = Vec::with_capacity(self.buildings.len());
            let mut middles = Vec::with_capacity(self.buildings.len());
            let mut cells = vec![Vec::new(); CELLS * CELLS];
            for i in 0..self.buildings.len() {
                let (_, outer) = self.span(i);
                let (mut lo, mut hi) = ([f32::MAX; 2], [f32::MIN; 2]);
                for p in &self.points[outer.clone()] {
                    let p = self.tile(p);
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
            let slabs = self
                .slabs
                .iter()
                .map(|d| {
                    let (mut lo, mut hi) = ([f64::MAX; 2], [f64::MIN; 2]);
                    for p in &d.line {
                        for k in 0..2 {
                            lo[k] = lo[k].min(f64::from(p[k]));
                            hi[k] = hi[k].max(f64::from(p[k]));
                        }
                    }
                    [lo[0], lo[1], hi[0], hi[1]]
                })
                .collect();
            Index {
                boxes,
                middles,
                starts,
                ids,
                slabs,
            }
        })
    }

    /// `p` in tile units as the scene reads it, so the ground under a
    /// middle is the drawn one's.
    fn tile(&self, p: &[i32; 2]) -> [f32; 2] {
        let scale = 1.0 / self.extent as f32;
        p.map(|v| v as f32 * scale)
    }

    /// Point `k` in tile units.
    fn point(&self, k: usize) -> V {
        self.tile(&self.points[k]).map(f64::from)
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

    fn inside(&self, i: usize, p: V) -> bool {
        let mut inside = false;
        for (a, b) in self.edges(i) {
            let (a, b) = (self.point(a), self.point(b));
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
                (b[0]..=b[2]).contains(&p[0]) && (b[1]..=b[3]).contains(&p[1]) && self.inside(i, p)
            })
            .map(|i| self.top(ix, i, &ground))
            .reduce(f32::max)
    }

    /// The first building whose roof stands above `alt`, but where a
    /// deck runs through it at most `ON_DECK` under that, or deck whose
    /// slab reaches it, that a disc of radius `r` meets going `len` from
    /// `s` along the unit `u` (tile units), `m` metres a tile unit, the
    /// ground read by `ground`.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn wall(
        &self,
        s: V,
        u: V,
        len: f64,
        r: f64,
        alt: f32,
        m: f32,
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
            if let Some((t, normal)) = self.meet(i, s, u, limit, r) {
                // A bridge's tower or anchorage its deck goes through is no
                // wall to what is on the deck.
                let at = [s[0] + u[0] * t, s[1] + u[1] * t];
                let on = self.deck(at, alt + DECK_DEPTH, m, &ground);
                if on.is_some_and(|d| alt - d <= ON_DECK) {
                    continue;
                }
                best = Some(Hit { t, top, normal });
            }
        }
        for (i, b) in ix.slabs.iter().enumerate() {
            let reach = f64::from(self.slabs[i].width / m);
            if b[2] + reach < lo[0]
                || b[0] - reach > hi[0]
                || b[3] + reach < lo[1]
                || b[1] - reach > hi[1]
            {
                continue;
            }
            let near =
                |b: [f64; 4]| !(b[2] < lo[0] || b[0] > hi[0] || b[3] < lo[1] || b[1] > hi[1]);
            self.pieces(i, m, near, &ground, |piece| {
                let Some(q) = piece.reaching(alt) else {
                    return;
                };
                let limit = best.map_or(len, |h| h.t);
                let edges = || (0..4).map(|k| (q[k], q[(k + 1) % 4]));
                if let Some((t, normal)) = meet(edges, inside(&q, s), s, u, limit, r) {
                    let at = [s[0] + u[0] * t, s[1] + u[1] * t];
                    let top = piece.top(at);
                    if !self.joins_under(i, at, top, m, &ground) {
                        best = Some(Hit { t, top, normal });
                    }
                }
            });
        }
        best
    }

    /// Where a disc of radius `r` going from `s` along `u` first touches
    /// building `i` within `limit`, and the wall's outward normal there.
    fn meet(&self, i: usize, s: V, u: V, limit: f64, r: f64) -> Option<(f64, V)> {
        let edges = || self.edges(i).map(|(a, b)| (self.point(a), self.point(b)));
        meet(edges, self.inside(i, s), s, u, limit, r)
    }

    /// The top in metres above sea of the highest deck over `p` (tile
    /// units) no higher than `alt`, `m` metres a tile unit, its ground
    /// read by `ground`; `None` where there is none.
    pub(super) fn deck(
        &self,
        p: V,
        alt: f32,
        m: f32,
        ground: impl Fn([f32; 2]) -> f32,
    ) -> Option<f32> {
        let ix = self.index();
        let mut best: Option<f32> = None;
        for (i, b) in ix.slabs.iter().enumerate() {
            let reach = f64::from(self.slabs[i].width / m);
            if p[0] < b[0] - reach
                || p[0] > b[2] + reach
                || p[1] < b[1] - reach
                || p[1] > b[3] + reach
            {
                continue;
            }
            let near = |b: [f64; 4]| contains(b, p);
            self.pieces(i, m, near, &ground, |piece| {
                if !inside(&piece.p, p) {
                    return;
                }
                let top = piece.top(p);
                if top <= alt
                    && best.is_none_or(|b| top > b)
                    && !self.joins_under(i, p, top, m, &ground)
                {
                    best = Some(top);
                }
            });
        }
        best
    }

    /// The band of its waterways over `p` (tile units) whose middle line
    /// is nearest, `m` metres a tile unit: its width in metres, the
    /// metres above sea of its surface, its ground read by `ground`, and
    /// its line's way, a unit step (x east, y south).
    pub(super) fn stream(
        &self,
        p: V,
        m: f32,
        ground: impl Fn([f32; 2]) -> f32,
    ) -> Option<(f32, f32, V)> {
        let boxes = self.stream_boxes.get_or_init(|| {
            (self.streams.iter())
                .map(|s| {
                    let (mut lo, mut hi) = ([f64::MAX; 2], [f64::MIN; 2]);
                    for p in &s.line {
                        for k in 0..2 {
                            lo[k] = lo[k].min(f64::from(p[k]));
                            hi[k] = hi[k].max(f64::from(p[k]));
                        }
                    }
                    [lo[0], lo[1], hi[0], hi[1]]
                })
                .collect()
        });
        let mut offs = Vec::new();
        let mut best: Option<(&Stream, Afloat)> = None;
        for (s, b) in self.streams.iter().zip(boxes) {
            let reach = f64::from(s.width / m);
            if p[0] < b[0] - reach
                || p[0] > b[2] + reach
                || p[1] < b[1] - reach
                || p[1] > b[3] + reach
            {
                continue;
            }
            if let Some(a) = s.at(p, m, &mut offs)
                && best.is_none_or(|(_, b)| a.off < b.off)
            {
                best = Some((s, a));
            }
        }
        best.map(|(s, a)| (s.width, ground(a.level), a.along))
    }

    /// Whether a deck that joins deck `i` runs under `p` (tile units)
    /// within `JOINED` of its top there, `top`: `m` metres a tile unit,
    /// the ground read by `ground`.
    fn joins_under(
        &self,
        i: usize,
        p: V,
        top: f32,
        m: f32,
        ground: &impl Fn([f32; 2]) -> f32,
    ) -> bool {
        let mut under = false;
        for &k in &self.slabs[i].joined {
            if under {
                break;
            }
            let near = |b: [f64; 4]| contains(b, p);
            self.pieces(k as usize, m, near, ground, |piece| {
                if inside(&piece.p, p) {
                    let z = piece.top(p);
                    under |= z <= top && top - z < JOINED;
                }
            });
        }
        under
    }

    /// Each piece of deck `i` within the tile as drawn, between the cuts
    /// where its slope changes, whose box meets `keep`: `m` metres a tile
    /// unit, the ground read by `ground`.
    fn pieces(
        &self,
        i: usize,
        m: f32,
        keep: impl Fn([f64; 4]) -> bool,
        ground: &impl Fn([f32; 2]) -> f32,
        mut each: impl FnMut(&Piece),
    ) {
        let Slab {
            line,
            width,
            high,
            deck: d,
            ..
        } = &self.slabs[i];
        let n = line.len();
        let [s0, s1] = d.within;
        if n < 2 || s0 >= s1 {
            return;
        }
        let mut offs = Vec::with_capacity(n);
        mitres(line, width / 2.0 / m, &mut offs);
        let laid = Laid::new(d, line, *high, m, |p| ([p[0], p[1], ground(p)], 0.0));
        for step in laid.walk() {
            let corners = step.corners(band(line, &offs, step.seg));
            let p = corners.map(|(p, _)| p.map(f64::from));
            let (mut lo, mut hi) = ([f64::MAX; 2], [f64::MIN; 2]);
            for q in &p {
                for k in 0..2 {
                    lo[k] = lo[k].min(q[k]);
                    hi[k] = hi[k].max(q[k]);
                }
            }
            if !keep([lo[0], lo[1], hi[0], hi[1]]) {
                continue;
            }
            let z = corners.map(|(p, s)| laid.raise(p, s, step.knee)[2]);
            each(&Piece { p, z });
        }
    }
}

/// A piece of a deck: its corners in tile units, one kerb's from end to
/// end then the other's back, and its top at each in metres above sea.
struct Piece {
    p: [V; 4],
    z: [f32; 4],
}

impl Piece {
    /// How far along from its first end and across from its first kerb
    /// `q` lies, each 0 to 1.
    fn on(&self, q: V) -> (f64, f64) {
        let p = &self.p;
        let fraction = |a: V, b: V, d: f64| {
            let e = sub(b, a);
            let l = dot(e, e);
            if l > 0.0 {
                (dot(sub(q, a), e) / l).clamp(0.0, 1.0)
            } else {
                d
            }
        };
        let mid = |a: V, b: V| [(a[0] + b[0]) / 2.0, (a[1] + b[1]) / 2.0];
        let f = fraction(mid(p[0], p[3]), mid(p[1], p[2]), 0.0);
        let at = |a: V, b: V| [a[0] + (b[0] - a[0]) * f, a[1] + (b[1] - a[1]) * f];
        (f, fraction(at(p[0], p[1]), at(p[3], p[2]), 0.5))
    }

    /// Its top at `q`, between its corners'.
    fn top(&self, q: V) -> f32 {
        let (f, g) = self.on(q);
        let (f, g) = (f as f32, g as f32);
        let z = &self.z;
        let (a, b) = (z[0] + (z[1] - z[0]) * f, z[3] + (z[2] - z[3]) * f);
        a + (b - a) * g
    }

    /// The part of it along whose middle its slab reaches `alt`: the top
    /// above it and the underside below, as a ring wound as buildings'.
    fn reaching(&self, alt: f32) -> Option<[V; 4]> {
        let z = [(self.z[0] + self.z[3]) / 2.0, (self.z[1] + self.z[2]) / 2.0];
        let (lo, hi) = (alt, alt + DECK_DEPTH);
        let dz = z[1] - z[0];
        let (fa, fb) = if dz == 0.0 {
            if z[0] <= lo || z[0] >= hi {
                return None;
            }
            (0.0, 1.0)
        } else {
            let (a, b) = ((lo - z[0]) / dz, (hi - z[0]) / dz);
            (a.min(b).max(0.0), a.max(b).min(1.0))
        };
        if fa >= fb {
            return None;
        }
        let p = &self.p;
        let at = |a: V, b: V, f: f32| {
            let f = f64::from(f);
            [a[0] + (b[0] - a[0]) * f, a[1] + (b[1] - a[1]) * f]
        };
        let mut q = [
            at(p[0], p[1], fa),
            at(p[0], p[1], fb),
            at(p[3], p[2], fb),
            at(p[3], p[2], fa),
        ];
        let area: f64 = (0..4).map(|k| cross(q[k], q[(k + 1) % 4])).sum();
        if area < 0.0 {
            q.reverse();
        }
        Some(q)
    }
}

/// Whether `p` lies in the box `b`.
fn contains(b: [f64; 4], p: V) -> bool {
    (b[0]..=b[2]).contains(&p[0]) && (b[1]..=b[3]).contains(&p[1])
}

/// Whether `p` lies in the ring `q`.
fn inside(q: &[V], p: V) -> bool {
    let mut inside = false;
    for k in 0..q.len() {
        let (a, b) = (q[k], q[(k + 1) % q.len()]);
        if (a[1] > p[1]) != (b[1] > p[1])
            && p[0] < a[0] + (p[1] - a[1]) / (b[1] - a[1]) * (b[0] - a[0])
        {
            inside = !inside;
        }
    }
    inside
}

/// Where a disc of radius `r` going from `s` along `u` first touches the
/// walls `edges` within `limit`, at once when `inside` them, and the
/// wall's outward normal there.
fn meet<I: Iterator<Item = (V, V)>>(
    edges: impl Fn() -> I,
    inside: bool,
    s: V,
    u: V,
    limit: f64,
    r: f64,
) -> Option<(f64, V)> {
    // Starting in it or on it: out through the nearest wall.
    let near = edges()
        .map(|(a, b)| (point_segment(s, a, b), a, b))
        .min_by(|x, y| x.0.total_cmp(&y.0))?;
    if near.0 <= r || inside {
        return Some((0.0, outward(near.1, near.2)));
    }
    let mut best: Option<(f64, V)> = None;
    let mut take = |t: f64, n: V| {
        if t <= best.map_or(limit, |b| b.0) {
            best = Some((t, n));
        }
    };
    for (a, b) in edges() {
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

pub(super) fn ray_circle(s: V, u: V, c: V, r: f64) -> Option<f64> {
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
    pub(super) id: u64,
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
        let points = shared.blocks.as_ref().map_or(0, |b| b.len());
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
    use crate::map::render::view3d::camera::Bounds;
    use crate::map::render::view3d::deck::Deck;
    use crate::map::render::view3d::scene::Vertex;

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
        Blocks::new(
            &[building(&[outer, hole], 100.0)],
            Vec::new(),
            Vec::new(),
            4096,
        )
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
            .wall([0.0, 0.5], [1.0, 0.0], 1.0, 0.0, 50.0, 1000.0, ground)
            .unwrap();
        assert!((hit.t - 0.25).abs() < 1e-9, "{hit:?}");
        assert_eq!(hit.top, 100.0);
        assert!((hit.normal[0] + 1.0).abs() < 1e-9, "faces west: {hit:?}");
        let wide = b
            .wall([0.0, 0.5], [1.0, 0.0], 1.0, 0.05, 50.0, 1000.0, ground)
            .unwrap();
        assert!((wide.t - 0.2).abs() < 1e-9, "{wide:?}");
        assert_eq!(
            b.wall([0.0, 0.5], [1.0, 0.0], 0.2, 0.0, 50.0, 1000.0, ground),
            None,
            "short"
        );
        assert_eq!(
            b.wall([0.0, 0.5], [1.0, 0.0], 1.0, 0.0, 100.0, 1000.0, ground),
            None,
            "over the roof"
        );
        assert_eq!(
            b.wall([0.0, 0.1], [1.0, 0.0], 1.0, 0.1, 50.0, 1000.0, ground),
            None,
            "passes by"
        );
        let corner = b
            .wall([0.0, 0.1], [1.0, 0.0], 1.0, 0.2, 50.0, 1000.0, ground)
            .unwrap();
        assert!(corner.t > 0.0 && corner.t < 0.25, "{corner:?}");
    }

    #[test]
    fn a_path_out_of_the_courtyard_meets_its_wall_and_one_inside_at_once() {
        let b = courtyard();
        let ground = |_: [f32; 2]| 0.0;
        let hit = b
            .wall([0.5, 0.5], [0.0, -1.0], 1.0, 0.0, 50.0, 1000.0, ground)
            .unwrap();
        assert!((hit.t - 0.1).abs() < 1e-3, "{hit:?}");
        assert!(
            (hit.normal[1] - 1.0).abs() < 1e-9,
            "faces south, into the yard: {hit:?}"
        );
        let inside = b
            .wall([0.3, 0.5], [0.0, 1.0], 1.0, 0.0, 50.0, 1000.0, ground)
            .unwrap();
        assert_eq!(inside.t, 0.0);
        assert!(
            (inside.normal[0] + 1.0).abs() < 1e-9,
            "out the west wall: {inside:?}"
        );
    }

    /// Metres a tile unit in the decks' tests: the tile is 1 km across.
    const M: f32 = 1000.0;

    /// A deck `width` m wide and `high` m up from `a` to `b`, coming
    /// down to `ends` m, all of it within the tile.
    fn slab(a: [f32; 2], b: [f32; 2], width: f32, high: f32, ends: [f32; 2]) -> Slab {
        let len = (b[0] - a[0]).hypot(b[1] - a[1]);
        Slab {
            line: vec![a, b],
            width,
            high,
            deck: Deck {
                way: 0,
                ring: 0,
                ends,
                inset: [0.0; 2],
                along: vec![0.0, len],
                within: [0.0, len],
                lift: Vec::new(),
            },
            joined: Vec::new(),
        }
    }

    /// A viaduct 20 m wide and 12 m up along y = 0.5 from x = 0.2 to 0.8,
    /// its ramps down to the ground 200 m long, and over it one 24 m up
    /// along x = 0.5 crossing the whole tile, on flat ground 10 m up.
    fn decks() -> Blocks {
        let low = slab([0.2, 0.5], [0.8, 0.5], 20.0, 12.0, [0.0, 0.0]);
        let high = slab([0.5, 0.0], [0.5, 1.0], 20.0, 24.0, [24.0, 24.0]);
        Blocks::new(&[], vec![low, high], Vec::new(), 4096)
    }

    const GROUND: fn([f32; 2]) -> f32 = |_| 10.0;

    #[test]
    fn a_deck_answers_its_top_under_a_height_and_nothing_under_it() {
        let b = decks();
        let deck = |p: V, alt: f32| b.deck(p, alt, M, GROUND);
        assert_eq!(deck([0.45, 0.5], f32::INFINITY), Some(22.0), "on it");
        assert_eq!(deck([0.45, 0.505], 30.0), Some(22.0), "near its kerb");
        assert_eq!(deck([0.45, 0.52], 30.0), None, "past its kerb");
        assert_eq!(deck([0.45, 0.5], 21.0), None, "under it");
        assert_eq!(deck([0.1, 0.5], 100.0), None, "past its end");
    }

    #[test]
    fn crossing_decks_each_answer_from_above_their_top() {
        let b = decks();
        let deck = |alt: f32| b.deck([0.5, 0.5], alt, M, GROUND);
        assert_eq!(deck(f32::INFINITY), Some(34.0));
        assert_eq!(deck(30.0), Some(22.0), "between them");
        assert_eq!(deck(20.0), None, "under both");
    }

    #[test]
    fn a_ramp_meets_the_ground_with_no_step() {
        let b = decks();
        let deck = |x: f32| b.deck([f64::from(x), 0.5], 100.0, M, GROUND).unwrap();
        assert_eq!(deck(0.2), 10.0, "at its foot");
        assert!((deck(0.3) - 16.0).abs() < 1e-3, "6% up");
        assert!((deck(0.4) - 22.0).abs() < 1e-3, "at the top");
        // Climbed a metre at a time, the slab is never in the way.
        let (mut x, mut alt) = (0.15f64, 10.0f32);
        while x < 0.45 {
            let ahead = b.wall([x, 0.5], [1.0, 0.0], 0.001, 0.0, alt + 0.3, M, GROUND);
            assert_eq!(ahead, None, "a step at {x}");
            x += 0.001;
            alt = b.deck([x, 0.5], alt + 0.5, M, GROUND).unwrap_or(10.0);
        }
        assert!((alt - 22.0).abs() < 1e-3, "{alt}");
    }

    #[test]
    fn a_known_bridge_comes_down_to_the_ground_its_ramp_lands_on() {
        // 30 m above sea all along, landing at x = 0.2 and going on at
        // x = 0.8 into a way 12 m up.
        let mut s = slab([0.2, 0.5], [0.8, 0.5], 20.0, 12.0, [0.0, 12.0]);
        s.deck.lift = vec![[0.0, 30.0], [0.6, 30.0]];
        let b = Blocks::new(&[], vec![s], Vec::new(), 4096);
        let deck = |x: f32| b.deck([f64::from(x), 0.5], 100.0, M, GROUND).unwrap();
        assert_eq!(deck(0.2), 10.0, "at its foot");
        assert!((deck(0.25) - 13.0).abs() < 1e-3, "6% up");
        assert!((deck(0.5) - 28.0).abs() < 1e-3, "still 6% up");
        assert_eq!(deck(0.55), 30.0, "at its height");
        assert_eq!(deck(0.79), 30.0, "where it goes on");
    }

    #[test]
    fn a_path_meets_a_deck_side_only_at_its_slab() {
        let b = decks();
        // South across the low viaduct at x = 0.3, where it is 16 m up.
        let across = |alt: f32| b.wall([0.3, 0.45], [0.0, 1.0], 0.1, 0.0, alt, M, GROUND);
        let hit = across(15.0).expect("its side");
        assert!((hit.t - 0.04).abs() < 1e-6, "{hit:?}");
        assert!((hit.normal[1] + 1.0).abs() < 1e-9, "faces north: {hit:?}");
        assert!((hit.top - 16.0).abs() < 1e-3, "{hit:?}");
        assert_eq!(across(16.5), None, "over it");
        assert_eq!(across(13.5), None, "under it");
        // Along under the high deck, and into it at its height.
        let along = |alt: f32| b.wall([0.5, 0.1], [0.0, 1.0], 0.3, 0.0, alt, M, GROUND);
        assert_eq!(along(30.0), None, "flying under a bridge");
        let side = b.wall([0.4, 0.3], [1.0, 0.0], 0.2, 0.0, 33.0, M, GROUND);
        let side = side.expect("its side");
        assert!((side.t - 0.09).abs() < 1e-6, "{side:?}");
        assert!((side.normal[0] + 1.0).abs() < 1e-9, "faces west: {side:?}");
    }

    /// A ramp 7 m wide up from the ground at x = 0.2 to 12 m at x = 0.4,
    /// on to x = 0.5, and 5 m beside it a road 22 m wide 12 m up along the
    /// whole tile, that the ramp joins or not, on flat ground 10 m up.
    fn beside_a_road(joins: bool) -> Blocks {
        let ramp = slab([0.2, 0.5], [0.5, 0.5], 7.0, 12.0, [0.0, 12.0]);
        let mut road = slab([0.0, 0.505], [1.0, 0.505], 22.0, 12.0, [12.0, 12.0]);
        if joins {
            road.joined = vec![0];
        }
        Blocks::new(&[], vec![ramp, road], Vec::new(), 4096)
    }

    #[test]
    fn a_road_counts_over_a_ramp_but_where_the_ramp_joins_it_just_under_it() {
        for joins in [false, true] {
            let b = beside_a_road(joins);
            let deck = |x: f64| b.deck([x, 0.5], f32::INFINITY, M, GROUND).unwrap();
            assert_eq!(deck(0.3), 22.0, "joins {joins}: 6 m over the ramp");
            let near = deck(0.38);
            let ahead = b.wall([0.37, 0.5], [1.0, 0.0], 0.01, 0.0, 21.0, M, GROUND);
            if joins {
                assert!((near - 20.8).abs() < 1e-3, "the ramp: {near}");
                assert_eq!(ahead, None);
            } else {
                assert_eq!(near, 22.0);
                assert!(ahead.is_some_and(|h| h.top == 22.0), "{ahead:?}");
            }
        }
    }

    /// Ways' properties and points, and buildings' heights, bases and
    /// rings, in a tile's units.
    type Ways<'a> = &'a [(&'a [(&'a str, &'a str)], &'a [(i16, i16)])];
    type Roofs<'a> = &'a [(f64, f64, &'a [(i16, i16)])];

    /// The blocks of a tile of `ways` and `buildings`.
    fn tile(ways: Ways, buildings: Roofs) -> Arc<Blocks> {
        use crate::map::render::renderer::Renderer;
        use crate::map::render::view3d::scene::Scene;
        use crate::map::styler::{Schema, Styler};
        use crate::map::tile::decode::{DecodedTile, Feature, TileLayer, TilePoint};
        use crate::map::tile::{PropertyValue, Props};
        use crate::theme::ThemeId;

        let feature =
            |layer: &str, kind: &str, props: Vec<(&str, PropertyValue)>, pts: &[(i16, i16)]| {
                let mut p = Props::new();
                p.insert(Arc::from("$type"), PropertyValue::String(kind.into()));
                for (k, v) in props {
                    p.insert(Arc::from(k), v);
                }
                let (xs, ys) = (
                    pts.iter().map(|q| f64::from(q.0)),
                    pts.iter().map(|q| f64::from(q.1)),
                );
                Feature {
                    layer_name: Arc::from(layer),
                    properties: Arc::new(p),
                    points: Arc::new(vec![pts.iter().map(|&(x, y)| TilePoint { x, y }).collect()]),
                    min_x: xs.clone().fold(f64::MAX, f64::min),
                    max_x: xs.fold(f64::MIN, f64::max),
                    min_y: ys.clone().fold(f64::MAX, f64::min),
                    max_y: ys.fold(f64::MIN, f64::max),
                }
            };
        let value = |v: &str| match v.parse::<f64>() {
            Ok(n) => PropertyValue::Number(n),
            Err(_) => PropertyValue::String(v.into()),
        };
        let lines = ways
            .iter()
            .map(|(props, pts)| {
                let props = props.iter().map(|&(k, v)| (k, value(v))).collect();
                feature("transportation", "LineString", props, pts)
            })
            .collect();
        let roofs = buildings
            .iter()
            .map(|&(top, base, ring)| {
                let props = vec![
                    ("render_height", PropertyValue::Number(top)),
                    ("render_min_height", PropertyValue::Number(base)),
                ];
                feature("building", "Polygon", props, ring)
            })
            .collect();
        let mut tile = DecodedTile::empty();
        for (name, features) in [("transportation", lines), ("building", roofs)] {
            let tree = rstar::RTree::bulk_load(features);
            tile.layers
                .insert(name.to_string(), TileLayer { extent: 4096, tree });
        }
        let styler = Arc::new(Styler::new(ThemeId::Dark, Schema::OpenMapTiles));
        Scene::new(
            &tile,
            &Renderer::new(styler, "en".to_string(), 200, 120),
            BAY,
        )
        .blocks
        .clone()
    }

    /// Metres a tile unit at zoom 14 over Tokyo Bay, and the ground there.
    const BAY: f32 = 1988.0;
    const SHORE: fn([f32; 2]) -> f32 = |_| 3.0;

    /// Moves a point along `path` (a tile's units) from `alt` a metre at
    /// a time as a car does, standing on the deck at most 1.2 m over it or
    /// else the ground, and looking for a wall 0.8 m up: where it stands
    /// at the end, its biggest step, and where it first meets a wall.
    fn drive(b: &Blocks, path: &[(i16, i16)], alt: f32) -> (f32, f32, Option<V>) {
        drive_on(b, path, alt, SHORE)
    }

    /// As `drive`, over the ground `ground`.
    fn drive_on(
        b: &Blocks,
        path: &[(i16, i16)],
        mut alt: f32,
        ground: fn([f32; 2]) -> f32,
    ) -> (f32, f32, Option<V>) {
        let (mut step, mut wall) = (0.0f32, None);
        let unit = 1.0 / f64::from(BAY);
        for w in path.windows(2) {
            let v = |q: (i16, i16)| [f64::from(q.0) / 4096.0, f64::from(q.1) / 4096.0];
            let (a, b2) = (v(w[0]), v(w[1]));
            let len = ((b2[0] - a[0]).powi(2) + (b2[1] - a[1]).powi(2)).sqrt();
            let u = [(b2[0] - a[0]) / len, (b2[1] - a[1]) / len];
            let n = (len / unit).ceil() as usize;
            for k in 0..n {
                let p = [
                    a[0] + u[0] * len * k as f64 / n as f64,
                    a[1] + u[1] * len * k as f64 / n as f64,
                ];
                if wall.is_none()
                    && b.wall(p, u, len / n as f64, 0.0, alt + 0.8, BAY, ground)
                        .is_some()
                {
                    wall = Some(p);
                }
                let q = [p[0] + u[0] * len / n as f64, p[1] + u[1] * len / n as f64];
                let floor = ground(q.map(|v| v as f32));
                let under = b
                    .deck(q, alt + 1.2, BAY, ground)
                    .unwrap_or(floor)
                    .max(floor);
                step = step.max((under - alt).abs());
                alt = under;
            }
        }
        (alt, step, wall)
    }

    #[test]
    fn a_car_off_a_ramps_middle_gets_on_it_from_the_ground() {
        // A one-way ramp from the street up to a road, driven 2.5 m off
        // its middle: one wheel of a car 1.5 m off it.
        let ramp: &[(&str, &str)] = &[
            ("class", "motorway"),
            ("ramp", "1"),
            ("oneway", "1"),
            ("brunnel", "bridge"),
            ("layer", "1"),
        ];
        let street: &[(&str, &str)] = &[("class", "motorway"), ("ramp", "1"), ("oneway", "1")];
        let road: &[(&str, &str)] = &[("class", "motorway"), ("brunnel", "bridge"), ("layer", "1")];
        let b = tile(
            &[
                (street, &[(1000, 2000), (1500, 2000)]),
                (ramp, &[(1500, 2000), (2500, 2000)]),
                (road, &[(2500, 2000), (3500, 2000)]),
            ],
            &[],
        );
        let off = (2.5 * 4096.0 / BAY).round() as i16;
        let (alt, step, wall) = drive(&b, &[(1000, 2000 + off), (2400, 2000 + off)], 3.0);
        assert!((alt - 9.0).abs() < 0.01, "on the ramp's top: {alt}");
        assert!(step <= 0.3, "{step}");
        assert_eq!(wall, None);
    }

    #[test]
    fn a_short_bridge_lies_level_with_the_street() {
        // A 30 m bridge over a river, the street on at the ground each side.
        let street: &[(&str, &str)] = &[("class", "secondary")];
        let bridge: &[(&str, &str)] = &[
            ("class", "secondary"),
            ("brunnel", "bridge"),
            ("layer", "1"),
        ];
        let b = tile(
            &[
                (street, &[(1000, 2000), (1500, 2000)]),
                (bridge, &[(1500, 2000), (1562, 2000)]),
                (street, &[(1562, 2000), (2000, 2000)]),
            ],
            &[],
        );
        let (_, step, wall) = drive(&b, &[(1000, 2000), (2000, 2000)], 3.0);
        assert!(step <= 0.3, "{step}");
        assert_eq!(wall, None);
        let mid = [1531.0 / 4096.0, 2000.0 / 4096.0];
        let top = b.deck(mid, 100.0, BAY, SHORE);
        assert!(top.is_some_and(|t| (t - 3.0).abs() < 0.1), "{top:?}");
    }

    #[test]
    fn decks_side_by_side_stand_alike_over_a_hill() {
        // A carriageway on one long span beside its other carriageway on
        // short ones, 7 m apart, over a hill 6 m high in the middle.
        let way: &[(&str, &str)] = &[
            ("class", "motorway"),
            ("brunnel", "bridge"),
            ("layer", "2"),
            ("oneway", "1"),
        ];
        let long: Line = &[(100, 2000), (4000, 2000)];
        let short: Line = &[
            (100, 2014),
            (1000, 2014),
            (2000, 2014),
            (3000, 2014),
            (4000, 2014),
        ];
        let b = tile(&[(way, long), (way, short)], &[]);
        let hill: fn([f32; 2]) -> f32 = |p| 3.0 + 6.0 * (std::f32::consts::PI * p[0]).sin();
        let on = |x: i16, y: i16| [f64::from(x) / 4096.0, f64::from(y) / 4096.0];
        for x in [1500, 2000, 2600] {
            let alt = b.deck(on(x, 1990), 100.0, BAY, hill).unwrap();
            let (_, step, wall) = drive_on(&b, &[(x, 1990), (x, 2024)], alt, hill);
            assert!(step <= 0.3, "at {x}: {step}");
            assert_eq!(wall, None, "at {x}");
        }
    }

    type Point = (i16, i16);
    type Line = &'static [Point];
    type Roof = (f64, f64, Line);

    /// The Shiba-koen entrance in 14/14552/6453: the street, the ramp up
    /// at layer 1 and on at layer 2, and the main line it ends on, whose
    /// vertex there the tile drops, and that line on to the tile's edge.
    #[rustfmt::skip]
    const SHIBA: [Line; 7] = [
        &[(673, 890), (724, 891), (737, 888)],
        &[(737, 888), (807, 843), (824, 834), (845, 826), (868, 821), (892, 818), (917, 817),
          (973, 820), (1056, 837)],
        &[(1056, 837), (1133, 857), (1282, 902)],
        &[(-64, 627), (-20, 662), (8, 693), (23, 711), (65, 772), (101, 819), (119, 839),
          (143, 861), (166, 878), (202, 899), (222, 908), (280, 925), (317, 933), (510, 961),
          (575, 964), (605, 963), (646, 954), (710, 929), (822, 866), (866, 848), (889, 842),
          (911, 839), (960, 837), (1035, 849), (1456, 937), (1580, 957)],
        &[(1580, 957), (1905, 993), (2107, 1013)],
        &[(2107, 1013), (2406, 1018), (2428, 1017), (2460, 1013), (2474, 1010), (2499, 1001)],
        &[(2499, 1001), (2528, 986), (2560, 957), (2578, 926), (2587, 904), (2593, 881),
          (2597, 845), (2609, 518), (2610, -37), (2608, -64)],
    ];

    #[test]
    fn a_ramp_joins_the_road_it_meets_on_its_line() {
        let way = |ramp, layer| {
            let mut p = vec![
                ("class", "motorway"),
                ("brunnel", "bridge"),
                ("layer", layer),
            ];
            if ramp {
                p.push(("ramp", "1"));
            }
            p
        };
        let props = [
            vec![("class", "motorway"), ("ramp", "1")],
            way(true, "1"),
            way(true, "2"),
            way(false, "2"),
            way(false, "2"),
            way(false, "3"),
            way(false, "2"),
        ];
        let ways: Vec<_> = props.iter().zip(SHIBA).map(|(p, l)| (&p[..], l)).collect();
        let b = tile(&ways, &[]);
        let path: Vec<(i16, i16)> = SHIBA[0]
            .iter()
            .chain(&SHIBA[1][1..])
            .chain(&SHIBA[2][1..])
            .copied()
            .chain([(1456, 937)])
            .collect();
        for off in [-1.5, 0.0, 1.5] {
            let (alt, step, wall) = drive(&b, &beside(&path, off), 3.0);
            assert!(
                (alt - 15.0).abs() < 0.01,
                "{off} m right, on the main line: {alt}"
            );
            assert!(step <= 0.3, "{off} m right: {step}");
            assert_eq!(wall, None, "{off} m right");
        }
    }

    /// `path` moved `m` metres to its right, each vertex along the mean of
    /// its segments' normals.
    fn beside(path: &[Point], m: f64) -> Vec<Point> {
        let k = m * 4096.0 / f64::from(BAY);
        let normal = |a: Point, b: Point| {
            let (dx, dy) = (f64::from(b.0 - a.0), f64::from(b.1 - a.1));
            let l = dx.hypot(dy);
            [-dy / l, dx / l]
        };
        let n = path.len();
        (0..n)
            .map(|i| {
                let a = normal(path[i.max(1) - 1], path[i.max(1)]);
                let b = normal(path[i.min(n - 2)], path[i.min(n - 2) + 1]);
                let (nx, ny) = ((a[0] + b[0]) / 2.0, (a[1] + b[1]) / 2.0);
                let p = path[i];
                let at = |v: i16, d: f64| (f64::from(v) + d * k).round() as i16;
                (at(p.0, nx), at(p.1, ny))
            })
            .collect()
    }

    #[test]
    fn a_road_over_the_ramp_that_does_not_join_it_still_stops_and_holds() {
        let ramp = |layer| {
            vec![
                ("class", "motorway"),
                ("brunnel", "bridge"),
                ("layer", layer),
                ("ramp", "1"),
            ]
        };
        let road: Vec<_> = vec![("class", "motorway"), ("brunnel", "bridge"), ("layer", "2")];
        let props = [
            vec![("class", "motorway"), ("ramp", "1")],
            ramp("1"),
            ramp("2"),
            road.clone(),
            road.clone(),
            road.clone(),
            road.clone(),
            road,
        ];
        let over: Line = &[(885, -64), (885, 4160)];
        let lines = SHIBA.iter().copied().chain([over]);
        let ways: Vec<_> = props.iter().zip(lines).map(|(p, l)| (&p[..], l)).collect();
        let b = tile(&ways, &[]);
        let path: Vec<Point> = SHIBA[0].iter().chain(&SHIBA[1][1..]).copied().collect();
        let (_, _, wall) = drive(&b, &beside(&path, 1.5), 3.0);
        let x = wall.map(|p| p[0] * 4096.0);
        assert!(x.is_some_and(|x| (855.0..885.0).contains(&x)), "{x:?}");
        let top = b.deck([885.0 / 4096.0, 821.0 / 4096.0], f32::INFINITY, BAY, SHORE);
        assert_eq!(top, Some(15.0));
    }

    /// Rainbow Bridge's upper road, east and west, in 14/14552/6454 with
    /// the Shibaura anchorage, both towers and the Daiba anchorage, and
    /// on east in 14/14553/6454.
    #[rustfmt::skip]
    const RAINBOW: [Line; 4] = [
        &[(2193, -64), (2192, -39), (2196, 27), (2202, 65), (2213, 109), (2231, 155),
          (2251, 194), (2278, 232), (2311, 269), (2357, 307), (2384, 326), (2442, 357)],
        &[(2442, 357), (2520, 390), (3934, 940), (4130, 1012), (4160, 1021)],
        &[(4160, 1044), (4123, 1034), (3925, 962), (2512, 411), (2433, 378)],
        &[(-64, 976), (34, 1012), (63, 1021), (115, 1033)],
    ];
    #[rustfmt::skip]
    const DAIBA: [Line; 3] = [
        &[(115, 1033), (165, 1043), (193, 1046), (221, 1048), (280, 1049), (337, 1045),
          (393, 1036), (425, 1028), (499, 1005), (568, 979), (949, 809), (1046, 771),
          (1140, 738), (1239, 711), (1294, 698), (1385, 680), (1478, 669), (1518, 666),
          (1593, 665), (1664, 670), (1697, 674), (1773, 689), (1813, 699), (1887, 724),
          (1959, 755), (1996, 774), (2068, 817), (2104, 841), (2171, 897), (2232, 956),
          (2267, 997), (2300, 1040)],
        &[(109, 1056), (27, 1034), (-64, 1001)],
        &[(2300, 1040), (2405, 1187), (2515, 1346)],
    ];
    #[rustfmt::skip]
    const TOWERS: [Roof; 12] = [
        (30.0, 0.0, &[(2442, 319), (2408, 406), (2276, 355), (2310, 268)]),
        (45.0, 30.0, &[(2442, 319), (2408, 406), (2318, 371), (2350, 283)]),
        (31.0, 27.0, &[(2640, 416), (2650, 419), (2629, 473), (2620, 469)]),
        (126.0, 117.0, &[(2640, 416), (2650, 419), (2629, 473), (2620, 469)]),
        (126.0, 0.0, &[(2616, 478), (2620, 469), (2629, 473), (2626, 482)]),
        (126.0, 0.0, &[(2640, 416), (2644, 407), (2653, 411), (2650, 419)]),
        (31.0, 27.0, &[(3733, 843), (3743, 847), (3722, 900), (3713, 896)]),
        (126.0, 117.0, &[(3733, 843), (3743, 847), (3722, 900), (3713, 896)]),
        (126.0, 0.0, &[(3709, 906), (3713, 896), (3722, 900), (3719, 909)]),
        (126.0, 0.0, &[(3733, 843), (3737, 835), (3746, 838), (3743, 847)]),
        (30.0, 0.0, &[(3922, 998), (3957, 912), (4088, 964), (4054, 1050)]),
        (45.0, 30.0, &[(3922, 998), (3957, 912), (4046, 947), (4012, 1034)]),
    ];
    #[rustfmt::skip]
    const ANCHORAGE: [Roof; 2] = [
        (30.0, 0.0, &[(-64, 941), (-8, 964), (-42, 1050), (-64, 1042)]),
        (45.0, 30.0, &[(-64, 941), (-50, 947), (-64, 983)]),
    ];

    /// The two tiles of Rainbow Bridge, each with the road east over it.
    fn rainbow() -> [(Arc<Blocks>, Vec<Point>); 2] {
        let deck: &[(&str, &str)] = &[("class", "motorway"), ("brunnel", "bridge"), ("layer", "4")];
        let below: &[(&str, &str)] =
            &[("class", "motorway"), ("brunnel", "bridge"), ("layer", "2")];
        let west = tile(
            &RAINBOW[..3].iter().map(|&l| (deck, l)).collect::<Vec<_>>(),
            &TOWERS,
        );
        let east = tile(
            &[
                (deck, RAINBOW[3]),
                (deck, DAIBA[0]),
                (deck, DAIBA[1]),
                (below, DAIBA[2]),
            ],
            &ANCHORAGE,
        );
        let there = RAINBOW[0][2..].iter().chain(&RAINBOW[1][1..3]);
        let on = DAIBA[0][1..10].iter();
        [
            (west, there.copied().chain([(4090, 997)]).collect()),
            (
                east,
                [(0, 999)]
                    .into_iter()
                    .chain(RAINBOW[3][1..].iter().copied())
                    .chain(on.copied())
                    .collect(),
            ),
        ]
    }

    #[test]
    fn a_car_drives_over_rainbow_bridge_through_its_towers_and_anchorages() {
        let [(west, there), (east, on)] = rainbow();
        for (b, path) in [(west, there), (east, on)] {
            let (alt, step, wall) = drive(&b, &path, 27.0);
            assert!((alt - 27.0).abs() < 0.01, "{alt}");
            assert!(step <= 0.3, "{step}");
            assert_eq!(wall, None);
        }
    }

    #[test]
    fn a_tower_stops_what_flies_beside_the_bridge_or_high_over_it() {
        let [(west, _), _] = rainbow();
        let at = |x: i16, y: i16| [f64::from(x) / 4096.0, f64::from(y) / 4096.0];
        // South at the north leg of the west tower, off the deck, at its height.
        let beside = west.wall(at(2647, 353), [0.0, 1.0], 0.02, 0.0, 28.0, BAY, SHORE);
        assert!(beside.is_some_and(|h| h.top == 129.0), "{beside:?}");
        // East along the road 20 m over it, into the tower's top.
        let u = [0.932, 0.362];
        let over = west.wall(at(2520, 390), u, 0.04, 0.0, 47.0, BAY, SHORE);
        assert!(over.is_some_and(|h| h.top == 129.0), "{over:?}");
        // On the deck it goes through.
        let on = west.wall(at(2520, 390), u, 0.04, 0.0, 28.0, BAY, SHORE);
        assert_eq!(on, None);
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
