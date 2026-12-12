//! Bird's-eye 3D view. Each tile's geometry is extracted once into a
//! scene; a frame projects the scenes through a perspective camera.

mod camera;
pub(crate) use self::camera::tile_zoom;
#[cfg(test)]
mod golden_tests;
mod labels;
mod layers;
mod look;
mod marks;
mod scene;

use std::num::NonZeroUsize;
use std::sync::Arc;

use lru::LruCache;

use self::camera::{
    Camera, NEAR, NEAR_BUILDING, Placement, clip_near, cross_near, tile_meters, visible,
};
use self::layers::{Edge, Layers, STIPPLE};
use self::look::{CORNER_GAP, Colors, look};
use self::marks::{Flat, Ground as MarkGround};
use self::scene::{Building, Ground, Scene, WAYS, Way};
use super::frame::MapFrame;
use super::overlay::Overlays;
use super::renderer::Renderer;
use crate::geo;
use crate::map::tile::TileKey;
use crate::map::tile::decode::DecodedTile;
use crate::map::{View3d, Viewport};

/// Depths, in camera distances, over which building faces thin out.
const FADE_FROM: f32 = 1.0;
const FADE_TO: f32 = 2.6;
/// Dots across under which a building past `FADE_FROM` that shows no
/// edge or dither is drawn as a box: it only hides what is behind it.
const SPECK: f32 = 4.0;
const KEPT_SCENES: usize = 64;

/// A building corner projected at its top and its base.
struct Corner {
    ground: [f32; 2],
    top: (f32, f32),
    top_depth: f32,
    base: (f32, f32),
    base_depth: f32,
}

pub struct View3dRenderer {
    scenes: LruCache<TileKey, Arc<Scene>>,
    layers: Layers,
    edges: Vec<Edge>,
    /// Whether the tiles on screen carry building heights.
    heights: bool,
    next_id: u32,
    clipped: Vec<[f32; 2]>,
    rings: Vec<Vec<(f32, f32)>>,
    walls: Vec<Vec<Corner>>,
    /// Ground outlines, drawn once every ground face is down.
    shores: Vec<([f32; 2], [f32; 2], u8)>,
}

impl Default for View3dRenderer {
    fn default() -> Self {
        Self::new()
    }
}

impl View3dRenderer {
    pub fn new() -> Self {
        View3dRenderer {
            scenes: LruCache::new(NonZeroUsize::new(KEPT_SCENES).expect("nonzero")),
            layers: Layers::default(),
            edges: Vec::new(),
            heights: false,
            next_id: 1,
            clipped: Vec::new(),
            rings: Vec::new(),
            walls: Vec::new(),
            shores: Vec::new(),
        }
    }

    /// Drop the extracted scenes, which carry theme colors and leave out
    /// hidden layers.
    pub fn forget(&mut self) {
        self.scenes.clear();
    }

    #[cfg(test)]
    pub(crate) fn kept_scenes(&self) -> usize {
        self.scenes.len()
    }

