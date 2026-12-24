//! Plugin models: their lines and faces, hidden behind nearer terrain
//! and each other.

use super::super::camera::Dot;
use super::lines::dot_depth;
use super::{Layers, SLACK, ceil, floor};
use crate::theme::Color;

/// How far, in inverse depth, a model's face may stand in front of
/// its own edges before it hides them.
const MODEL_SLACK: f32 = 0.01;

impl Layers {
    /// A model's segment, hidden behind nearer terrain and models' faces.
    /// `faced` for a model with faces.
    pub(in crate::map::render::view3d) fn model_line(
        &mut self,
        a: Dot,
        b: Dot,
        color: Color,
        faced: bool,
    ) {
        let mut over = std::mem::take(&mut self.over);
        let mut models = std::mem::take(&mut self.models);
        let mut shaped = std::mem::take(&mut self.shaped);
        let mut loose = std::mem::take(&mut self.loose);
        let w = self.w;
        self.walk((a.0, a.1), (b.0, b.1), |i, t| {
            let near = dot_depth(w, a, b, i, t);
            let k = i - self.base;
            if near >= self.ground[k].max(self.near[k]) * (1.0 - SLACK)
                && near * (1.0 + MODEL_SLACK) >= self.mnear[k]
            {
                over[k] = color;
                models.push(i);
                if faced {
                    shaped.push(i);
                    loose[k] |= self.mnear[k] == 0.0;
                }
            }
        });
        self.over = over;
        self.models = models;
        self.shaped = shaped;
        self.loose = loose;
    }

    /// A triangle of a model's face, hidden behind nearer terrain and
    /// models' faces.
    pub(in crate::map::render::view3d) fn model_face(&mut self, k: [Dot; 3], fill: Color) {
        let [a, b, c] = k;
        let x0 = a.0.min(b.0).min(c.0);
        let x1 = a.0.max(b.0).max(c.0);
        let y0 = a.1.min(b.1).min(c.1);
        let y1 = a.1.max(b.1).max(c.1);
        if x1 < 0.0 || y1 < 0.0 || x0 >= self.w as f32 || y0 >= self.h as f32 {
            return;
        }
        let area = (b.0 - a.0) * (c.1 - a.1) - (b.1 - a.1) * (c.0 - a.0);
        if area.abs() < 1e-6 {
            return;
        }
        let inv = 1.0 / area;
        let c0 = ceil(x0 - 0.5).max(0) as usize;
        let c1 = floor(x1 - 0.5).min(self.w as isize - 1);
        let r0 = ceil(y0 - 0.5).max(self.strip.start as isize) as usize;
        let r1 = floor(y1 - 0.5).min(self.strip.end as isize - 1);
        if c1 < c0 as isize || r1 < r0 as isize {
            return;
        }
        for r in r0..r1 as usize + 1 {
            let py = r as f32 + 0.5;
            let row = (r - self.strip.start) * self.w;
            for col in c0..c1 as usize + 1 {
                let px = col as f32 + 0.5;
                let wa = ((b.0 - px) * (c.1 - py) - (b.1 - py) * (c.0 - px)) * inv;
                let wb = ((c.0 - px) * (a.1 - py) - (c.1 - py) * (a.0 - px)) * inv;
                let wc = 1.0 - wa - wb;
                if wa < -1e-4 || wb < -1e-4 || wc < -1e-4 {
                    continue;
                }
                let near = wa * a.2 + wb * b.2 + wc * c.2;
                let i = row + col;
                if near <= self.mnear[i] || near < self.ground[i].max(self.near[i]) * (1.0 - SLACK)
                {
                    continue;
                }
                if self.mnear[i] == 0.0 {
                    self.models.push(i + self.base);
                    self.shaped.push(i + self.base);
                }
                self.mnear[i] = near;
                self.mface[i] = fill;
            }
        }
    }

    /// Canvas dots a model shows on, in front of what is behind it.
    pub(in crate::map::render::view3d) fn model_dots(&self) -> &[usize] {
        &self.models
    }

    /// Canvas dots a model with faces shows on.
    pub(in crate::map::render::view3d) fn shaped_dots(&self) -> &[usize] {
        &self.shaped
    }
}

/// With sextants, make the lines of models with faces that run beside
/// the faces part of them, and so on along those lines, across all the
/// `strips` of one canvas: in the fill of the face they touch, not as
/// bright dots outside the shape.
pub(in crate::map::render::view3d) fn grow_shapes(strips: &mut [&mut Layers]) {
    let Some(first) = strips.first() else {
        return;
    };
    if !first.sextants {
        return;
    }
    let (w, h) = (first.w, first.h);
    let of = |strips: &[&mut Layers], r: usize| strips.partition_point(|l| l.strip.end <= r);
    let mut todo: Vec<usize> = strips
        .iter()
        .filter(|l| !l.shaped.is_empty())
        .flat_map(|l| {
            (0..l.mnear.len())
                .filter(|&k| l.mnear[k] > 0.0)
                .map(|k| k + l.base)
        })
        .collect();
    while let Some(i) = todo.pop() {
        let (r, c) = (i / w, i % w);
        let l = &strips[of(strips, r)];
        let face = l.mface[i - l.base];
        for rr in r.saturating_sub(1)..(r + 2).min(h) {
            let s = of(strips, rr);
            let Some(l) = strips.get_mut(s).filter(|l| l.strip.contains(&rr)) else {
                continue;
            };
            for n in rr * w + c.saturating_sub(1)..rr * w + (c + 2).min(w) {
                let k = n - l.base;
                if l.loose[k] {
                    l.loose[k] = false;
                    l.mnear[k] = f32::MIN_POSITIVE;
                    l.mface[k] = face;
                    l.over[k] = Color::NONE;
                    todo.push(n);
                }
            }
        }
    }
}
