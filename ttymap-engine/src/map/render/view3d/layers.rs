//! Dot-resolution buffers for the 3D view: faces filled with a depth test,
//! lines drawn over them, handed to `pack` as `Dots`. Each `Layers`
//! holds one strip of rows of the canvas, so strips can be drawn at once.

use std::collections::HashMap;
use std::ops::Range;

use super::camera::{Dot, Rolled};
use super::cover::{self, Patch};
use super::fog::{Far, Fog};
use super::terrain::{self, Corner, Ridges};
use crate::theme::palette::mix;
use crate::theme::{Color, Indexed};

use super::record::{Edge, STIPPLE, Segment};

/// Ordered-dither rank of each dot in a braille cell, out of 8.
const BAYER: [[u8; 2]; 4] = [[0, 4], [6, 2], [1, 5], [7, 3]];

#[derive(Default)]
pub(super) struct Layers {
    w: usize,
    /// Rows of the whole canvas.
    h: usize,
    /// The canvas rows this strip holds, `w` dots each: dot `i` of the
    /// canvas is at `i - base` in the buffers.
    strip: Range<usize>,
    base: usize,
    face: Vec<Color>,
    line: Vec<Color>,
    /// Plugin lines, in front of everything.
    over: Vec<Color>,
    /// Dither density of the face in eighths.
    dens: Vec<u8>,
    /// Inverse depth of the face, 0 for the ground.
    near: Vec<f32>,
    id: Vec<u32>,
    rows: Vec<Vec<f32>>,
    /// Rows above the end of the ground.
    pub(super) sky: usize,
    /// For a banked camera, its screen and the row the ground ends at
    /// on it, in place of `sky`.
    pub(super) roll: Option<(Rolled, f32)>,
    /// Whether the ground is terrain, else flat.
    pub(super) terrain: bool,
    /// The haze's color, whose dots above the horizon are sky.
    pub(super) haze: Option<Color>,
    /// Dots of roads, shores and buildings' edges, which a skyline glyph
    /// must not cover.
    hard: Vec<bool>,
    /// For each column of dots, the canvas row (to a fraction of a dot)
    /// the terrain's top edge crosses its middle at: the true skyline.
    ridge: Vec<f32>,
    /// Inverse depth of the terrain, 0 where there is none.
    ground: Vec<f32>,
    /// Lighting of the terrain, 0 dark to 255 lit.
    shade: Vec<u8>,
    /// Elevation of the terrain in metres.
    elev: Vec<u16>,
    /// Land cover under the terrain (`cover::PARK` and so on).
    cover: Vec<u8>,
    /// Whether the near terrain is steep there.
    steep: Vec<bool>,
    /// Whether the terrain is outlined there, while `silhouettes` works.
    edge: Vec<bool>,
    /// Canvas dots a model shows on.
    models: Vec<usize>,
    /// Inverse depth of the nearest model face, 0 where there is none.
    mnear: Vec<f32>,
    /// That face's fill.
    mface: Vec<Color>,
    /// Canvas dots a model with faces shows on, its lines' included.
    shaped: Vec<usize>,
    /// Dots of the lines of models with faces that no face covers.
    loose: Vec<bool>,
    /// Whether models' outlines are drawn in sextants: their lines beside
    /// their faces then join the faces.
    pub(super) sextants: bool,
}

/// Colors of the far ground and the sky, from the palette.
pub(super) struct Haze {
    pub(super) water: Color,
    pub(super) land: Color,
    pub(super) sky: Color,
}

/// Fog levels a color is tinted in.
const TINTS: usize = 8;
/// Share of the braille cells water keeps its dots in that far land
/// keeps, so the sea reads stronger than the land.
const LAND_DOTS: f32 = 0.5;
/// Dots above the horizon the sky's haze reaches, and the share of
/// braille cells it shows in.
const SKY_DOTS: (usize, f32) = (4, 0.5);

/// How far, in inverse depth, terrain may stand in front of what is
/// drawn on it before it hides it.
const SLACK: f32 = 0.006;
/// How far, in inverse depth, a model's face may stand in front of
/// its own edges before it hides them.
const MODEL_SLACK: f32 = 0.01;
/// The same for water, which lies level on sloping shores.
const WATER_SLACK: f32 = 0.01;
/// Order in which braille cells drop the terrain's dots as it quiets.
const QUIET: [[u8; 4]; 4] = [[0, 8, 2, 10], [12, 4, 14, 6], [3, 11, 1, 9], [15, 7, 13, 5]];

/// Where the dot at row `r`, column `x` comes in `QUIET`'s order, 0 to 15.
fn order(r: usize, x: usize) -> f32 {
    f32::from(QUIET[r / 4 % 4][x / 2 % 4])
}

/// `v.ceil() as isize` without a call into libm.
fn ceil(v: f32) -> isize {
    let t = v as isize;
    t.saturating_add(isize::from((t as f32) < v))
}

/// `v.floor() as isize` without a call into libm.
fn floor(v: f32) -> isize {
    let t = v as isize;
    t.saturating_sub(isize::from((t as f32) > v))
}

/// The rows `r0..=r1` of a `w` by `h` canvas whose dots a terrain
/// triangle may cover, as `Layers::tri` finds them, or `None` if it
/// covers none.
pub(super) fn tri_rows(k: [Corner; 3], w: usize, h: usize) -> Option<(usize, usize)> {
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

/// The least and greatest x and y of `rings`, as `[x0, y0, x1, y1]`.
pub(super) fn bounds(rings: &[Vec<(f32, f32)>]) -> [f32; 4] {
    let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
    for &(x, y) in rings.iter().flatten() {
        (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x), y1.max(y));
    }
    [x0, y0, x1, y1]
}

/// Whether a fill within `bounds` covers no dot center, as most far
/// faces do.
pub(super) fn between_dots([x0, y0, x1, y1]: [f32; 4]) -> bool {
    (x0 - 0.5).ceil() >= (x1 - 0.5).ceil() || (y0 - 0.5).ceil() >= (y1 - 0.5).ceil()
}

