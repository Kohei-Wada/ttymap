//! Buildings in the 3D view: walls facing the camera, roofs and edges,
//! thinning out with depth, and past the near tiles the mid band's
//! tallest, paled by the fog.

use std::ops::Range;
use std::sync::Arc;

use super::camera::{Camera, Placement, ROUNDING, clip, clip_near, clip_polygon};
use super::fog::Fog;
use super::look::{CORNER_GAP, Colors, Look, gone, look};
use super::record::Edge;
use super::record::{self, Out};
use super::scene::{Bounds, Building, Cell, Scene};
use super::terrain::{self, TileGround};
use super::walls::{self, Wall};
use super::{Bands, Frame, Painter};
use crate::map::terrain::grid::Grid;
use crate::theme::Color;
use crate::theme::palette::mix;

/// Depths, in camera distances, over which building faces thin out.
const FADE_FROM: f32 = 1.0;
const FADE_TO: f32 = 2.6;
/// Buildings of the mid band: only those taller than this, in metres,
/// the ones that show edges past the near ones; left out from this much
/// fog on, thinning out over the last `MID_FADE` of it; at most this
/// many a frame.
const MID_TOP: f32 = 35.0;
const MID_BUILDING_FOG: f32 = 0.4;
const MID_FADE: f32 = 0.5;
const MID_BUILDINGS: usize = 400;
/// Screen rows a floor of a near low building spans over which its roof
/// edge turns louder.
const ROOF: (f32, f32) = (4.0, 10.0);

/// A building corner projected at its top and its base.
pub(super) struct Corner {
    ground: [f32; 2],
    top: (f32, f32),
    top_depth: f32,
    base: (f32, f32),
    base_depth: f32,
    base_z: f32,
}

/// The ground under a tile's buildings: its elevation at every corner
/// and under the middle of each, and how far each corner strays from
/// that middle. A tile's grid does not change, so it is read once.
pub(super) struct Footing {
    scene: Arc<Scene>,
    grid: Arc<Grid>,
    corners: Vec<f32>,
    start: Vec<usize>,
    middle: Vec<f32>,
    stray: Vec<f32>,
}

impl Footing {
    pub(super) fn new(scene: Arc<Scene>, grid: Arc<Grid>) -> Self {
        let mut f = Footing {
            corners: Vec::new(),
            start: Vec::with_capacity(scene.buildings.len()),
            middle: Vec::with_capacity(scene.buildings.len()),
            stray: Vec::with_capacity(scene.buildings.len()),
            scene,
            grid,
        };
        for b in &f.scene.buildings {
            let middle = f.grid.at([b.bounds.x, b.bounds.y]);
            f.start.push(f.corners.len());
            let mut stray = 0.0_f32;
            for v in b.rings.iter().flatten() {
                let h = f.grid.at(v.p);
                stray = stray.max((h - middle).abs());
                f.corners.push(h);
            }
            f.middle.push(middle);
            f.stray.push(stray);
        }
        f
    }

    /// Whether this was read for `scene` from `grid`.
    pub(super) fn reads(&self, scene: &Arc<Scene>, grid: &Arc<Grid>) -> bool {
        Arc::ptr_eq(&self.scene, scene) && Arc::ptr_eq(&self.grid, grid)
    }
}

/// A building as a frame draws it: standing `lz` metres up. One that
/// starts on the ground reaches down to the ground under it (`foot`) at
/// each corner, so its walls meet the roads around it. One of the mid
/// band (`mid`: the sky's color and how far the fog turns it toward it)
/// stands past the near range and is paled by the fog instead of thinned
/// out with depth.
struct Standing<'a> {
    b: &'a Building,
    place: Placement,
    lz: f32,
    foot: Option<Foot<'a>>,
    mid: Option<(Color, f32)>,
}

/// A building being drawn, its corners projected into the painter's
/// `walls`: its `top` and `base`, its `n` rings, whether it reaches the
/// near plane, the uneven ground its walls `follow` down, its look and
/// id, and for a low one near the eye how `low` it stands on screen and
/// its louder `roof` edge.
struct Drawing<'a> {
    top: f32,
    base: f32,
    n: usize,
    cut: bool,
    follow: Option<Foot<'a>>,
    look: Look,
    id: u32,
    low: Option<f32>,
    roof: Option<Color>,
}

/// The ground one building stands on: the tile's, and its elevation at
/// each corner and how far that strays from its middle.
#[derive(Clone, Copy)]
pub(super) struct Foot<'a> {
    ground: TileGround<'a>,
    corners: &'a [f32],
    stray: f32,
}

