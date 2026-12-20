//! Roads in the 3D view: the near tiles' ways, and past them the mid
//! band's and the far ground's, thinning out into the fog.

use super::camera::{CORNERS, Camera, Placement, clip, cross_near};
use super::cover::Patch;
use super::fog::Fog;
use super::look::Colors;
use super::record::{self, Out, Segment};
use super::scene::{Scene, Shape, WAYS, Way};
use super::terrain::{self, TileGround};
use super::{Bands, Painter};
use crate::theme::Color;

/// Fog past which a major road is left out: farther on, more and more
/// roads crowd into each row and pile up into level stripes, so the
/// smaller ones stop sooner.
fn road_fog(way: Way) -> f32 {
    match way {
        Way::Motorway => 0.6,
        _ => 0.3,
    }
}

/// Camera distances of depth past which a way of the near tiles is left
/// out, or for the mid band's roads starts to thin out; as much farther
/// as the near range's floor in metres stretches it.
pub(super) fn way_end(cam: &Camera, way: Way) -> f32 {
    cam.seen(
        cam.stretch()
            * match way {
                Way::Path => 0.9,
                Way::Street => 1.4,
                Way::Tertiary => 1.8,
                Way::Main | Way::Rail | Way::Stream | Way::River => 2.3,
                Way::Motorway => 2.8,
            },
    )
}

/// The roads the mid band carries on past their end in the near tiles,
/// in paint order: tertiary ones, then secondary ones (the main roads
/// that are not major).
pub(super) const MID_WAYS: [Way; 2] = [Way::Tertiary, Way::Main];

/// Fog, thickening from a mid road's own end, past which it is left out;
/// it thins out all the way there. Looking along the ground, tertiary
/// roads are gone about where the near range ends, crowding the rows
/// there otherwise, and secondary ones reach on into the mid band.
fn mid_fog(way: Way) -> f32 {
    match way {
        Way::Tertiary => 0.3,
        _ => 0.45,
    }
}

/// Screen dots a road must span to be drawn as a band, else one line.
const BAND_DOTS: f32 = 4.0;

/// Which of a near way's segment to draw: up to the near range's end,
/// what carries on past it under the fog, or both.
#[derive(Clone, Copy, PartialEq)]
enum Part {
    Near,
    Beyond,
    Both,
}

/// What the segments of one near way share.
struct NearWay<'a> {
    place: Placement,
    lift: Option<TileGround<'a>>,
    /// Camera distances of depth past which it is left out.
    end: f32,
    color: Color,
    /// Its class, the index of its `Way` in `WAYS`.
    class: usize,
    /// Under the `fog`, the fog past which it is left out once it
    /// carries on past `end`, and its index in `MID_WAYS` if it thins
    /// out as the mid band's roads do; `None` where it stops at `end`.
    cut: Option<(f32, Option<usize>)>,
    fog: Option<Fog>,
}

/// Density, in eighths, of a band's fill.
const BAND_DENS: u8 = 2;

/// For each segment of `line` (tile units) a band's quad, left start,
/// left end, right end, right start, where the road `width` metres wide
/// spans at least `BAND_DOTS` on screen; `None` where it stays a line.
fn band_segments(
    cam: &Camera,
    place: Placement,
    lift: Option<TileGround<'_>>,
    line: &[[f32; 2]],
    width: f32,
    end: f32,
) -> Vec<Option<[[f32; 2]; 4]>> {
    let n = line.len();
    if width <= 0.0 || n < 2 {
        return Vec::new();
    }
    let half = width / 2.0 / place.scale;
    let normal = |a: [f32; 2], b: [f32; 2]| {
        let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
        let l = (dx * dx + dy * dy).sqrt().max(1e-9);
        [-dy / l, dx / l]
    };
    // Mitred offsets at each vertex, capped at twice the half width.
    let offs: Vec<[f32; 2]> = (0..n)
        .map(|i| {
            let prev = (i > 0).then(|| normal(line[i - 1], line[i]));
            let next = (i + 1 < n).then(|| normal(line[i], line[i + 1]));
            match (prev, next) {
                (Some(p), Some(q)) => {
                    let m = [p[0] + q[0], p[1] + q[1]];
                    let l = (m[0] * m[0] + m[1] * m[1]).sqrt();
                    if l < 1e-6 {
                        return [q[0] * half, q[1] * half];
                    }
                    let m = [m[0] / l, m[1] / l];
                    let k = (half / (m[0] * q[0] + m[1] * q[1]).max(0.5)).min(2.0 * half);
                    [m[0] * k, m[1] * k]
                }
                (Some(v), None) | (None, Some(v)) => [v[0] * half, v[1] * half],
                (None, None) => [0.0, 0.0],
            }
        })
        .collect();
    (0..n - 1)
        .map(|i| {
            let (a, b) = (line[i], line[i + 1]);
            let depth = |p: [f32; 2]| {
                let y = place.ground(cam, p)[1];
                cam.depth(y, lift.map_or(0.0, |g| g.z(p)))
            };
            // The nearer end decides: a long straight block runs on from it.
            let d = depth(a).min(depth(b));
            if d > cam.dist * end {
                return None;
            }
            let dots = width * cam.f / d.max(cam.near());
            (dots >= BAND_DOTS).then(|| {
                let (oa, ob) = (offs[i], offs[i + 1]);
                [
                    [a[0] + oa[0], a[1] + oa[1]],
                    [b[0] + ob[0], b[1] + ob[1]],
                    [b[0] - ob[0], b[1] - ob[1]],
                    [a[0] - oa[0], a[1] - oa[1]],
                ]
            })
        })
        .collect()
}

