//! Road tunnels to drive through: each near tile's bores as its tile
//! holds them, and the lines of those a frame loaded followed from mouth
//! to mouth across tiles, with a floor from the ground at one mouth to
//! the ground at the other and walls at their kerbs.

use serde::{Deserialize, Serialize};

use super::relief::Relief;
use crate::geo;

/// Metres from a bore's floor to its roof.
pub(super) const ROOF: f32 = 5.0;
/// Metres over a bore's roof an eye that was in it still counts as in it:
/// a camera kept under the roof jumps a metre where the bore begins.
const EYE_HOLD_M: f32 = 1.5;
/// Metres within which the ends of two pieces of a bore meet: a tile
/// simplifies its stretch of a line on its own.
const JOIN_M: f64 = 8.0;
/// The most pieces followed from a point to a mouth.
const HOPS: usize = 64;
/// Metres a path is walked in to find where it leaves a bore.
const STEP_M: f64 = 0.25;
/// Metres between the points of a bore's lines as seen from inside, and
/// between its lamps, each `LAMP_M` long.
const LINE_M: f64 = 5.0;
const LAMPS_M: f64 = 20.0;
const LAMP_M: f64 = 2.0;
/// Metres of ground a bore keeps over its roof once `RAMP_M` in from a
/// mouth, so that a street over it stays out of it.
const CRUST_M: f32 = 1.0;
const RAMP_M: f64 = 100.0;
/// Lines across a mouth, floor to roof, that make it a patch of light,
/// and metres within which it is only outlined, as they would stripe the
/// view.
const MOUTH_LINES: usize = 21;
const OUTLINED_M: f64 = 50.0;

/// A road tunnel's line in its tile, in tile units, its metres from kerb
/// to kerb, whether each end comes out onto a way on the ground, and its
/// way's kind, as `scene::Way` numbers it.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct Bore {
    pub(super) line: Vec<[f32; 2]>,
    pub(super) width: f32,
    pub(super) mouth: [bool; 2],
    pub(super) way: u8,
}

/// What an end of a piece meets.
#[derive(Clone, Copy, Debug, PartialEq)]
enum End {
    /// A mouth, with the ground there in metres above sea.
    Mouth(f32),
    /// The end `.1` of piece `.0`.
    Next(usize, usize),
    /// Nothing that is loaded.
    Open,
}

type V = [f64; 2];

/// A bore cut to its own tile, in tile units at the frame's zoom from
/// the map's corner.
#[derive(Clone, Debug)]
struct Piece {
    line: Vec<V>,
    along: Vec<f64>,
    half: f64,
    way: u8,
    /// Tile units a metre.
    unit: f64,
    ends: [End; 2],
    bbox: [f64; 4],
    /// The ground over it every `LINE_M`, metres above sea.
    ground: Vec<f32>,
}

/// Where a point lies by a piece: the length along it and how far off
/// its line.
struct On {
    s: f64,
    off: f64,
}

/// The bores of the near tiles a frame loaded, joined where a line goes
/// on into the next tile.
#[derive(Clone, Debug, Default)]
pub(super) struct Bores {
    pieces: Vec<Piece>,
}

impl Bores {
    /// The bores of `relief`'s tiles at zoom `z`.
    pub(super) fn new(relief: &Relief, z: u32) -> Self {
        let mut pieces = Vec::new();
        for ((x, y), blocks) in relief.all_blocks() {
            let o = [f64::from(x), f64::from(y)];
            let m = geo::tile_meters(geo::tile2ll(o[0] + 0.5, o[1] + 0.5, z).lat, z);
            for b in blocks.bores() {
                let line: Vec<V> = b
                    .line
                    .iter()
                    .map(|p| [o[0] + f64::from(p[0]), o[1] + f64::from(p[1])])
                    .collect();
                for (run, own) in clip(&line, o) {
                    let end = |k: usize, p: V| {
                        if !own[k] || !b.mouth[k] {
                            return End::Open;
                        }
                        let at = [(p[0] - o[0]) as f32, (p[1] - o[1]) as f32];
                        End::Mouth(relief.footing(x, y, at))
                    };
                    let ends = [end(0, run[0]), end(1, run[run.len() - 1])];
                    let mut piece = Piece::new(run, f64::from(b.width) / 2.0 / m, 1.0 / m, ends);
                    piece.way = b.way;
                    let len = piece.along[piece.along.len() - 1];
                    let n = (len / (LINE_M * piece.unit)).ceil() as usize;
                    piece.ground = (0..=n)
                        .map(|k| {
                            let (p, _) = piece.point(len * k as f64 / n.max(1) as f64);
                            relief.footing(x, y, [(p[0] - o[0]) as f32, (p[1] - o[1]) as f32])
                        })
                        .collect();
                    pieces.push(piece);
                }
            }
        }
        join(&mut pieces);
        Bores { pieces }
    }