/// Stand the `walls` of a building whose top is at `top` on the
/// ground at their corners; whether one then reaches the near plane.
#[inline(never)]
fn stand(cam: &Camera, walls: &mut [Vec<Corner>], f: Foot<'_>, top: f32) -> bool {
    let mut cut = false;
    for (c, h) in walls.iter_mut().flatten().zip(f.corners) {
        let [x, y] = c.ground;
        c.base_z = (h - f.ground.pivot).min(top);
        c.base_depth = cam.depth(y, c.base_z);
        cut |= c.base_depth < cam.near();
        c.base = cam.screen(x, y, c.base_z, c.base_depth);
    }
    cut
}

/// Whether ground straying `stray` metres under `b`, standing `lz`
/// metres up, shows on screen: half a dot or more, seen from its
/// nearest point.
fn uneven(cam: &Camera, place: Placement, b: &Building, lz: f32, stray: f32) -> bool {
    let Bounds { x, y, r } = b.bounds;
    let c = place.ground(cam, [x, y]);
    let e = place.ground(cam, [x + r, y]);
    let reach = ((e[0] - c[0]).powi(2) + (e[1] - c[1]).powi(2)).sqrt();
    let depth = (cam.depth(c[1], lz) - reach).max(cam.near());
    stray * cam.f / depth >= 0.5
}

/// Whether a building in `cell` of a tile at `place` may show: one
/// that `Placement::sees` passes over the near range and `gone` leaves
/// in. A cell that may not holds none that may.
fn may_show(cam: &Camera, place: Placement, cell: &Cell, heights: bool) -> bool {
    let Cell { bounds, reach, top } = *cell;
    if bounds.r < 0.0 {
        return false;
    }
    // On the ground a building's middle lies within `reach` times the
    // warp's stretch of the cell's; `sees` draws its circle at the tile's
    // scale.
    let middle = [bounds.x, bounds.y];
    let stretch = place.stretch(middle, bounds.r);
    let [x, y] = place.ground(cam, middle);
    let size = x.abs() + y.abs() + cam.dist;
    let r = stretch.max(place.scale) * bounds.r;
    if !cam.sees([x, y], r + ROUNDING * (size + r), top, cam.near_end) {
        return false;
    }
    let off = stretch * reach * cam.cos_p.abs();
    let least = cam.depth(y, 0.0) - off - ROUNDING * (size + off);
    !gone(top, heights, least / cam.ground_dist())
}

/// The part of `share`, a range over every tile's buildings laid end to
/// end, that falls in a tile of `n` buildings whose first is at `from`.
fn within(share: &Range<usize>, from: usize, n: usize) -> Range<usize> {
    let end = share.end.min(from + n).saturating_sub(from);
    (share.start.max(from) - from).min(end)..end
}

/// A building of the mid band drawn in a frame: its tile, its place in
/// the tile's scene, the ground it stands on and how far the fog pales it.
pub(super) struct MidBuilding {
    tile: usize,
    building: usize,
    base: f32,
    tint: f32,
}

/// The mid band's buildings drawn under the `fog`: its tallest, thinned
/// out with the fog.
pub(super) fn mid_buildings(cam: &Camera, bands: &Bands, fog: Fog) -> Vec<MidBuilding> {
    let mut mids = Vec::new();
    'tiles: for (tile, m) in bands.mid.iter().enumerate() {
        for (i, b) in m.scene.buildings.iter().enumerate() {
            if b.top <= MID_TOP {
                continue;
            }
            let [x, y] = [b.bounds.x, b.bounds.y];
            let gy = m.place.ground(cam, [x, y])[1];
            let t = fog.at(cam.depth(gy, 0.0).max(1.0));
            let keep = (MID_BUILDING_FOG - t) / (MID_BUILDING_FOG * MID_FADE);
            // Thinned in a fixed scatter, so a building does not flicker.
            if (i as f32 * 0.618_034).fract() >= keep {
                continue;
            }
            if mids.len() == MID_BUILDINGS {
                break 'tiles;
            }
            mids.push(MidBuilding {
                tile,
                building: i,
                base: bands.band(cam, &m.grid, m.place, m.cells).z([x, y]),
                tint: Fog::tint(t),
            });
        }
    }
    log::debug!("mid band: {} buildings", mids.len());
    mids
}