/// Inverse depth as `a*x + b*y + c` through the first three points of
/// `pts` that span a triangle.
fn plane_of(pts: &[(f32, f32, f32)]) -> Option<[f32; 3]> {
    let p0 = pts[0];
    for j in 1..pts.len() {
        for k in j + 1..pts.len() {
            let (p1, p2) = (pts[j], pts[k]);
            let (ux, uy, uz) = (p1.0 - p0.0, p1.1 - p0.1, p1.2 - p0.2);
            let (vx, vy, vz) = (p2.0 - p0.0, p2.1 - p0.1, p2.2 - p0.2);
            let det = ux * vy - uy * vx;
            if det.abs() < 1e-3 {
                continue;
            }
            let a = (uz * vy - vz * uy) / det;
            let b = (ux * vz - vx * uz) / det;
            return Some([a, b, p0.2 - a * p0.0 - b * p0.1]);
        }
    }
    None
}

/// A mid or far tile in one frame, and where it lies on the tile its
/// roads come from.
struct BandTile<'a> {
    place: Placement,
    ground: TileGround<'a>,
    /// Where the tile lies on the roads' tile, in its units.
    off: [f32; 2],
    scale: f32,
}

impl BandTile<'_> {
    /// Depth where the tile comes nearest, allowing for its highest ground.
    fn nearest(&self, cam: &Camera) -> f32 {
        let g = &self.ground;
        let rise = match g.grid {
            Some(grid) if cam.sin_p < 0.0 => (grid.lo - g.pivot).min(0.0) * cam.sin_p,
            grid => grid.map_or(0.0, |grid| (grid.hi - g.pivot).max(0.0)) * cam.sin_p,
        };
        CORNERS
            .map(|c| cam.depth(self.place.ground(cam, c)[1], 0.0) - rise)
            .into_iter()
            .fold(f32::MAX, f32::min)
    }
}

impl<O: Out> Painter<O> {
    /// This painter's share of the near tiles' ways class by class, then
    /// past them, under the fog, of the mid band's roads and the far
    /// ground's major ones.
    pub(super) fn draw_roads(
        &mut self,
        cam: &Camera,
        bands: &Bands,
        zoom: f64,
        colors: &Colors,
        fog: Option<Fog>,
    ) {
        for (c, way) in WAYS.into_iter().enumerate() {
            if zoom < way.min_zoom() {
                continue;
            }
            self.rec.set_slot(record::WAYS + c);
            self.draw_ways(cam, bands, c, colors.way(way), fog);
        }
        let Some(fog) = fog else {
            return;
        };
        for i in self.mine(bands.far.len()) {
            let t = &bands.far[i];
            if let Some((c, key, on)) = &t.cover {
                let Patch { off, scale, .. } = Patch::of(&c.water, key, on);
                let tile = BandTile {
                    place: t.place,
                    ground: bands.band(cam, &t.grid, t.place, t.cells),
                    off,
                    scale,
                };
                self.far_ways(cam, &tile, &c.roads, zoom, colors, fog);
            }
        }
        for i in self.mine(bands.mid.len()) {
            let m = &bands.mid[i];
            let tile = BandTile {
                place: m.place,
                ground: bands.band(cam, &m.grid, m.place, m.cells),
                off: [0.0, 0.0],
                scale: 1.0,
            };
            self.mid_ways(cam, &tile, &m.scene, zoom, colors, fog);
        }
    }