    pub(super) fn is_empty(&self) -> bool {
        self.pieces.is_empty()
    }

    /// The length of piece `i`.
    fn len(&self, i: usize) -> f64 {
        let a = &self.pieces[i].along;
        a[a.len() - 1]
    }

    /// The length to the mouth past end `e` of piece `i`, and the ground
    /// there; `None` where its line leads to nothing loaded.
    fn reach(&self, mut i: usize, mut e: usize) -> Option<(f64, f32)> {
        let mut len = 0.0;
        for _ in 0..HOPS {
            match self.pieces[i].ends[e] {
                End::Mouth(h) => return Some((len, h)),
                End::Open => return None,
                End::Next(j, f) => {
                    len += self.len(j);
                    (i, e) = (j, 1 - f);
                }
            }
        }
        None
    }

    /// The floor `s` along piece `i`: straight from the ground at the
    /// mouth behind to the ground at the one ahead, level from the one
    /// mouth that is loaded; its roof under the ground by `CRUST_M` once
    /// `RAMP_M` in.
    fn floor(&self, i: usize, s: f64) -> Option<f32> {
        let back = self.reach(i, 0).map(|(l, h)| (l + s, h));
        let ahead = self.reach(i, 1).map(|(l, h)| (l + self.len(i) - s, h));
        let (line, mouth) = match (back, ahead) {
            (Some((a, ha)), Some((b, hb))) => {
                (ha + (hb - ha) * (a / (a + b).max(1e-12)) as f32, a.min(b))
            }
            (Some((a, h)), None) | (None, Some((a, h))) => (h, a),
            (None, None) => return None,
        };
        let piece = &self.pieces[i];
        let ramp = (mouth / piece.unit / RAMP_M).min(1.0) as f32;
        Some(line.min(piece.ground_at(s) - (ROOF + CRUST_M) * ramp))
    }

    /// Of the bores whose kerbs `p` lies within, the highest floor from
    /// which up to its roof holds `alt`, and the piece it is on.
    fn at(&self, p: V, alt: f32) -> Option<(f32, usize)> {
        let mut best: Option<(f32, usize)> = None;
        for (i, piece) in self.pieces.iter().enumerate() {
            let b = piece.bbox;
            let reach = piece.half;
            if p[0] < b[0] - reach
                || p[0] > b[2] + reach
                || p[1] < b[1] - reach
                || p[1] > b[3] + reach
            {
                continue;
            }
            let Some(on) = piece.on(p) else { continue };
            if on.off > piece.half {
                continue;
            }
            let Some(floor) = self.floor(i, on.s) else {
                continue;
            };
            if (floor..=floor + ROOF).contains(&alt) && best.is_none_or(|b| floor > b.0) {
                best = Some((floor, i));
            }
        }
        best
    }

    /// Metres above sea of the floor of the bore at `p` (tile units at
    /// the frame's zoom) from which up to its roof holds `alt`, the
    /// highest such; `None` in none.
    pub(super) fn floor_at(&self, p: V, alt: f32) -> Option<f32> {
        self.at(p, alt).map(|(f, _)| f)
    }

    /// `floor_at` for an eye: one that `was` in a bore stays in it up to
    /// `EYE_HOLD_M` over its roof, so that it does not flicker in and out.
    pub(super) fn eye_floor(&self, p: V, alt: f32, was: bool) -> Option<f32> {
        self.floor_at(p, alt)
            .or_else(|| was.then(|| self.floor_at(p, alt - EYE_HOLD_M)).flatten())
    }

