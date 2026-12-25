//! The ground and roads past the near ones, faded into the fog toward
//! the sky's color, and the horizon along the top of the ground.

use std::collections::HashMap;

use super::super::cover;
use super::super::fog::Fog;
use super::super::record::Segment;
use super::Layers;
use super::lines::dot_depth;
use super::{SLACK, order};
use crate::theme::palette::mix;
use crate::theme::{Color, Indexed};

/// Colors of the far ground and the sky, from the palette.
pub(in crate::map::render::view3d) struct Haze {
    pub(in crate::map::render::view3d) water: Color,
    pub(in crate::map::render::view3d) land: Color,
    pub(in crate::map::render::view3d) sky: Color,
}

/// Fog levels a color is tinted in.
const TINTS: usize = 8;
/// Share of the braille cells water keeps its dots in that far land
/// keeps, so the sea reads stronger than the land.
pub(super) const LAND_DOTS: f32 = 0.5;
/// Dots above the horizon the sky's haze reaches, and the share of
/// braille cells it shows in.
const SKY_DOTS: (usize, f32) = (4, 0.5);

impl Layers {
    /// Fill the flat ground farther than inverse depth `from` with sparse
    /// dots of land or water, and fade everything there toward the sky's
    /// color: fewer braille cells keep their dots and their colors pale
    /// the thicker the fog. Slope dots already there keep their density.
    pub(in crate::map::render::view3d) fn far_ground(&mut self, from: f32, fog: Fog, haze: &Haze) {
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
    pub(in crate::map::render::view3d) fn far_roads(
        &mut self,
        roads: &[Segment],
        fog: Fog,
        sky: Color,
        fade: f32,
    ) {
        let mut tints = Tints::new(sky);
        for road in roads {
            self.far_road(road, fog, fade, &mut tints);
        }
    }

    /// Draw a road past the near ones: on the terrain, hidden where it
    /// stands in front, paled by the fog like the far ground, and thinned
    /// out over the last `fade` of the fog up to the road's own end.
    pub(in crate::map::render::view3d) fn far_road(
        &mut self,
        road: &Segment,
        fog: Fog,
        fade: f32,
        tints: &mut Tints,
    ) {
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

    /// Draw a road past the near ones standing in the air, as `far_road`
    /// does one on the terrain, but hidden by whatever stands in front of
    /// it and over the sky.
    pub(in crate::map::render::view3d) fn raised_road(
        &mut self,
        road: &Segment,
        fog: Fog,
        fade: f32,
        tints: &mut Tints,
    ) {
        let &(a, b, color, cut) = road;
        let mut line = std::mem::take(&mut self.line);
        let mut hard = std::mem::take(&mut self.hard);
        let (front, w, base) = (&self.near, self.w, self.base);
        self.walk((a.0, a.1), (b.0, b.1), |i, t| {
            let near = dot_depth(w, a, b, i, t);
            if near < front[i - base] * (1.0 - SLACK) {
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
    pub(in crate::map::render::view3d) fn horizon(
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
}

/// The top row of the ground in each column of the `strips` of one
/// canvas, and its inverse depth there.
pub(in crate::map::render::view3d) fn ground_tops(
    strips: &[&mut Layers],
) -> Vec<Option<(usize, f32)>> {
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

/// Colors tinted toward the sky, worked out once each.
pub(in crate::map::render::view3d) struct Tints {
    sky: Color,
    indexed: Vec<Option<[Color; TINTS]>>,
    rgb: HashMap<[u8; 3], [Color; TINTS]>,
}

impl Tints {
    pub(in crate::map::render::view3d) fn new(sky: Color) -> Self {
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