impl<O: Out> Painter<O> {
    /// This painter's share of the near tiles' buildings, then of the
    /// `mids`, paled toward the sky.
    pub(super) fn draw_buildings(&mut self, f: &Frame<'_>, mids: &[MidBuilding]) {
        let (cam, bands, colors) = (f.cam, f.bands, f.colors);
        self.rec.set_slot(record::BUILDINGS);
        self.edges = record::EDGES;
        // A share of the buildings, not of the tiles: one tile may hold
        // most of them.
        let total = bands.scenes.iter().map(|(s, _)| s.buildings.len()).sum();
        let share = self.mine(total);
        let mut from = 0;
        for (i, (scene, place)) in bands.scenes.iter().enumerate() {
            let part = within(&share, from, scene.buildings.len());
            from += scene.buildings.len();
            if part.is_empty() {
                continue;
            }
            let lift = bands.lift(cam, i);
            let footing = bands.footings[i].as_deref();
            let heights = self.heights;
            self.live.clear();
            self.live.extend(
                scene
                    .cells
                    .cells
                    .iter()
                    .map(|c| may_show(cam, *place, c, heights)),
            );
            for k in part {
                if !self.live[usize::from(scene.cells.of[k])] {
                    continue;
                }
                let b = &scene.buildings[k];
                let (lz, foot) = match (lift, footing) {
                    (Some(ground), Some(f)) => (
                        f.middle[k] - ground.pivot,
                        Some(Foot {
                            ground,
                            corners: &f.corners[f.start[k]..],
                            stray: f.stray[k],
                        }),
                    ),
                    _ => {
                        let at = [b.bounds.x, b.bounds.y];
                        let z = lift.map_or_else(|| terrain::flat_z(cam, *place, at), |g| g.z(at));
                        (z, None)
                    }
                };
                let s = Standing {
                    b,
                    place: *place,
                    lz,
                    foot,
                    mid: None,
                };
                self.draw_building(cam, colors, &s);
            }
        }
        self.rec.set_slot(record::MID_BUILDINGS);
        self.edges = record::MID_EDGES;
        for i in self.mine(mids.len()) {
            let m = &mids[i];
            let tile = &bands.mid[m.tile];
            let s = Standing {
                b: &tile.scene.buildings[m.building],
                place: tile.place,
                lz: m.base,
                foot: None,
                mid: Some((f.palette.sky, m.tint)),
            };
            self.draw_building(cam, colors, &s);
        }
    }

    /// One building, `s`.
    fn draw_building(&mut self, cam: &Camera, colors: &Colors, s: &Standing<'_>) {
        let (b, place, lz) = (s.b, s.place, s.lz);
        let [_, cy] = place.ground(cam, [b.bounds.x, b.bounds.y]);
        let depth = cam.depth(cy, 0.0) / cam.ground_dist();
        if gone(b.top, self.heights, depth) {
            return;
        }
        let (top, base) = (b.top + lz, b.base + lz);
        let end = if s.mid.is_some() {
            f32::MAX
        } else {
            cam.near_end
        };
        if !place.sees(cam, b.bounds, b.top, end) {
            return;
        }
        let Some((mut cut, [x0, x1, y0, y1], rise)) = self.corners(cam, s, top, base) else {
            return;
        };
        if !cut && (x1 < 0.0 || y1 < 0.0 || x0 > cam.w || y0 > cam.h) {
            return;
        }
        let n = b.rings.len();
        let follow = s
            .foot
            .filter(|f| b.base <= 0.0 && uneven(cam, place, b, lz, f.stray));
        if let Some(f) = follow {
            cut |= stand(cam, &mut self.walls[..n], f, top);
        }

        let fade = match s.mid {
            Some(_) => 0.5,
            None => ((depth - FADE_FROM) / (FADE_TO - FADE_FROM)).clamp(0.0, 1.0),
        };
        let mut look = look(b, colors, depth, fade, x1 - x0, rise, self.heights);
        if let Some((sky, tint)) = s.mid {
            look = look.tinted(|c| mix(c, sky, tint));
        }
        // Past where low blocks lose their edges, one that shows nothing
        // would only hide the roads and ground behind it.
        if look.blank() && depth >= FADE_FROM {
            return;
        }
        let id = self.next_id;
        self.next_id += 1;
        let (low, roof) = self.low(cam, colors, s, top, base);
        let d = Drawing {
            top,
            base,
            n,
            cut,
            follow,
            look,
            id,
            low,
            roof,
        };
        self.walls(cam, colors, s, &d);
        self.roof(cam, &d);
    }

