//! Dot-resolution buffers for the 3D view: faces filled with a depth test,
//! lines drawn over them, handed to `pack` as `Dots`. Each `Layers`
//! holds one strip of rows of the canvas, so strips can be drawn at once.
//!
//! What draws into them is split by job: `terrain` (its triangles and
//! dots), `fill` (rings), `lines`, `models`, `far` (the ground and roads
//! in the fog, the horizon) and `outline` (the terrain's silhouettes).

use std::ops::Range;

use super::camera::Rolled;
use super::record::MOUTH;
use crate::theme::Color;

mod far;
mod fill;
mod lines;
mod models;
mod outline;
mod terrain;
#[cfg(test)]
mod tests;

pub(super) use self::far::{Haze, Tints, ground_tops};
pub(super) use self::fill::{between_dots, bounds};
pub(super) use self::models::grow_shapes;
pub(super) use self::outline::{Outlines, silhouettes};
pub(super) use self::terrain::tri_rows;

#[derive(Default, Clone)]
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
    /// For flat ground curving away, the dot row it ends at in each
    /// column of cells, in place of `sky`, which is then the highest.
    pub(super) rim: Vec<f32>,
    /// Seen from far out, the dot rows the earth's disk spans in each
    /// column of dots, from and to; the sky is all around it.
    pub(super) disk: Vec<(f32, f32)>,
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
    /// How dark models' shadows make each dot, 0 for none.
    shadow: Vec<u8>,
    /// Canvas dots a shadow falls on.
    shadowed: Vec<usize>,
    /// Whether models' outlines are drawn in sextants: their lines beside
    /// their faces then join the faces.
    pub(super) sextants: bool,
    /// Which side of a road tunnel's bore the lines drawn now are seen
    /// from, if they are a bore's.
    pub(super) bore: Bore,
    /// Columns and canvas rows round the strip's opened mouths, if any.
    opened: Option<[Range<usize>; 2]>,
}

/// Which side of a road tunnel's bore its lines are seen from: they stay
/// behind models, and from outside show only through opened mouths.
#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum Bore {
    #[default]
    No,
    Inside,
    Outside,
}

/// Inverse depth of an opened mouth's dots: a face, behind everything.
const OPENED: f32 = f32::MIN_POSITIVE;

/// Ordered-dither rank of each dot in a braille cell, out of 8.
const BAYER: [[u8; 2]; 4] = [[0, 4], [6, 2], [1, 5], [7, 3]];

/// How far, in inverse depth, terrain may stand in front of what is
/// drawn on it before it hides it.
const SLACK: f32 = 0.006;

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
        self.opened = None;
        self.roll = None;
        self.rim.clear();
        self.disk.clear();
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
        self.shadow.clear();
        self.shadow.resize(n, 0);
        self.shadowed.clear();
    }

    /// The canvas rows this strip holds.
    pub(super) fn strip(&self) -> Range<usize> {
        self.strip.clone()
    }

    /// Make the tunnel mouths in sight see-through: what stands in a bore
    /// shows inside its mouth's dark face. Only opened dots keep `MOUTH`.
    pub(super) fn open_mouths(&mut self) {
        let mut opened: Option<[Range<usize>; 2]> = None;
        for k in 0..self.id.len() {
            if self.id[k] & MOUTH == 0 {
                continue;
            }
            if self.near[k] > 0.0 && self.near[k] >= self.ground[k] * (1.0 - SLACK) {
                self.near[k] = OPENED;
                self.ground[k] = 0.0;
                let (x, r) = ((k + self.base) % self.w, (k + self.base) / self.w);
                opened = Some(match opened {
                    Some([xs, rs]) => [
                        xs.start.min(x)..xs.end.max(x + 1),
                        rs.start.min(r)..rs.end.max(r + 1),
                    ],
                    None => [x..x + 1, r..r + 1],
                });
            } else {
                self.id[k] &= !MOUTH;
            }
        }
        self.opened = opened;
    }

    /// Whether a bore drawn now may show anywhere in the strip.
    pub(super) fn bore_seen(&self) -> bool {
        self.bore != Bore::Outside || self.opened.is_some()
    }

    /// Whether a bore drawn now shows at dot `k` of the strip.
    fn bore_shows(&self, k: usize) -> bool {
        match self.bore {
            Bore::No => true,
            Bore::Inside => self.mnear[k] == 0.0,
            Bore::Outside => self.id[k] & MOUTH != 0 && self.mnear[k] == 0.0,
        }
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
            rim: &self.rim,
            disk: &self.disk,
            row0: self.strip.start,
            haze: self.haze,
        }
    }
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
    /// Where flat ground curving away ends in each column of cells.
    rim: &'a [f32],
    disk: &'a [(f32, f32)],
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

    /// Inverse depth of what dot `i` shows, 0 where none is known: on
    /// flat ground and in the haze.
    #[inline]
    pub(super) fn depth(&self, i: usize) -> f32 {
        self.near[i].max(self.ground[i])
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
            None => match self.rim.get(i % self.w / 2) {
                Some(&end) => ((self.row0 + r) as f32) < end,
                None => match self.disk.get(i % self.w) {
                    Some(&(top, bottom)) => {
                        let row = (self.row0 + r) as f32 + 0.5;
                        row < top || row >= bottom
                    }
                    None => self.row0 + r < self.sky,
                },
            },
        };
        above && (!self.terrain || self.ground[i] == 0.0)
    }
}
