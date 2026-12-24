//! The 3D view's drawing, recorded once in paint order: each strip of
//! rows then plays what reaches it into its own `Layers`, many strips at
//! once. Each painter records its share of each step's items into that
//! step's slot; a slot plays each painter's share in turn, so the calls
//! come in the order one painter would have made them.

use std::ops::Range;

use super::camera::{Dot, Surface};
use super::cover::Patch;
use super::fog::Fog;
use super::layers::{Layers, Tints, between_dots, bounds, tri_rows};
use super::scene::WAYS as WAY_KINDS;
use super::terrain::Corner;
use crate::theme::Color;

/// A screen-space line; `.2` of each end is its inverse depth.
pub(super) struct Edge {
    pub(super) a: (f32, f32, f32),
    pub(super) b: (f32, f32, f32),
    pub(super) color: Color,
    pub(super) id: u32,
}

/// A line on screen, its color, and the fog past which it is left out.
pub(super) type Segment = (Dot, Dot, Color, f32);

/// Share of a far road's reach in fog over which it thins out.
pub(super) const ROAD_FADE: f32 = 0.3;

pub(super) const NEAR_TERRAIN: usize = 0;
pub(super) const FAR_TERRAIN: usize = 1;
pub(super) const GROUND: usize = 2;
pub(super) const SHORES: usize = 3;
/// Then the near tiles' ways, kind by kind as `scene::WAYS` has them.
pub(super) const WAYS: usize = 4;
/// Then the raised ways' decks, over every way on the ground.
pub(super) const DECKS: usize = WAYS + WAY_KINDS.len();
/// Then the mid band's roads by `MID_WAYS`: for each, those the near
/// tiles' ways carry on, then the mid tiles' own.
pub(super) const MID_ROADS: usize = DECKS + 1;
/// Then the major roads the near tiles' ways carry on, kind by kind,
/// then the far tiles'.
pub(super) const FAR_ROADS: usize = MID_ROADS + 4;
pub(super) const FAR_TILE_ROADS: usize = FAR_ROADS + WAY_KINDS.len();
pub(super) const BUILDINGS: usize = FAR_TILE_ROADS + 1;
pub(super) const MID_BUILDINGS: usize = BUILDINGS + 1;
/// The raised ways' edges, before the buildings' so threads agree.
pub(super) const DECK_EDGES: usize = MID_BUILDINGS + 1;
pub(super) const EDGES: usize = DECK_EDGES + 1;
pub(super) const MID_EDGES: usize = EDGES + 1;
pub(super) const SLOTS: usize = MID_EDGES + 1;

/// Frames after which a recorder gives back most of what its last frame
/// did not fill: a painter's share of each slot changes from frame to
/// frame, and each buffer would keep the most it ever held.
const TRIM_EVERY: u32 = 64;

/// A terrain triangle's cover, by its tile's place in the frame's list
/// of patches; `NO_COVER` for none.
pub(super) const NO_COVER: u32 = u32::MAX;

/// One call to `Layers`.
enum Call {
    Tri {
        k: [Corner; 3],
        shade: u8,
        steep: bool,
        none: u8,
        cover: u32,
    },
    TerrainLine(Dot, Dot, Color),
    GroundLine((f32, f32), (f32, f32), Color),
    Fill {
        rings: Range<usize>,
        plane: Option<[f32; 3]>,
        color: Color,
        dens: u8,
        id: u32,
    },
    OnTerrain {
        rings: Range<usize>,
        surface: Surface,
        color: Color,
        dens: u8,
    },
    Road(Segment, Fog, f32),
    Edge(Edge),
}

/// Where a painter's drawing goes: recorded to play later, or drawn
/// right away.
pub(super) trait Out {
    /// Send the calls that follow to `slot`.
    fn set_slot(&mut self, slot: usize);
    fn tri(&mut self, k: [Corner; 3], shade: u8, steep: bool, cover: u32, none: u8);
    fn terrain_line(&mut self, a: Dot, b: Dot, color: Color);
    fn ground_line(&mut self, a: (f32, f32), b: (f32, f32), color: Color);
    fn fill(
        &mut self,
        rings: &[Vec<(f32, f32)>],
        plane: Option<[f32; 3]>,
        color: Color,
        dens: u8,
        id: u32,
    );
    fn fill_on_terrain(
        &mut self,
        rings: &[Vec<(f32, f32)>],
        surface: Surface,
        color: Color,
        dens: u8,
    );
    /// A road past the near ones into `slot`, paled by `fog` and thinned
    /// over the last `fade` of it.
    fn road(&mut self, slot: usize, road: Segment, fog: Fog, fade: f32);
    fn edge(&mut self, slot: usize, e: Edge);
}