    /// `tile` hands the decoded tile for a key to its callback, or
    /// requests the tile and returns without calling it. Plugin
    /// `overlays` are drawn in front of the map.
    pub fn draw(
        &mut self,
        vp: &Viewport,
        view: View3d,
        renderer: &Renderer,
        overlays: &Overlays,
        mut tile: impl FnMut(&TileKey, &mut dyn FnMut(&DecodedTile)),
    ) -> MapFrame {
        let (width, height) = (renderer.width(), renderer.height());
        let z = tile_zoom(vp.zoom, width);
        let grid = geo::tile_grid_size(z);
        let cam = Camera::new(vp, view, width, height, z);
        let center = geo::ll2tile(vp.center.lon, vp.center.lat, z);

        let mut scenes = Vec::new();
        for (tx, ty, place) in visible(&cam, center.x, center.y, grid, tile_meters(vp, z)) {
            let key = TileKey::new(z, tx.rem_euclid(grid), ty);
            let scene = match self.scenes.get(&key) {
                Some(s) => s.clone(),
                None => {
                    let mut built = None;
                    tile(&key, &mut |t| built = Some(Scene::new(t, renderer)));
                    let Some(s) = built else {
                        continue;
                    };
                    let s = Arc::new(s);
                    self.scenes.put(key, s.clone());
                    s
                }
            };
            scenes.push((scene, place));
        }

        let colors = Colors::new(renderer.styler().palette());
        self.layers.reset(width, height);
        self.edges.clear();
        self.heights = z == geo::MAX_TILE_ZOOM;
        self.next_id = 1;
        // The ground ends where the buildings do.
        let end = cam.cy - cam.f * cam.sin_p * (1.0 - 1.0 / cam.far) / cam.cos_p.max(1e-4);
        self.layers.sky = (end.max(0.0) as usize).min(height);

        self.shores.clear();
        for (scene, place) in &scenes {
            self.draw_ground(&cam, scene, *place, &colors);
        }
        let mut shores = std::mem::take(&mut self.shores);
        for &(p, q, color) in &shores {
            self.ground_segment(&cam, p, q, cam.far, color);
        }
        shores.clear();
        self.shores = shores;
        for way in WAYS {
            if vp.zoom < way.min_zoom() {
                continue;
            }
            for (scene, place) in &scenes {
                self.draw_ways(&cam, scene, *place, way, colors.way(way));
            }
        }
        for (scene, place) in &scenes {
            for b in &scene.buildings {
                self.draw_building(&cam, b, *place, &colors);
            }
        }
        for e in &self.edges {
            self.layers.edge(e);
        }
        // Terrain would supply the ground's height here.
        let ground = MarkGround {
            cam: &cam,
            height: &Flat,
            cx: center.x,
            cy: center.y,
            z,
            tile_m: tile_meters(vp, z),
        };
        for line in &overlays.lines {
            ground.line(line, &mut self.layers);
        }

        let (cols, rows) = (width / 2, height / 4);
        let mut cells = self.layers.cells(colors.bg);
        if renderer.labels_visible() {
            let labels = labels::project(&cam, &scenes, vp.zoom);
            labels::place(&labels, &mut cells, cols, rows, colors.bg);
        }
        for mark in &overlays.marks {
            ground.mark(mark, &mut cells, cols, colors.bg);
        }
        MapFrame {
            cells,
            cols: cols as u16,
            rows: rows as u16,
            center: vp.center,
            zoom: vp.zoom,
            view3d: Some(view),
        }
    }

    fn draw_ground(&mut self, cam: &Camera, scene: &Scene, place: Placement, colors: &Colors) {
        for g in &scene.ground {
            if !place.sees(cam, g.bounds, 0.0, cam.far) {
                continue;
            }
            if g.what == Ground::Water {
                for ring in &g.rings {
                    for (i, &a) in ring.iter().enumerate() {
                        let b = ring[(i + 1) % ring.len()];
                        // The tile's cut through a shape its neighbour also has.
                        let out =
                            |k: usize| (a[k] <= 0.0 && b[k] <= 0.0) || (a[k] >= 1.0 && b[k] >= 1.0);
                        if !out(0) && !out(1) {
                            self.shores.push((
                                place.ground(cam, a),
                                place.ground(cam, b),
                                colors.water,
                            ));
                        }
                    }
                }
            }
            let mut n = 0;
            for ring in &g.rings {
                self.clipped.clear();
                clip_near(
                    cam,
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
                        .map(|&[x, y]| cam.screen(x, y, 0.0, cam.depth(y, 0.0))),
                );
                n += 1;
            }
            let (color, dens, id) = match g.what {
                Ground::Green => (colors.green, 0, STIPPLE),
                Ground::Wood => (colors.wood, 0, STIPPLE),
                Ground::Water => (colors.water, 1, 0),
            };
            self.layers.fill(&self.rings[..n], None, color, dens, id);
        }
    }