    /// This painter's share of the near tiles' ways of the `c`th class;
    /// under the `fog`, those that carry on past their end are queued for
    /// later. Roads near enough to span `BAND_DOTS` are drawn as bands of
    /// their width.
    fn draw_ways(&mut self, cam: &Camera, bands: &Bands, c: usize, color: Color, fog: Option<Fog>) {
        let (way, carry) = (WAYS[c], fog.is_some());
        let end = way_end(cam, way);
        let mid = MID_WAYS.iter().position(|&m| m == way);
        // Fills first, so no band's fill covers another's kerbs.
        for fill in [true, false] {
            for i in self.mine(bands.scenes.len()) {
                let (scene, place) = &bands.scenes[i];
                let (place, lift) = (*place, bands.lift(i));
                let mut near = NearWay {
                    place,
                    lift,
                    end,
                    color,
                    class: c,
                    cut: None,
                    fog,
                };
                for w in scene.ways.iter().filter(|w| w.what.way == way) {
                    if fill && w.what.width <= 0.0 {
                        continue;
                    }
                    // Under the fog, major roads carry on to where the far ones
                    // take over, and the mid band's ones thin out into it.
                    let cut = if w.what.major {
                        Some((road_fog(way), None))
                    } else {
                        mid.map(|k| (mid_fog(way), Some(k)))
                    };
                    near.cut = cut.filter(|_| carry && lift.is_some());
                    let on = near.cut.is_some();
                    if !place.sees(cam, w.bounds, 0.0, if on { f32::MAX } else { end }) {
                        continue;
                    }
                    for line in &w.rings {
                        let segs = band_segments(cam, place, lift, line, w.what.width, end);
                        if fill {
                            for quad in segs.iter().flatten() {
                                self.band_fill(cam, place, lift, *quad, color);
                            }
                            continue;
                        }
                        for (k, pair) in line.windows(2).enumerate() {
                            // A band's two kerbs, carried on past the near range
                            // as its one line; else the way's one line.
                            let (a, b) = (pair[0], pair[1]);
                            let (n, pieces) = match segs.get(k).copied().flatten() {
                                Some([l0, l1, r1, r0]) => (
                                    3,
                                    [
                                        (l0, l1, Part::Near),
                                        (r0, r1, Part::Near),
                                        (a, b, Part::Beyond),
                                    ],
                                ),
                                None => (1, [(a, b, Part::Both); 3]),
                            };
                            for &(a, b, part) in &pieces[..n] {
                                self.way_segment(cam, &near, (a, b, part));
                            }
                        }
                    }
                }
            }
        }
    }

    /// One segment of a near way, on the flat ground or cut to the grid.
    fn way_segment(
        &mut self,
        cam: &Camera,
        way: &NearWay<'_>,
        (a, b, part): ([f32; 2], [f32; 2], Part),
    ) {
        let &NearWay {
            place,
            lift,
            end,
            color,
            class,
            cut,
            fog,
        } = way;
        let (near, far) = (part != Part::Beyond, part != Part::Near);
        let Some(lift) = lift else {
            if !near {
                return;
            }
            let ([px, py], [qx, qy]) = (place.ground(cam, a), place.ground(cam, b));
            if let Some((a, b)) = terrain::reach(cam, [px, py, 0.0], [qx, qy, 0.0], end) {
                self.rec.ground_line((a.0, a.1), (b.0, b.1), color);
            }
            return;
        };
        // Cut to the grid, so the way follows the slope.
        for (p, q) in terrain::pieces(cam, place, lift, a, b) {
            let beyond = cam.depth(p[1], p[2]).min(cam.depth(q[1], q[2])) > cam.dist * end;
            if !(cut.is_some() && beyond) {
                if !near {
                    continue;
                }
                if let Some((a, b)) = terrain::reach(cam, p, q, end) {
                    self.rec.terrain_line(a, b, color);
                }
            } else if !far {
                continue;
            } else if let (Some((cut, k)), Some((a, b)), Some(fog)) = (cut, clip(cam, p, q), fog) {
                self.road(cam, fog, Some(class), k, (a, b, color, cut));
            }
        }
    }