/// Drawing straight into one `Layers` holding the whole canvas, as one
/// thread does. Roads past the near ones and building edges come after
/// what is drawn after them, so they are kept in `later` to play then.
pub(super) struct Direct<'a> {
    pub(super) l: &'a mut Layers,
    pub(super) patches: &'a [Option<Patch<'a>>],
    pub(super) later: Recorder,
}

impl Out for Direct<'_> {
    fn set_slot(&mut self, _: usize) {}

    fn tri(&mut self, k: [Corner; 3], shade: u8, steep: bool, cover: u32, none: u8) {
        let cover = self.patches.get(cover as usize).copied().flatten();
        self.l.tri(k, shade, steep, cover, none);
    }

    fn terrain_line(&mut self, a: Dot, b: Dot, color: Color) {
        self.l.terrain_line(a, b, color);
    }

    fn ground_line(&mut self, a: (f32, f32), b: (f32, f32), color: Color) {
        self.l.ground_line(a, b, color);
    }

    fn fill(
        &mut self,
        rings: &[Vec<(f32, f32)>],
        plane: Option<[f32; 3]>,
        color: Color,
        dens: u8,
        id: u32,
    ) {
        self.l.fill(rings, plane, color, dens, id);
    }

    fn fill_on_terrain(
        &mut self,
        rings: &[Vec<(f32, f32)>],
        surface: Surface,
        color: Color,
        dens: u8,
    ) {
        self.l.fill_on_terrain(rings, surface, color, dens);
    }

    fn road(&mut self, slot: usize, road: Segment, fog: Fog, fade: f32) {
        self.later.road(slot, road, fog, fade);
    }

    fn edge(&mut self, slot: usize, e: Edge) {
        self.later.edge(slot, e);
    }
}

/// The calls one painter made, by slot, and for each strip the ones that
/// may reach it.
#[derive(Default)]
pub(super) struct Recorder {
    w: usize,
    h: usize,
    /// Rows of each strip but maybe the last.
    strip: usize,
    /// The slot calls go to.
    slot: usize,
    slots: Vec<Vec<Call>>,
    /// By slot and strip, where in the slot's calls those reaching the
    /// strip are.
    strips: Vec<Vec<Vec<u32>>>,
    /// The rings of the fills, kept from frame to frame.
    rings: Vec<Vec<(f32, f32)>>,
    used: usize,
    frames: u32,
}

impl Recorder {
    /// Start a frame on a `w` by `h` canvas played in strips of `strip`
    /// rows.
    pub(super) fn reset(&mut self, w: usize, h: usize, strip: usize) {
        self.frames = self.frames.wrapping_add(1);
        if self.frames.is_multiple_of(TRIM_EVERY) {
            self.trim();
        }
        (self.w, self.h, self.strip, self.slot, self.used) = (w, h, strip.max(1), 0, 0);
        self.slots.resize_with(SLOTS, Vec::new);
        self.slots.iter_mut().for_each(Vec::clear);
        let n = h.div_ceil(self.strip).max(1);
        self.strips.resize_with(SLOTS, Vec::new);
        for strips in &mut self.strips {
            strips.resize_with(n, Vec::new);
            strips.iter_mut().for_each(Vec::clear);
        }
    }

    /// Give back what the last frame did not fill, past room for twice
    /// that: growing back would cost more than it saves.
    fn trim(&mut self) {
        self.slots.iter_mut().for_each(leave_room);
        self.strips.iter_mut().flatten().for_each(leave_room);
        self.rings.truncate(self.used);
        leave_room(&mut self.rings);
        self.rings.iter_mut().for_each(leave_room);
    }

    #[cfg(test)]
    pub(super) fn edges(&self, slot: usize) -> impl Iterator<Item = &Edge> {
        self.slots[slot].iter().filter_map(|c| match c {
            Call::Edge(e) => Some(e),
            _ => None,
        })
    }

    fn push(&mut self, slot: usize, rows: Range<u32>, call: Call) {
        if rows.is_empty() {
            return;
        }
        let at = self.slots[slot].len() as u32;
        self.slots[slot].push(call);
        let strips = rows.start as usize / self.strip..(rows.end as usize - 1) / self.strip + 1;
        for strip in &mut self.strips[slot][strips] {
            strip.push(at);
        }
    }

    /// Rows `lo..=hi` give or take one, cut to the canvas; all of it
    /// unless both are finite.
    fn rows(&self, lo: f32, hi: f32) -> Range<u32> {
        if !(lo.is_finite() && hi.is_finite()) {
            return 0..self.h as u32;
        }
        // Truncating what is not negative floors it, without a call to libm.
        let h = self.h as f32;
        let lo = (lo - 1.0).clamp(0.0, h) as u32;
        let hi = (hi + 2.0).clamp(0.0, h) as u32;
        lo..hi
    }