    fn draw_ways(&mut self, cam: &Camera, scene: &Scene, place: Placement, way: Way, color: u8) {
        let far = match way {
            Way::Path => 0.9,
            Way::Street => 1.4,
            Way::Tertiary => 1.8,
            Way::Primary | Way::Rail | Way::Stream | Way::River => 2.3,
            Way::Motorway => 2.8,
        };
        for w in scene.ways.iter().filter(|w| w.what == way) {
            if !place.sees(cam, w.bounds, 0.0, far) {
                continue;
            }
            for line in &w.rings {
                for pair in line.windows(2) {
                    let (p, q) = (place.ground(cam, pair[0]), place.ground(cam, pair[1]));
                    self.ground_segment(cam, p, q, far, color);
                }
            }
        }
    }

    fn ground_segment(&mut self, cam: &Camera, p: [f32; 2], q: [f32; 2], far: f32, color: u8) {
        let near = cam.dist * NEAR;
        let (dp, dq) = (cam.depth(p[1], 0.0), cam.depth(q[1], 0.0));
        if (dp < near && dq < near) || dp.min(dq) > cam.dist * far {
            return;
        }
        let cut = |a: [f32; 2], b: [f32; 2], da: f32, db: f32| {
            if da >= near {
                return (a, da);
            }
            (cross_near(a, b, da, db, near), near)
        };
        let (a, da) = cut(p, q, dp, dq);
        let (b, db) = cut(q, p, dq, dp);
        self.layers.ground_line(
            cam.screen(a[0], a[1], 0.0, da),
            cam.screen(b[0], b[1], 0.0, db),
            color,
        );
    }

