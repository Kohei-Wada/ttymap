//! A raised way's deck: how high it stands along its line, and the walk
//! along it that both the drawing and the answers about it take.

use serde::{Deserialize, Serialize};

/// A raised ring of a way: its `ring`th of the `way`th way, the height
/// at each end it stands at where it meets another way, how far in from
/// each it already stands so, alongside a way it joins, the length along
/// it to each vertex, the stretch of that within the tile, in tile
/// units, and on a known bridge the metres above sea it stands at along
/// it.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct Deck {
    pub(super) way: usize,
    pub(super) ring: usize,
    pub(super) ends: [f32; 2],
    pub(super) inset: [f32; 2],
    pub(super) along: Vec<f32>,
    pub(super) within: [f32; 2],
    /// Points along it and the height there, -inf off the bridge; empty
    /// on no known bridge.
    pub(super) lift: Vec<[f32; 2]>,
}

impl Deck {
    /// The point `s` along `line`, its ring.
    pub(super) fn on(&self, line: &[[f32; 2]], s: f32) -> [f32; 2] {
        let k = self
            .along
            .partition_point(|&a| a <= s)
            .clamp(1, line.len() - 1);
        let t = (s - self.along[k - 1]) / (self.along[k] - self.along[k - 1]).max(1e-9);
        let (a, b) = (line[k - 1], line[k]);
        [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]
    }

    /// The metres above sea a known bridge stands at `s` along it, -inf
    /// off one: where higher, its deck stands there.
    pub(super) fn lifted(&self, s: f32) -> f32 {
        let k = self.lift.partition_point(|p| p[0] <= s);
        match (
            k.checked_sub(1).map(|i| self.lift[i]),
            self.lift.get(k).copied(),
        ) {
            (Some(a), Some(b)) if a[1].is_finite() && b[1].is_finite() => {
                let t = (s - a[0]) / (b[0] - a[0]).max(1e-9);
                a[1] + (b[1] - a[1]) * t
            }
            (Some(p), None) | (None, Some(p)) => p[1],
            _ => f32::NEG_INFINITY,
        }
    }

    /// As [`Deck::lifted`], come down at `RAMP` to `ground`, the metres
    /// above sea at each end of its line, at the ends on the ground, `m`
    /// metres a tile unit.
    fn landed(&self, s: f32, m: f32, ground: [f32; 2]) -> f32 {
        let len = self.along[self.along.len() - 1];
        let from = [s - self.inset[0], len - self.inset[1] - s];
        (0..2)
            .filter(|&e| self.ends[e] == 0.0)
            .fold(self.lifted(s), |z, e| {
                z.min(ground[e] + RAMP * m * from[e].max(0.0))
            })
    }

    /// The highest it stands on a known bridge, -inf on none.
    pub(super) fn top(&self) -> f32 {
        self.lift.iter().fold(f32::NEG_INFINITY, |t, p| t.max(p[1]))
    }
}

/// Slope a raised way comes down or up at to where it meets another.
pub(super) const RAMP: f32 = 0.06;

/// How high a raised way's deck stands over the ground `s` along it,
/// `len` long: `deck`, coming down or up at `RAMP` to the heights its
/// `ends` stand at, from `inset` in from each, straight between them
/// where it is too short for that, `m` metres a tile unit.
pub(super) fn rise(ends: [f32; 2], inset: [f32; 2], deck: f32, m: f32, s: f32, len: f32) -> f32 {
    let ([a, b], r) = (ends, RAMP * m);
    let len = (len - inset[0] - inset[1]).max(0.0);
    let s = (s - inset[0]).clamp(0.0, len);
    if (a - b).abs() > r * len {
        return a + (b - a) * s / len.max(1e-9);
    }
    deck.max(a - r * s)
        .max(b - r * (len - s))
        .min(a + r * s)
        .min(b + r * (len - s))
}