    fn line_rows(&self, a: f32, b: f32) -> Range<u32> {
        self.rows(a.min(b), a.max(b))
    }

    /// Keep `rings` for a fill, and their bounds.
    fn keep(&mut self, rings: &[Vec<(f32, f32)>]) -> (Range<usize>, [f32; 4]) {
        let start = self.used;
        for ring in rings {
            if self.used == self.rings.len() {
                self.rings.push(Vec::new());
            }
            let kept = &mut self.rings[self.used];
            kept.clear();
            kept.extend_from_slice(ring);
            self.used += 1;
        }
        (start..self.used, bounds(rings))
    }
}

impl Out for Recorder {
    fn set_slot(&mut self, slot: usize) {
        self.slot = slot;
    }

    fn tri(&mut self, k: [Corner; 3], shade: u8, steep: bool, cover: u32, none: u8) {
        if let Some((r0, r1)) = tri_rows(k, self.w, self.h) {
            let call = Call::Tri {
                k,
                shade,
                steep,
                none,
                cover,
            };
            self.push(self.slot, r0 as u32..r1 as u32 + 1, call);
        }
    }

    fn terrain_line(&mut self, a: Dot, b: Dot, color: Color) {
        let rows = self.line_rows(a.1, b.1);
        self.push(self.slot, rows, Call::TerrainLine(a, b, color));
    }

    fn ground_line(&mut self, a: (f32, f32), b: (f32, f32), color: Color) {
        let rows = self.line_rows(a.1, b.1);
        self.push(self.slot, rows, Call::GroundLine(a, b, color));
    }

    fn fill(
        &mut self,
        rings: &[Vec<(f32, f32)>],
        plane: Option<[f32; 3]>,
        color: Color,
        dens: u8,
        id: u32,
    ) {
        let (rings, [x0, y0, x1, y1]) = self.keep(rings);
        if between_dots([x0, y0, x1, y1]) {
            self.used = rings.start;
            return;
        }
        let rows = self.rows(y0, y1);
        let call = Call::Fill {
            rings,
            plane,
            color,
            dens,
            id,
        };
        self.push(self.slot, rows, call);
    }

    fn fill_on_terrain(
        &mut self,
        rings: &[Vec<(f32, f32)>],
        surface: Surface,
        color: Color,
        dens: u8,
    ) {
        let (rings, [_, y0, _, y1]) = self.keep(rings);
        let rows = self.rows(y0, y1);
        let call = Call::OnTerrain {
            rings,
            surface,
            color,
            dens,
        };
        self.push(self.slot, rows, call);
    }

    /// A road past the near ones into `slot`, paled by `fog` and thinned
    /// over the last `fade` of it.
    fn road(&mut self, slot: usize, road: Segment, fog: Fog, fade: f32) {
        let rows = self.line_rows(road.0.1, road.1.1);
        self.push(slot, rows, Call::Road(road, fog, fade));
    }

    fn edge(&mut self, slot: usize, e: Edge) {
        let rows = self.line_rows(e.a.1, e.b.1);
        self.push(slot, rows, Call::Edge(e));
    }
}

fn leave_room<T>(v: &mut Vec<T>) {
    v.shrink_to(2 * v.len());
}

