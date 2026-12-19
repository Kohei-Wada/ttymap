//! Buildings in the 3D view: walls facing the camera, roofs and edges,
//! thinning out with depth, and past the near tiles the mid band's
//! tallest, paled by the fog.

use std::ops::Range;
use std::sync::Arc;

use super::camera::{Camera, Placement, clip, clip_near, clip_polygon};
use super::fog::Fog;
use super::look::{CORNER_GAP, Colors, look};
use super::record::Edge;
use super::record::{self, Out};
use super::scene::{Bounds, Building, Scene};
use super::terrain::{self, TileGround};
use super::walls::{self, Wall};
use super::{Bands, Painter};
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
    /// `mids`, paled toward the `sky`.
    pub(super) fn draw_buildings(
        &mut self,
        cam: &Camera,
        bands: &Bands,
        colors: &Colors,
        mids: &[MidBuilding],
        sky: Color,
    ) {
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
            let lift = bands.lift(i);
            let footing = bands.footings[i].as_deref();
            for k in part {
                let b = &scene.buildings[k];
                let (base, foot) = match (lift, footing) {
                    (Some(ground), Some(f)) => (
                        f.middle[k] - ground.pivot,
                        Some(Foot {
                            ground,
                            corners: &f.corners[f.start[k]..],
                            stray: f.stray[k],
                        }),
                    ),
                    _ => (lift.map_or(0.0, |g| g.lift([b.bounds.x, b.bounds.y])), None),
                };
                self.draw_building(cam, b, *place, colors, base, foot, None);
            }
        }
        self.rec.set_slot(record::MID_BUILDINGS);
        self.edges = record::MID_EDGES;
        for i in self.mine(mids.len()) {
            let m = &mids[i];
            let tile = &bands.mid[m.tile];
            let b = &tile.scene.buildings[m.building];
            self.draw_building(
                cam,
                b,
                tile.place,
                colors,
                m.base,
                None,
                Some((sky, m.tint)),
            );
        }
    }

    /// One building standing `lz` metres up; one that starts on the
    /// ground reaches down to the `ground` at each corner, so its walls
    /// meet the roads around it. A building of the mid band
    /// (`mid`: the sky's color and how far the fog turns it toward it)
    /// stands past the near range and is paled by the fog instead of
    /// thinned out with depth.
    #[allow(clippy::too_many_arguments)]
    fn draw_building(
        &mut self,
        cam: &Camera,
        b: &Building,
        place: Placement,
        colors: &Colors,
        lz: f32,
        foot: Option<Foot<'_>>,
        mid: Option<(Color, f32)>,
    ) {
        let (b_top, b_base) = (b.top + lz, b.base + lz);
        let end = if mid.is_some() {
            f32::MAX
        } else {
            cam.near_end
        };
        if !place.sees(cam, b.bounds, b.top, end) {
            return;
        }
        // A top this close would project mirrored or blow up; an eye
        // cuts the building at the near plane instead.
        let near = cam.near_building();
        let clip_at = cam.near();
        let mut cut = false;
        let (mut x0, mut x1) = (f32::MAX, f32::MIN);
        let (mut y0, mut y1) = (f32::MAX, f32::MIN);
        let mut rise = 0.0_f32;
        let n = b.rings.len();
        while self.walls.len() < n {
            self.walls.push(Vec::new());
        }
        while self.rings.len() < n {
            self.rings.push(Vec::new());
        }
        for (ring, corners) in b.rings.iter().zip(&mut self.walls) {
            corners.clear();
            for v in ring {
                let [x, y] = place.ground(cam, v.p);
                let base_z = b_base;
                let (dt, db) = (cam.depth(y, b_top), cam.depth(y, base_z));
                if dt < near {
                    return;
                }
                cut |= dt.min(db) < clip_at;
                let top = cam.screen(x, y, b_top, dt);
                let base = cam.screen(x, y, base_z, db);
                x0 = x0.min(top.0).min(base.0);
                x1 = x1.max(top.0).max(base.0);
                y0 = y0.min(top.1).min(base.1);
                y1 = y1.max(top.1).max(base.1);
                rise = rise.max(base.1 - top.1);
                corners.push(Corner {
                    ground: [x, y],
                    top,
                    top_depth: dt,
                    base,
                    base_depth: db,
                    base_z,
                });
            }
        }
        if !cut && (x1 < 0.0 || y1 < 0.0 || x0 > cam.w || y0 > cam.h) {
            return;
        }
        let follow = foot.filter(|f| b.base <= 0.0 && uneven(cam, place, b, lz, f.stray));
        if let Some(f) = follow {
            cut |= stand(cam, &mut self.walls[..n], f, b_top);
        }

        let [_, cy] = place.ground(cam, [b.bounds.x, b.bounds.y]);
        let depth = cam.depth(cy, 0.0) / cam.ground_dist();
        let fade = match mid {
            Some(_) => 0.5,
            None => ((depth - FADE_FROM) / (FADE_TO - FADE_FROM)).clamp(0.0, 1.0),
        };
        let mut look = look(b, colors, depth, fade, x1 - x0, rise, self.heights);
        if let Some((sky, tint)) = mid {
            look = look.tinted(|c| mix(c, sky, tint));
        }
        // Past where low blocks lose their edges, one that shows nothing
        // would only hide the roads and ground behind it.
        if look.blank() && depth >= FADE_FROM {
            return;
        }
        let id = self.next_id;
        self.next_id += 1;
        // A low building near the eye: dots on its walls, a louder roof edge.
        let high = walls::high(cam, b_top);
        let near_low =
            self.marks && mid.is_none() && (b.top <= MID_TOP || !self.heights) && high > 0.0;
        let roof = near_low
            .then(|| {
                let rows = self.walls[..n]
                    .iter()
                    .flatten()
                    .map(|c| walls::floor_rows(cam, c.ground, b_base))
                    .fold(0.0, f32::max);
                walls::keep(rows * high, ROOF)
            })
            .filter(|&k| k > 0.0)
            .map(|k| colors.roof[walls::level(k)]);

        // Walls, each a vertical plane; only those facing the camera.
        let eye_y = -cam.dist * cam.cos_p;
        let (mx, my) = (cam.w / 2.0, cam.cy);
        for (ring, corners) in b.rings.iter().zip(&self.walls[..n]) {
            let len = corners.len();
            let mut facing_prev = facing(&corners[len - 1], &corners[0], eye_y) < 0.0;
            let mut last_edge = f32::MIN;
            for (i, v) in ring.iter().enumerate() {
                let (p, q) = (&corners[i], &corners[(i + 1) % len]);
                let den = facing(p, q, eye_y);
                let faces = den < 0.0;
                let at = |c: &Corner, z: f32| [c.ground[0], c.ground[1], z];
                self.foot.clear();
                if faces && let Some(Foot { ground: g, .. }) = follow {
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
                    let k = 1.0 / (cam.f * den);
                    let plane = cam.roll_plane([
                        nx * k,
                        -ny * cam.sin_p * k,
                        (ny * (my * cam.sin_p + cam.f * cam.cos_p) - nx * mx) * k,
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
                    if near_low && !v.cut && on_screen {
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
                            ground: lz,
                            base: b_base,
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
                            let color = roof.unwrap_or(color);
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

        if let Some(plane) = cam.level(b_top) {
            for (ring, corners) in self.rings.iter_mut().zip(&self.walls[..n]) {
                ring.clear();
                if cut {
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
            let (color, dens) = look.roof;
            self.rec
                .fill(&self.rings[..n], Some(plane), color, dens, id);
        }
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
    use super::super::scene::{Bounds, Vertex};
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
        let place = Placement {
            east: 0.0,
            north: 0.0,
            scale: 1.0,
        };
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
        r.draw_building(
            &cam,
            &b,
            place,
            &Colors::new(&crate::theme::DARK),
            0.0,
            None,
            None,
        );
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
