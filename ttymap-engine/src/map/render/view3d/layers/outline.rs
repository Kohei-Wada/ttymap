//! The terrain's outlines where it hides farther terrain or the sky,
//! marked per strip and joined across strips.

use super::super::fog::Far;
use super::super::terrain::Ridges;
use super::Layers;
use crate::theme::Color;

/// Which outlines the terrain gets: `near` those of near ground, `None`
/// for none; `far` those past its seam.
#[derive(Clone, Copy, PartialEq)]
pub(in crate::map::render::view3d) struct Outlines {
    pub(in crate::map::render::view3d) near: Option<Ridges>,
    pub(in crate::map::render::view3d) far: Option<(Far, Ridges)>,
    /// Whether the ball goes on past the terrain's end, which then hides
    /// nothing.
    pub(in crate::map::render::view3d) ball: bool,
}

impl Outlines {
    fn is_far(&self, g: f32) -> bool {
        self.far.is_some_and(|(f, _)| g < f.seam)
    }

    /// The outlines ground at inverse depth `g` gets.
    fn params(&self, g: f32) -> Option<Ridges> {
        match self.far {
            Some((f, p)) if g < f.seam => f.outlined(g).then_some(p),
            _ => self.near,
        }
    }

    /// Whether dot `x` of the terrain row `here` hides farther terrain
    /// or the sky, `above` the row over it and `below` the one under it
    /// if any.
    fn edge(&self, above: &[f32], here: &[f32], below: Option<&[f32]>, x: usize) -> bool {
        let g = here[x];
        if g == 0.0 {
            return false;
        }
        let Some(p) = self.params(g) else {
            return false;
        };
        let far = g * (1.0 - p.jump);
        // Far ground lies near the horizon, where each row up is
        // much farther even on a plain: measure the jump above
        // from the slope of the ground below instead.
        let below = below.map_or(0.0, |b| b[x]);
        let up = if self.is_far(g) && below > g {
            (2.0 * g - below) * (1.0 - p.jump)
        } else {
            far
        };
        if self.ball {
            let hides = |v: f32, by: f32| v < by && v != 0.0;
            return hides(above[x], up) || hides(here[x - 1], far) || hides(here[x + 1], far);
        }
        above[x] < up || here[x - 1] < far || here[x + 1] < far
    }
}

impl Layers {
    /// The terrain's row `r` of the strip.
    fn ground_row(&self, r: usize) -> &[f32] {
        let o = (r - self.strip.start) * self.w;
        &self.ground[o..o + self.w]
    }

    /// Mark the dots on an outline in the rows of the strip whose
    /// neighbours it holds; `silhouettes` does the rest.
    pub(in crate::map::render::view3d) fn outline(&mut self, o: &Outlines) {
        let (w, h) = (self.w, self.h);
        let mut edge = std::mem::take(&mut self.edge);
        for r in self.strip() {
            let row = &mut edge[(r - self.strip.start) * w..][..w];
            row.fill(false);
            if r == 0 || r - 1 < self.strip.start || (r + 1 < h && r + 1 >= self.strip.end) {
                continue;
            }
            let (above, here) = (self.ground_row(r - 1), self.ground_row(r));
            let below = (r + 1 < h).then(|| self.ground_row(r + 1));
            for (x, e) in row.iter_mut().enumerate().take(w.saturating_sub(1)).skip(1) {
                *e = o.edge(above, here, below, x);
            }
        }
        self.edge = edge;
    }
}

/// Outline the terrain where it hides farther terrain or the sky, over
/// the `strips` of one canvas in order from the top, each marked by
/// `Layers::outline` with `o`.
pub(in crate::map::render::view3d) fn silhouettes(
    strips: &mut [&mut Layers],
    color: Color,
    o: &Outlines,
) {
    let (w, h) = (strips[0].w, strips[0].h);
    if w < 3 {
        return;
    }
    let at: Vec<usize> = (0..strips.len())
        .flat_map(|k| strips[k].strip().map(move |_| k))
        .collect();
    // The rows whose neighbours lie in other strips.
    for k in 0..strips.len() {
        let strip = strips[k].strip();
        for r in strip.clone() {
            if r == 0 || !(r - 1 < strip.start || (r + 1 < h && r + 1 >= strip.end)) {
                continue;
            }
            let row = |r: usize| strips[at[r]].ground_row(r);
            let (above, here) = (row(r - 1), row(r));
            let below = (r + 1 < h).then(|| row(r + 1));
            let marks: Vec<bool> = (1..w.saturating_sub(1))
                .map(|x| o.edge(above, here, below, x))
                .collect();
            let start = (r - strip.start) * w + 1;
            strips[k].edge[start..start + marks.len()].copy_from_slice(&marks);
        }
    }
    let mut lit = Vec::new();
    let (mut part, mut stack) = (Vec::new(), Vec::new());
    for k in 0..strips.len() {
        let base = strips[k].base;
        for local in 0..strips[k].edge.len() {
            if !strips[k].edge[local] {
                continue;
            }
            let start = base + local;
            let Some(p) = o.params(strips[k].ground[local]) else {
                continue;
            };
            part.clear();
            strips[k].edge[local] = false;
            stack.push(start);
            let (mut lo, mut hi) = (u16::MAX, 0);
            while let Some(i) = stack.pop() {
                part.push(i);
                let l = &strips[at[i / w]];
                let elev = l.elev[i - l.base];
                (lo, hi) = (lo.min(elev), hi.max(elev));
                let (r, x) = ((i / w) as isize, (i % w) as isize);
                for dr in -1..=1 {
                    for dx in -1..=1 {
                        let (rr, xx) = (r + dr, x + dx);
                        if rr < 0 || xx < 0 || rr >= h as isize || xx >= w as isize {
                            continue;
                        }
                        let j = rr as usize * w + xx as usize;
                        let l = &mut strips[at[rr as usize]];
                        let base = l.base;
                        if l.edge[j - base] {
                            l.edge[j - base] = false;
                            stack.push(j);
                        }
                    }
                }
            }
            if part.len() >= p.min_len && f32::from(hi - lo) >= p.relief {
                lit.extend_from_slice(&part);
            }
        }
    }
    for i in lit {
        let l = &mut strips[at[i / w]];
        l.line[i - l.base] = color;
    }
}