    /// Project the corners of `s` at its `top` and its `base` into
    /// `walls`: whether one reaches the near plane, the box they span on
    /// screen as `[x0, x1, y0, y1]` and the most a wall rises on it.
    /// `None` for a top this close, which would project mirrored or
    /// blow up; an eye cuts the building at the near plane instead.
    fn corners(
        &mut self,
        cam: &Camera,
        s: &Standing<'_>,
        top: f32,
        base: f32,
    ) -> Option<(bool, [f32; 4], f32)> {
        let near = cam.near_building();
        let clip_at = cam.near();
        let mut cut = false;
        let (mut x0, mut x1) = (f32::MAX, f32::MIN);
        let (mut y0, mut y1) = (f32::MAX, f32::MIN);
        let mut rise = 0.0_f32;
        let n = s.b.rings.len();
        while self.walls.len() < n {
            self.walls.push(Vec::new());
        }
        while self.rings.len() < n {
            self.rings.push(Vec::new());
        }
        for (ring, corners) in s.b.rings.iter().zip(&mut self.walls) {
            corners.clear();
            for v in ring {
                let [x, y] = s.place.ground(cam, v.p);
                let (dt, db) = (cam.depth(y, top), cam.depth(y, base));
                if dt < near {
                    return None;
                }
                cut |= dt.min(db) < clip_at;
                let t = cam.screen(x, y, top, dt);
                let b = cam.screen(x, y, base, db);
                x0 = x0.min(t.0).min(b.0);
                x1 = x1.max(t.0).max(b.0);
                y0 = y0.min(t.1).min(b.1);
                y1 = y1.max(t.1).max(b.1);
                rise = rise.max(b.1 - t.1);
                corners.push(Corner {
                    ground: [x, y],
                    top: t,
                    top_depth: dt,
                    base: b,
                    base_depth: db,
                    base_z: base,
                });
            }
        }
        Some((cut, [x0, x1, y0, y1], rise))
    }

    /// For a low building near the eye, which gets dots on its walls and
    /// a louder roof edge: how high it stands on screen, and that edge's
    /// color if it changes.
    fn low(
        &self,
        cam: &Camera,
        colors: &Colors,
        s: &Standing<'_>,
        top: f32,
        base: f32,
    ) -> (Option<f32>, Option<Color>) {
        let high = walls::high(cam, top);
        let near_low =
            self.marks && s.mid.is_none() && (s.b.top <= MID_TOP || !self.heights) && high > 0.0;
        if !near_low {
            return (None, None);
        }
        let rows = self.walls[..s.b.rings.len()]
            .iter()
            .flatten()
            .map(|c| walls::floor_rows(cam, c.ground, base))
            .fold(0.0, f32::max);
        let roof = Some(walls::keep(rows * high, ROOF))
            .filter(|&k| k > 0.0)
            .map(|k| colors.roof[walls::level(k)]);
        (Some(high), roof)
    }

