//! The terrain: its triangles kept nearest per dot with their lighting,
//! elevation and land cover, then dithered into dots by them.

use super::super::camera::Surface;
use super::super::cover::{self, Patch};
use super::super::fog::Far;
use super::super::globe::SEA_DENS;
use super::super::ground::COVER_DENS;
use super::super::terrain::{self, Corner};
use super::far::LAND_DOTS;
use super::{Layers, ceil, floor, order};
use crate::theme::Color;

/// How far, in inverse depth, terrain may stand in front of water on it
/// before it hides it: water lies level on sloping shores.
const WATER_SLACK: f32 = 0.01;

/// The rows `r0..=r1` of a `w` by `h` canvas whose dots a terrain
/// triangle may cover, as `Layers::tri` finds them, or `None` if it
/// covers none.
pub(in crate::map::render::view3d) fn tri_rows(
    k: [Corner; 3],
    w: usize,
    h: usize,
) -> Option<(usize, usize)> {
    let [a, b, c] = k.map(|k| k.p);
    let x0 = a.0.min(b.0).min(c.0);
    let x1 = a.0.max(b.0).max(c.0);
    let y0 = a.1.min(b.1).min(c.1);
    let y1 = a.1.max(b.1).max(c.1);
    if x1 < 0.0 || y1 < 0.0 || x0 >= w as f32 || y0 >= h as f32 {
        return None;
    }
    let area = (b.0 - a.0) * (c.1 - a.1) - (b.1 - a.1) * (c.0 - a.0);
    if area.abs() < 1e-6 {
        return None;
    }
    let c0 = ceil(x0 - 0.5).max(0);
    let c1 = floor(x1 - 0.5).min(w as isize - 1);
    let r0 = ceil(y0 - 0.5).max(0);
    let r1 = floor(y1 - 0.5).min(h as isize - 1);
    (c1 >= c0 && r1 >= r0).then_some((r0 as usize, r1 as usize))
}

impl Layers {
    /// Rasterize a terrain triangle, keeping the nearest terrain at each
    /// dot with its lighting, elevation and land cover.
    /// `cover` says what lies on it; without, `none`.
    pub(in crate::map::render::view3d) fn tri(
        &mut self,
        k: [Corner; 3],
        shade: u8,
        steep: bool,
        cover: Option<Patch<'_>>,
        none: u8,
    ) {
        let [a, b, c] = k.map(|k| k.p);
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
        for (col, ridge) in self.ridge[c0..c1 as usize + 1].iter_mut().enumerate() {
            if y0 < *ridge {
                *ridge = ridge.min(top_at([a, b, c], (c0 + col) as f32 + 0.5));
            }
        }
        // No dot of the triangle is nearer than `past`, rounding included.
        let (zlo, zhi) = (a.2.min(b.2).min(c.2), a.2.max(b.2).max(c.2));
        let past = zhi * (1.0 + 1e-5) + 3e-4 * (zhi - zlo);
        for r in r0..r1 as usize + 1 {
            let py = r as f32 + 0.5;
            let row = (r - self.strip.start) * self.w;
            for col in c0..c1 as usize + 1 {
                if self.ground[row + col] >= past {
                    continue;
                }
                let px = col as f32 + 0.5;
                let wa = ((b.0 - px) * (c.1 - py) - (b.1 - py) * (c.0 - px)) * inv;
                let wb = ((c.0 - px) * (a.1 - py) - (c.1 - py) * (a.0 - px)) * inv;
                let wc = 1.0 - wa - wb;
                if wa < -1e-4 || wb < -1e-4 || wc < -1e-4 {
                    continue;
                }
                let near = wa * a.2 + wb * b.2 + wc * c.2;
                let i = row + col;
                if near <= self.ground[i] {
                    continue;
                }
                self.ground[i] = near;
                self.near[i] = near;
                self.shade[i] = shade;
                self.steep[i] = steep;
                let metres = wa * k[0].metres + wb * k[1].metres + wc * k[2].metres;
                self.elev[i] = metres.clamp(0.0, 65535.0) as u16;
                self.cover[i] = cover.map_or(none, |cover| {
                    // Perspective-correct: weigh by inverse depth.
                    let (pa, pb, pc) = (wa * a.2 / near, wb * b.2 / near, wc * c.2 / near);
                    cover.at([
                        pa * k[0].uv[0] + pb * k[1].uv[0] + pc * k[2].uv[0],
                        pa * k[0].uv[1] + pb * k[1].uv[1] + pc * k[2].uv[1],
                    ])
                });
            }
        }
    }

