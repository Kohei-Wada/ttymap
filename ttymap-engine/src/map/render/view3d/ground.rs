//! The ground of the 3D view: the near tiles' water, parks and woods,
//! and past them the far ground and the horizon in the fog.

use super::camera::{Camera, Placement, Surface, clip_polygon, hypot};
use super::globe::{SEA_DENS, clip_depth};
use super::look::Colors;
use super::record::{self, Out};
use super::scene::{Ground, Scene};
use super::terrain::{self, CURVE_STEP_M, TileGround};
use super::{Bands, Painter};

/// Density, in eighths, of parks and woods: half the sea's, so they read
/// as land without their color.
pub(super) const COVER_DENS: u8 = 2;

impl<O: Out> Painter<O> {
    /// This painter's share of the near tiles' water, and their parks and
    /// woods on flat ground, then of the shores drawn over them; `draw`
    /// adds the far ground and the horizon under the fog.
    pub(super) fn draw_ground(&mut self, cam: &Camera, bands: &Bands, colors: &Colors) {
        if let Some(g) = &bands.globe {
            self.draw_globe(cam, g, colors);
        }
        let seam = bands.globe.as_ref().map(|g| g.seam);
        self.shores.clear();
        self.rec.set_slot(record::GROUND);
        for i in self.mine(bands.scenes.len()) {
            let (scene, place) = &bands.scenes[i];
            self.scene_ground(cam, scene, *place, bands.lift(cam, i), colors, seam);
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
        seam: Option<f32>,
    ) {
        for g in &scene.ground {
            // On terrain, parks and woods come with the mesh.
            if lift.is_some() && !g.what.wet() {
                continue;
            }
            if !place.sees(cam, g.bounds, 0.0, cam.near_end) {
                continue;
            }
            if g.what.wet() {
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
                            for (p, q) in terrain::bent(cam, place, a, b) {
                                self.shores.push((p, q, colors.water));
                            }
                            continue;
                        };
                        let pieces = terrain::pieces(cam, place, lift, a, b, &mut self.stops);
                        self.shores
                            .extend(pieces.map(|(p, q)| (p, q, colors.water)));
                    }
                }
            }
            // On terrain, water comes with the mesh, lying on the ground, and
            // all but a river lies level at its shore's mean height too.
            if lift.is_some() && g.what == Ground::River {
                continue;
            }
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
                // Level at `z0`, dropped with the earth's curve.
                self.foot.clear();
                for (i, &a) in ring.iter().enumerate() {
                    let b = ring[(i + 1) % ring.len()];
                    let [pa, pb] = [a, b].map(|p| place.ground(cam, p));
                    let k = (hypot(pb[0] - pa[0], pb[1] - pa[1]) / CURVE_STEP_M)
                        .ceil()
                        .clamp(1.0, 64.0) as usize;
                    self.foot.extend((0..k).map(|s| {
                        let t = s as f32 / k as f32;
                        let p = [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t];
                        let [x, y] = place.ground(cam, p);
                        let drop = lift.map_or_else(|| cam.bend().drop(x, y), |l| l.drop(p));
                        [x, y, z0 - drop]
                    }));
                }
                match seam {
                    // Past the seam the ball draws the ground.
                    Some(s) => clip_depth(
                        cam,
                        &self.foot,
                        (cam.near(), s),
                        &mut self.slab,
                        &mut self.cuts,
                    ),
                    None => clip_polygon(cam, &self.foot, &mut self.cuts),
                }
                self.rings[n].extend(self.cuts.iter().map(|&(x, y, _)| (x, y)));
                if self.rings[n].len() >= 3 {
                    n += 1;
                }
            }
            let (color, dens) = match g.what {
                Ground::Green => (colors.green, COVER_DENS),
                Ground::Wood => (colors.wood, COVER_DENS),
                Ground::Water | Ground::River => (colors.water, SEA_DENS),
            };
            if lift.is_none() {
                self.rec.fill(&self.rings[..n], None, color, dens, 0);
                continue;
            }
            if let Some(water) = cam.water(z0) {
                self.rec
                    .fill_on_terrain(&self.rings[..n], Surface::Water(water), color, dens);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::super::camera::{Dot, Surface};
    use super::super::fog::Fog;
    use super::super::record::{Edge, Out, Segment};
    use super::super::terrain::{Corner, Curve};
    use super::*;
    use crate::map::render::renderer::Renderer;
    use crate::map::styler::{Schema, Styler};
    use crate::map::terrain::grid::Grid;
    use crate::map::tile::decode::{DecodedTile, Feature, TileLayer, TilePoint};
    use crate::map::tile::{PropertyValue, Props};
    use crate::theme::{Color, ThemeId};

    /// The fills on the terrain a painter made.
    #[derive(Default)]
    struct Fills(Vec<Surface>);

    impl Out for Fills {
        fn set_slot(&mut self, _: usize) {}
        fn tri(&mut self, _: [Corner; 3], _: u8, _: bool, _: u32, _: u8) {}
        fn terrain_line(&mut self, _: Dot, _: Dot, _: Color) {}
        fn ground_line(&mut self, _: (f32, f32), _: (f32, f32), _: Color) {}
        fn fill(&mut self, _: &[Vec<(f32, f32)>], _: Option<[f32; 3]>, _: Color, _: u8, _: u32) {}
        fn fill_on_terrain(&mut self, _: &[Vec<(f32, f32)>], s: Surface, _: Color, _: u8) {
            self.0.push(s);
        }
        fn road(&mut self, _: usize, _: Segment, _: Fog, _: f32) {}
        fn raised(&mut self, _: Segment, _: Fog, _: f32) {}
        fn edge(&mut self, _: usize, _: Edge) {}
    }

    /// A tile with one water area of `class` across its middle.
    fn tile(class: &str) -> DecodedTile {
        let ring: Vec<TilePoint> = [
            (500, 1500),
            (3500, 1500),
            (3500, 2500),
            (500, 2500),
            (500, 1500),
        ]
        .map(|(x, y)| TilePoint { x, y })
        .to_vec();
        let mut p = Props::new();
        p.insert(Arc::from("$type"), PropertyValue::String("Polygon".into()));
        p.insert(Arc::from("class"), PropertyValue::String(class.into()));
        let f = Feature {
            layer_name: Arc::from("water"),
            properties: Arc::new(p),
            points: Arc::new(vec![ring]),
            min_x: 500.0,
            max_x: 3500.0,
            min_y: 1500.0,
            max_y: 2500.0,
        };
        let mut tile = DecodedTile::empty();
        tile.layers.insert(
            "water".to_string(),
            TileLayer {
                extent: 4096,
                tree: rstar::RTree::bulk_load(vec![f]),
            },
        );
        tile
    }

    /// What a painter fills on terrain falling 15 m across water of `class`.
    fn fills(class: &str) -> Vec<Surface> {
        let cam = super::super::tests::camera(200, 120);
        let place = Placement::square(-200.0, 500.0, 400.0);
        let grid = Grid::from_fn(|[u, _]| 20.0 - 15.0 * u);
        let lift = TileGround {
            grid: Some(&grid),
            pivot: 0.0,
            curve: Some(Curve::new(&cam, place)),
            far: None,
        };
        let styler = Arc::new(Styler::new(ThemeId::Dark, Schema::OpenMapTiles));
        let scene = Scene::new(
            &tile(class),
            &Renderer::new(styler, "en".into(), 200, 120),
            400.0,
        );
        let colors = Colors::new(&crate::theme::DARK.in_3d(false));
        let mut p = Painter::<Fills>::default();
        p.scene_ground(&cam, &scene, place, Some(lift), &colors, None);
        assert!(!p.shores.is_empty(), "{class}: no shore");
        p.rec.0
    }

    #[test]
    fn a_lake_on_sloping_shores_lies_level_and_a_river_on_the_ground() {
        let lake = fills("lake");
        assert!(
            matches!(lake[..], [Surface::Water(_)]),
            "a lake is filled level once"
        );
        assert!(fills("river").is_empty(), "a river comes with the terrain");
    }
}
