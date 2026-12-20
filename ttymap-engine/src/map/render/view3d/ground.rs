//! The ground of the 3D view: the near tiles' water, parks and woods,
//! and past them the far ground and the horizon in the fog.

use super::camera::{Camera, Placement, clip_near, clip_polygon};
use super::look::Colors;
use super::record::STIPPLE;
use super::record::{self, Out};
use super::scene::{Ground, Scene};
use super::terrain::{self, TileGround};
use super::{Bands, Painter};

/// Longest piece of a water's edge kept straight on the curved earth:
/// the curve sags under a metre between its ends.
const CURVE_STEP_M: f32 = 7_500.0;

impl<O: Out> Painter<O> {
    /// This painter's share of the near tiles' water, and their parks and
    /// woods on flat ground, then of the shores drawn over them; `draw`
    /// adds the far ground and the horizon under the fog.
    pub(super) fn draw_ground(&mut self, cam: &Camera, bands: &Bands, colors: &Colors) {
        self.shores.clear();
        self.rec.set_slot(record::GROUND);
        for i in self.mine(bands.scenes.len()) {
            let (scene, place) = &bands.scenes[i];
            self.scene_ground(cam, scene, *place, bands.lift(cam, i), colors);
        }
        self.rec.set_slot(record::SHORES);
        let mut shores = std::mem::take(&mut self.shores);
        for &(p, q, color) in &shores {
            let Some((a, b)) = terrain::reach(cam, p, q, cam.near_end) else {
                continue;
            };
            if bands.terrain {
                self.rec.terrain_line(a, b, color);
            } else {
                self.rec.ground_line((a.0, a.1), (b.0, b.1), color);
            }
        }
        shores.clear();
        self.shores = shores;
    }

    fn scene_ground(
        &mut self,
        cam: &Camera,
        scene: &Scene,
        place: Placement,
        lift: Option<TileGround<'_>>,
        colors: &Colors,
    ) {
        for g in &scene.ground {
            // On terrain, parks and woods come with the mesh.
            if lift.is_some() && g.what != Ground::Water {
                continue;
            }
            if !place.sees(cam, g.bounds, 0.0, cam.near_end) {
                continue;
            }
            if g.what == Ground::Water {
                for ring in &g.rings {
                    for (i, &a) in ring.iter().enumerate() {
                        let b = ring[(i + 1) % ring.len()];
                        // The tile's cut through a shape its neighbour also has.
                        let out =
                            |k: usize| (a[k] <= 0.0 && b[k] <= 0.0) || (a[k] >= 1.0 && b[k] >= 1.0);
                        if out(0) || out(1) {
                            continue;
                        }
                        let Some(lift) = lift else {
                            let ([px, py], [qx, qy]) = (place.ground(cam, a), place.ground(cam, b));
                            self.shores
                                .push(([px, py, 0.0], [qx, qy, 0.0], colors.water));
                            continue;
                        };
                        for (p, q) in terrain::pieces(cam, place, lift, a, b) {
                            self.shores.push((p, q, colors.water));
                        }
                    }
                }
            }
            // On terrain, water lies level at its shore's mean height.
            let z0 = lift.map_or(0.0, |lift| {
                let ring = &g.rings[0];
                let step = (ring.len() / 16).max(1);
                let (mut sum, mut k) = (0.0, 0);
                for &p in ring.iter().step_by(step) {
                    sum += lift.lift(p);
                    k += 1;
                }
                sum / k.max(1) as f32
            });
            let mut n = 0;
            for ring in &g.rings {
                if self.rings.len() == n {
                    self.rings.push(Vec::new());
                }
                self.rings[n].clear();
                if let Some(lift) = lift {
                    // Level at `z0`, dropped with the earth's curve.
                    self.foot.clear();
                    for (i, &a) in ring.iter().enumerate() {
                        let b = ring[(i + 1) % ring.len()];
                        let [pa, pb] = [a, b].map(|p| place.ground(cam, p));
                        let k = ((pb[0] - pa[0]).hypot(pb[1] - pa[1]) / CURVE_STEP_M)
                            .ceil()
                            .clamp(1.0, 64.0) as usize;
                        self.foot.extend((0..k).map(|s| {
                            let t = s as f32 / k as f32;
                            let p = [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t];
                            let [x, y] = place.ground(cam, p);
                            [x, y, z0 - lift.drop(p)]
                        }));
                    }
                    clip_polygon(cam, &self.foot, &mut self.cuts);
                    self.rings[n].extend(self.cuts.iter().map(|&(x, y, _)| (x, y)));
                } else {
                    self.clipped.clear();
                    clip_near(
                        cam,
                        z0,
                        ring.iter().map(|&p| place.ground(cam, p)),
                        &mut self.clipped,
                    );
                    self.rings[n].extend(
                        self.clipped
                            .iter()
                            .map(|&[x, y]| cam.screen(x, y, z0, cam.depth(y, z0))),
                    );
                }
                if self.rings[n].len() >= 3 {
                    n += 1;
                }
            }
            let (color, dens, id) = match g.what {
                Ground::Green => (colors.green, 0, STIPPLE),
                Ground::Wood => (colors.wood, 0, STIPPLE),
                Ground::Water => (colors.water, 1, 0),
            };
            if lift.is_none() {
                self.rec.fill(&self.rings[..n], None, color, dens, id);
                continue;
            }
            if let Some(plane) = cam.level(z0) {
                self.rec
                    .fill_on_terrain(&self.rings[..n], plane, color, dens);
            }
        }
    }
}