    /// A band's quad (tile units) filled on the ground in sparse dots of
    /// its road's color.
    fn band_fill(
        &mut self,
        cam: &Camera,
        place: Placement,
        lift: Option<TileGround<'_>>,
        quad: [[f32; 2]; 4],
        color: Color,
    ) {
        let pts = quad.map(|p| match lift {
            Some(g) => g.point(cam, place, p),
            None => {
                let [x, y] = place.ground(cam, p);
                [x, y, 0.0]
            }
        });
        let near = cam.near();
        let mut ring: Vec<[f32; 3]> = Vec::with_capacity(6);
        for k in 0..4 {
            let (a, b) = (pts[k], pts[(k + 1) % 4]);
            let (da, db) = (cam.depth(a[1], a[2]), cam.depth(b[1], b[2]));
            if da >= near {
                ring.push(a);
            }
            if (da < near) != (db < near) {
                ring.push(cross_near(a, b, da, db, near));
            }
        }
        if ring.len() < 3 {
            return;
        }
        let scr: Vec<(f32, f32, f32)> = ring
            .iter()
            .map(|p| {
                let d = cam.depth(p[1], p[2]).max(near);
                let (x, y) = cam.screen(p[0], p[1], p[2], d);
                (x, y, 1.0 / d)
            })
            .collect();
        let rings = [scr.iter().map(|&(x, y, _)| (x, y)).collect::<Vec<_>>()];
        match lift {
            None => self.rec.fill(&rings, None, color, BAND_DENS, 0),
            Some(_) => {
                if let Some(plane) = plane_of(&scr) {
                    self.rec.fill_on_terrain(&rings, plane, color, BAND_DENS);
                }
            }
        }
    }

    /// Queue the major roads of a low-zoom tile that lie on the far
    /// terrain tile `tile`, on its terrain and the earth's curve.
    fn far_ways(
        &mut self,
        cam: &Camera,
        tile: &BandTile<'_>,
        roads: &[Shape<Way>],
        zoom: f64,
        colors: &Colors,
        fog: Fog,
    ) {
        let thick = fog.at(tile.nearest(cam).max(1.0));
        for r in roads
            .iter()
            .filter(|r| zoom >= r.what.min_zoom() && thick < road_fog(r.what))
        {
            let color = colors.way(r.what);
            let cut = road_fog(r.what);
            self.band_line(cam, tile, r, color, (cut, None), fog);
        }
    }

    /// Queue the secondary and tertiary roads of a mid tile's scene that
    /// lie on it, as `far_ways` does the major ones.
    fn mid_ways(
        &mut self,
        cam: &Camera,
        tile: &BandTile<'_>,
        scene: &Scene,
        zoom: f64,
        colors: &Colors,
        fog: Fog,
    ) {
        let nearest = tile.nearest(cam).max(1.0);
        for w in scene.ways.iter().filter(|w| !w.what.major) {
            let way = w.what.way;
            let Some(k) = MID_WAYS.iter().position(|&m| m == way) else {
                continue;
            };
            let from = Fog {
                start: cam.dist * way_end(cam, way),
                ..fog
            };
            let cut = mid_fog(way);
            if zoom >= way.min_zoom() && from.at(nearest) < cut {
                self.band_line(cam, tile, w, colors.way(way), (cut, Some(k)), fog);
            }
        }
    }

    /// Queue the part of a road's lines (in the low-zoom tile's units)
    /// that lies on the far tile `tile`, on its terrain and the earth's
    /// curve.
    fn band_line<T>(
        &mut self,
        cam: &Camera,
        tile: &BandTile<'_>,
        road: &Shape<T>,
        color: Color,
        (cut, mid): (f32, Option<usize>),
        fog: Fog,
    ) {
        let (b, rings) = (road.bounds, &road.rings);
        let (off, scale) = (tile.off, tile.scale);
        if b.x + b.r < off[0]
            || b.x - b.r > off[0] + scale
            || b.y + b.r < off[1]
            || b.y - b.r > off[1] + scale
        {
            return;
        }
        let uv = |p: [f32; 2]| [(p[0] - off[0]) / scale, (p[1] - off[1]) / scale];
        for line in rings {
            for pair in line.windows(2) {
                let Some((a, b)) = terrain::on_tile(uv(pair[0]), uv(pair[1])) else {
                    continue;
                };
                for (p, q) in terrain::pieces(cam, tile.place, tile.ground, a, b) {
                    if let Some((p, q)) = clip(cam, p, q) {
                        self.road(cam, fog, None, mid, (p, q, color, cut));
                    }
                }
            }
        }
    }