    /// The walls of `d` that face the camera, each a vertical plane, with
    /// their edges; those of one on uneven ground reach down to it.
    fn walls(&mut self, cam: &Camera, colors: &Colors, s: &Standing<'_>, d: &Drawing<'_>) {
        let (b, place) = (s.b, s.place);
        let (b_top, cut, look, id) = (d.top, d.cut, &d.look, d.id);
        let eye_y = -cam.dist * cam.cos_p;
        let (mx, my) = (cam.w / 2.0, cam.cy);
        for (ring, corners) in b.rings.iter().zip(&self.walls[..d.n]) {
            let len = corners.len();
            let mut facing_prev = facing(&corners[len - 1], &corners[0], eye_y) < 0.0;
            let mut last_edge = f32::MIN;
            for (i, v) in ring.iter().enumerate() {
                let (p, q) = (&corners[i], &corners[(i + 1) % len]);
                let den = facing(p, q, eye_y);
                let faces = den < 0.0;
                let at = |c: &Corner, z: f32| [c.ground[0], c.ground[1], z];
                self.foot.clear();
                if faces && let Some(Foot { ground: g, .. }) = d.follow {
                    let (a, b) = (v.p, ring[(i + 1) % len].p);
                    terrain::grid_stops(a, b, g.cells(), &mut self.stops);
                    if self.stops.len() > 1 {
                        self.foot.push(at(p, p.base_z));
                        self.foot.extend(self.stops.iter().map(|&t| {
                            let [x, y, z] = g.point(
                                cam,
                                place,
                                [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t],
                            );
                            [x, y, z.min(b_top)]
                        }));
                    }
                }
                if faces {
                    let (nx, ny) = normal(p, q);
                    let (k, tall) = (1.0 / (cam.f * den), cam.f / cam.fy);
                    let plane = cam.roll_plane([
                        nx * k,
                        -ny * cam.sin_p * k * tall,
                        (ny * (my * cam.sin_p * tall + cam.f * cam.cos_p) - nx * mx) * k,
                    ]);
                    let (color, dens) = look.wall(v.light);
                    let quad = &mut self.rings[0];
                    quad.clear();
                    if !self.foot.is_empty() {
                        self.foot.extend([at(q, b_top), at(p, b_top)]);
                        clip_polygon(cam, &self.foot, &mut self.cuts);
                        self.foot.truncate(self.foot.len() - 2);
                        quad.extend(self.cuts.iter().map(|&(x, y, _)| (x, y)));
                    } else if cut {
                        let wall = [at(p, p.base_z), at(q, q.base_z), at(q, b_top), at(p, b_top)];
                        clip_polygon(cam, &wall, &mut self.cuts);
                        quad.extend(self.cuts.iter().map(|&(x, y, _)| (x, y)));
                    } else {
                        quad.extend([p.base, q.base, q.top, p.top]);
                    }
                    self.rec
                        .fill(&self.rings[..1], Some(plane), color, dens, id);
                    let shown = |c: &Corner| [c.top.0, c.base.0].map(|x| x >= 0.0 && x <= cam.w);
                    let on_screen = cut || [p, q].iter().any(|c| shown(c).contains(&true));
                    if let Some(high) = d.low
                        && !v.cut
                        && on_screen
                    {
                        let ends = [at(p, p.base_z), at(q, q.base_z)];
                        let wall = Wall {
                            p: p.ground,
                            q: q.ground,
                            foot: if self.foot.is_empty() {
                                &ends
                            } else {
                                &self.foot
                            },
                            anchor: v.p,
                            lit: v.light > 0.0,
                            ground: s.lz,
                            base: d.base,
                            top: b_top,
                            shop: b.base <= 0.0,
                            high,
                        };
                        walls::draw(&mut self.rec, self.edges, cam, &wall, colors);
                    }
                }
                if let Some(color) = look.edge {
                    let line =
                        |a: [f32; 3], b: [f32; 3], pa: (f32, f32), pb: (f32, f32), da, db| {
                            if cut {
                                clip(cam, a, b)
                            } else {
                                Some(((pa.0, pa.1, 1.0 / da), (pb.0, pb.1, 1.0 / db)))
                            }
                        };
                    if !v.cut {
                        let top = (at(p, b_top), at(q, b_top));
                        if let Some((a, b)) =
                            line(top.0, top.1, p.top, q.top, p.top_depth, q.top_depth)
                        {
                            let color = d.roof.unwrap_or(color);
                            self.rec.edge(self.edges, Edge { a, b, color, id });
                        }
                        if faces && look.base && !self.foot.is_empty() {
                            for k in 1..self.foot.len() {
                                if let Some((a, b)) = clip(cam, self.foot[k - 1], self.foot[k]) {
                                    self.rec.edge(self.edges, Edge { a, b, color, id });
                                }
                            }
                        } else if faces && look.base {
                            let base = (at(p, p.base_z), at(q, q.base_z));
                            if let Some((a, b)) =
                                line(base.0, base.1, p.base, q.base, p.base_depth, q.base_depth)
                            {
                                self.rec.edge(self.edges, Edge { a, b, color, id });
                            }
                        }
                    }
                    let silhouette = faces != facing_prev;
                    let apart = (p.top.0 - last_edge).abs() > CORNER_GAP;
                    if (silhouette || (faces && v.corner && apart))
                        && look.verticals
                        && let Some((a, b)) = line(
                            at(p, b_top),
                            at(p, p.base_z),
                            p.top,
                            p.base,
                            p.top_depth,
                            p.base_depth,
                        )
                    {
                        last_edge = p.top.0;
                        self.rec.edge(self.edges, Edge { a, b, color, id });
                    }
                }
                facing_prev = faces;
            }
        }
    }

    /// The roof of `d`, if the camera sees it from above.
    fn roof(&mut self, cam: &Camera, d: &Drawing<'_>) {
        let b_top = d.top;
        let Some(plane) = cam.level(b_top) else {
            return;
        };
        for (ring, corners) in self.rings.iter_mut().zip(&self.walls[..d.n]) {
            ring.clear();
            if d.cut {
                self.clipped.clear();
                clip_near(
                    cam,
                    b_top,
                    corners.iter().map(|c| c.ground),
                    &mut self.clipped,
                );
                ring.extend(
                    self.clipped
                        .iter()
                        .map(|&[x, y]| cam.screen(x, y, b_top, cam.depth(y, b_top))),
                );
            } else {
                ring.extend(corners.iter().map(|c| c.top));
            }
        }
        let (color, dens) = d.look.roof;
        self.rec
            .fill(&self.rings[..d.n], Some(plane), color, dens, d.id);
    }
}

