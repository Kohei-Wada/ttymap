//! Roads in the 3D view: the near tiles' ways, and past them the mid
//! band's and the far ground's, thinning out into the fog.

use super::camera::{CORNERS, Camera, Placement, clip};
use super::cover::Patch;
use super::fog::Fog;
use super::layers::{self, Segment};
use super::look::Colors;
use super::record::{self, Out};
use super::scene::{Bounds, Scene, Shape, WAYS, Way};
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
                    ground: bands.band(&t.grid),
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
                ground: bands.band(&m.grid),
                off: [0.0, 0.0],
                scale: 1.0,
            };
            self.mid_ways(cam, &tile, &m.scene, zoom, colors, fog);
        }
    }

    /// This painter's share of the near tiles' ways of the `c`th class;
    /// under the `fog`, those that carry on past their end are queued for
    /// later.
    fn draw_ways(&mut self, cam: &Camera, bands: &Bands, c: usize, color: Color, fog: Option<Fog>) {
        let (way, carry) = (WAYS[c], fog.is_some());
        let end = way_end(cam, way);
        let mid = MID_WAYS.iter().position(|&m| m == way);
        for i in self.mine(bands.scenes.len()) {
            let (scene, place) = &bands.scenes[i];
            let (place, lift) = (*place, bands.lift(i));
            for w in scene.ways.iter().filter(|w| w.what.way == way) {
                // Under the fog, major roads carry on to where the far ones
                // take over, and the mid band's ones thin out into it.
                let cut = if w.what.major {
                    Some((road_fog(way), None))
                } else {
                    mid.map(|k| (mid_fog(way), Some(k)))
                };
                let cut = cut.filter(|_| carry && lift.is_some());
                let on = cut.is_some();
                if !place.sees(cam, w.bounds, 0.0, if on { f32::MAX } else { end }) {
                    continue;
                }
                for line in &w.rings {
                    for pair in line.windows(2) {
                        let (a, b) = (pair[0], pair[1]);
                        let Some(lift) = lift else {
                            let ([px, py], [qx, qy]) = (place.ground(cam, a), place.ground(cam, b));
                            if let Some((a, b)) =
                                terrain::reach(cam, [px, py, 0.0], [qx, qy, 0.0], end)
                            {
                                self.rec.ground_line((a.0, a.1), (b.0, b.1), color);
                            }
                            continue;
                        };
                        // Cut to the grid, so the way follows the slope.
                        for (p, q) in terrain::pieces(cam, place, lift, a, b) {
                            let beyond =
                                cam.depth(p[1], p[2]).min(cam.depth(q[1], q[2])) > cam.dist * end;
                            if !(on && beyond) {
                                if let Some((a, b)) = terrain::reach(cam, p, q, end) {
                                    self.rec.terrain_line(a, b, color);
                                }
                            } else if let (Some((cut, k)), Some((a, b)), Some(fog)) =
                                (cut, clip(cam, p, q), fog)
                            {
                                self.road(cam, fog, Some(c), k, (a, b, color, cut));
                            }
                        }
                    }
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
            self.band_line(cam, tile, r.bounds, &r.rings, color, (cut, None), fog);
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
                self.band_line(
                    cam,
                    tile,
                    w.bounds,
                    &w.rings,
                    colors.way(way),
                    (cut, Some(k)),
                    fog,
                );
            }
        }
    }

    /// Queue the part of a line (in the low-zoom tile's units) that lies
    /// on the far tile `tile`, on its terrain and the earth's curve.
    #[allow(clippy::too_many_arguments)]
    fn band_line(
        &mut self,
        cam: &Camera,
        tile: &BandTile<'_>,
        b: Bounds,
        rings: &[Vec<[f32; 2]>],
        color: Color,
        (cut, mid): (f32, Option<usize>),
        fog: Fog,
    ) {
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
                (slot, fog, layers::ROAD_FADE)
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
