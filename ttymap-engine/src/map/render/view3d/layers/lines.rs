//! Lines: walked dot by dot across the strip, on the terrain, on the
//! ground, as buildings' edges and as plugin lines.

use super::super::record::Edge;
use super::{Bore, Layers, SLACK};
use crate::theme::Color;

impl Layers {
    /// A line on the terrain, hidden where the terrain stands in front.
    pub(in crate::map::render::view3d) fn terrain_line(
        &mut self,
        a: (f32, f32, f32),
        b: (f32, f32, f32),
        color: Color,
    ) {
        let mut line = std::mem::take(&mut self.line);
        let mut hard = std::mem::take(&mut self.hard);
        let (ground, w, base) = (&self.ground, self.w, self.base);
        self.walk((a.0, a.1), (b.0, b.1), |i, t| {
            if dot_depth(w, a, b, i, t) >= ground[i - base] * (1.0 - SLACK) {
                line[i - base] = color;
                hard[i - base] = true;
            }
        });
        self.line = line;
        self.hard = hard;
    }

    /// Calls `dot` with the index on the canvas and the line parameter of
    /// each dot from `a` to `b` that is in the strip.
    pub(super) fn walk(&self, a: (f32, f32), b: (f32, f32), mut dot: impl FnMut(usize, f32)) {
        if self.w == 0 || self.strip.is_empty() {
            return;
        }
        let (dx, dy) = (b.0 - a.0, b.1 - a.1);
        let (mut t0, mut t1) = (0.0_f32, 1.0_f32);
        for (d, lo, hi) in [
            (dx, -a.0, self.w as f32 - 0.01 - a.0),
            (dy, -a.1, self.h as f32 - 0.01 - a.1),
        ] {
            if d == 0.0 {
                if lo > 0.0 || hi < 0.0 {
                    return;
                }
                continue;
            }
            let (u, v) = (lo / d, hi / d);
            t0 = t0.max(u.min(v));
            t1 = t1.min(u.max(v));
        }
        if t0.is_nan() || t1.is_nan() || t0 > t1 {
            return;
        }
        let steps = ((dx.abs().max(dy.abs()) * (t1 - t0)).ceil() as usize).clamp(1, 4096);
        let at = |s: usize| t0 + (t1 - t0) * s as f32 / steps as f32;
        let row = |t: f32| ((a.1 + dy * t).max(0.0) as usize).min(self.h - 1);
        // The row moves one way along the line, so the steps in the strip
        // are one run, found by halving.
        let (start, end) = (self.strip.start, self.strip.end);
        let before = |s: usize| {
            let r = row(at(s));
            if dy >= 0.0 { r < start } else { r >= end }
        };
        let within = |s: usize| {
            let r = row(at(s));
            if dy >= 0.0 { r < end } else { r >= start }
        };
        let (s0, s1) = if !before(0) && within(steps) {
            (0, steps + 1)
        } else {
            let s0 = first(steps + 1, |s| !before(s));
            (s0, s0 + first(steps + 1 - s0, |s| !within(s0 + s)))
        };
        for s in s0..s1 {
            let t = at(s);
            let y = row(t);
            let x = ((a.0 + dx * t).max(0.0) as usize).min(self.w - 1);
            dot(y * self.w + x, t);
        }
    }

    /// A line on the ground, under every face.
    pub(in crate::map::render::view3d) fn ground_line(
        &mut self,
        a: (f32, f32),
        b: (f32, f32),
        color: Color,
    ) {
        let mut line = std::mem::take(&mut self.line);
        let mut hard = std::mem::take(&mut self.hard);
        let (sky, base, w) = (self.sky * self.w, self.base, self.w);
        let ground = |i: usize| match self.roll {
            Some((r, end)) => r.row((i % w) as f32 + 0.5, (i / w) as f32 + 0.5) >= end,
            None => i >= sky,
        };
        self.walk(a, b, |i, _| {
            if ground(i) {
                line[i - base] = color;
                hard[i - base] = true;
            }
        });
        self.line = line;
        self.hard = hard;
    }

    /// A building's line hidden where a nearer face covers it, except on
    /// its own face.
    pub(in crate::map::render::view3d) fn edge(&mut self, e: &Edge) {
        if e.a == e.b {
            return self.dot(e);
        }
        let mut line = std::mem::take(&mut self.line);
        let mut hard = std::mem::take(&mut self.hard);
        self.walk((e.a.0, e.a.1), (e.b.0, e.b.1), |i, t| {
            let (near, i) = (e.a.2 + (e.b.2 - e.a.2) * t, i - self.base);
            // Slack, so an edge on the boundary of a face does not flicker.
            if self.id[i] == e.id || near * 1.002 > self.near[i] {
                line[i] = e.color;
                hard[i] = true;
            }
        });
        self.line = line;
        self.hard = hard;
    }

    /// An edge that is one dot, as `edge` draws it.
    fn dot(&mut self, e: &Edge) {
        let (x, y) = (e.a.0, e.a.1);
        if !(x >= 0.0 && y >= 0.0 && x < self.w as f32 && y < self.h as f32) {
            return;
        }
        let r = y as usize;
        if !self.strip.contains(&r) {
            return;
        }
        let i = r * self.w + x as usize - self.base;
        if self.id[i] == e.id || e.a.2 * 1.002 > self.near[i] {
            self.line[i] = e.color;
        }
    }

    /// A plugin line, in front of everything.
    pub(in crate::map::render::view3d) fn mark_line(
        &mut self,
        a: (f32, f32),
        b: (f32, f32),
        color: Color,
    ) {
        if self.bore == Bore::Outside && self.opened.is_none() {
            return;
        }
        let mut over = std::mem::take(&mut self.over);
        self.walk(a, b, |i, _| {
            let k = i - self.base;
            if self.bore_shows(k) {
                over[k] = color;
            }
        });
        self.over = over;
    }
}

/// The first of `0..n` for which `past` holds, `n` if none; `past` holds
/// from some point on.
fn first(n: usize, past: impl Fn(usize) -> bool) -> usize {
    let (mut lo, mut hi) = (0, n);
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        if past(mid) {
            hi = mid;
        } else {
            lo = mid + 1;
        }
    }
    lo
}

/// Inverse depth of the line from `a` to `b` at the center of dot `i`
/// (`w` dots a row), where the terrain's is taken, not where the walk
/// sampled it at `t`: near the horizon, half a row is a step in depth.
pub(super) fn dot_depth(w: usize, a: (f32, f32, f32), b: (f32, f32, f32), i: usize, t: f32) -> f32 {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let t = if dy.abs() >= dx.abs() && dy != 0.0 {
        ((i / w) as f32 + 0.5 - a.1) / dy
    } else if dx != 0.0 {
        ((i % w) as f32 + 0.5 - a.0) / dx
    } else {
        t
    };
    a.2 + (b.2 - a.2) * t.clamp(0.0, 1.0)
}
