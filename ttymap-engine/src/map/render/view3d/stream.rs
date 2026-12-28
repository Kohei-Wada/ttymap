//! A waterway drawn as a band of water, level across with its middle
//! line: where its surface is read, for the drawing and for the answers
//! about it alike.

use serde::{Deserialize, Serialize};

use super::deck::{band, lerp, mitres};

/// A waterway line wide enough to float on, in tile units, and its band's
/// width in metres, as drawn.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct Stream {
    pub(super) line: Vec<[f32; 2]>,
    pub(super) width: f32,
}

/// The point of a water band's middle line, from `a` to `b`, whose ground
/// its surface stands at, `t` along it: across the band it lies level.
pub(super) fn level(a: [f32; 2], b: [f32; 2], t: f32) -> [f32; 2] {
    lerp(a, b, t)
}

/// Where a point lies on a stream's band.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Afloat {
    /// The point of its middle line whose ground its surface stands at.
    pub(super) level: [f32; 2],
    /// Its line's way, a unit step in tile units (x east, y south).
    pub(super) along: [f64; 2],
    /// Tile units from its middle line, across.
    pub(super) off: f64,
}

type V = [f64; 2];
fn cross(a: V, b: V) -> f64 {
    a[0] * b[1] - a[1] * b[0]
}
fn sub(a: V, b: V) -> V {
    [a[0] - b[0], a[1] - b[1]]
}
fn wide(p: [f32; 2]) -> V {
    p.map(f64::from)
}

impl Stream {
    /// Where `p` (tile units) lies on its band, `m` metres a tile unit,
    /// in the quads the drawing fills; `None` off it.
    pub(super) fn at(&self, p: V, m: f32, offs: &mut Vec<[f32; 2]>) -> Option<Afloat> {
        let n = self.line.len();
        if n < 2 || self.width <= 0.0 {
            return None;
        }
        // Mitred, a kerb stands at most twice the half width off its line.
        let reach = f64::from(self.width / m);
        let near = |a: [f32; 2], b: [f32; 2]| {
            let (a, b) = (wide(a), wide(b));
            p[0] >= a[0].min(b[0]) - reach
                && p[0] <= a[0].max(b[0]) + reach
                && p[1] >= a[1].min(b[1]) - reach
                && p[1] <= a[1].max(b[1]) + reach
        };
        if !self.line.windows(2).any(|w| near(w[0], w[1])) {
            return None;
        }
        offs.clear();
        mitres(&self.line, self.width / 2.0 / m, offs);
        let mut best: Option<Afloat> = None;
        for k in 0..n - 1 {
            let (a, b) = (self.line[k], self.line[k + 1]);
            if !near(a, b) {
                continue;
            }
            let Some((s, off)) = across(band(&self.line, offs, k).map(wide), p) else {
                continue;
            };
            let d = sub(wide(b), wide(a));
            let len = d[0].hypot(d[1]);
            if len <= 0.0 || best.is_some_and(|b| b.off <= off) {
                continue;
            }
            best = Some(Afloat {
                level: level(a, b, s as f32),
                along: [d[0] / len, d[1] / len],
                off,
            });
        }
        best
    }
}

/// Where `p` lies in a band's `quad` (left start, left end, right end,
/// right start): how far along, on the straight from left to right that
/// far along that holds it, and how far that is from its middle; `None`
/// outside it.
fn across(quad: [V; 4], p: V) -> Option<(f64, f64)> {
    let [l0, l1, r1, r0] = quad;
    let (dl, d0) = (sub(l1, l0), sub(r0, l0));
    let dd = sub(sub(r1, r0), dl);
    let e0 = sub(p, l0);
    // cross(p - L(s), R(s) - L(s)) = 0, L and R the kerbs s along.
    let (a, b, c) = (-cross(dl, dd), cross(e0, dd) - cross(dl, d0), cross(e0, d0));
    let eps = 1e-9;
    let roots: [Option<f64>; 2] = if a.abs() < 1e-12 {
        [(b.abs() > 1e-15).then_some(-c / b), None]
    } else {
        let disc = b * b - 4.0 * a * c;
        if disc < 0.0 {
            return None;
        }
        let q = disc.sqrt();
        [Some((-b - q) / (2.0 * a)), Some((-b + q) / (2.0 * a))]
    };
    roots
        .into_iter()
        .flatten()
        .filter(|s| (-eps..=1.0 + eps).contains(s))
        .find_map(|s| {
            let s = s.clamp(0.0, 1.0);
            let l = [l0[0] + dl[0] * s, l0[1] + dl[1] * s];
            let r = [r0[0] + (r1[0] - r0[0]) * s, r0[1] + (r1[1] - r0[1]) * s];
            let w = sub(r, l);
            let ww = w[0] * w[0] + w[1] * w[1];
            if ww <= 0.0 {
                return None;
            }
            let pl = sub(p, l);
            let u = (pl[0] * w[0] + pl[1] * w[1]) / ww;
            (-eps..=1.0 + eps)
                .contains(&u)
                .then(|| (s, (u - 0.5).abs() * ww.sqrt()))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 1 km a tile unit.
    const M: f32 = 1000.0;

    fn stream(line: &[[f32; 2]], width: f32) -> Stream {
        Stream {
            line: line.to_vec(),
            width,
        }
    }

    fn at(s: &Stream, p: V) -> Option<Afloat> {
        s.at(p, M, &mut Vec::new())
    }

    #[test]
    fn a_point_on_the_band_reads_the_middle_line_level_across() {
        // East along y = 0.5, 20 m wide: 0.01 tile units each side.
        let s = stream(&[[0.2, 0.5], [0.8, 0.5]], 20.0);
        let a = at(&s, [0.35, 0.509]).unwrap();
        assert!((a.level[0] - 0.35).abs() < 1e-6 && (a.level[1] - 0.5).abs() < 1e-6);
        assert!((a.off - 0.009).abs() < 1e-9, "{}", a.off);
        assert_eq!(a.along, [1.0, 0.0]);
        assert_eq!(at(&s, [0.35, 0.511]), None, "past its kerb");
        assert_eq!(at(&s, [0.81, 0.5]), None, "past its end");
    }

    #[test]
    fn a_bend_leaves_no_gap_between_its_quads() {
        // East, then north: the outer corner of the bend is mitred.
        let s = stream(&[[0.2, 0.5], [0.5, 0.5], [0.5, 0.2]], 20.0);
        for p in [[0.5, 0.509], [0.509, 0.509], [0.505, 0.5], [0.491, 0.491]] {
            assert!(at(&s, p).is_some(), "{p:?}");
        }
        let north = at(&s, [0.5, 0.3]).unwrap();
        assert!((north.along[1] + 1.0).abs() < 1e-9, "{:?}", north.along);
    }

    #[test]
    fn across_a_quad_the_level_moves_with_the_mitred_kerbs() {
        // A quad whose kerbs lean: its middle runs from (0, 0) to (1, 0).
        let quad = [[0.0, -0.1], [1.2, -0.1], [0.8, 0.1], [0.0, 0.1]];
        let (s, off) = across(quad, [0.9, 0.0]).unwrap();
        assert!((s - 0.9).abs() < 1e-9 && off.abs() < 1e-9, "{s} {off}");
        assert_eq!(across(quad, [1.1, 0.05]), None);
    }
}