/// How high a raised way's deck stands `s` along it over the ground `z`
/// there: over the higher of that and the straight line between the
/// ground `chord` where it enters and leaves the tile, by `rise` taken
/// straight between the ends of `knee`, the stretch between two of its
/// cuts that `s` lies on, so a bridge too short to reach its height lies
/// level; `m` metres a tile unit.
pub(super) fn deck_z(
    d: &Deck,
    deck: f32,
    m: f32,
    s: f32,
    z: f32,
    chord: [f32; 2],
    knee: [f32; 2],
) -> f32 {
    let ([s0, s1], len) = (d.within, d.along[d.along.len() - 1]);
    let line = chord[0] + (chord[1] - chord[0]) * (s - s0) / (s1 - s0).max(1e-9);
    let up = |s: f32| rise(d.ends, d.inset, deck, m, s, len);
    let t = (s - knee[0]) / (knee[1] - knee[0]).max(1e-9);
    z.max(line) + up(knee[0]) + (up(knee[1]) - up(knee[0])) * t.clamp(0.0, 1.0)
}

/// Metres at most between the points where a deck takes up the ground
/// under it again, so decks side by side stand alike over a slope.
const GROUND_STEP: f32 = 10.0;

/// The stretches between `cuts` along a deck, none longer than
/// `GROUND_STEP`, `m` metres a tile unit, each with the two cuts it lies
/// between.
fn spans(mut cuts: [f32; 6], m: f32) -> impl Iterator<Item = ([f32; 2], [f32; 2])> {
    cuts.sort_by(f32::total_cmp);
    let step = GROUND_STEP / m;
    (0..5).flat_map(move |k| {
        let (a, b) = (cuts[k], cuts[k + 1]);
        let n = if b > a {
            ((b - a) / step).ceil() as usize
        } else {
            0
        };
        let at = move |j: usize| a + (b - a) * j as f32 / n as f32;
        (0..n).map(move |j| ([at(j), at(j + 1)], [a, b]))
    })
}

/// How far along a raised way its slope changes: where it leaves the ways
/// it runs alongside, and where the ramps from its ends meet its `deck`,
/// `m` metres a tile unit.
fn knees(d: &Deck, deck: f32, m: f32) -> [f32; 4] {
    let len = d.along[d.along.len() - 1];
    let up = |e: usize| d.inset[e] + (deck - d.ends[e]).abs() / (RAMP * m);
    [d.inset[0], up(0), len - up(1), len - d.inset[1]]
}

/// A piece of a deck: on the `seg`th segment of its line, from `t[0]` to
/// `t[1]` of that segment, `s` along the deck, between the cuts `knee`.
pub(super) struct Step {
    pub(super) seg: usize,
    pub(super) t: [f32; 2],
    pub(super) s: [f32; 2],
    pub(super) knee: [f32; 2],
}

impl Step {
    /// Its two ends on the segment from `a` to `b`, each with how far
    /// along the deck it lies.
    pub(super) fn ends(&self, a: [f32; 2], b: [f32; 2]) -> [([f32; 2], f32); 2] {
        [
            (lerp(a, b, self.t[0]), self.s[0]),
            (lerp(a, b, self.t[1]), self.s[1]),
        ]
    }

    /// Its corners on `band`, its segment's, one kerb's from end to end
    /// then the other's back, each with how far along the deck it lies.
    pub(super) fn corners(&self, [l0, l1, r1, r0]: [[f32; 2]; 4]) -> [([f32; 2], f32); 4] {
        let ([ta, tb], [sa, sb]) = (self.t, self.s);
        [
            (lerp(l0, l1, ta), sa),
            (lerp(l0, l1, tb), sb),
            (lerp(r0, r1, tb), sb),
            (lerp(r0, r1, ta), sa),
        ]
    }
}

/// Deck `d` laid over the ground, `deck` metres high, `m` metres a tile
/// unit. `ground` reads the ground under a point in tile units: the point
/// where its heights are wanted, the ground's height last, and the sea's
/// height there.
pub(super) struct Laid<'a, G> {
    d: &'a Deck,
    deck: f32,
    m: f32,
    ground: G,
    chord: [f32; 2],
    land: [f32; 2],
}

impl<'a, G: Fn([f32; 2]) -> ([f32; 3], f32)> Laid<'a, G> {
    /// Deck `d` along `line`, its ring.
    pub(super) fn new(d: &'a Deck, line: &[[f32; 2]], deck: f32, m: f32, ground: G) -> Self {
        let [s0, s1] = d.within;
        let chord = [s0, s1].map(|s| ground(d.on(line, s)).0[2]);
        let land = [line[0], line[line.len() - 1]].map(|p| {
            let (q, sea) = ground(p);
            q[2] - sea
        });
        Self {
            d,
            deck,
            m,
            ground,
            chord,
            land,
        }
    }

