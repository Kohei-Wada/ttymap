//! Faces: rings filled by the even-odd rule, with a depth test or on
//! the ground.

use super::{Bore, Layers};
use crate::theme::Color;

/// The least and greatest x and y of `rings`, as `[x0, y0, x1, y1]`.
pub(in crate::map::render::view3d) fn bounds(rings: &[Vec<(f32, f32)>]) -> [f32; 4] {
    let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
    for &(x, y) in rings.iter().flatten() {
        (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x), y1.max(y));
    }
    [x0, y0, x1, y1]
}

/// Whether a fill within `bounds` covers no dot center, as most far
/// faces do.
pub(in crate::map::render::view3d) fn between_dots([x0, y0, x1, y1]: [f32; 4]) -> bool {
    (x0 - 0.5).ceil() >= (x1 - 0.5).ceil() || (y0 - 0.5).ceil() >= (y1 - 0.5).ceil()
}

impl Layers {
    /// Hand `span` each run of dots `x0..x1` on row `r` of the strip whose
    /// centers lie inside `rings`, by the even-odd rule.
    pub(super) fn scan(
        &mut self,
        rings: &[Vec<(f32, f32)>],
        mut span: impl FnMut(&mut Self, usize, usize, usize),
    ) {
        let strip = self.strip();
        let (mut top, mut bottom) = (strip.end, strip.start);
        for ring in rings {
            let Some(&last) = ring.last() else {
                continue;
            };
            let mut prev = last;
            for &(x1, y1) in ring {
                let (x0, y0) = std::mem::replace(&mut prev, (x1, y1));
                let r0 = ((y0.min(y1) - 0.5).ceil().max(0.0) as usize).max(strip.start);
                let r1 = ((y0.max(y1) - 0.5).ceil().max(0.0) as usize).min(strip.end);
                if r0 >= r1 {
                    continue;
                }
                let slope = (x1 - x0) / (y1 - y0);
                let rows = r0 - strip.start..r1 - strip.start;
                for (r, xs) in self.rows[rows].iter_mut().enumerate() {
                    xs.push(x0 + ((r0 + r) as f32 + 0.5 - y0) * slope);
                }
                top = top.min(r0);
                bottom = bottom.max(r1);
            }
        }
        for r in top..bottom {
            let k = r - strip.start;
            let mut xs = std::mem::take(&mut self.rows[k]);
            xs.sort_unstable_by(f32::total_cmp);
            for &[left, right] in xs.as_chunks::<2>().0 {
                let x0 = (left - 0.5).ceil().max(0.0) as usize;
                let x1 = ((right - 0.5).ceil().max(0.0) as usize).min(self.w);
                if x0 < x1 {
                    span(self, r, x0, x1);
                }
            }
            xs.clear();
            self.rows[k] = xs;
        }
    }

    /// Fill rings by the even-odd rule. `plane` gives the inverse depth
    /// as `a*x + b*y + c`; `None` paints on the ground.
    pub(in crate::map::render::view3d) fn fill(
        &mut self,
        rings: &[Vec<(f32, f32)>],
        plane: Option<[f32; 3]>,
        color: Color,
        dens: u8,
        id: u32,
    ) {
        if !between_dots(bounds(rings)) {
            self.fill_over_dots(rings, plane, color, dens, id);
        }
    }

    /// A bore's floor, faced and depth-tested, its face's id kept: only in
    /// opened mouths while seen from outside.
    pub(in crate::map::render::view3d) fn fill_floor(
        &mut self,
        rings: &[Vec<(f32, f32)>],
        [a, b, c]: [f32; 3],
        color: Color,
        dens: u8,
    ) {
        // From outside only the opened mouths are scanned, if any.
        let [cols, rows] = match (self.bore, &self.opened) {
            (Bore::Outside, None) => return,
            (Bore::Outside, Some(o)) => o.clone(),
            _ => [0..usize::MAX, 0..usize::MAX],
        };
        self.scan(rings, |l, r, x0, x1| {
            let (x0, x1) = (x0.max(cols.start), x1.min(cols.end));
            if !rows.contains(&r) || x0 >= x1 {
                return;
            }
            let i0 = r * l.w + x0 - l.base;
            let mut near = a * (x0 as f32 + 0.5) + b * (r as f32 + 0.5) + c;
            for i in i0..i0 + x1 - x0 {
                if near > l.near[i] && l.bore_shows(i) {
                    l.near[i] = near;
                    l.face[i] = color;
                    l.line[i] = Color::NONE;
                    l.dens[i] = dens;
                }
                near += a;
            }
        });
    }

    /// `fill` for rings whose bounds are not `between_dots`.
    pub(in crate::map::render::view3d) fn fill_over_dots(
        &mut self,
        rings: &[Vec<(f32, f32)>],
        plane: Option<[f32; 3]>,
        color: Color,
        dens: u8,
        id: u32,
    ) {
        self.scan(rings, |l, r, x0, x1| {
            let (i0, i1) = (r * l.w + x0 - l.base, r * l.w + x1 - l.base);
            let Some([a, b, c]) = plane else {
                if r < l.sky {
                    return;
                }
                l.face[i0..i1].fill(color);
                l.line[i0..i1].fill(Color::NONE);
                l.dens[i0..i1].fill(dens);
                return;
            };
            let mut near = a * (x0 as f32 + 0.5) + b * (r as f32 + 0.5) + c;
            for i in i0..i1 {
                if near > l.near[i] {
                    l.near[i] = near;
                    l.face[i] = color;
                    l.line[i] = Color::NONE;
                    l.dens[i] = dens;
                    l.id[i] = id;
                }
                near += a;
            }
        });
    }
}