/// Whether the dot at row `r`, column `x` is one of a stipple's.
fn stippled(r: usize, x: usize) -> bool {
    let step = [2, 0, 4, 0][r % 4];
    step > 0 && (x + step / 2).is_multiple_of(4)
}

impl Layers {
    #[cfg(test)]
    pub(super) fn reset(&mut self, w: usize, h: usize) {
        self.reset_strip(w, h, 0..h);
    }

    /// Clear the buffers to hold rows `strip` of a `w` by `h` canvas.
    pub(super) fn reset_strip(&mut self, w: usize, h: usize, strip: Range<usize>) {
        let n = w * strip.len();
        self.w = w;
        self.h = h;
        self.base = strip.start * w;
        self.rows.resize_with(strip.len(), Vec::new);
        self.strip = strip;
        for buf in [
            &mut self.face,
            &mut self.line,
            &mut self.over,
            &mut self.mface,
        ] {
            buf.clear();
            buf.resize(n, Color::NONE);
        }
        self.dens.clear();
        self.dens.resize(n, 0);
        self.hard.clear();
        self.hard.resize(n, false);
        self.ridge.clear();
        self.ridge.resize(w, f32::INFINITY);
        self.near.clear();
        self.near.resize(n, 0.0);
        self.id.clear();
        self.id.resize(n, 0);
        self.sky = 0;
        self.roll = None;
        self.ground.clear();
        self.ground.resize(n, 0.0);
        self.shade.clear();
        self.shade.resize(n, 0);
        self.elev.clear();
        self.elev.resize(n, 0);
        self.cover.clear();
        self.cover.resize(n, 0);
        self.steep.clear();
        self.steep.resize(n, false);
        self.edge.resize(n, false);
        self.models.clear();
        self.mnear.clear();
        self.mnear.resize(n, 0.0);
        self.shaped.clear();
        self.loose.clear();
        self.loose.resize(n, false);
    }

    /// The canvas rows this strip holds.
    pub(super) fn strip(&self) -> Range<usize> {
        self.strip.clone()
    }

    /// Rasterize a terrain triangle, keeping the nearest terrain at each
    /// dot with its lighting, elevation and land cover.
    /// `cover` says what lies on it; without, `none`.
    pub(super) fn tri(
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

    /// A line on the terrain, hidden where the terrain stands in front.
    pub(super) fn terrain_line(&mut self, a: (f32, f32, f32), b: (f32, f32, f32), color: Color) {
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

    /// Dither the terrain by its lighting: slopes turned away from the
    /// light get dots colored by elevation, and lit snow fewer the more it
    /// faces the light. Steep near slopes left without get the far land's
    /// dots, so a slope filling the view is not blank. `quiet` (0 to 1) is
    /// the share of braille cells that keep their dots.
    /// Past `far.seam` the share fades toward the horizon instead.
    pub(super) fn shade_dots(&mut self, colors: &terrain::Colors, quiet: f32, far: Option<Far>) {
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
            } else if self.steep[i] && order < keep * LAND_DOTS {
                self.face[i] = colors.at(0);
                self.dens[i] = 1;
            }
        }
    }

    /// Fill the flat ground farther than inverse depth `from` with sparse
    /// dots of land or water, and fade everything there toward the sky's
    /// color: fewer braille cells keep their dots and their colors pale
    /// the thicker the fog. Slope dots already there keep their density.
    pub(super) fn far_ground(&mut self, from: f32, fog: Fog, haze: &Haze) {
        let mut tints = Tints::new(haze.sky);
        for i in 0..self.ground.len() {
            let g = self.ground[i];
            if g == 0.0 || g >= from {
                continue;
            }
            let t = fog.at(1.0 / g);
            let order = order(self.strip.start + i / self.w, i % self.w);
            if self.dens[i] == 0 {
                let (color, share) = match self.cover[i] {
                    cover::UNKNOWN => continue,
                    cover::WATER => (haze.water, 1.0),
                    _ => (haze.land, LAND_DOTS),
                };
                if order < Fog::keep(t) * share * 16.0 {
                    self.face[i] = tints.at(color, Fog::tint(t));
                    self.dens[i] = 1;
                }
            } else {
                self.face[i] = tints.at(self.face[i], Fog::tint(t));
            }
            if self.line[i] != Color::NONE {
                self.line[i] = tints.at(self.line[i], Fog::tint(t));
            }
        }
    }

    #[cfg(test)]
    pub(super) fn far_roads(&mut self, roads: &[Segment], fog: Fog, sky: Color, fade: f32) {
        let mut tints = Tints::new(sky);
        for road in roads {
            self.far_road(road, fog, fade, &mut tints);
        }
    }

    /// Draw a road past the near ones: on the terrain, hidden where it
    /// stands in front, paled by the fog like the far ground, and thinned
    /// out over the last `fade` of the fog up to the road's own end.
    pub(super) fn far_road(&mut self, road: &Segment, fog: Fog, fade: f32, tints: &mut Tints) {
        let &(a, b, color, cut) = road;
        let mut line = std::mem::take(&mut self.line);
        let mut hard = std::mem::take(&mut self.hard);
        let (ground, w, base) = (&self.ground, self.w, self.base);
        self.walk((a.0, a.1), (b.0, b.1), |i, t| {
            let near = dot_depth(w, a, b, i, t);
            let g = ground[i - base];
            if g == 0.0 || near < g * (1.0 - SLACK) {
                return;
            }
            let t = fog.at(1.0 / near);
            let keep = ((cut - t) / (cut * fade)).min(1.0);
            if order(i / w, i % w) >= keep * 16.0 {
                return;
            }
            line[i - base] = tints.at(color, Fog::tint(t));
            hard[i - base] = true;
        });
        self.line = line;
        self.hard = hard;
    }