    /// Where a disc of radius `r` going `len` from `s` along the unit `u`
    /// (tile units) first touches the walls of the bore it starts in at
    /// `alt`, the way they face there, inwards, and that bore's floor;
    /// `Some(None)` when it stays in or goes out by a mouth, `None` when
    /// it starts in none.
    pub(super) fn wall(
        &self,
        s: V,
        u: V,
        len: f64,
        r: f64,
        alt: f32,
    ) -> Option<Option<(f64, V, f32)>> {
        let (floor, first) = self.at(s, alt)?;
        let step = (STEP_M * self.pieces[first].unit).min(len.max(1e-9));
        let n = (len / step).ceil() as usize;
        for k in 0..=n {
            let t = (k as f64 * step).min(len);
            let q = [s[0] + u[0] * t, s[1] + u[1] * t];
            let held = self.pieces.iter().enumerate().any(|(i, piece)| {
                piece.on(q).is_some_and(|on| {
                    // The floor may rise or fall along the path.
                    on.off <= (piece.half - r).max(0.0)
                        && self.floor(i, on.s).is_some_and(|f| (alt - f).abs() <= ROOF)
                })
            });
            if held {
                continue;
            }
            if self.pieces.iter().any(|piece| piece.past_mouth(q, r)) {
                return Some(None);
            }
            let near = self
                .pieces
                .iter()
                .filter_map(|piece| piece.nearest(q))
                .min_by(|a, b| dist(*a, q).total_cmp(&dist(*b, q)))?;
            let back = ((k as f64 - 1.0) * step).max(0.0);
            return Some(Some((back, unit([near[0] - q[0], near[1] - q[1]]), floor)));
        }
        Some(None)
    }
}

/// A line of a bore as seen from inside, or a quad of its floor: points
/// in tile units at the frame's zoom with their metres above sea, what it
/// is, and the kind of its way.
pub(super) struct Seen {
    pub(super) points: Vec<[f64; 3]>,
    pub(super) kind: Kind,
    pub(super) way: u8,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Kind {
    Wall,
    Lamp,
    /// Across a mouth, the outside showing through it.
    Mouth,
    Floor,
}

impl Bores {
    /// The lines of the bores within `reach` (tile units) of `p`: each
    /// kerb at the floor and at the roof, and lamps in a row under the
    /// roof along the middle, and each mouth filled with light.
    pub(super) fn seen(&self, p: V, reach: f64, outside: bool) -> Vec<Seen> {
        let mut out = Vec::new();
        for (i, piece) in self.pieces.iter().enumerate() {
            let b = piece.bbox;
            if p[0] < b[0] - reach
                || p[0] > b[2] + reach
                || p[1] < b[1] - reach
                || p[1] > b[3] + reach
            {
                continue;
            }
            let len = self.len(i);
            let n = (len / (LINE_M * piece.unit)).ceil().max(1.0) as usize;
            let mut kerbs: [Vec<[f64; 3]>; 4] = Default::default();
            for k in 0..=n {
                let s = len * k as f64 / n as f64;
                let (c, d) = piece.point(s);
                let Some(floor) = self.floor(i, s) else {
                    continue;
                };
                let f = f64::from(floor);
                for (side, kerb) in kerbs.chunks_mut(2).enumerate() {
                    let o = if side == 0 { piece.half } else { -piece.half };
                    let q = [c[0] - d[1] * o, c[1] + d[0] * o];
                    kerb[0].push([q[0], q[1], f]);
                    kerb[1].push([q[0], q[1], f + f64::from(ROOF)]);
                }
            }
            for w in kerbs[0].windows(2).zip(kerbs[2].windows(2)) {
                let ([a0, a1], [b0, b1]) = (w.0, w.1) else {
                    continue;
                };
                out.push(Seen {
                    points: vec![*a0, *b0, *b1, *a1],
                    kind: Kind::Floor,
                    way: piece.way,
                });
            }
            out.extend(
                kerbs
                    .into_iter()
                    .filter(|k| k.len() > 1)
                    .map(|points| Seen {
                        points,
                        kind: Kind::Wall,
                        way: piece.way,
                    }),
            );
            for (e, s) in [(0, 0.0), (1, len)] {
                let End::Mouth(floor) = piece.ends[e] else {
                    continue;
                };
                let (c, d) = piece.point(s);
                let side = [-d[1] * piece.half, d[0] * piece.half];
                if outside && dist(p, c) < OUTLINED_M * piece.unit {
                    let (f, r) = (f64::from(floor), f64::from(floor + ROOF));
                    let (a, b) = (
                        [c[0] + side[0], c[1] + side[1]],
                        [c[0] - side[0], c[1] - side[1]],
                    );
                    out.push(Seen {
                        points: vec![
                            [a[0], a[1], f],
                            [a[0], a[1], r],
                            [b[0], b[1], r],
                            [b[0], b[1], f],
                            [a[0], a[1], f],
                        ],
                        kind: Kind::Mouth,
                        way: piece.way,
                    });
                    continue;
                }
                out.extend((0..MOUTH_LINES).map(|k| {
                    let z = f64::from(floor + ROOF * k as f32 / (MOUTH_LINES - 1) as f32);
                    Seen {
                        points: vec![
                            [c[0] + side[0], c[1] + side[1], z],
                            [c[0] - side[0], c[1] - side[1], z],
                        ],
                        kind: Kind::Mouth,
                        way: piece.way,
                    }
                }));
            }
            let lamps = (len / (LAMPS_M * piece.unit)).floor() as usize;
            for k in 0..lamps {
                let s = (k as f64 + 0.5) * LAMPS_M * piece.unit;
                let half = LAMP_M / 2.0 * piece.unit;
                let ends = [(s - half).max(0.0), (s + half).min(len)];
                let points: Option<Vec<_>> = ends
                    .iter()
                    .map(|&s| {
                        let (c, _) = piece.point(s);
                        Some([c[0], c[1], f64::from(self.floor(i, s)? + ROOF) - 0.3])
                    })
                    .collect();
                if let Some(points) = points {
                    out.push(Seen {
                        points,
                        kind: Kind::Lamp,
                        way: piece.way,
                    });
                }
            }
        }
        out
    }
}

impl Piece {
    /// The point `s` along it, and its way there, a unit step.
    fn point(&self, s: f64) -> (V, V) {
        let k = self
            .along
            .partition_point(|&a| a <= s)
            .clamp(1, self.line.len() - 1);
        let (a, b) = (self.line[k - 1], self.line[k]);
        let t = (s - self.along[k - 1]) / (self.along[k] - self.along[k - 1]).max(1e-12);
        (
            lerp(a, b, t.clamp(0.0, 1.0)),
            unit([b[0] - a[0], b[1] - a[1]]),
        )
    }