    /// Its pieces within its tile.
    pub(super) fn walk(&self) -> impl Iterator<Item = Step> + 'a {
        walk(self.d, self.deck, self.m)
    }

    /// The point `p` (tile units) `s` along it between the cuts `knee`,
    /// raised onto it.
    pub(super) fn raise(&self, p: [f32; 2], s: f32, knee: [f32; 2]) -> [f32; 3] {
        let (mut q, sea) = (self.ground)(p);
        let (d, m) = (self.d, self.m);
        q[2] =
            deck_z(d, self.deck, m, s, q[2], self.chord, knee).max(d.landed(s, m, self.land) + sea);
        q
    }
}

/// The pieces of deck `d` within its tile, `deck` metres high, `m` metres
/// a tile unit, segment by segment: the neighbour has the rest, and each
/// segment bends where its ramps meet the deck's full height.
fn walk(d: &Deck, deck: f32, m: f32) -> impl Iterator<Item = Step> + '_ {
    let knees = knees(d, deck, m);
    let [s0, s1] = d.within;
    let pieces = d.along.windows(2).enumerate().filter_map(move |(seg, w)| {
        let (sa, sb) = (w[0], w[1]);
        let (ca, cb) = (sa.max(s0), sb.min(s1));
        if ca >= cb {
            return None;
        }
        let mut cuts = [ca, cb, ca, ca, ca, ca];
        for (c, k) in cuts[2..].iter_mut().zip(knees) {
            *c = k.clamp(ca, cb);
        }
        let t = move |c: f32| (c - sa) / (sb - sa).max(1e-9);
        Some(spans(cuts, m).map(move |(c, knee)| Step {
            seg,
            t: [t(c[0]), t(c[1])],
            s: c,
            knee,
        }))
    });
    pieces.flatten()
}

/// The band along the `seg`th segment of `line`, `offs` its left kerb's
/// offsets from its vertices: one kerb's corners from end to end, then
/// the other's back.
pub(super) fn band(line: &[[f32; 2]], offs: &[[f32; 2]], seg: usize) -> [[f32; 2]; 4] {
    let (a, b, oa, ob) = (line[seg], line[seg + 1], offs[seg], offs[seg + 1]);
    [
        [a[0] + oa[0], a[1] + oa[1]],
        [b[0] + ob[0], b[1] + ob[1]],
        [b[0] - ob[0], b[1] - ob[1]],
        [a[0] - oa[0], a[1] - oa[1]],
    ]
}

pub(super) fn lerp(a: [f32; 2], b: [f32; 2], t: f32) -> [f32; 2] {
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]
}

/// The offsets of a line's left kerb from each of its vertices, `half`
/// its half width, mitred and capped at twice that, into `offs`.
pub(super) fn mitres(line: &[[f32; 2]], half: f32, offs: &mut Vec<[f32; 2]>) {
    let n = line.len();
    let normal = |a: [f32; 2], b: [f32; 2]| {
        let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
        let l = (dx * dx + dy * dy).sqrt().max(1e-9);
        [-dy / l, dx / l]
    };
    offs.extend((0..n).map(|i| {
        let prev = (i > 0).then(|| normal(line[i - 1], line[i]));
        let next = (i + 1 < n).then(|| normal(line[i], line[i + 1]));
        match (prev, next) {
            (Some(p), Some(q)) => {
                let m = [p[0] + q[0], p[1] + q[1]];
                let l = (m[0] * m[0] + m[1] * m[1]).sqrt();
                if l < 1e-6 {
                    return [q[0] * half, q[1] * half];
                }
                let m = [m[0] / l, m[1] / l];
                let k = (half / (m[0] * q[0] + m[1] * q[1]).max(0.5)).min(2.0 * half);
                [m[0] * k, m[1] * k]
            }
            (Some(v), None) | (None, Some(v)) => [v[0] * half, v[1] * half],
            (None, None) => [0.0, 0.0],
        }
    }));
}