    /// Draw the horizon along the top of the ground, `tops` as
    /// `ground_tops` gives it, where it lies at least `from` metres of depth away,
    /// colored by the water or land there, with a band of the sky's haze
    /// above it.
    pub(super) fn horizon(
        &mut self,
        tops: &[Option<(usize, f32)>],
        from: f32,
        fog: Fog,
        haze: &Haze,
    ) {
        let mut tints = Tints::new(haze.sky);
        let w = self.w;
        for (x, &top) in tops.iter().enumerate() {
            let Some((r, g)) = top else {
                continue;
            };
            let depth = 1.0 / g;
            if r == 0 || depth < from {
                continue;
            }
            let i = r * w + x;
            if self.strip.contains(&r) && self.line[i - self.base] == Color::NONE {
                let i = i - self.base;
                let color = match self.cover[i] {
                    cover::WATER => haze.water,
                    cover::UNKNOWN if self.elev[i] == 0 => haze.water,
                    _ => haze.land,
                };
                self.line[i] = tints.at(color, Fog::tint(fog.at(depth)));
            }
            for up in 1..=SKY_DOTS.0 {
                let Some(r) = r.checked_sub(up) else { break };
                if !self.strip.contains(&r) {
                    continue;
                }
                let j = r * w + x - self.base;
                if order(r, x) < SKY_DOTS.1 * 16.0
                    && self.face[j] == Color::NONE
                    && self.line[j] == Color::NONE
                {
                    self.face[j] = haze.sky;
                    self.dens[j] = 1;
                }
            }
        }
    }

    /// Scatter dots over parks and woods on the terrain, as the flat
    /// ground does.
    pub(super) fn stipple_cover(&mut self, green: Color, wood: Color) {
        for r in self.strip() {
            for x in (0..self.w).filter(|&x| stippled(r, x)) {
                let i = r * self.w + x - self.base;
                match self.cover[i] {
                    cover::PARK => self.line[i] = green,
                    cover::WOOD => self.line[i] = wood,
                    _ => {}
                }
            }
        }
    }

    /// Fill rings lying on a horizontal plane (inverse depth `plane`)
    /// where the terrain does not hide them.
    pub(super) fn fill_on_terrain(
        &mut self,
        rings: &[Vec<(f32, f32)>],
        plane: [f32; 3],
        color: Color,
        dens: u8,
    ) {
        let [a, b, c] = plane;
        self.scan(rings, |l, r, x0, x1| {
            let mut near = a * (x0 as f32 + 0.5) + b * (r as f32 + 0.5) + c;
            let row = r * l.w - l.base;
            for i in row + x0..row + x1 {
                let g = l.ground[i];
                if g > 0.0 && near >= g * (1.0 - WATER_SLACK) {
                    l.face[i] = color;
                    l.line[i] = Color::NONE;
                    l.dens[i] = dens;
                }
                near += a;
            }
        });
    }

