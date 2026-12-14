//! Dot-resolution buffers for the 3D view: faces filled with a depth test,
//! lines drawn over them, and both turned into braille cells.

use std::collections::HashMap;

use super::camera::Dot;
use super::cover::{self, Patch};
use super::fog::{Far, Fog};
use super::look::BAYER;
use super::terrain::{self, Corner, Ridges};
use crate::map::render::braille::BRAILLE_MAP;
use crate::map::render::frame::MapCell;
use crate::theme::palette::mix;
use crate::theme::{Color, Indexed};

/// Face id of ground drawn as scattered dots.
pub(super) const STIPPLE: u32 = u32::MAX;

/// A screen-space line; `.2` of each end is its inverse depth.
pub(super) struct Edge {
    pub(super) a: (f32, f32, f32),
    pub(super) b: (f32, f32, f32),
    pub(super) color: Color,
    pub(super) id: u32,
}

#[derive(Default)]
pub(super) struct Layers {
    w: usize,
    h: usize,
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
    /// Inverse depth of the terrain, 0 where there is none.
    ground: Vec<f32>,
    /// Lighting of the terrain, 0 dark to 255 lit.
    shade: Vec<u8>,
    /// Elevation of the terrain in metres.
    elev: Vec<u16>,
    /// Land cover under the terrain (`cover::PARK` and so on).
    cover: Vec<u8>,
}

/// A line on screen, its color, and the fog past which it is left out.
pub(super) type Segment = (Dot, Dot, Color, f32);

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

/// Share of a far road's reach in fog over which it thins out.
pub(super) const ROAD_FADE: f32 = 0.3;

/// How far, in inverse depth, terrain may stand in front of what is
/// drawn on it before it hides it.
const SLACK: f32 = 0.006;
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

/// Whether the dot at row `r`, column `x` is one of a stipple's.
fn stippled(r: usize, x: usize) -> bool {
    let step = [2, 0, 4, 0][r % 4];
    step > 0 && (x + step / 2).is_multiple_of(4)
}

impl Layers {
    pub(super) fn reset(&mut self, w: usize, h: usize) {
        self.w = w;
        self.h = h;
        for buf in [&mut self.face, &mut self.line, &mut self.over] {
            buf.clear();
            buf.resize(w * h, Color::NONE);
        }
        self.dens.clear();
        self.dens.resize(w * h, 0);
        self.near.clear();
        self.near.resize(w * h, 0.0);
        self.id.clear();
        self.id.resize(w * h, 0);
        self.rows.resize_with(h, Vec::new);
        self.sky = 0;
        self.ground.clear();
        self.ground.resize(w * h, 0.0);
        self.shade.clear();
        self.shade.resize(w * h, 0);
        self.elev.clear();
        self.elev.resize(w * h, 0);
        self.cover.clear();
        self.cover.resize(w * h, 0);
    }