/// Play the calls `recs` recorded into `slots` that may reach the `k`th
/// strip into its layers `l`, slot by slot, each recorder's in turn.
/// `patches` are the frame's terrain covers, `tints` the strip's colors
/// toward the sky.
pub(super) fn play(
    recs: &[&Recorder],
    slots: Range<usize>,
    k: usize,
    l: &mut Layers,
    patches: &[Option<Patch<'_>>],
    tints: &mut Tints,
) {
    for slot in slots {
        for rec in recs {
            let calls = &rec.slots[slot];
            for &at in &rec.strips[slot][k] {
                match &calls[at as usize] {
                    Call::Tri {
                        k,
                        shade,
                        steep,
                        none,
                        cover,
                    } => {
                        let cover = patches.get(*cover as usize).copied().flatten();
                        l.tri(*k, *shade, *steep, cover, *none);
                    }
                    Call::TerrainLine(a, b, color) => l.terrain_line(*a, *b, *color),
                    Call::GroundLine(a, b, color) => l.ground_line(*a, *b, *color),
                    Call::Fill {
                        rings,
                        plane,
                        color,
                        dens,
                        id,
                    } => l.fill_over_dots(&rec.rings[rings.clone()], *plane, *color, *dens, *id),
                    Call::OnTerrain {
                        rings,
                        surface,
                        color,
                        dens,
                    } => l.fill_on_terrain(&rec.rings[rings.clone()], *surface, *color, *dens),
                    Call::Road(road, fog, fade) => l.far_road(road, *fog, *fade, tints),
                    Call::Edge(e) => l.edge(e),
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::Indexed;

    const PLANE: Option<[f32; 3]> = Some([0.0, 0.0, 1.0]);

    /// A recorder of a 40 by 40 canvas in four strips, sending to `GROUND`.
    fn recorder() -> Recorder {
        let mut rec = Recorder::default();
        rec.reset(40, 40, 10);
        rec.set_slot(GROUND);
        rec
    }

    fn rect(x0: f32, y0: f32, x1: f32, y1: f32) -> Vec<Vec<(f32, f32)>> {
        vec![vec![(x0, y0), (x1, y0), (x1, y1), (x0, y1)]]
    }

    /// How many of the calls recorded to `GROUND` reach each strip.
    fn reaching(rec: &Recorder) -> Vec<usize> {
        rec.strips[GROUND].iter().map(Vec::len).collect()
    }

    #[test]
    fn a_fill_is_recorded_once_for_the_strips_its_rows_reach() {
        let mut rec = recorder();
        rec.fill(&rect(2.0, 12.0, 30.0, 17.0), PLANE, Indexed(61), 0, 1);
        assert_eq!(reaching(&rec), [0, 1, 0, 0]);
        rec.fill_on_terrain(
            &rect(2.0, 5.0, 30.0, 25.0),
            Surface::Plane([0.0, 0.0, 1.0]),
            Indexed(31),
            0,
        );
        assert_eq!(reaching(&rec), [1, 2, 1, 0]);
        assert_eq!((rec.slots[GROUND].len(), rec.used), (2, 2));
    }

    #[test]
    fn a_fill_between_dot_centers_is_not_recorded() {
        let mut rec = recorder();
        // No dot center, at halves, is within either: one is too narrow,
        // the other too low.
        rec.fill(&rect(3.6, 2.0, 4.4, 30.0), PLANE, Indexed(61), 0, 1);
        rec.fill(&rect(2.0, 7.6, 30.0, 8.4), None, Indexed(61), 0, 1);
        rec.fill(&[], PLANE, Indexed(61), 0, 1);
        assert_eq!(reaching(&rec), [0, 0, 0, 0]);
        assert_eq!((rec.slots[GROUND].len(), rec.used), (0, 0));
    }

    #[test]
    fn a_recorder_gives_back_what_its_last_frames_did_not_need() {
        let held = |rec: &Recorder| {
            let calls: usize = rec.slots.iter().map(Vec::capacity).sum();
            let rings: usize = rec.rings.iter().map(Vec::capacity).sum();
            (calls, rings)
        };
        let mut rec = recorder();
        let ring: Vec<Vec<_>> = vec![
            (0..1000)
                .map(|k| {
                    (
                        20.0 + (k as f32).cos() * 10.0,
                        20.0 + (k as f32).sin() * 10.0,
                    )
                })
                .collect(),
        ];
        for _ in 0..100 {
            rec.fill(&ring, PLANE, Indexed(61), 0, 1);
        }
        let heavy = held(&rec);
        for _ in 0..TRIM_EVERY {
            rec.reset(40, 40, 10);
            rec.set_slot(GROUND);
            rec.fill(&rect(2.0, 12.0, 30.0, 17.0), PLANE, Indexed(61), 0, 1);
        }
        let light = held(&rec);
        assert!(
            light.0 < heavy.0 / 10 && light.1 < heavy.1 / 10,
            "{heavy:?} {light:?}"
        );
        assert_eq!(reaching(&rec), [0, 1, 0, 0]);
    }

    #[test]
    fn a_recorded_fill_plays_as_one_drawn_at_once() {
        let fills = [
            rect(2.0, 12.0, 30.0, 17.0),
            rect(3.6, 2.0, 4.4, 30.0),
            rect(10.3, 3.2, 35.7, 38.9),
        ];
        let mut whole = Layers::default();
        whole.reset(40, 40);
        let mut rec = recorder();
        for (id, rings) in fills.iter().enumerate() {
            whole.fill(rings, PLANE, Indexed(61 + id as u8), 0, id as u32 + 1);
            rec.fill(rings, PLANE, Indexed(61 + id as u8), 0, id as u32 + 1);
        }
        let mut tints = Tints::new(Indexed(0));
        for k in 0..4 {
            let mut strip = Layers::default();
            strip.reset_strip(40, 40, k * 10..k * 10 + 10);
            play(&[&rec], GROUND..GROUND + 1, k, &mut strip, &[], &mut tints);
            let dots = k * 400..k * 400 + 400;
            assert!(strip.dots().id == &whole.dots().id[dots], "strip {k}");
        }
    }
}