/// Outward normal of the wall from `p` to `q`.
fn normal(p: &Corner, q: &Corner) -> (f32, f32) {
    (-(q.ground[1] - p.ground[1]), q.ground[0] - p.ground[0])
}

/// Negative when the wall faces a camera standing over `(0, eye_y)`.
fn facing(p: &Corner, q: &Corner, eye_y: f32) -> f32 {
    let (nx, ny) = normal(p, q);
    nx * p.ground[0] + ny * (p.ground[1] - eye_y)
}

#[cfg(test)]
mod tests {
    use super::super::layers::{Layers, Tints};
    use super::super::pack;
    use super::super::scene::{Bounds, Cells, Vertex};
    use super::super::tests::camera;
    use super::*;
    use crate::theme::Indexed;

    const BLANK: char = '\u{2800}';

    /// A 30 m square tower, `top` meters tall, centred `north` meters
    /// north of the map center.
    fn tower(north: f32, top: f32) -> Building {
        let half = 15.0;
        let ring = [(-half, -half), (half, -half), (half, half), (-half, half)]
            .map(|(east, n)| Vertex {
                // At scale 1 tile units are meters, y down.
                p: [east, -(north + n)],
                light: 0.5,
                cut: false,
                corner: true,
            })
            .to_vec();
        Building {
            rings: vec![ring],
            bounds: Bounds {
                x: 0.0,
                y: -north,
                r: half * 2.0_f32.sqrt(),
            },
            base: 0.0,
            top,
        }
    }

    /// Draw the tower `ahead` camera distances past the camera's feet.
    fn draw_tower(width: usize, height: usize, ahead: f32) -> (Drawn, Camera, Building) {
        let cam = camera(width, height);
        draw_tower_over(cam, ahead, |cam| cam.dist * 2.5, |_| {})
    }

    /// Draw a tower `top(cam)` metres tall `ahead` camera distances past
    /// the camera's feet, over what `under` drew first.
    fn draw_tower_over(
        cam: Camera,
        ahead: f32,
        top: impl Fn(&Camera) -> f32,
        under: impl FnOnce(&mut Layers),
    ) -> (Drawn, Camera, Building) {
        let (width, height) = (cam.w as usize, cam.h as usize);
        let place = Placement::square(0.0, 0.0, 1.0);
        let b = tower(cam.dist * (ahead - cam.cos_p), top(&cam));
        let mut r: Painter = Painter {
            next_id: 1,
            heights: true,
            edges: record::EDGES,
            ..Default::default()
        };
        r.rec.reset(width, height, height);
        r.rec.set_slot(record::BUILDINGS);
        let mut layers = Layers::default();
        layers.reset(width, height);
        under(&mut layers);
        assert!(
            place.sees(&cam, b.bounds, b.top, cam.near_end),
            "culled before the guard"
        );
        let s = Standing {
            b: &b,
            place,
            lz: 0.0,
            foot: None,
            mid: None,
        };
        r.draw_building(&cam, &Colors::new(&crate::theme::DARK), &s);
        let mut tints = Tints::new(Indexed(0));
        record::play(
            &[&r.rec],
            record::BUILDINGS..record::SLOTS,
            0,
            &mut layers,
            &[],
            &mut tints,
        );
        (Drawn { painter: r, layers }, cam, b)
    }

    struct Drawn {
        painter: Painter,
        layers: Layers,
    }

    impl Drawn {
        fn edges(&self) -> Vec<&Edge> {
            self.painter.rec.edges(record::EDGES).collect()
        }
    }

    /// The same cases each run.
    struct Rng(u64);

    impl Rng {
        fn unit(&mut self) -> f32 {
            self.0 = self
                .0
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            (self.0 >> 40) as f32 / (1u64 << 24) as f32
        }

        fn within(&mut self, lo: f32, hi: f32) -> f32 {
            lo + (hi - lo) * self.unit()
        }
    }