    /// Rasterize a terrain triangle, keeping the nearest terrain at each
    /// dot with its lighting, elevation and land cover.
    /// `cover` says what lies on it; without, `none`.
    pub(super) fn tri(&mut self, k: [Corner; 3], shade: u8, cover: Option<Patch<'_>>, none: u8) {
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
        let r0 = ceil(y0 - 0.5).max(0) as usize;
        let r1 = floor(y1 - 0.5).min(self.h as isize - 1);
        if c1 < c0 as isize || r1 < r0 as isize {
            return;
        }
        // No dot of the triangle is nearer than `past`, rounding included.
        let (zlo, zhi) = (a.2.min(b.2).min(c.2), a.2.max(b.2).max(c.2));
        let past = zhi * (1.0 + 1e-5) + 3e-4 * (zhi - zlo);
        for r in r0..r1 as usize + 1 {
            let py = r as f32 + 0.5;
            for col in c0..c1 as usize + 1 {
                if self.ground[r * self.w + col] >= past {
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
                let i = r * self.w + col;
                if near <= self.ground[i] {
                    continue;
                }
                self.ground[i] = near;
                self.near[i] = near;
                self.shade[i] = shade;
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
        let (ground, w) = (&self.ground, self.w);
        self.walk((a.0, a.1), (b.0, b.1), |i, t| {
            if dot_depth(w, a, b, i, t) >= ground[i] * (1.0 - SLACK) {
                line[i] = color;
            }
        });
        self.line = line;
    }

    /// Outline the terrain where it hides farther terrain or the sky.
    /// `near` says which outlines near ground gets, `None` for none;
    /// `far` says it past its seam.
    pub(super) fn silhouettes(
        &mut self,
        color: Color,
        near: Option<Ridges>,
        far: Option<(Far, Ridges)>,
    ) {
        let w = self.w;
        let is_far = |g: f32| far.is_some_and(|(f, _)| g < f.seam);
        let params = |g: f32| match far {
            Some((f, p)) if g < f.seam => f.outlined(g).then_some(p),
            _ => near,
        };
        let mut edge = vec![false; w * self.h];
        for r in 1..self.h {
            for x in 1..w.saturating_sub(1) {
                let i = r * w + x;
                let g = self.ground[i];
                if g == 0.0 {
                    continue;
                }
                let Some(p) = params(g) else { continue };
                let far = g * (1.0 - p.jump);
                // Far ground lies near the horizon, where each row up is
                // much farther even on a plain: measure the jump above
                // from the slope of the ground below instead.
                let below = self.ground.get(i + w).copied().unwrap_or(0.0);
                let up = if is_far(g) && below > g {
                    (2.0 * g - below) * (1.0 - p.jump)
                } else {
                    far
                };
                if self.ground[i - w] < up || self.ground[i - 1] < far || self.ground[i + 1] < far {
                    edge[i] = true;
                }
            }
        }
        let mut seen = vec![false; edge.len()];
        let (mut part, mut stack) = (Vec::new(), Vec::new());
        for start in 0..edge.len() {
            if !edge[start] || seen[start] {
                continue;
            }
            let Some(p) = params(self.ground[start]) else {
                continue;
            };
            part.clear();
            seen[start] = true;
            stack.push(start);
            let (mut lo, mut hi) = (u16::MAX, 0);
            while let Some(i) = stack.pop() {
                part.push(i);
                (lo, hi) = (lo.min(self.elev[i]), hi.max(self.elev[i]));
                let (r, x) = ((i / w) as isize, (i % w) as isize);
                for dr in -1..=1 {
                    for dx in -1..=1 {
                        let (rr, xx) = (r + dr, x + dx);
                        if rr < 0 || xx < 0 || rr >= self.h as isize || xx >= w as isize {
                            continue;
                        }
                        let j = rr as usize * w + xx as usize;
                        if edge[j] && !seen[j] {
                            seen[j] = true;
                            stack.push(j);
                        }
                    }
                }
            }
            if part.len() >= p.min_len && f32::from(hi - lo) >= p.relief {
                for &i in &part {
                    self.line[i] = color;
                }
            }
        }
    }

    /// Dither the terrain by its lighting: slopes turned away from the
    /// light get dots colored by elevation, and lit snow fewer the more it
    /// faces the light. `quiet` (0 to 1) is the share of braille cells
    /// that keep their dots.
    /// Past `far.seam` the share fades toward the horizon instead.
    pub(super) fn shade_dots(&mut self, colors: &terrain::Colors, quiet: f32, far: Option<Far>) {
        for i in 0..self.ground.len() {
            let g = self.ground[i];
            if g == 0.0 {
                continue;
            }
            let keep = far.and_then(|f| f.dots(g)).unwrap_or(quiet) * 16.0;
            let order = order(i / self.w, i % self.w);
            if order >= keep {
                continue;
            }
            let shade = self.shade[i];
            let d = terrain::dots(shade, self.elev[i], order < keep * terrain::lit_snow(shade));
            if d > 0 {
                self.face[i] = colors.at(self.elev[i]);
                self.dens[i] = d;
            }
        }
    }

    /// Fill the flat ground past the seam with sparse dots of land or
    /// water, and fade everything there toward the sky's color: fewer
    /// braille cells keep their dots and their colors pale the thicker
    /// the fog. Slope dots already there keep their density.
    pub(super) fn far_ground(&mut self, far: Far, fog: Fog, haze: &Haze) {
        let mut tints = Tints::new(haze.sky);
        for i in 0..self.ground.len() {
            let g = self.ground[i];
            if g == 0.0 || g >= far.seam {
                continue;
            }
            let t = fog.at(1.0 / g);
            let order = order(i / self.w, i % self.w);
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

    /// Draw the roads past the near ones: on the terrain, hidden where it
    /// stands in front, paled by the fog like the far ground, and thinned
    /// out over the last `fade` of the fog up to each road's own end.
    pub(super) fn far_roads(&mut self, roads: &[Segment], fog: Fog, sky: Color, fade: f32) {
        let mut tints = Tints::new(sky);
        let mut line = std::mem::take(&mut self.line);
        let (ground, w) = (&self.ground, self.w);
        for &(a, b, color, cut) in roads {
            self.walk((a.0, a.1), (b.0, b.1), |i, t| {
                let near = dot_depth(w, a, b, i, t);
                if ground[i] == 0.0 || near < ground[i] * (1.0 - SLACK) {
                    return;
                }
                let t = fog.at(1.0 / near);
                let keep = ((cut - t) / (cut * fade)).min(1.0);
                if order(i / w, i % w) >= keep * 16.0 {
                    return;
                }
                line[i] = tints.at(color, Fog::tint(t));
            });
        }
        self.line = line;
    }

    /// Draw the horizon along the top of the ground where it lies at
    /// least `from` metres of depth away, colored by the water or land
    /// there, with a band of the sky's haze above it.
    pub(super) fn horizon(&mut self, from: f32, fog: Fog, haze: &Haze) {
        let mut tints = Tints::new(haze.sky);
        let w = self.w;
        for x in 0..w {
            let Some(r) = (0..self.h).find(|&r| self.ground[r * w + x] > 0.0) else {
                continue;
            };
            let i = r * w + x;
            let depth = 1.0 / self.ground[i];
            if r == 0 || depth < from {
                continue;
            }
            if self.line[i] == Color::NONE {
                let color = match self.cover[i] {
                    cover::WATER => haze.water,
                    cover::UNKNOWN if self.elev[i] == 0 => haze.water,
                    _ => haze.land,
                };
                self.line[i] = tints.at(color, Fog::tint(fog.at(depth)));
            }
            for up in 1..=SKY_DOTS.0 {
                let Some(r) = r.checked_sub(up) else { break };
                let j = r * w + x;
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
        for r in 0..self.h {
            for x in (0..self.w).filter(|&x| stippled(r, x)) {
                let i = r * self.w + x;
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
            for i in r * l.w + x0..r * l.w + x1 {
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

    /// Hand `span` each run of dots `x0..x1` on row `r` whose centers lie
    /// inside `rings`, by the even-odd rule.
    fn scan(
        &mut self,
        rings: &[Vec<(f32, f32)>],
        mut span: impl FnMut(&mut Self, usize, usize, usize),
    ) {
        let (mut top, mut bottom) = (self.h, 0);
        for ring in rings {
            let Some(&last) = ring.last() else {
                continue;
            };
            let mut prev = last;
            for &(x1, y1) in ring {
                let (x0, y0) = std::mem::replace(&mut prev, (x1, y1));
                let r0 = (y0.min(y1) - 0.5).ceil().max(0.0) as usize;
                let r1 = ((y0.max(y1) - 0.5).ceil().max(0.0) as usize).min(self.h);
                if r0 >= r1 {
                    continue;
                }
                let slope = (x1 - x0) / (y1 - y0);
                for (r, xs) in self.rows[r0..r1].iter_mut().enumerate() {
                    xs.push(x0 + ((r0 + r) as f32 + 0.5 - y0) * slope);
                }
                top = top.min(r0);
                bottom = bottom.max(r1);
            }
        }
        for r in top..bottom {
            let mut xs = std::mem::take(&mut self.rows[r]);
            xs.sort_unstable_by(f32::total_cmp);
            for &[left, right] in xs.as_chunks::<2>().0 {
                let x0 = (left - 0.5).ceil().max(0.0) as usize;
                let x1 = ((right - 0.5).ceil().max(0.0) as usize).min(self.w);
                if x0 < x1 {
                    span(self, r, x0, x1);
                }
            }
            xs.clear();
            self.rows[r] = xs;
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
        let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
        for &(x, y) in rings.iter().flatten() {
            (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x), y1.max(y));
        }
        // Most far faces fall between dot centers.
        if (x0 - 0.5).ceil() >= (x1 - 0.5).ceil() || (y0 - 0.5).ceil() >= (y1 - 0.5).ceil() {
            return;
        }
        self.scan(rings, |l, r, x0, x1| {
            let (i0, i1) = (r * l.w + x0, r * l.w + x1);
            let Some([a, b, c]) = plane else {
                if r < l.sky {
                    return;
                }
                if id == STIPPLE {
                    for x in (x0..x1).filter(|&x| stippled(r, x)) {
                        l.line[r * l.w + x] = color;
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

    /// Fill the dots inside a screen box at one inverse depth.
    pub(super) fn block(&mut self, a: (f32, f32), b: (f32, f32), near: f32, color: Color, id: u32) {
        let x0 = (a.0 - 0.5).ceil().max(0.0) as usize;
        let x1 = ((b.0 - 0.5).ceil().max(0.0) as usize).min(self.w);
        let y0 = (a.1 - 0.5).ceil().max(0.0) as usize;
        let y1 = ((b.1 - 0.5).ceil().max(0.0) as usize).min(self.h);
        for r in y0..y1 {
            for i in r * self.w + x0..r * self.w + x1 {
                if near > self.near[i] {
                    self.near[i] = near;
                    self.face[i] = color;
                    self.line[i] = Color::NONE;
                    self.dens[i] = 0;
                    self.id[i] = id;
                }
            }
        }
    }

    /// Calls `dot` with the index and the line parameter of each dot from
    /// `a` to `b` that is on the canvas.
    fn walk(&self, a: (f32, f32), b: (f32, f32), mut dot: impl FnMut(usize, f32)) {
        if self.w == 0 || self.h == 0 {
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
        for s in 0..=steps {
            let t = t0 + (t1 - t0) * s as f32 / steps as f32;
            let x = ((a.0 + dx * t).max(0.0) as usize).min(self.w - 1);
            let y = ((a.1 + dy * t).max(0.0) as usize).min(self.h - 1);
            dot(y * self.w + x, t);
        }
    }

    /// A line on the ground, under every face.
    pub(super) fn ground_line(&mut self, a: (f32, f32), b: (f32, f32), color: Color) {
        let mut line = std::mem::take(&mut self.line);
        let sky = self.sky * self.w;
        self.walk(a, b, |i, _| {
            if i >= sky {
                line[i] = color;
            }
        });
        self.line = line;
    }

    /// A line hidden where a nearer face covers it, except on its own face.
    pub(super) fn edge(&mut self, e: &Edge) {
        let mut line = std::mem::take(&mut self.line);
        self.walk((e.a.0, e.a.1), (e.b.0, e.b.1), |i, t| {
            let near = e.a.2 + (e.b.2 - e.a.2) * t;
            // Slack, so an edge on the boundary of a face does not flicker.
            if self.id[i] == e.id || near * 1.002 > self.near[i] {
                line[i] = e.color;
            }
        });
        self.line = line;
    }

    /// A plugin line, in front of everything.
    pub(super) fn mark_line(&mut self, a: (f32, f32), b: (f32, f32), color: Color) {
        let mut over = std::mem::take(&mut self.over);
        self.walk(a, b, |i, _| over[i] = color);
        self.over = over;
    }

    /// A model's line, hidden behind nearer terrain and faces.
    pub(super) fn model_line(&mut self, a: Dot, b: Dot, color: Color) {
        let mut over = std::mem::take(&mut self.over);
        let w = self.w;
        self.walk((a.0, a.1), (b.0, b.1), |i, t| {
            let near = dot_depth(w, a, b, i, t);
            if near >= self.ground[i].max(self.near[i]) * (1.0 - SLACK) {
                over[i] = color;
            }
        });
        self.over = over;
    }

    /// Lines, and the faces' dither under them, as braille cells.
    pub(super) fn cells(&self, bg: Color) -> Vec<MapCell> {
        let (cols, rows) = (self.w / 2, self.h / 4);
        let mut out = Vec::with_capacity(cols * rows);
        for row in 0..rows {
            for col in 0..cols {
                let (mut bits, mut fill) = (0u8, 0u8);
                let mut built = 0;
                let mut lines = [Color::NONE; 8];
                let mut faces = [Color::NONE; 8];
                let (mut marked, mut marks) = (0u8, [Color::NONE; 8]);
                for y in 0..4 {
                    for x in 0..2 {
                        let i = (row * 4 + y) * self.w + col * 2 + x;
                        built += usize::from(self.id[i] != 0);
                        if self.over[i] != Color::NONE {
                            marked |= BRAILLE_MAP[y][x];
                            marks[y * 2 + x] = self.over[i];
                        }
                        if self.line[i] != Color::NONE {
                            bits |= BRAILLE_MAP[y][x];
                            lines[y * 2 + x] = self.line[i];
                        } else if self.dens[i] > BAYER[y][x] {
                            fill |= BRAILLE_MAP[y][x];
                            faces[y * 2 + x] = self.face[i];
                        }
                    }
                }
                // Edges too close to tell apart would fill the cell.
                if built >= 4 && bits.count_ones() >= 6 {
                    bits &= 0x47;
                }
                let fg = match common(&marks).or_else(|| common(&lines)) {
                    Some(c) => c,
                    None => common(&faces).unwrap_or(Color::NONE),
                };
                out.push(MapCell {
                    ch: char::from_u32(0x2800 + (bits | fill | marked) as u32).unwrap_or(' '),
                    fg,
                    bg,
                });
            }
        }
        out
    }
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
struct Tints {
    sky: Color,
    indexed: Vec<Option<[Color; TINTS]>>,
    rgb: HashMap<[u8; 3], [Color; TINTS]>,
}

impl Tints {
    fn new(sky: Color) -> Self {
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

/// The most common color other than 0.
fn common(colors: &[Color; 8]) -> Option<Color> {
    let mut best = None;
    let mut most = 0;
    for &c in colors {
        if c == Color::NONE {
            continue;
        }
        let n = colors.iter().filter(|&&o| o == c).count();
        if n > most {
            most = n;
            best = Some(c);
        }
    }
    best
}

#[cfg(test)]
mod tests {
    use super::*;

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

    #[test]
    fn a_near_face_hides_a_far_line() {
        let mut l = layers(40, 20);
        l.fill(&rect(8.0, 0.0, 24.0, 20.0), flat(1.0), Indexed(61), 0, 1);
        l.edge(&horizontal(9.5, 0.5, 2));
        let cells = l.cells(Indexed(0));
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
        let cells = l.cells(Indexed(0));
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
        let cells = l.cells(Indexed(0));
        assert!(row(&cells, 2)[4..12].iter().all(|c| c.ch != BLANK));
    }

    #[test]
    fn density_eight_sets_every_dot_and_zero_none() {
        let mut l = layers(40, 20);
        l.fill(&rect(0.0, 0.0, 20.0, 20.0), flat(1.0), Indexed(61), 8, 1);
        l.fill(&rect(20.0, 0.0, 40.0, 20.0), flat(1.0), Indexed(67), 0, 2);
        let cells = l.cells(Indexed(0));
        for r in 0..5 {
            for c in row(&cells, r)[..10].iter() {
                assert_eq!((c.ch, c.fg, c.bg), ('\u{28ff}', Indexed(61), Indexed(0)));
            }
            assert!(row(&cells, r)[10..].iter().all(|c| c.ch == BLANK));
        }
    }

    #[test]
    fn cells_cover_the_canvas_in_braille() {
        let cells = layers(40, 20).cells(Indexed(0));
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
        assert_eq!(l.cells(Indexed(0)).len(), 100);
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

    fn outlined(l: &Layers) -> usize {
        l.line.iter().filter(|&&c| c != Indexed(0)).count()
    }

    #[test]
    fn a_plain_near_the_horizon_gets_no_outline() {
        // A plane: inverse depth falls linearly up the screen, fast
        // against itself near the horizon (row 0).
        let mut l = far_ground(|r| 2e-6 * (r as f32 + 1.0));
        l.silhouettes(Indexed(9), Some(RIDGE), Some((FAR, RIDGE)));
        assert_eq!(outlined(&l), 0);
    }

    #[test]
    fn a_far_ridge_over_farther_ground_is_outlined() {
        // A ridge at rows 20 and below hides ground twice as far.
        let mut l = far_ground(|r| if r >= 20 { 2e-5 } else { 1e-5 });
        l.silhouettes(Indexed(9), None, Some((FAR, RIDGE)));
        assert!(outlined(&l) >= 38, "{}", outlined(&l));
        // Unless the outline spans too little elevation.
        let mut l = far_ground(|r| if r >= 20 { 2e-5 } else { 1e-5 });
        let flat = Ridges {
            relief: 200.0,
            ..RIDGE
        };
        l.silhouettes(Indexed(9), None, Some((FAR, flat)));
        assert_eq!(outlined(&l), 0);
        for (i, e) in l.elev.iter_mut().enumerate() {
            *e = (i % 40 * 20) as u16;
        }
        l.silhouettes(Indexed(9), None, Some((FAR, flat)));
        assert!(outlined(&l) >= 38, "a range rising 800 m along it");
        // Without far terrain, only the near rule counts: none here.
        let mut l = far_ground(|r| if r >= 20 { 2e-5 } else { 1e-5 });
        l.silhouettes(Indexed(9), None, None);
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
        l.far_ground(FAR, FOG, &HAZE);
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
        l.far_ground(FAR, FOG, &HAZE);
        assert!(l.dens.iter().all(|&d| d == 0));
    }

    #[test]
    fn the_horizon_is_drawn_with_haze_above_it() {
        let mut l = far_plain();
        l.horizon(1.0, FOG, &HAZE);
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
        l.horizon(1e6, FOG, &HAZE);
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
        assert!(l.cells(Indexed(0)).is_empty());
    }
}