    fn new(line: Vec<V>, half: f64, unit: f64, ends: [End; 2]) -> Self {
        let mut along = Vec::with_capacity(line.len());
        let mut s = 0.0;
        let (mut lo, mut hi) = ([f64::MAX; 2], [f64::MIN; 2]);
        for (k, p) in line.iter().enumerate() {
            if k > 0 {
                s += dist(line[k - 1], *p);
            }
            along.push(s);
            for c in 0..2 {
                lo[c] = lo[c].min(p[c]);
                hi[c] = hi[c].max(p[c]);
            }
        }
        Piece {
            line,
            along,
            half,
            unit,
            ends,
            bbox: [lo[0], lo[1], hi[0], hi[1]],
            ground: Vec::new(),
            way: 0,
        }
    }

    /// The ground over it `s` along.
    fn ground_at(&self, s: f64) -> f32 {
        let n = self.ground.len() - 1;
        let len = self.along[self.along.len() - 1];
        let k = (s / len.max(1e-12) * n as f64).clamp(0.0, n as f64);
        let (a, t) = (
            (k.floor() as usize).min(n.saturating_sub(1)),
            k.fract() as f32,
        );
        let b = (a + 1).min(n);
        let t = if k >= n as f64 { 1.0 } else { t };
        self.ground[a] + (self.ground[b] - self.ground[a]) * t
    }

    /// The way out of the piece at end `e`, a unit step.
    fn out(&self, e: usize) -> V {
        let n = self.line.len();
        let (a, b) = if e == 0 {
            (self.line[1], self.line[0])
        } else {
            (self.line[n - 2], self.line[n - 1])
        };
        unit([b[0] - a[0], b[1] - a[1]])
    }

    fn tip(&self, e: usize) -> V {
        if e == 0 {
            self.line[0]
        } else {
            self.line[self.line.len() - 1]
        }
    }