    fn draw_building(&mut self, cam: &Camera, b: &Building, place: Placement, colors: &Colors) {
        if !place.sees(cam, b.bounds, b.top, cam.far) {
            return;
        }
        // A top this close would project mirrored or blow up.
        let near = cam.dist * NEAR_BUILDING;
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
                let (dt, db) = (cam.depth(y, b.top), cam.depth(y, b.base));
                if dt < near {
                    return;
                }
                let top = cam.screen(x, y, b.top, dt);
                let base = cam.screen(x, y, b.base, db);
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
                });
            }
        }
        if x1 < 0.0 || y1 < 0.0 || x0 > cam.w || y0 > cam.h {
            return;
        }

        let [_, cy] = place.ground(cam, [b.bounds.x, b.bounds.y]);
        let depth = cam.depth(cy, 0.0) / cam.dist;
        let fade = ((depth - FADE_FROM) / (FADE_TO - FADE_FROM)).clamp(0.0, 1.0);
        let look = look(b, colors, depth, fade, x1 - x0, rise, self.heights);
        let id = self.next_id;
        self.next_id += 1;
        if look.blank() && depth >= FADE_FROM && (x1 - x0).max(rise) < SPECK {
            let near = self.walls[..n]
                .iter()
                .flatten()
                .map(|c| 1.0 / c.top_depth.min(c.base_depth))
                .fold(0.0, f32::max);
            self.layers.block((x0, y0), (x1, y1), near, look.roof.0, id);
            return;
        }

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
                if faces {
                    let (nx, ny) = normal(p, q);
                    let k = 1.0 / (cam.f * den);
                    let plane = [
                        nx * k,
                        -ny * cam.sin_p * k,
                        (ny * (my * cam.sin_p + cam.f * cam.cos_p) - nx * mx) * k,
                    ];
                    let (color, dens) = look.wall(v.light);
                    let quad = &mut self.rings[0];
                    quad.clear();
                    quad.extend([p.base, q.base, q.top, p.top]);
                    self.layers
                        .fill(&self.rings[..1], Some(plane), color, dens, id);
                }
                if let Some(color) = look.edge {
                    if !v.cut {
                        self.edges.push(Edge {
                            a: (p.top.0, p.top.1, 1.0 / p.top_depth),
                            b: (q.top.0, q.top.1, 1.0 / q.top_depth),
                            color,
                            id,
                        });
                        if faces && look.base {
                            self.edges.push(Edge {
                                a: (p.base.0, p.base.1, 1.0 / p.base_depth),
                                b: (q.base.0, q.base.1, 1.0 / q.base_depth),
                                color,
                                id,
                            });
                        }
                    }
                    let silhouette = faces != facing_prev;
                    let apart = (p.top.0 - last_edge).abs() > CORNER_GAP;
                    if (silhouette || (faces && v.corner && apart)) && look.verticals {
                        last_edge = p.top.0;
                        self.edges.push(Edge {
                            a: (p.top.0, p.top.1, 1.0 / p.top_depth),
                            b: (p.base.0, p.base.1, 1.0 / p.base_depth),
                            color,
                            id,
                        });
                    }
                }
                facing_prev = faces;
            }
        }

        let above = cam.dist * cam.sin_p - b.top;
        if above > 0.0 {
            for (ring, corners) in self.rings.iter_mut().zip(&self.walls[..n]) {
                ring.clear();
                ring.extend(corners.iter().map(|c| c.top));
            }
            let plane = [
                0.0,
                cam.cos_p / (cam.f * above),
                (cam.sin_p - my * cam.cos_p / cam.f) / above,
            ];
            let (color, dens) = look.roof;
            self.layers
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
    use super::scene::{Bounds, Vertex};
    use super::*;
    use crate::geo::LonLat;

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

    fn camera(width: usize, height: usize) -> Camera {
        let vp = Viewport {
            center: LonLat {
                lon: 139.69,
                lat: 35.69,
            },
            zoom: 18.0,
            width,
            height,
            view3d: None,
        };
        let view = View3d {
            heading: 0.0,
            pitch: 12.0,
        };
        Camera::new(&vp, view, width, height, tile_zoom(vp.zoom, width))
    }

    /// Draw the tower `ahead` camera distances past the camera's feet.
    fn draw_tower(width: usize, height: usize, ahead: f32) -> (View3dRenderer, Camera, Building) {
        let cam = camera(width, height);
        let place = Placement {
            east: 0.0,
            north: 0.0,
            scale: 1.0,
        };
        let b = tower(cam.dist * (ahead - cam.cos_p), cam.dist * 2.5);
        let mut r = View3dRenderer::new();
        r.layers.reset(width, height);
        r.heights = true;
        assert!(
            place.sees(&cam, b.bounds, b.top, cam.far),
            "culled before the guard"
        );
        r.draw_building(&cam, &b, place, &Colors::new(&crate::theme::DARK));
        for e in &r.edges {
            r.layers.edge(e);
        }
        (r, cam, b)
    }

    #[test]
    fn a_tower_over_the_camera_is_skipped_not_mirrored() {
        for (width, height) in [(200, 120), (40, 40)] {
            let (r, cam, b) = draw_tower(width, height, 0.5);
            let [_, y] = cam.turn(0.0, -b.bounds.y);
            assert!(
                cam.depth(y, b.top) < cam.dist * NEAR_BUILDING,
                "{width}: the top must reach the near plane"
            );
            assert!(r.edges.is_empty(), "{width}: {} edges", r.edges.len());
            assert!(r.layers.cells(0).iter().all(|c| c.ch == BLANK), "{width}");
        }
    }

    #[test]
    fn the_same_tower_farther_ahead_is_drawn() {
        for (width, height) in [(200, 120), (40, 40)] {
            let (r, _, _) = draw_tower(width, height, 2.0);
            assert!(!r.edges.is_empty(), "{width}");
            for e in &r.edges {
                for v in [e.a.0, e.a.1, e.a.2, e.b.0, e.b.1, e.b.2] {
                    assert!(v.is_finite(), "{width}: {v}");
                }
            }
            assert!(r.layers.cells(0).iter().any(|c| c.ch != BLANK), "{width}");
        }
    }
}