    /// Hand `span` each run of dots `x0..x1` on row `r` of the strip whose
    /// centers lie inside `rings`, by the even-odd rule.
    fn scan(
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
    pub(super) fn fill(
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

    /// `fill` for rings whose bounds are not `between_dots`.
    pub(super) fn fill_over_dots(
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
                if id == STIPPLE {
                    for x in (x0..x1).filter(|&x| stippled(r, x)) {
                        l.line[r * l.w + x - l.base] = color;
                    }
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

    /// Calls `dot` with the index on the canvas and the line parameter of
    /// each dot from `a` to `b` that is in the strip.
    fn walk(&self, a: (f32, f32), b: (f32, f32), mut dot: impl FnMut(usize, f32)) {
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
    pub(super) fn ground_line(&mut self, a: (f32, f32), b: (f32, f32), color: Color) {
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
    pub(super) fn edge(&mut self, e: &Edge) {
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
    pub(super) fn mark_line(&mut self, a: (f32, f32), b: (f32, f32), color: Color) {
        let mut over = std::mem::take(&mut self.over);
        self.walk(a, b, |i, _| over[i - self.base] = color);
        self.over = over;
    }

    /// A model's segment, hidden behind nearer terrain and models' faces.
    /// `faced` for a model with faces.
    pub(super) fn model_line(&mut self, a: Dot, b: Dot, color: Color, faced: bool) {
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

    /// With sextants, make the lines of models with faces that run
    /// beside the faces part of them, and so on along those lines: in the
    /// fill of the face they touch, not as bright dots outside the shape.
    pub(super) fn grow_shapes(&mut self) {
        if !self.sextants {
            return;
        }
        let (w, rows) = (self.w, self.strip.len());
        let mut todo: Vec<usize> = (0..self.mnear.len())
            .filter(|&k| self.mnear[k] > 0.0)
            .collect();
        while let Some(k) = todo.pop() {
            let (r, c) = (k / w, k % w);
            for rr in r.saturating_sub(1)..(r + 2).min(rows) {
                for cc in c.saturating_sub(1)..(c + 2).min(w) {
                    let n = rr * w + cc;
                    if self.loose[n] {
                        self.loose[n] = false;
                        self.mnear[n] = f32::MIN_POSITIVE;
                        self.mface[n] = self.mface[k];
                        self.over[n] = Color::NONE;
                        todo.push(n);
                    }
                }
            }
        }
    }

    /// A triangle of a model's face, hidden behind nearer terrain and
    /// models' faces.
    pub(super) fn model_face(&mut self, k: [Dot; 3], fill: Color) {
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
    pub(super) fn model_dots(&self) -> &[usize] {
        &self.models
    }

    /// Canvas dots a model with faces shows on.
    pub(super) fn shaped_dots(&self) -> &[usize] {
        &self.shaped
    }

    /// What the buffers drew, for `pack` to turn into cells: the strip's
    /// rows, which start on a cell's.
    pub(super) fn dots(&self) -> Dots<'_> {
        Dots {
            w: self.w,
            h: self.strip.len(),
            over: &self.over,
            line: &self.line,
            face: &self.face,
            dens: &self.dens,
            id: &self.id,
            near: &self.near,
            ground: &self.ground,
            mnear: &self.mnear,
            mface: &self.mface,
            sextants: self.sextants,
            hard: &self.hard,
            ridge: &self.ridge,
            terrain: self.terrain,
            sky: self.sky,
            roll: self.roll,
            row0: self.strip.start,
            haze: self.haze,
        }
    }
}

/// Which outlines the terrain gets: `near` those of near ground, `None`
/// for none; `far` those past its seam.
#[derive(Clone, Copy)]
pub(super) struct Outlines {
    pub(super) near: Option<Ridges>,
    pub(super) far: Option<(Far, Ridges)>,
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
    pub(super) fn outline(&mut self, o: &Outlines) {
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
pub(super) fn silhouettes(strips: &mut [&mut Layers], color: Color, o: &Outlines) {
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

/// The top row of the ground in each column of the `strips` of one
/// canvas, and its inverse depth there.
pub(super) fn ground_tops(strips: &[&mut Layers]) -> Vec<Option<(usize, f32)>> {
    let w = strips[0].w;
    let mut tops = vec![None; w];
    for l in strips {
        for (k, row) in l.ground.chunks_exact(w).enumerate() {
            for (top, &g) in tops.iter_mut().zip(row) {
                if top.is_none() && g > 0.0 {
                    *top = Some((l.strip.start + k, g));
                }
            }
        }
    }
    tops
}

/// The 3D view at dot resolution, the colors `w` dots a row: what
/// `Layers` drew, before it is packed into braille cells.
pub(super) struct Dots<'a> {
    pub(super) w: usize,
    pub(super) h: usize,
    /// Plugin lines and models, in front of everything.
    pub(super) over: &'a [Color],
    /// Lines, over the faces.
    pub(super) line: &'a [Color],
    face: &'a [Color],
    dens: &'a [u8],
    /// Face id, 0 where there is no face.
    pub(super) id: &'a [u32],
    near: &'a [f32],
    ground: &'a [f32],
    /// Inverse depth of the nearest model face, 0 where there is none.
    pub(super) mnear: &'a [f32],
    /// That face's fill.
    pub(super) mface: &'a [Color],
    /// Whether models' outlines are drawn in sextants.
    pub(super) sextants: bool,
    /// Roads, shores and buildings' edges, which a skyline glyph must not
    /// cover.
    pub(super) hard: &'a [bool],
    /// The terrain's top edge in each column of dots, as a canvas row.
    pub(super) ridge: &'a [f32],
    terrain: bool,
    /// Rows above the end of the ground.
    sky: usize,
    /// For a banked camera, in place of `sky`.
    roll: Option<(Rolled, f32)>,
    /// Canvas row of the first dot row.
    pub(super) row0: usize,
    haze: Option<Color>,
}

impl Dots<'_> {
    /// The face's color at dot `i`, row `r` and column `x`, if its
    /// dither keeps the dot.
    #[inline]
    pub(super) fn face(&self, i: usize, r: usize, x: usize) -> Option<Color> {
        (self.dens[i] > BAYER[r % 4][x % 2]).then_some(self.face[i])
    }

    /// Whether dot `i`, on strip row `r`, shows the sky: nothing drawn
    /// there, no building in front and no ground behind.
    #[inline]
    pub(super) fn sky(&self, i: usize, r: usize) -> bool {
        if self.line[i] != Color::NONE || self.over[i] != Color::NONE || self.near[i] > 0.0 {
            return false;
        }
        // The haze over the end of flat ground is sky too.
        if self.face[i] != Color::NONE && Some(self.face[i]) != self.haze {
            return false;
        }
        let above = match self.roll {
            Some((t, end)) => t.row((i % self.w) as f32 + 0.5, (self.row0 + r) as f32 + 0.5) < end,
            None => self.row0 + r < self.sky,
        };
        above && (!self.terrain || self.ground[i] == 0.0)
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
fn dot_depth(w: usize, a: (f32, f32, f32), b: (f32, f32, f32), i: usize, t: f32) -> f32 {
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

/// Colors tinted toward the sky, worked out once each.
pub(super) struct Tints {
    sky: Color,
    indexed: Vec<Option<[Color; TINTS]>>,
    rgb: HashMap<[u8; 3], [Color; TINTS]>,
}

impl Tints {
    pub(super) fn new(sky: Color) -> Self {
        Tints {
            sky,
            indexed: vec![None; 256],
            rgb: HashMap::new(),
        }
    }

    fn at(&mut self, color: Color, t: f32) -> Color {
        let sky = self.sky;
        let tint = || std::array::from_fn(|k| mix(color, sky, k as f32 / (TINTS - 1) as f32));
        let levels = match color {
            Indexed(index) => self.indexed[usize::from(index)].get_or_insert_with(tint),
            Color::Rgb(rgb) => self.rgb.entry(rgb).or_insert_with(tint),
        };
        levels[((t * (TINTS - 1) as f32).round() as usize).min(TINTS - 1)]
    }
}

#[cfg(test)]
mod tests {
    use super::super::pack;
    use super::super::record::ROAD_FADE;
    use super::*;
    use crate::map::render::frame::MapCell;

    const BLANK: char = '\u{2800}';

    fn layers(w: usize, h: usize) -> Layers {
        let mut l = Layers::default();
        l.reset(w, h);
        l
    }

    fn rect(x0: f32, y0: f32, x1: f32, y1: f32) -> Vec<Vec<(f32, f32)>> {
        vec![vec![(x0, y0), (x1, y0), (x1, y1), (x0, y1)]]
    }

    /// A flat plane at inverse depth `near`.
    fn flat(near: f32) -> Option<[f32; 3]> {
        Some([0.0, 0.0, near])
    }

    fn horizontal(y: f32, near: f32, id: u32) -> Edge {
        Edge {
            a: (0.0, y, near),
            b: (39.9, y, near),
            color: Indexed(250),
            id,
        }
    }

    fn row(cells: &[MapCell], r: usize) -> &[MapCell] {
        &cells[r * 20..(r + 1) * 20]
    }

    /// 40x20 dots of flat ground under `sky` rows of sky, packed with a
    /// sky of color 24 drawn in blocks or not.
    fn under_sky(sky: usize, draw: impl Fn(&mut Layers), blocks: bool) -> Vec<MapCell> {
        let mut l = layers(40, 20);
        l.sky = sky;
        draw(&mut l);
        let sky = super::super::sky::Paint::with_rows(vec![Indexed(24); 5], blocks);
        pack::cells(&l.dots(), Indexed(16), Indexed(16), Some(&sky))
    }

    #[test]
    fn the_skyline_is_a_block_in_the_grounds_color_on_the_sky() {
        let cells = under_sky(6, |_| {}, true);
        for c in row(&cells, 0) {
            assert_eq!((c.ch, c.bg), (BLANK, Indexed(24)), "sky");
        }
        // Dot rows 4 and 5 sky, 6 and 7 ground: the lower half.
        for c in row(&cells, 1) {
            assert_eq!(
                (c.ch, c.fg, c.bg),
                ('▄', Indexed(16), Indexed(24)),
                "skyline"
            );
        }
        for c in row(&cells, 2) {
            assert_eq!(c.bg, Indexed(16), "ground");
        }
    }

    #[test]
    fn a_slope_gets_eighths_and_a_wall_quadrants() {
        let cells = under_sky(
            8,
            |l| {
                // Ground up to dot row 5 left of x 20, to row 7 right of it.
                l.fill(&rect(0.0, 5.0, 20.0, 20.0), flat(1.0), Indexed(61), 0, 1);
                l.fill(&rect(20.0, 7.0, 40.0, 20.0), flat(1.0), Indexed(61), 0, 2);
            },
            true,
        );
        let r = row(&cells, 1);
        assert_eq!(r[5].ch, '▆', "three dot rows of ground: six eighths");
        assert_eq!(r[15].ch, '▂', "one dot row of ground: two eighths");
        assert_eq!(r[9].ch, '▅', "next to the step: between");
        assert_eq!(r[10].ch, '▂');
    }

    #[test]
    fn roads_and_models_keep_their_dots_on_the_skyline() {
        let road = under_sky(
            6,
            |l| l.ground_line((0.0, 6.5), (39.9, 6.5), Indexed(222)),
            true,
        );
        assert!(
            row(&road, 1)
                .iter()
                .all(|c| c.ch != '▄' && c.fg == Indexed(222))
        );
        let model = under_sky(
            6,
            |l| l.mark_line((0.0, 5.5), (39.9, 5.5), Indexed(14)),
            true,
        );
        assert!(
            row(&model, 1)
                .iter()
                .all(|c| c.ch != '▄' && c.fg == Indexed(14))
        );
        assert!(row(&model, 1).iter().all(|c| c.bg == Indexed(24)));
    }

    #[test]
    fn a_model_behind_a_nearer_face_shows_on_no_dots() {
        let mut l = layers(40, 20);
        l.fill(&rect(0.0, 0.0, 20.0, 20.0), flat(1.0), Indexed(250), 8, 7);
        l.model_line((5.0, 10.5, 0.5), (35.0, 10.5, 0.5), Indexed(14), false);
        let shown: Vec<_> = l.model_dots().iter().map(|i| i % 40).collect();
        assert!(shown.iter().all(|&x| x >= 20), "{shown:?}");
        assert!(shown.contains(&30));
    }

    /// A model's face over dots 4 to 20 across and 4 to 12 down, in
    /// color 30.
    fn model_square(l: &mut Layers) {
        let (a, b) = ((4.0, 4.0, 0.5), (20.0, 12.0, 0.5));
        l.model_face([a, (20.0, 4.0, 0.5), b], Indexed(30));
        l.model_face([a, b, (4.0, 12.0, 0.5)], Indexed(30));
    }

    #[test]
    fn a_models_face_hides_the_lines_behind_it() {
        let mut l = layers(40, 16);
        model_square(&mut l);
        l.model_line((0.0, 8.5, 0.25), (39.0, 8.5, 0.25), Indexed(14), true);
        assert_eq!(l.over[8 * 40 + 10], Color::NONE);
        assert_eq!(l.over[8 * 40 + 30], Indexed(14));
    }

    #[test]
    fn with_sextants_lines_beside_faces_join_them_and_lines_apart_stay() {
        for sextants in [true, false] {
            let mut l = layers(40, 16);
            l.sextants = sextants;
            model_square(&mut l);
            // Down the face's right edge, a dot outside it, and on from
            // there to x 30.
            l.model_line((20.5, 4.5, 0.5), (20.5, 11.5, 0.5), Indexed(14), true);
            l.model_line((20.5, 6.5, 0.5), (30.5, 6.5, 0.5), Indexed(14), true);
            l.model_line((30.5, 14.5, 0.5), (38.5, 14.5, 0.5), Indexed(14), true);
            l.grow_shapes();
            let at = |x: usize, y: usize| (l.over[y * 40 + x], l.mface[y * 40 + x]);
            if sextants {
                assert_eq!(at(20, 8), (Color::NONE, Indexed(30)));
                assert_eq!(at(30, 6), (Color::NONE, Indexed(30)));
            } else {
                assert_eq!(at(20, 8), (Indexed(14), Color::NONE));
            }
            assert_eq!(at(34, 14), (Indexed(14), Color::NONE), "apart");
        }
    }

    #[test]
    fn with_sextants_a_models_outline_is_sextants_of_its_fill() {
        let sextant =
            |c: &MapCell| ('\u{1FB00}'..='\u{1FB3B}').contains(&c.ch) || "▌▐█".contains(c.ch);
        for sextants in [true, false] {
            let mut l = layers(40, 16);
            l.sextants = sextants;
            l.model_face(
                [(4.0, 2.0, 0.5), (36.0, 2.0, 0.5), (4.0, 14.0, 0.5)],
                Indexed(30),
            );
            let cells = pack::cells(&l.dots(), Indexed(0), Indexed(0), None);
            let blocks = cells.iter().filter(|c| sextant(c)).count();
            let dots = cells
                .iter()
                .filter(|c| c.fg == Indexed(30) && ('\u{2801}'..='\u{28ff}').contains(&c.ch))
                .count();
            if sextants {
                assert!(blocks > 3 && dots == 0, "{blocks} {dots}");
                assert!(
                    cells
                        .iter()
                        .filter(|c| sextant(c))
                        .all(|c| c.fg == Indexed(30))
                );
            } else {
                assert!(blocks == 0 && dots > 3, "{blocks} {dots}");
            }
        }
    }

    #[test]
    fn a_models_outline_on_the_sky_keeps_the_skys_color_behind() {
        let cells = under_sky(
            20,
            |l| {
                l.sextants = true;
                l.model_face(
                    [(4.0, 2.0, 0.5), (36.0, 2.0, 0.5), (4.0, 14.0, 0.5)],
                    Indexed(30),
                );
            },
            true,
        );
        let outline: Vec<_> = cells
            .iter()
            .filter(|c| ('\u{1FB00}'..='\u{1FB3B}').contains(&c.ch))
            .collect();
        assert!(!outline.is_empty());
        assert!(
            outline
                .iter()
                .all(|c| c.fg == Indexed(30) && c.bg == Indexed(24))
        );
    }

    #[test]
    fn a_roof_keeps_its_line_on_the_skyline() {
        let roof = under_sky(6, |l| l.edge(&horizontal(5.5, 1.0, 7)), true);
        for c in row(&roof, 1) {
            assert_eq!((c.fg, c.bg), (Indexed(250), Indexed(24)));
            assert!(c.ch != '▄');
        }
    }

    #[test]
    fn without_blocks_the_skyline_keeps_its_braille_on_the_sky() {
        let cells = under_sky(6, |_| {}, false);
        for c in row(&cells, 1) {
            assert_eq!((c.ch, c.bg), (BLANK, Indexed(24)));
        }
    }

    #[test]
    fn an_empty_cell_all_sky_is_an_upper_half_in_two_colors() {
        let mut l = layers(40, 20);
        l.sky = 6;
        l.mark_line((0.0, 1.5), (9.9, 1.5), Indexed(14));
        let sky = super::super::sky::Paint::with_halves(
            vec![Indexed(24); 5],
            vec![[Indexed(23), Indexed(25)]; 5],
        );
        let cells = pack::cells(&l.dots(), Indexed(16), Indexed(16), Some(&sky));
        for c in &row(&cells, 0)[5..] {
            assert_eq!((c.ch, c.fg, c.bg), ('▀', Indexed(23), Indexed(25)));
        }
        for c in &row(&cells, 0)[..5] {
            assert!(('\u{2801}'..='\u{28ff}').contains(&c.ch), "{c:?}");
            assert_eq!(
                (c.fg, c.bg),
                (Indexed(14), Indexed(24)),
                "a line on the sky"
            );
        }
        for c in row(&cells, 1) {
            assert_eq!(
                (c.ch, c.fg, c.bg),
                ('▄', Indexed(16), Indexed(24)),
                "skyline"
            );
        }
    }

    #[test]
    fn a_near_face_hides_a_far_line() {
        let mut l = layers(40, 20);
        l.fill(&rect(8.0, 0.0, 24.0, 20.0), flat(1.0), Indexed(61), 0, 1);
        l.edge(&horizontal(9.5, 0.5, 2));
        let cells = pack::cells(&l.dots(), Indexed(0), Indexed(0), None);
        let r = row(&cells, 2);
        assert!(r[4..12].iter().all(|c| c.ch == BLANK), "covered span");
        assert!(r[..4].iter().all(|c| c.ch != BLANK), "left of the face");
        assert!(r[12..].iter().all(|c| c.ch != BLANK), "right of the face");
    }

    #[test]
    fn a_line_nearer_than_the_face_shows() {
        let mut l = layers(40, 20);
        l.fill(&rect(8.0, 0.0, 24.0, 20.0), flat(1.0), Indexed(61), 0, 1);
        l.edge(&horizontal(9.5, 2.0, 2));
        let cells = pack::cells(&l.dots(), Indexed(0), Indexed(0), None);
        assert!(
            row(&cells, 2)
                .iter()
                .all(|c| c.ch != BLANK && c.fg == Indexed(250))
        );
    }

    #[test]
    fn a_face_shows_its_own_edges() {
        let mut l = layers(40, 20);
        l.fill(&rect(8.0, 0.0, 24.0, 20.0), flat(1.0), Indexed(61), 0, 7);
        l.edge(&horizontal(9.5, 0.5, 7));
        let cells = pack::cells(&l.dots(), Indexed(0), Indexed(0), None);
        assert!(row(&cells, 2)[4..12].iter().all(|c| c.ch != BLANK));
    }

    #[test]
    fn density_eight_sets_every_dot_and_zero_none() {
        let mut l = layers(40, 20);
        l.fill(&rect(0.0, 0.0, 20.0, 20.0), flat(1.0), Indexed(61), 8, 1);
        l.fill(&rect(20.0, 0.0, 40.0, 20.0), flat(1.0), Indexed(67), 0, 2);
        let cells = pack::cells(&l.dots(), Indexed(0), Indexed(0), None);
        for r in 0..5 {
            for c in row(&cells, r)[..10].iter() {
                assert_eq!((c.ch, c.fg, c.bg), ('\u{28ff}', Indexed(61), Indexed(0)));
            }
            assert!(row(&cells, r)[10..].iter().all(|c| c.ch == BLANK));
        }
    }

    #[test]
    fn cells_cover_the_canvas_in_braille() {
        let cells = pack::cells(&layers(40, 20).dots(), Indexed(0), Indexed(0), None);
        assert_eq!(cells.len(), 20 * 5);
        assert!(
            cells
                .iter()
                .all(|c| ('\u{2800}'..='\u{28ff}').contains(&c.ch) && c.bg == Indexed(0))
        );
    }

    #[test]
    fn rings_off_the_canvas_do_not_panic() {
        let mut l = layers(40, 20);
        let ring = vec![vec![
            (-30.0, -10.0),
            (90.0, 5.0),
            (50.0, 70.0),
            (-5.0, 25.0),
        ]];
        l.fill(&ring, flat(1.0), Indexed(61), 4, 1);
        l.fill(&ring, None, Indexed(31), 2, 0);
        l.fill(&ring, None, Indexed(71), 0, STIPPLE);
        l.edge(&Edge {
            a: (-50.0, -50.0, 1.0),
            b: (100.0, 80.0, 1.0),
            color: Indexed(250),
            id: 3,
        });
        l.ground_line((-10.0, 30.0), (60.0, -4.0), Indexed(215));
        assert_eq!(
            pack::cells(&l.dots(), Indexed(0), Indexed(0), None).len(),
            100
        );
    }

    /// Far ground over 40x40 dots: inverse depth by row, 0 for sky.
    fn far_ground(g: impl Fn(usize) -> f32) -> Layers {
        let mut l = layers(40, 40);
        for r in 0..40 {
            for x in 0..40 {
                l.ground[r * 40 + x] = g(r);
            }
        }
        l
    }

    const FAR: Far = Far {
        seam: 1e-3,
        horizon: 1e-6,
    };

    const RIDGE: Ridges = Ridges {
        jump: 0.06,
        min_len: 1,
        relief: 0.0,
    };

    fn outline(l: &mut Layers, color: Color, near: Option<Ridges>, far: Option<(Far, Ridges)>) {
        let o = Outlines { near, far };
        l.outline(&o);
        silhouettes(&mut [l], color, &o);
    }

    fn outlined(l: &Layers) -> usize {
        l.line.iter().filter(|&&c| c != Indexed(0)).count()
    }

    #[test]
    fn a_plain_near_the_horizon_gets_no_outline() {
        // A plane: inverse depth falls linearly up the screen, fast
        // against itself near the horizon (row 0).
        let mut l = far_ground(|r| 2e-6 * (r as f32 + 1.0));
        outline(&mut l, Indexed(9), Some(RIDGE), Some((FAR, RIDGE)));
        assert_eq!(outlined(&l), 0);
    }

    #[test]
    fn a_far_ridge_over_farther_ground_is_outlined() {
        // A ridge at rows 20 and below hides ground twice as far.
        let mut l = far_ground(|r| if r >= 20 { 2e-5 } else { 1e-5 });
        outline(&mut l, Indexed(9), None, Some((FAR, RIDGE)));
        assert!(outlined(&l) >= 38, "{}", outlined(&l));
        // Unless the outline spans too little elevation.
        let mut l = far_ground(|r| if r >= 20 { 2e-5 } else { 1e-5 });
        let flat = Ridges {
            relief: 200.0,
            ..RIDGE
        };
        outline(&mut l, Indexed(9), None, Some((FAR, flat)));
        assert_eq!(outlined(&l), 0);
        for (i, e) in l.elev.iter_mut().enumerate() {
            *e = (i % 40 * 20) as u16;
        }
        outline(&mut l, Indexed(9), None, Some((FAR, flat)));
        assert!(outlined(&l) >= 38, "a range rising 800 m along it");
        // Without far terrain, only the near rule counts: none here.
        let mut l = far_ground(|r| if r >= 20 { 2e-5 } else { 1e-5 });
        outline(&mut l, Indexed(9), None, None);
        assert_eq!(outlined(&l), 0);
    }

    const HAZE: Haze = Haze {
        water: Indexed(69),
        land: Indexed(65),
        sky: Indexed(60),
    };

    /// Far ground over 40x40 dots from row 8 down, water on the left
    /// half and land on the right, nearer down the screen.
    fn far_plain() -> Layers {
        let mut l = far_ground(|r| if r < 8 { 0.0 } else { 1e-5 * (r - 7) as f32 });
        for i in 0..l.cover.len() {
            l.cover[i] = if i % 40 < 20 { cover::WATER } else { 0 };
        }
        l
    }

    /// Clear at the bottom row (3125 m), thickest at the top (100 km).
    const FOG: Fog = Fog {
        start: 4e3,
        end: 1e5,
    };

    #[test]
    fn far_ground_gets_water_and_land_dots_thinning_with_the_fog() {
        let mut l = far_plain();
        l.far_ground(FAR.seam, FOG, &HAZE);
        let dots = |rows: std::ops::Range<usize>, cols: std::ops::Range<usize>| {
            rows.flat_map(|r| cols.clone().map(move |x| r * 40 + x))
                .filter(|&i| l.dens[i] > 0)
                .count()
        };
        // Far (top) rows keep fewer dots than near ones, land fewer than water.
        assert!(dots(8..16, 0..20) < dots(32..40, 0..20));
        assert!(dots(32..40, 20..40) < dots(32..40, 0..20));
        assert!(dots(32..40, 20..40) > 0);
        // Water stays water colored, the farthest tinted toward the sky.
        let near: Vec<Color> = (0..20)
            .map(|x| l.face[39 * 40 + x])
            .filter(|&c| c != Indexed(0))
            .collect();
        assert!(near.iter().all(|&c| c == HAZE.water), "{near:?}");
        let far: Vec<Color> = (0..20)
            .map(|x| l.face[8 * 40 + x])
            .filter(|&c| c != Indexed(0))
            .collect();
        assert!(far.iter().all(|&c| c != HAZE.water), "{far:?}");
        assert!(
            l.face[..8 * 40].iter().all(|&c| c == Indexed(0)),
            "no ground in the sky"
        );
    }

    /// Near terrain over 40x40 dots at `metres`, every dot lit `shade`.
    fn lit_ground(metres: u16, shade: u8) -> Layers {
        let mut l = far_ground(|_| 1.0);
        l.elev.fill(metres);
        l.shade.fill(shade);
        l.shade_dots(&terrain::Colors::new(&crate::theme::DARK), 1.0, None);
        l
    }

    fn dotted(l: &Layers) -> usize {
        l.dens.iter().filter(|&&d| d > 0).count()
    }

    #[test]
    fn lit_snow_keeps_fewer_dots_the_more_it_faces_the_light() {
        let all = lit_ground(4000, 0)
            .ground
            .iter()
            .filter(|&&g| g != 0.0)
            .count();
        assert_eq!(
            dotted(&lit_ground(4000, 166)),
            all,
            "as lit as dotted ground"
        );
        let flat = dotted(&lit_ground(4000, terrain::FLAT));
        assert!(
            (all * 2 / 5..all * 3 / 4).contains(&flat),
            "{flat} of {all}"
        );
        assert!(dotted(&lit_ground(4000, 190)) < flat);
        assert_eq!(dotted(&lit_ground(4000, 230)), 0, "facing the light");
        assert_eq!(dotted(&lit_ground(2000, 170)), 0, "bare lit ground");
        let shaded = lit_ground(4000, 100);
        assert_eq!(dotted(&shaded), all);
        assert!(shaded.dens.iter().all(|&d| d == 2), "shaded snow as before");
    }

    #[test]
    fn far_ground_without_its_water_yet_stays_blank() {
        let mut l = far_plain();
        l.cover.fill(cover::UNKNOWN);
        l.far_ground(FAR.seam, FOG, &HAZE);
        assert!(l.dens.iter().all(|&d| d == 0));
    }

    #[test]
    fn the_horizon_is_drawn_with_haze_above_it() {
        let mut l = far_plain();
        let tops = ground_tops(&[&mut l]);
        l.horizon(&tops, 1.0, FOG, &HAZE);
        // Row 8 is the top of the ground; water left, land right.
        for x in 0..40 {
            assert_ne!(l.line[8 * 40 + x], Indexed(0), "{x}");
        }
        assert!(
            l.line[9 * 40..].iter().all(|&c| c == Indexed(0)),
            "only the top"
        );
        let sky = (4..8)
            .flat_map(|r| (0..40).map(move |x| r * 40 + x))
            .filter(|&i| l.face[i] == HAZE.sky && l.dens[i] > 0)
            .count();
        assert!(sky > 0 && sky < 4 * 40, "{sky}");
        assert!(l.dens[..4 * 40].iter().all(|&d| d == 0), "haze stays low");
        // A top nearer than `from` is not the horizon.
        let mut l = far_plain();
        let tops = ground_tops(&[&mut l]);
        l.horizon(&tops, 1e6, FOG, &HAZE);
        assert!(l.line.iter().all(|&c| c == Indexed(0)));
    }

    /// A far road across each row of `far_plain`, `cut` its fog limit.
    fn far_road(l: &mut Layers, r: usize, cut: f32) {
        let g = l.ground[r * 40];
        let y = r as f32 + 0.5;
        l.far_roads(
            &[((0.0, y, g), (40.0, y, g), Indexed(214), cut)],
            FOG,
            HAZE.sky,
            ROAD_FADE,
        );
    }

    fn drawn(l: &Layers, r: usize) -> Vec<Color> {
        l.line[r * 40..(r + 1) * 40]
            .iter()
            .copied()
            .filter(|&c| c != Indexed(0))
            .collect()
    }

    #[test]
    fn far_roads_pale_with_the_fog_then_thin_out_and_stop() {
        let mut l = far_plain();
        for r in 8..40 {
            far_road(&mut l, r, 0.6);
        }
        let fog = |r: usize| FOG.at(1.0 / l.ground[r * 40]);
        // Clear of the fog at the bottom, in its own color.
        assert!(fog(39) < 0.01);
        assert_eq!(drawn(&l, 39), vec![Indexed(214); 40]);
        // Paler farther up, whole until the fog nears the road's end.
        let pale = (8..40).find(|&r| fog(r) < 0.6 * (1.0 - ROAD_FADE)).unwrap();
        assert_eq!(drawn(&l, pale).len(), 40);
        assert!(drawn(&l, pale).iter().all(|&c| c != Indexed(214)));
        // Thinner past that, none past its end.
        let thin = (8..40)
            .filter(|&r| (0.6 * (1.0 - ROAD_FADE)..0.6).contains(&fog(r)))
            .map(|r| drawn(&l, r).len())
            .collect::<Vec<_>>();
        assert!(thin.iter().any(|&n| n > 0 && n < 40), "{thin:?}");
        for r in (8..40).filter(|&r| fog(r) >= 0.6) {
            assert!(drawn(&l, r).is_empty(), "row {r}");
        }
        // A smaller road stops sooner.
        let mut l = far_plain();
        let r = (8..40).find(|&r| (0.31..0.5).contains(&fog(r))).unwrap();
        far_road(&mut l, r, 0.3);
        assert!(drawn(&l, r).is_empty());
    }

    #[test]
    fn far_roads_hide_behind_nearer_terrain_and_stay_out_of_the_sky() {
        let mut l = far_plain();
        let g = l.ground[39 * 40];
        // Farther than the ground at the bottom row: behind it.
        l.far_roads(
            &[(
                (0.0, 39.5, g * 0.5),
                (40.0, 39.5, g * 0.5),
                Indexed(214),
                1.0,
            )],
            FOG,
            HAZE.sky,
            ROAD_FADE,
        );
        assert!(drawn(&l, 39).is_empty());
        l.far_roads(
            &[((0.0, 2.5, g), (40.0, 2.5, g), Indexed(214), 1.0)],
            FOG,
            HAZE.sky,
            ROAD_FADE,
        );
        assert!(drawn(&l, 2).is_empty());
    }

    #[test]
    fn ceil_and_floor_match_the_float_ones() {
        let edge = [
            0.0,
            -0.0,
            0.5,
            -0.5,
            1.0,
            -1.0,
            1.5,
            -1.5,
            199.5,
            8_388_607.5,
            3e9,
            -3e9,
            1e30,
            -1e30,
        ];
        let odd = [f32::INFINITY, f32::NEG_INFINITY, f32::NAN];
        let steps = (-4000..4000).map(|i| i as f32 * 0.1 + 0.05);
        for v in edge.into_iter().chain(odd).chain(steps) {
            assert_eq!(ceil(v), v.ceil() as isize, "{v}");
            assert_eq!(floor(v), v.floor() as isize, "{v}");
        }
    }

    #[test]
    fn an_empty_canvas_does_not_panic() {
        let mut l = layers(0, 0);
        l.fill(&rect(-1.0, -1.0, 3.0, 3.0), flat(1.0), Indexed(61), 4, 1);
        l.edge(&horizontal(1.0, 1.0, 2));
        l.ground_line((0.0, 0.0), (5.0, 5.0), Indexed(215));
        l.far_roads(
            &[((0.0, 0.0, 1.0), (5.0, 5.0, 1.0), Indexed(214), 1.0)],
            FOG,
            Indexed(60),
            ROAD_FADE,
        );
        assert!(pack::cells(&l.dots(), Indexed(0), Indexed(0), None).is_empty());
    }
}