    /// Whether `q` lies past end `e`, across its line there.
    fn beyond(&self, e: usize, q: V) -> bool {
        let (t, o) = (self.tip(e), self.out(e));
        (q[0] - t[0]) * o[0] + (q[1] - t[1]) * o[1] > 0.0
    }

    /// Where `q` lies by the piece; `None` past an end that does not go
    /// on into another piece.
    fn on(&self, q: V) -> Option<On> {
        for e in 0..2 {
            if !matches!(self.ends[e], End::Next(..)) && self.beyond(e, q) {
                return None;
            }
        }
        let mut best: Option<On> = None;
        for k in 1..self.line.len() {
            let (a, b) = (self.line[k - 1], self.line[k]);
            let d = [b[0] - a[0], b[1] - a[1]];
            let l = d[0] * d[0] + d[1] * d[1];
            let t = if l > 0.0 {
                (((q[0] - a[0]) * d[0] + (q[1] - a[1]) * d[1]) / l).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let near = [a[0] + d[0] * t, a[1] + d[1] * t];
            let off = dist(near, q);
            if best.as_ref().is_none_or(|b| off < b.off) {
                let s = self.along[k - 1] + (self.along[k] - self.along[k - 1]) * t;
                best = Some(On { s, off });
            }
        }
        best
    }

    /// The nearest point of its line to `q`, past its ends too.
    fn nearest(&self, q: V) -> Option<V> {
        let mut best: Option<V> = None;
        for k in 1..self.line.len() {
            let (a, b) = (self.line[k - 1], self.line[k]);
            let d = [b[0] - a[0], b[1] - a[1]];
            let l = d[0] * d[0] + d[1] * d[1];
            let t = if l > 0.0 {
                (((q[0] - a[0]) * d[0] + (q[1] - a[1]) * d[1]) / l).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let near = [a[0] + d[0] * t, a[1] + d[1] * t];
            if best.is_none_or(|b| dist(near, q) < dist(b, q)) {
                best = Some(near);
            }
        }
        best
    }

    /// Whether `q` has gone out by one of its mouths, a disc of radius
    /// `r` round it within the kerbs.
    fn past_mouth(&self, q: V, r: f64) -> bool {
        (0..2).any(|e| {
            if !matches!(self.ends[e], End::Mouth(_)) || !self.beyond(e, q) {
                return false;
            }
            let (t, o) = (self.tip(e), self.out(e));
            let across = ((q[0] - t[0]) * o[1] - (q[1] - t[1]) * o[0]).abs();
            across <= self.half + r
        })
    }
}

/// Joins each end that is no mouth to the nearest end of another piece
/// that meets it, facing it, within `JOIN_M`.
fn join(pieces: &mut [Piece]) {
    let mut pairs = Vec::new();
    for i in 0..pieces.len() {
        for j in i + 1..pieces.len() {
            for e in 0..2 {
                for f in 0..2 {
                    let (a, b) = (&pieces[i], &pieces[j]);
                    if matches!(a.ends[e], End::Mouth(_)) || matches!(b.ends[f], End::Mouth(_)) {
                        continue;
                    }
                    let d = dist(a.tip(e), b.tip(f));
                    let (oa, ob) = (a.out(e), b.out(f));
                    if d <= JOIN_M * a.unit.max(b.unit) && oa[0] * ob[0] + oa[1] * ob[1] < -0.5 {
                        pairs.push((d, i, e, j, f));
                    }
                }
            }
        }
    }
    pairs.sort_by(|a, b| a.0.total_cmp(&b.0));
    for (_, i, e, j, f) in pairs {
        if pieces[i].ends[e] == End::Open && pieces[j].ends[f] == End::Open {
            pieces[i].ends[e] = End::Next(j, f);
            pieces[j].ends[f] = End::Next(i, e);
        }
    }
}

/// The runs of `line` within the unit square at `o`, each with whether
/// it starts and ends at the line's own ends, not at the square's edge.
fn clip(line: &[V], o: V) -> Vec<(Vec<V>, [bool; 2])> {
    let mut out: Vec<(Vec<V>, [bool; 2])> = Vec::new();
    let n = line.len();
    let mut open = false;
    for k in 1..n {
        let (a, b) = (line[k - 1], line[k]);
        let Some((t0, t1)) = within(a, b, o) else {
            open = false;
            continue;
        };
        let (p0, p1) = (lerp(a, b, t0), lerp(a, b, t1));
        match out.last_mut() {
            Some(run) if open && t0 == 0.0 => run.0.push(p1),
            _ => out.push((vec![p0, p1], [k == 1 && t0 == 0.0, false])),
        }
        open = t1 == 1.0;
        if open
            && k + 1 == n
            && let Some(run) = out.last_mut()
        {
            run.1[1] = true;
        }
    }
    out.retain(|(run, _)| dist(run[0], run[run.len() - 1]) > 1e-9 || run.len() > 2);
    out
}

/// The stretch of the segment from `a` to `b` within the unit square at
/// `o`, as fractions of it.
fn within(a: V, b: V, o: V) -> Option<(f64, f64)> {
    let d = [b[0] - a[0], b[1] - a[1]];
    let (mut t0, mut t1) = (0.0f64, 1.0f64);
    for k in 0..2 {
        for (p, q) in [(-d[k], a[k] - o[k]), (d[k], o[k] + 1.0 - a[k])] {
            if p == 0.0 {
                if q < 0.0 {
                    return None;
                }
            } else if p < 0.0 {
                t0 = t0.max(q / p);
            } else {
                t1 = t1.min(q / p);
            }
        }
    }
    (t0 < t1).then_some((t0, t1))
}

fn lerp(a: V, b: V, t: f64) -> V {
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]
}

fn dist(a: V, b: V) -> f64 {
    (b[0] - a[0]).hypot(b[1] - a[1])
}

fn unit(a: V) -> V {
    let l = a[0].hypot(a[1]);
    if l > 0.0 { [a[0] / l, a[1] / l] } else { a }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::super::blocks::Blocks;
    use super::*;
    use crate::map::terrain::grid::Grid;
    use crate::map::tile::TileKey;

    #[test]
    fn a_bore_under_a_street_keeps_its_roof_under_it_past_a_ramp_in_from_its_mouths() {
        let key = TileKey {
            z: 15,
            x: 29100,
            y: 12903,
        };
        let bore = Bore {
            line: vec![[0.2, 0.5], [0.8, 0.5]],
            width: 10.0,
            mouth: [true, true],
            way: 6,
        };
        let mut relief = Relief::new(100, 100, 1.0, 5.0);
        relief.add_blocks(
            &key,
            &Arc::new(Blocks::new(&[], Vec::new(), vec![bore], 4096)),
        );
        relief.add(&key, &Arc::new(Grid::from_fn(|_| 100.0)));
        let bores = Bores::new(&relief, 15);
        let o = [f64::from(key.x), f64::from(key.y)];
        let m = geo::tile_meters(geo::tile2ll(o[0] + 0.5, o[1] + 0.5, 15).lat, 15);
        let at = |metres: f64, alt: f32| bores.floor_at([o[0] + 0.2 + metres / m, o[1] + 0.5], alt);
        assert!(at(1.0, 101.2).is_some_and(|f| f > 99.9), "in by its mouth");
        assert_eq!(at(300.0, 101.2), None, "on the street over it");
        let deep = 100.0 - ROOF - CRUST_M;
        assert_eq!(at(300.0, deep + 1.2), Some(deep));
        let half = at(RAMP_M / 2.0, 100.0 - (ROOF + CRUST_M) / 2.0 + 1.2).unwrap();
        assert!(
            (half - (100.0 - (ROOF + CRUST_M) / 2.0)).abs() < 0.01,
            "{half}"
        );
        // An eye that was in it stays in a little over its roof by the mouth.
        let eye =
            |alt: f32, was: bool| bores.eye_floor([o[0] + 0.2 + 1.0 / m, o[1] + 0.5], alt, was);
        let over = 100.0 + ROOF + 0.6;
        assert_eq!(eye(over, false), None);
        assert!(eye(over, true).is_some_and(|f| f > 99.9));
        assert_eq!(eye(over + EYE_HOLD_M, true), None, "risen out of it");
    }

    #[test]
    fn a_bore_is_seen_as_its_kerbs_lamps_under_the_roof_and_light_at_its_mouths() {
        let key = TileKey {
            z: 15,
            x: 29100,
            y: 12903,
        };
        let bore = Bore {
            line: vec![[0.2, 0.5], [0.8, 0.5]],
            width: 10.0,
            mouth: [true, true],
            way: 6,
        };
        let mut relief = Relief::new(100, 100, 1.0, 5.0);
        relief.add_blocks(
            &key,
            &Arc::new(Blocks::new(&[], Vec::new(), vec![bore], 4096)),
        );
        // A hill over it from mouth to mouth.
        let hill = |[x, _]: [f32; 2]| 100.0 + 2000.0 * (x - 0.2).min(0.8 - x).max(0.0);
        relief.add(&key, &Arc::new(Grid::from_fn(hill)));
        let h = f64::from(relief.footing(key.x, key.y, [0.2, 0.5]));
        let bores = Bores::new(&relief, 15);
        let o = [f64::from(key.x), f64::from(key.y)];
        let seen = bores.seen([o[0] + 0.5, o[1] + 0.5], 0.1, false);
        let kind = |k| seen.iter().filter(|s| s.kind == k).collect::<Vec<_>>();
        let (lamps, kerbs, mouths) = (kind(Kind::Lamp), kind(Kind::Wall), kind(Kind::Mouth));
        let mut heights: Vec<_> = kerbs.iter().map(|k| k.points[0][2]).collect();
        heights.sort_by(f64::total_cmp);
        assert_eq!(heights, [h, h, h + 5.0, h + 5.0]);
        let m = geo::tile_meters(geo::tile2ll(o[0] + 0.5, o[1] + 0.5, 15).lat, 15);
        let across: Vec<_> = kerbs
            .iter()
            .map(|k| ((k.points[0][1] - o[1] - 0.5) * m).abs())
            .collect();
        assert!(across.iter().all(|a| (a - 5.0).abs() < 0.01), "{across:?}");
        // A lamp every 20 m along its 0.6 tile.
        assert_eq!(lamps.len(), (0.6 * m / LAMPS_M).floor() as usize);
        assert!(
            lamps
                .iter()
                .all(|l| l.points.iter().all(|p| (p[2] - h - 4.7).abs() < 1e-4))
        );
        // Each mouth a patch of the outside, kerb to kerb from floor to roof.
        let xs: Vec<_> = mouths
            .iter()
            .map(|l| ((l.points[0][0] - o[0]) * 10.0).round())
            .collect();
        assert_eq!(mouths.len(), 2 * MOUTH_LINES, "{xs:?}");
        assert!(xs.iter().all(|&x| x == 2.0 || x == 8.0), "{xs:?}");
        assert!(
            mouths
                .iter()
                .all(|l| l.points.len() == 2 && (h..=h + 5.0).contains(&l.points[0][2]))
        );
        // The floor in quads kerb to kerb, every 5 m or so.
        let floors = kind(Kind::Floor);
        assert!(
            floors.len() as f64 >= 0.6 * m / LINE_M - 1.0,
            "{}",
            floors.len()
        );
        assert!(floors.iter().all(|q| q.points.len() == 4 && q.way == 6));
        let wide = |q: &Seen| ((q.points[0][1] - q.points[1][1]) * m).abs();
        assert!(floors.iter().all(|q| (wide(q) - 10.0).abs() < 0.01));
        // Near a mouth seen from outside, only its outline: its lines
        // would stripe the view of the bore through it.
        let at = [o[0] + 0.2 - 20.0 / m, o[1] + 0.5];
        let mouth = |s: &&Seen| s.kind == Kind::Mouth && s.points[0][0] < o[0] + 0.5;
        assert_eq!(
            bores.seen(at, 0.1, false).iter().filter(mouth).count(),
            MOUTH_LINES
        );
        let by = bores.seen(at, 0.1, true);
        let near: Vec<_> = by
            .iter()
            .filter(|s| s.kind == Kind::Mouth && s.points[0][0] < o[0] + 0.5)
            .collect();
        assert_eq!(near.len(), 1, "one ring");
        assert_eq!(near[0].points.len(), 5);
        assert!(
            bores.seen([o[0] + 0.5, o[1] + 0.9], 0.1, false).is_empty(),
            "too far off"
        );
    }
}
