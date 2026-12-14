//! The ground of the 3D view: the near tiles' water, parks and woods,
//! and past them the far ground and the horizon in the fog.

use super::camera::{Camera, Placement, clip_near};
use super::fog::{self, Far, Fog};
use super::layers::{Haze, STIPPLE};
use super::look::Colors;
use super::roads::way_end;
use super::scene::{Ground, Scene, Way};
use super::terrain::{self, TileGround};
use super::{Bands, View3dRenderer};
use crate::theme::ColorPalette;

impl View3dRenderer {
    /// The near tiles' water, and their parks and woods on flat ground,
    /// with the shores drawn over them; then under the fog the far
    /// ground and the horizon.
    pub(super) fn draw_ground(
        &mut self,
        cam: &Camera,
        bands: &Bands,
        colors: &Colors,
        haze: Option<(Far, Fog, f32)>,
        palette: &ColorPalette,
    ) {
        self.shores.clear();
        for (i, (scene, place)) in bands.scenes.iter().enumerate() {
            self.scene_ground(cam, scene, *place, bands.lift(i), colors);
        }
        let mut shores = std::mem::take(&mut self.shores);
        for &(p, q, color) in &shores {
            let Some((a, b)) = terrain::reach(cam, p, q, cam.near_end) else {
                continue;
            };
            if bands.terrain {
                self.layers.terrain_line(a, b, color);
            } else {
                self.layers.ground_line((a.0, a.1), (b.0, b.1), color);
            }
        }
        shores.clear();
        self.shores = shores;
        if let Some((far, fog, horizon)) = haze {
            let haze = Haze {
                water: colors.water,
                land: palette.terrain_low,
                sky: palette.sky,
            };
            // The near tiles' streets end short of the seam: the ground
            // between them would stay blank.
            let streets = cam.dist * way_end(cam, Way::Street);
            self.layers
                .far_ground(far.seam.max(1.0 / streets), fog, &haze);
            self.layers
                .horizon(horizon * fog::HORIZON_SHARE, fog, &haze);
        }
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
                self.clipped.clear();
                clip_near(
                    cam,
                    z0,
                    ring.iter().map(|&p| place.ground(cam, p)),
                    &mut self.clipped,
                );
                if self.clipped.len() < 3 {
                    continue;
                }
                if self.rings.len() == n {
                    self.rings.push(Vec::new());
                }
                self.rings[n].clear();
                self.rings[n].extend(
                    self.clipped
                        .iter()
                        .map(|&[x, y]| cam.screen(x, y, z0, cam.depth(y, z0))),
                );
                n += 1;
            }
            let (color, dens, id) = match g.what {
                Ground::Green => (colors.green, 0, STIPPLE),
                Ground::Wood => (colors.wood, 0, STIPPLE),
                Ground::Water => (colors.water, 1, 0),
            };
            if lift.is_none() {
                self.layers.fill(&self.rings[..n], None, color, dens, id);
                continue;
            }
            if let Some(plane) = cam.level(z0) {
                self.layers
                    .fill_on_terrain(&self.rings[..n], plane, color, dens);
            }
        }
    }
}