    /// Dither the terrain by its lighting: slopes turned away from the
    /// light get dots colored by elevation, and lit snow fewer the more it
    /// faces the light. Steep near slopes left without get the far land's
    /// dots, so a slope filling the view is not blank. `quiet` (0 to 1) is
    /// the share of braille cells that keep their dots.
    /// Past `far.seam` the share fades toward the horizon instead.
    pub(in crate::map::render::view3d) fn shade_dots(
        &mut self,
        colors: &terrain::Colors,
        quiet: f32,
        far: Option<Far>,
    ) {
        for i in 0..self.ground.len() {
            let g = self.ground[i];
            if g == 0.0 {
                continue;
            }
            let keep = far.and_then(|f| f.dots(g)).unwrap_or(quiet) * 16.0;
            let order = order(self.strip.start + i / self.w, i % self.w);
            if order >= keep {
                continue;
            }
            let shade = self.shade[i];
            let d = terrain::dots(shade, self.elev[i], order < keep * terrain::lit_snow(shade));
            if d > 0 {
                self.face[i] = colors.at(self.elev[i]);
                self.dens[i] = d;
            } else if self.steep[i]
                && !matches!(self.cover[i], cover::PARK | cover::WOOD)
                && order < keep * LAND_DOTS
            {
                self.face[i] = colors.at(0);
                self.dens[i] = 1;
            }
        }
    }

    /// Lay parks and woods on the terrain as the flat ground has them,
    /// where its slopes have no dots, so the hills still show; and water
    /// over any dots, as level water is drawn, wherever the terrain inside
    /// it shows.
    pub(in crate::map::render::view3d) fn cover_dots(
        &mut self,
        green: Color,
        wood: Color,
        water: Color,
    ) {
        for i in 0..self.cover.len() {
            if self.cover[i] == cover::WET {
                self.face[i] = water;
                self.line[i] = Color::NONE;
                self.dens[i] = SEA_DENS;
                continue;
            }
            if self.dens[i] > 0 {
                continue;
            }
            self.face[i] = match self.cover[i] {
                cover::PARK => green,
                cover::WOOD => wood,
                _ => continue,
            };
            self.dens[i] = COVER_DENS;
        }
    }

    /// Fill rings lying on a horizontal plane (inverse depth `plane`)
    /// where the terrain does not hide them.
    pub(in crate::map::render::view3d) fn fill_on_terrain(
        &mut self,
        rings: &[Vec<(f32, f32)>],
        surface: Surface,
        color: Color,
        dens: u8,
    ) {
        self.scan(rings, |l, r, x0, x1| {
            let row = r * l.w - l.base;
            let y = r as f32 + 0.5;
            let on = |l: &mut Self, i: usize, near: f32| {
                let g = l.ground[i];
                if g > 0.0 && near >= g * (1.0 - WATER_SLACK) {
                    l.face[i] = color;
                    l.line[i] = Color::NONE;
                    l.dens[i] = dens;
                }
            };
            match surface {
                Surface::Plane([a, b, c]) => {
                    let mut near = a * (x0 as f32 + 0.5) + b * y + c;
                    for i in row + x0..row + x1 {
                        on(l, i, near);
                        near += a;
                    }
                }
                Surface::Water(water) => {
                    for (x, i) in (x0..x1).zip(row + x0..row + x1) {
                        on(l, i, water.near(x as f32 + 0.5, y));
                    }
                }
            }
        });
    }
}

/// The highest canvas row the triangle `k` reaches at column `x`.
fn top_at(k: [(f32, f32, f32); 3], x: f32) -> f32 {
    let mut top = f32::INFINITY;
    for (p, q) in [(k[0], k[1]), (k[1], k[2]), (k[2], k[0])] {
        let (lo, hi) = if p.0 <= q.0 { (p, q) } else { (q, p) };
        if lo.0 <= x && x <= hi.0 && hi.0 > lo.0 {
            top = top.min(lo.1 + (hi.1 - lo.1) * (x - lo.0) / (hi.0 - lo.0));
        }
    }
    top
}