    /// A frame's camera of any kind, from anywhere between the poles'
    /// circles and up to where the ball takes over, and the near tiles
    /// around it.
    fn somewhere(rng: &mut Rng) -> (Camera, Vec<Placement>) {
        use super::super::camera::frame;
        use crate::geo::LonLat;
        use crate::map::camera::Alt;
        let center = LonLat {
            lon: f64::from(rng.within(-180.0, 180.0)),
            lat: f64::from(rng.within(-72.0, 72.0)),
        };
        let eye = rng.unit() < 0.4;
        let view = crate::map::View3d {
            heading: f64::from(rng.within(0.0, 360.0)),
            pitch: f64::from(if eye {
                rng.within(-90.0, 90.0)
            } else {
                rng.within(12.0, 90.0)
            }),
            alt: eye.then_some(Alt {
                m: 0.0,
                sea: false,
                eye: true,
            }),
            fov: f64::from(rng.within(30.0, 110.0)),
            roll: f64::from(if rng.unit() < 0.5 {
                0.0
            } else {
                rng.within(-80.0, 80.0)
            }),
        };
        let size = (
            rng.within(40.0, 400.0) as usize,
            rng.within(20.0, 240.0) as usize,
        );
        let zoom = f64::from(rng.within(5.0, 19.0));
        let rise = if rng.unit() < 0.5 {
            0.0
        } else {
            rng.within(1.0, 4000.0)
        };
        let (mut cam, at, _) = frame(center, zoom, view, (size.0, size.1, 1.0), rise);
        cam.set_ball(if rng.unit() < 0.7 { 0.0 } else { rng.unit() });
        (cam.zlo, cam.zhi) = (rng.within(-800.0, 0.0), rng.within(0.0, 3000.0));
        let zt = at.z.min(14);
        let k = f64::from(1u32 << (at.z - zt));
        let (x, y) = ((at.cx / k).floor(), (at.cy / k).floor());
        let tiles = (-2..=2)
            .flat_map(|i| (-2..=2).map(move |j| (f64::from(i), f64::from(j))))
            .map(|(i, j)| at.placement(zt, x + i, y + j))
            .collect();
        (cam, tiles)
    }