    /// Queue a road past the near ones under the `fog`: one of the mid
    /// band's `k`th, or with `None` a major one; `near` the class of near
    /// way it carries on, `None` for a mid or far tile's own.
    fn road(
        &mut self,
        cam: &Camera,
        fog: Fog,
        near: Option<usize>,
        k: Option<usize>,
        road: Segment,
    ) {
        let (slot, fog, fade) = match k {
            Some(k) => {
                let from = Fog {
                    start: cam.dist * way_end(cam, MID_WAYS[k]),
                    ..fog
                };
                let slot = record::MID_ROADS + 2 * k + usize::from(near.is_none());
                (slot, from, 1.0)
            }
            None => {
                let slot = near.map_or(record::FAR_TILE_ROADS, |c| record::FAR_ROADS + c);
                (slot, fog, record::ROAD_FADE)
            }
        };
        self.rec.road(slot, road, fog, fade);
    }
}

#[cfg(test)]
mod tests {
    use super::super::HORIZON_M;
    use super::super::camera::MID_REACH;
    use super::super::tests::camera;
    use super::*;

    #[test]
    fn mid_roads_thin_out_from_their_near_end() {
        // Looking along the ground, the near range ends soonest.
        let cam = camera(200, 120);
        let seam = cam.dist * cam.near_end;
        let fog = |way| Fog {
            start: cam.dist * way_end(&cam, way),
            end: HORIZON_M,
        };
        for way in MID_WAYS {
            assert!(way_end(&cam, way) < cam.near_end, "{way:?}");
            assert!(fog(way).at(seam) > 0.0, "{way:?}");
        }
        assert!(fog(Way::Tertiary).at(seam * 1.05) >= mid_fog(Way::Tertiary));
        let secondary = fog(Way::Main);
        assert!(secondary.at(seam * MID_REACH) < mid_fog(Way::Main));
    }

    #[test]
    fn a_near_road_is_a_band_and_a_far_one_a_line() {
        let cam = camera(200, 120);
        // A primary road straight ahead from the pivot, in 20 m steps.
        let place = Placement {
            east: -0.5,
            north: 4000.0,
            scale: 1.0,
        };
        let line: Vec<[f32; 2]> = (0..200).map(|k| [0.5, 4000.0 - 20.0 * k as f32]).collect();
        let end = way_end(&cam, Way::Main);
        let segs = band_segments(&cam, place, None, &line, 16.0, end);
        assert!(16.0 * cam.f / cam.dist >= BAND_DOTS);
        assert!(segs[0].is_some(), "a band at the pivot");
        let first_line = segs
            .iter()
            .position(Option::is_none)
            .expect("a line farther");
        assert!(segs[first_line..].iter().all(Option::is_none));
        let depth = cam.depth(20.0 * first_line as f32, 0.0);
        assert!(depth < cam.dist * end, "a line before the way ends");
        // The band is as wide as the road, at both sides of its middle.
        let [l0, _, _, r0] = segs[0].unwrap();
        assert!(((r0[0] - l0[0]).abs() - 16.0).abs() < 1e-3, "{l0:?} {r0:?}");
        assert!((l0[0] + r0[0] - 1.0).abs() < 1e-3, "{l0:?} {r0:?}");
    }

    #[test]
    fn a_oneway_road_is_half_as_wide() {
        use crate::map::tile::decode::Feature;
        use crate::map::tile::{PropertyValue, Props};
        use std::sync::Arc;
        let road = |oneway: bool| {
            let mut p = Props::new();
            p.insert(Arc::from("class"), PropertyValue::String("primary".into()));
            if oneway {
                p.insert(Arc::from("oneway"), PropertyValue::Number(1.0));
            }
            let f = Feature {
                layer_name: Arc::from("transportation"),
                properties: Arc::new(p),
                points: Arc::new(Vec::new()),
                min_x: 0.0,
                max_x: 0.0,
                min_y: 0.0,
                max_y: 0.0,
            };
            super::super::scene::line("transportation", &f)
                .unwrap()
                .width
        };
        assert_eq!(road(false), 16.0);
        assert_eq!(road(true), 8.0);
    }

    #[test]
    fn ways_reach_as_far_into_the_floor_as_into_the_near_range() {
        let close = camera(200, 120);
        let mut far = camera(200, 120);
        (far.near_end, far.haze) = (close.haze, close.haze);
        assert!(close.dist * close.haze < 1000.0);
        for way in WAYS {
            let (a, b) = (way_end(&close, way), way_end(&far, way));
            assert!(a > 2.0 * b, "{way:?}");
            assert!(
                (a / close.near_end - b / far.near_end).abs() < 1e-6,
                "{way:?}"
            );
        }
        // Main roads run on to about where the near buildings end.
        assert!(close.dist * way_end(&close, Way::Main) > 1500.0);
    }
}