    /// Buildings of any size and height over a tile and a little past it.
    fn buildings(rng: &mut Rng, n: usize) -> Vec<Building> {
        (0..n)
            .map(|_| {
                let (x, y) = (rng.within(-0.02, 1.02), rng.within(-0.02, 1.02));
                let half = rng.within(0.0002, 0.01);
                let ring = [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)]
                    .map(|(u, v)| Vertex {
                        p: [x + u * half, y + v * half],
                        light: 0.5,
                        cut: false,
                        corner: true,
                    })
                    .to_vec();
                Building {
                    rings: vec![ring],
                    bounds: Bounds {
                        x,
                        y,
                        r: half * 2.0_f32.sqrt(),
                    },
                    base: 0.0,
                    top: 3.0 * 2.0_f32.powf(rng.within(0.0, 7.0)),
                }
            })
            .collect()
    }

    /// Each building of each case, whether its tile carries heights and
    /// whether the cell it is in may show.
    fn each_case(cases: usize, mut check: impl FnMut(&Camera, Placement, &Building, bool, bool)) {
        let mut rng = Rng(7);
        let (mut left_out, mut kept) = (0, 0);
        for _ in 0..cases {
            let (cam, tiles) = somewhere(&mut rng);
            for place in tiles {
                let heights = rng.unit() < 0.8;
                let bs = buildings(&mut rng, 40);
                let cells = Cells::new(&bs);
                for (b, &c) in bs.iter().zip(&cells.of) {
                    let may = may_show(&cam, place, &cells.cells[usize::from(c)], heights);
                    if may {
                        kept += 1
                    } else {
                        left_out += 1
                    }
                    check(&cam, place, b, heights, may);
                }
            }
        }
        assert!(
            left_out > 10 * kept / 100 && kept > 10 * left_out / 100,
            "{left_out} {kept}"
        );
    }

    #[test]
    fn a_cell_left_out_holds_no_building_its_own_tests_keep() {
        each_case(3000, |cam, place, b, heights, may| {
            if may {
                return;
            }
            let [_, y] = place.ground(cam, [b.bounds.x, b.bounds.y]);
            let depth = cam.depth(y, 0.0) / cam.ground_dist();
            assert!(
                !place.sees(cam, b.bounds, b.top, cam.near_end) || gone(b.top, heights, depth),
                "{:?} {} at {place:?}",
                b.bounds,
                b.top
            );
        });
    }

    #[test]
    fn no_building_in_a_cell_left_out_would_have_been_drawn() {
        let mut drawn = 0;
        each_case(200, |cam, place, b, heights, may| {
            let mut r: Painter = Painter {
                next_id: 1,
                heights,
                edges: record::EDGES,
                ..Default::default()
            };
            r.rec.reset(cam.w as usize, cam.h as usize, cam.h as usize);
            r.rec.set_slot(record::BUILDINGS);
            let s = Standing {
                b,
                place,
                lz: 0.0,
                foot: None,
                mid: None,
            };
            r.draw_building(cam, &Colors::new(&crate::theme::DARK), &s);
            assert!(
                may || r.next_id == 1,
                "{:?} {} at {place:?}",
                b.bounds,
                b.top
            );
            drawn += usize::from(r.next_id > 1);
        });
        assert!(drawn > 1000, "{drawn}");
    }

    #[test]
    fn the_painters_share_each_building_once_and_in_order() {
        // One tile holding most of the buildings, and empty ones.
        let tiles = [0, 3, 500, 0, 41, 1];
        let total: usize = tiles.iter().sum();
        for shares in [1, 2, 6, 16, 1000] {
            let mut drawn = Vec::new();
            let mut busiest = 0;
            for k in 0..shares {
                let p: Painter = Painter {
                    part: (k, shares),
                    ..Default::default()
                };
                let (mut from, before) = (0, drawn.len());
                for (tile, n) in tiles.into_iter().enumerate() {
                    drawn.extend(within(&p.mine(total), from, n).map(|b| (tile, b)));
                    from += n;
                }
                busiest = busiest.max(drawn.len() - before);
            }
            let all = tiles
                .into_iter()
                .enumerate()
                .flat_map(|(tile, n)| (0..n).map(move |b| (tile, b)));
            assert!(drawn.iter().copied().eq(all), "{shares} shares");
            assert!(busiest <= total.div_ceil(shares), "{shares} shares");
        }
    }

    #[test]
    fn a_tower_over_the_camera_is_skipped_not_mirrored() {
        for (width, height) in [(200, 120), (40, 40)] {
            let (r, cam, b) = draw_tower(width, height, 0.5);
            let [_, y] = cam.turn(0.0, -b.bounds.y);
            assert!(
                cam.depth(y, b.top) < cam.near_building(),
                "{width}: the top must reach the near plane"
            );
            assert!(r.edges().is_empty(), "{width}: {} edges", r.edges().len());
            assert!(
                pack::cells(&r.layers.dots(), Indexed(0), Indexed(0), None)
                    .iter()
                    .all(|c| c.ch == BLANK),
                "{width}"
            );
        }
    }

    #[test]
    fn the_same_tower_farther_ahead_is_drawn() {
        for (width, height) in [(200, 120), (40, 40)] {
            let (r, _, _) = draw_tower(width, height, 2.0);
            assert!(!r.edges().is_empty(), "{width}");
            for e in r.edges() {
                for v in [e.a.0, e.a.1, e.a.2, e.b.0, e.b.1, e.b.2] {
                    assert!(v.is_finite(), "{width}: {v}");
                }
            }
            assert!(
                pack::cells(&r.layers.dots(), Indexed(0), Indexed(0), None)
                    .iter()
                    .any(|c| c.ch != BLANK),
                "{width}"
            );
        }
    }

    #[test]
    fn a_far_low_block_showing_nothing_leaves_the_roads_behind_it() {
        // Past where low blocks lose their edges they showed nothing but
        // still hid the roads behind them, emptying a band of the view (#523).
        let (w, h) = (200, 120);
        let roads = |l: &mut Layers| {
            for y in 0..h {
                let y = y as f32 + 0.5;
                l.ground_line((0.0, y), (w as f32, y), Indexed(3));
            }
        };
        let drawn = |l: &Layers| {
            pack::cells(&l.dots(), Indexed(0), Indexed(0), None)
                .iter()
                .filter(|c| c.ch != BLANK && c.fg == Indexed(3))
                .count()
        };
        let all = {
            let mut l = Layers::default();
            l.reset(w, h);
            roads(&mut l);
            drawn(&l)
        };
        let (low, cam, b) = draw_tower_over(camera(w, h), 2.0, |_| 10.0, roads);
        let [_, y] = cam.turn(0.0, -b.bounds.y);
        assert!(cam.depth(y, 0.0) / cam.ground_dist() >= FADE_FROM);
        assert_eq!(drawn(&low.layers), all);
        // A tower there still stands in front of them.
        let (tall, _, _) = draw_tower_over(camera(w, h), 2.0, |_| 120.0, roads);
        assert!(drawn(&tall.layers) < all);
    }
}
