//! Bird's-eye 3D view. Each tile's geometry is extracted once into a
//! scene; a frame projects the scenes through a perspective camera.

mod camera;
mod cover;
mod fog;
pub(crate) use self::camera::tile_zoom;
#[cfg(test)]
mod golden_tests;
mod labels;
mod layers;
mod lens;
pub use self::lens::{Lens, Relief};
mod look;
mod marks;
mod scene;
pub(crate) mod terrain;

use std::num::NonZeroUsize;
use std::sync::Arc;

use lru::LruCache;

use self::camera::{
    Anchor, CORNERS, Camera, NEAR, NEAR_BUILDING, Placement, SKYLINE_M, clip_near, cross_near,
    sight, tile_meters,
};
use self::layers::{Edge, Haze, Layers, STIPPLE, Segment};
use self::look::{CORNER_GAP, Colors, look};
use self::marks::Ground as MarkGround;
use self::scene::{Bounds, Building, Ground, Scene, Shape, WAYS, Way};
use self::terrain::{Bend, Cover, Grid, Patch};
use super::frame::MapFrame;
use super::overlay::Overlays;
use super::renderer::Renderer;
use crate::geo;
use crate::map::tile::TileKey;
use crate::map::tile::decode::DecodedTile;
use crate::map::{View3d, Viewport};
use crate::theme::palette::mix;

/// Depths, in camera distances, over which building faces thin out.
const FADE_FROM: f32 = 1.0;
const FADE_TO: f32 = 2.6;
/// Dots across under which a building past `FADE_FROM` that shows no
/// edge or dither is drawn as a box: it only hides what is behind it.
const SPECK: f32 = 4.0;
const KEPT_SCENES: usize = 64;
/// Most bytes of terrain grids kept, about 1500 grids: a full turn sees
/// up to about 560 (Kawasaki at zoom 16), which then are each built once.
const KEPT_GRID_BYTES: usize = 8 << 20;
/// Highest and lowest the terrain may stand from the pivot, in metres,
/// while choosing the tiles in sight.
const RELIEF_REACH: f32 = 4500.0;
/// Nearest the near tiles may end when too many are in sight, in camera
/// distances: looking straight down, all the ground is at one depth.
const MIN_SEAM: f32 = 1.5;
/// How far the far terrain reaches from the camera, in metres.
pub(super) const HORIZON_M: f32 = 150_000.0;
/// Most vector tiles the far ground reads its water and roads from in a
/// frame.
const FAR_COVERS: usize = 24;
/// Buildings of the mid band: only those taller than this, in metres,
/// the ones that show edges past the near ones; left out from this much
/// fog on, thinning out over the last `MID_FADE` of it; at most this
/// many a frame.
const MID_TOP: f32 = 35.0;
const MID_BUILDING_FOG: f32 = 0.4;
const MID_FADE: f32 = 0.5;
const MID_BUILDINGS: usize = 400;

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
/// out, or for the mid band's roads starts to thin out.
fn way_end(way: Way) -> f32 {
    match way {
        Way::Path => 0.9,
        Way::Street => 1.4,
        Way::Tertiary => 1.8,
        Way::Primary | Way::Rail | Way::Stream | Way::River => 2.3,
        Way::Motorway => 2.8,
    }
}

/// The roads the mid band carries on past their end in the near tiles,
/// in paint order: tertiary ones, then secondary ones (drawn as primary
/// ones when not major).
const MID_WAYS: [Way; 2] = [Way::Tertiary, Way::Primary];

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

/// What the far ground reads from a low-zoom vector tile.
struct FarCover {
    water: Cover,
    roads: Vec<Shape<Way>>,
}

/// A building corner projected at its top and its base.
struct Corner {
    ground: [f32; 2],
    top: (f32, f32),
    top_depth: f32,
    base: (f32, f32),
    base_depth: f32,
}

/// A far terrain tile in one frame, and where it lies on the low-zoom
/// tile its roads come from.
struct FarTile<'a> {
    place: Placement,
    grid: &'a Grid,
    /// Where the tile lies on the low-zoom tile, in its units.
    off: [f32; 2],
    scale: f32,
    pivot: f32,
    bend: Bend,
}

/// A mid tile in one frame, with its terrain and its scene.
struct MidTile {
    place: Placement,
    grid: Arc<Grid>,
    scene: Arc<Scene>,
}

/// The terrain under one tile in one frame.
#[derive(Clone, Copy)]
struct Lift<'a> {
    grid: Option<&'a Grid>,
    pivot: f32,
}

impl FarTile<'_> {
    /// Depth where the tile comes nearest, allowing for its highest ground.
    fn nearest(&self, cam: &Camera) -> f32 {
        let rise = (self.grid.hi - self.pivot).max(0.0) * cam.sin_p;
        CORNERS
            .map(|c| cam.depth(self.place.ground(cam, c)[1], 0.0) - rise)
            .into_iter()
            .fold(f32::MAX, f32::min)
    }
}

impl Lift<'_> {
    fn z(&self, p: [f32; 2]) -> f32 {
        terrain::lift(self.grid, self.pivot, p)
    }
}

/// Hands out the terrain grid of a tile, or `None` while it is on its way.
pub(crate) type GridSource<'a> = &'a mut dyn FnMut(&TileKey) -> Option<Grid>;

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
    shores: Vec<([f32; 3], [f32; 3], u8)>,
    grids: LruCache<TileKey, Arc<Grid>>,
    grid_bytes: usize,
    covers: LruCache<TileKey, Arc<Cover>>,
    /// Water and roads of the far ground, by the low-zoom tile they
    /// come from.
    far_covers: LruCache<TileKey, Arc<FarCover>>,
    /// Major roads past the near ones, drawn once the near ones are.
    far_roads: Vec<Segment>,
    /// The mid band's roads by `MID_WAYS`, drawn before the major ones.
    mid_roads: [Vec<Segment>; 2],
    /// Whether major roads carry on past the near ones this frame.
    carry: bool,
    /// Elevation the camera turns around, kept while the grids near the
    /// center are on their way.
    pivot: f32,
    pts: Vec<Option<(f32, f32, f32)>>,
}

impl Default for View3dRenderer {
    fn default() -> Self {
        Self::new()
    }
}

impl View3dRenderer {
    pub fn new() -> Self {
        let kept = NonZeroUsize::new(KEPT_SCENES).expect("nonzero");
        View3dRenderer {
            scenes: LruCache::new(kept),
            layers: Layers::default(),
            edges: Vec::new(),
            heights: false,
            next_id: 1,
            clipped: Vec::new(),
            rings: Vec::new(),
            walls: Vec::new(),
            shores: Vec::new(),
            grids: LruCache::unbounded(),
            grid_bytes: 0,
            covers: LruCache::new(kept),
            far_covers: LruCache::new(NonZeroUsize::new(FAR_COVERS * 2).expect("nonzero")),
            far_roads: Vec::new(),
            mid_roads: Default::default(),
            carry: false,
            pivot: 0.0,
            pts: Vec::new(),
        }
    }

    /// Drop the extracted scenes, which carry theme colors and leave out
    /// hidden layers.
    pub fn forget(&mut self) {
        self.scenes.clear();
        self.covers.clear();
        self.far_covers.clear();
    }

    #[cfg(test)]
    pub(crate) fn kept_scenes(&self) -> usize {
        self.scenes.len()
    }

    fn grid(&mut self, key: &TileKey, source: &mut GridSource<'_>) -> Option<Arc<Grid>> {
        if let Some(g) = self.grids.get(key) {
            return Some(g.clone());
        }
        let g = Arc::new(source(key)?);
        self.grid_bytes += g.bytes();
        self.grids.put(key.clone(), g.clone());
        while self.grid_bytes > KEPT_GRID_BYTES {
            let Some((_, old)) = self.grids.pop_lru() else {
                break;
            };
            self.grid_bytes -= old.bytes();
        }
        Some(g)
    }

    /// `tile` hands the decoded tile for a key to its callback, or
    /// requests the tile and returns without calling it; its flag says
    /// whether the tile is wanted now, else it may come later without
    /// holding up the frame. With `terrain`,
    /// the ground stands at its elevation; without, it is flat. Plugin
    /// `overlays` are drawn in front of the map.
    pub(crate) fn draw(
        &mut self,
        vp: &Viewport,
        view: View3d,
        renderer: &Renderer,
        overlays: &Overlays,
        mut tile: impl FnMut(&TileKey, bool, &mut dyn FnMut(&DecodedTile)),
        mut terrain: Option<GridSource<'_>>,
    ) -> MapFrame {
        let (width, height) = (renderer.width(), renderer.height());
        let z = tile_zoom(vp.zoom, width);
        let grid = geo::tile_grid_size(z);
        let mut cam = Camera::new(vp, view, width, height, z);
        let center = geo::ll2tile(vp.center.lon, vp.center.lat, z);
        if let Some(source) = terrain.as_mut() {
            if let Some(p) = terrain::pivot((center.x, center.y), |tx, ty| {
                (0..grid).contains(&ty).then_some(())?;
                self.grid(&TileKey::new(z, tx.rem_euclid(grid), ty), source)
            }) {
                self.pivot = p;
            }
            (cam.zlo, cam.zhi) = (-RELIEF_REACH, RELIEF_REACH);
        }

        let mut scenes = Vec::new();
        let mut grids = Vec::new();
        let mut ground = Vec::new();
        let tiles = sight(
            &cam,
            center.x,
            center.y,
            z,
            tile_meters(vp, z),
            terrain.is_some().then_some(HORIZON_M),
        );
        if let Some(seam) = tiles.seam {
            cam.far = cam.far.min((seam / cam.dist).max(MIN_SEAM));
        }
        let (near, tiles, mids) = (tiles.near, tiles.far, tiles.mid);
        // Ask for the near tiles together, so they load in parallel
        // while the far ground is built; each is waited for below.
        for (tx, ty, _) in &near {
            let key = TileKey::new(z, tx.rem_euclid(grid), *ty);
            if !self.scenes.contains(&key) {
                tile(&key, false, &mut |_| {});
            }
        }
        let mut relief = Relief::new(width, height, cam.far, self.pivot);
        let mut far = Vec::new();
        if let Some(source) = terrain.as_mut() {
            let mut asked = Vec::new();
            for (key, place, _) in &tiles {
                if let Some(g) = self.grid(key, source) {
                    relief.add_far(key, &g);
                    let on = terrain::cover_key(key);
                    if !asked.contains(&on) && asked.len() < FAR_COVERS {
                        asked.push(on.clone());
                    }
                    let cover = if asked.contains(&on) {
                        self.far_cover(&on, renderer, &mut tile)
                    } else {
                        None
                    };
                    far.push((*place, g, cover.map(|c| (c, key.clone(), on))));
                }
            }
            log::debug!("far terrain: {} tiles, {} drawn", tiles.len(), far.len());
        }
        for (tx, ty, place) in near {
            let key = TileKey::new(z, tx.rem_euclid(grid), ty);
            let g = terrain.as_mut().and_then(|source| self.grid(&key, source));
            if let Some(g) = &g {
                relief.add(&key, g);
            }
            let scene = self.scene(&key, true, renderer, &mut tile);
            if terrain.is_some() {
                let cover = scene.as_ref().map(|s| match self.covers.get(&key) {
                    Some(c) => c.clone(),
                    None => {
                        let c = Arc::new(Cover::new(s));
                        self.covers.put(key.clone(), c.clone());
                        c
                    }
                });
                ground.push((place, g.clone(), cover));
            }
            if let Some(scene) = scene {
                scenes.push((scene, place));
                grids.push(g);
            }
        }
        // The ground past the near tiles drops with the earth's curve.
        let curve = Bend {
            back: cam.dist * cam.cos_p,
            from: cam.dist * cam.far,
        };
        let mut mid = Vec::new();
        if let Some(source) = terrain.as_mut() {
            for (key, place) in mids {
                let Some(g) = self.grid(&key, source) else {
                    continue;
                };
                // Its ground and what stands on it, as the grid has it now,
                // so tiles only the relief allowed for may be in sight cost nothing.
                let drop = CORNERS
                    .map(|c| {
                        let [x, y] = place.ground(&cam, c);
                        curve.drop(x, y)
                    })
                    .into_iter()
                    .fold(0.0, f32::max);
                let lo = g.lo - self.pivot - drop;
                if !place.shows(&cam, lo, g.hi - self.pivot + SKYLINE_M) {
                    continue;
                }
                if let Some(scene) = self.scene(&key, false, renderer, &mut tile) {
                    mid.push(MidTile {
                        place,
                        grid: g,
                        scene,
                    });
                }
            }
            log::debug!("mid band: {} tiles drawn", mid.len());
        }

        let colors = Colors::new(renderer.styler().palette());
        self.layers.reset(width, height);
        self.edges.clear();
        self.heights = z == geo::MAX_TILE_ZOOM;
        self.next_id = 1;
        let on = terrain.is_some();
        let pivot = self.pivot;
        let mut haze = None;
        let mut bend = None;
        let lift = |i: usize| {
            on.then(|| Lift {
                grid: grids[i].as_deref(),
                pivot,
            })
        };
        if on {
            let (mut lo, mut hi) = (f32::MAX, f32::MIN);
            for g in ground.iter().filter_map(|(_, g, _)| g.as_ref()) {
                (lo, hi) = (lo.min(g.lo), hi.max(g.hi));
            }
            let (lo, hi) = if lo <= hi { (lo, hi) } else { (pivot, pivot) };
            (cam.zlo, cam.zhi) = ((lo - pivot).min(0.0), (hi - pivot).max(0.0));
            let mut pts = std::mem::take(&mut self.pts);
            for (place, g, cover) in &ground {
                terrain::mesh(
                    &cam,
                    *place,
                    g.as_deref(),
                    pivot,
                    cover.as_deref().map(Patch::whole),
                    &mut self.layers,
                    &mut pts,
                    None,
                );
            }
            let seam = cam.dist * cam.far;
            bend = Some(curve);
            for (place, g, cover) in &far {
                terrain::mesh(
                    &cam,
                    *place,
                    Some(&**g),
                    pivot,
                    cover
                        .as_ref()
                        .map(|(c, key, on)| Patch::of(&c.water, key, on)),
                    &mut self.layers,
                    &mut pts,
                    Some(curve),
                );
            }
            self.pts = pts;
            let far = (!far.is_empty()).then_some(terrain::Far {
                seam: 1.0 / seam,
                horizon: 1.0 / HORIZON_M,
            });
            // The sea's horizon from the camera's height over it.
            let eye = pivot.max(0.0) + cam.dist * cam.sin_p;
            let horizon = terrain::horizon(eye).min(HORIZON_M);
            haze = far.map(|f| {
                (
                    f,
                    terrain::Fog {
                        start: seam,
                        end: horizon,
                    },
                    horizon,
                )
            });
            let tc = terrain::Colors::new(renderer.styler().palette());
            let ways = scenes.iter().map(|(s, _)| s.ways.len()).sum::<usize>() as f32
                / scenes.len().max(1) as f32;
            let quiet = terrain::quiet(hi - lo, cam.dist, ways);
            log::debug!(
                "terrain: relief {:.0} m, camera {:.0} m, ways/tile {ways:.0}, quiet {quiet:.2}",
                hi - lo,
                cam.dist
            );
            self.layers.shade_dots(&tc, quiet, far);
            let near = terrain::ridges(quiet);
            if near.is_some() || far.is_some() {
                let far = far.map(|f| (f, terrain::FAR_RIDGES));
                self.layers.silhouettes(tc.ridge, near, far);
            }
            self.layers.stipple_cover(colors.green, colors.wood);
        } else {
            // The ground ends where the buildings do.
            let end = cam.cy - cam.f * cam.sin_p * (1.0 - 1.0 / cam.far) / cam.cos_p.max(1e-4);
            self.layers.sky = (end.max(0.0) as usize).min(height);
        }

        self.shores.clear();
        for (i, (scene, place)) in scenes.iter().enumerate() {
            self.draw_ground(&cam, scene, *place, lift(i), &colors);
        }
        let mut shores = std::mem::take(&mut self.shores);
        for &(p, q, color) in &shores {
            if on {
                terrain::segment(&cam, &mut self.layers, p, q, cam.far, color);
            } else {
                self.ground_segment(&cam, [p[0], p[1]], [q[0], q[1]], cam.far, color);
            }
        }
        shores.clear();
        self.shores = shores;
        let fog = haze.map(|(_, fog, _)| fog);
        if let Some((far, fog, horizon)) = haze {
            let p = renderer.styler().palette();
            let haze = Haze {
                water: colors.water,
                land: p.terrain_low,
                sky: p.sky,
            };
            self.layers.far_ground(far, fog, &haze);
            self.layers
                .horizon(horizon * terrain::HORIZON_SHARE, fog, &haze);
        }
        self.far_roads.clear();
        self.mid_roads.iter_mut().for_each(Vec::clear);
        self.carry = fog.is_some();
        for way in WAYS {
            if vp.zoom < way.min_zoom() {
                continue;
            }
            for (i, (scene, place)) in scenes.iter().enumerate() {
                self.draw_ways(&cam, scene, *place, lift(i), way, colors.way(way));
            }
        }
        if let (Some(fog), Some(bend)) = (fog, bend) {
            for (place, g, cover) in &far {
                if let Some((c, key, on)) = cover {
                    let Patch { off, scale, .. } = Patch::of(&c.water, key, on);
                    let tile = FarTile {
                        place: *place,
                        grid: g,
                        off,
                        scale,
                        pivot,
                        bend,
                    };
                    self.far_ways(&cam, &tile, &c.roads, vp.zoom, &colors, fog);
                }
            }
            for m in &mid {
                let tile = FarTile {
                    place: m.place,
                    grid: &m.grid,
                    off: [0.0, 0.0],
                    scale: 1.0,
                    pivot,
                    bend,
                };
                self.mid_ways(&cam, &tile, &m.scene, vp.zoom, &colors, fog);
            }
            let sky = renderer.styler().palette().sky;
            for (way, roads) in MID_WAYS.iter().zip(&self.mid_roads) {
                let from = terrain::Fog {
                    start: cam.dist * way_end(*way),
                    ..fog
                };
                self.layers.far_roads(roads, from, sky, 1.0);
            }
            let roads = std::mem::take(&mut self.far_roads);
            self.layers.far_roads(&roads, fog, sky, layers::ROAD_FADE);
            self.far_roads = roads;
        }
        for (i, (scene, place)) in scenes.iter().enumerate() {
            let lift = lift(i);
            for b in &scene.buildings {
                let base = lift.map_or(0.0, |l| l.z([b.bounds.x, b.bounds.y]));
                self.draw_building(&cam, b, *place, &colors, base, None);
            }
        }
        // Only z14 tiles know how tall buildings are.
        if let (Some(fog), Some(bend)) = (fog, bend)
            && self.heights
        {
            let sky = renderer.styler().palette().sky;
            let mut left = MID_BUILDINGS;
            for m in &mid {
                for (i, b) in m.scene.buildings.iter().enumerate() {
                    if b.top <= MID_TOP {
                        continue;
                    }
                    let [x, y] = [b.bounds.x, b.bounds.y];
                    let [gx, gy] = m.place.ground(&cam, [x, y]);
                    let t = fog.at(cam.depth(gy, 0.0).max(1.0));
                    let keep = (MID_BUILDING_FOG - t) / (MID_BUILDING_FOG * MID_FADE);
                    // Thinned in a fixed scatter, so a building does not flicker.
                    if (i as f32 * 0.618_034).fract() >= keep {
                        continue;
                    }
                    if left == 0 {
                        break;
                    }
                    left -= 1;
                    let base = m.grid.at([x, y]) - pivot - bend.drop(gx, gy);
                    let tint = terrain::Fog::tint(t);
                    self.draw_building(
                        &cam,
                        b,
                        m.place,
                        &colors,
                        base,
                        Some(&|c| mix(c, sky, tint)),
                    );
                }
            }
            log::debug!("mid band: {} buildings", MID_BUILDINGS - left);
        }
        for e in &self.edges {
            self.layers.edge(e);
        }
        let ground = MarkGround {
            cam: &cam,
            relief: &relief,
            at: Anchor {
                cx: center.x,
                cy: center.y,
                z,
                tile_m: tile_meters(vp, z),
            },
        };
        for line in &overlays.lines {
            ground.line(line, &mut self.layers);
        }

        let (cols, rows) = (width / 2, height / 4);
        let mut cells = self.layers.cells(colors.bg);
        if renderer.labels_visible() {
            let z = |i: usize, p: [f32; 2]| lift(i).map_or(0.0, |l| l.z(p));
            let labels = labels::project(&cam, &scenes, vp.zoom, &z);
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
            heading: view.heading,
            view3d: Some(view),
            relief: Some(Arc::new(relief)),
            credits: None,
        }
    }

    /// The scene of tile `key`, built once and kept; `now` as `draw`'s
    /// `tile` takes it.
    fn scene(
        &mut self,
        key: &TileKey,
        now: bool,
        renderer: &Renderer,
        tile: &mut impl FnMut(&TileKey, bool, &mut dyn FnMut(&DecodedTile)),
    ) -> Option<Arc<Scene>> {
        if let Some(s) = self.scenes.get(key) {
            return Some(s.clone());
        }
        let mut built = None;
        tile(key, now, &mut |t| built = Some(Scene::new(t, renderer)));
        let s = Arc::new(built?);
        self.scenes.put(key.clone(), s.clone());
        Some(s)
    }

    /// The water and roads of the far ground from the low-zoom tile
    /// `key`, asked for without holding up the frame.
    fn far_cover(
        &mut self,
        key: &TileKey,
        renderer: &Renderer,
        tile: &mut impl FnMut(&TileKey, bool, &mut dyn FnMut(&DecodedTile)),
    ) -> Option<Arc<FarCover>> {
        if let Some(c) = self.far_covers.get(key) {
            return Some(c.clone());
        }
        let mut built = None;
        tile(key, false, &mut |t| {
            built = Some(Arc::new(FarCover {
                water: Cover::water(t, renderer),
                roads: scene::major_roads(t, renderer),
            }))
        });
        let c = built?;
        self.far_covers.put(key.clone(), c.clone());
        Some(c)
    }

    fn draw_ground(
        &mut self,
        cam: &Camera,
        scene: &Scene,
        place: Placement,
        lift: Option<Lift<'_>>,
        colors: &Colors,
    ) {
        for g in &scene.ground {
            // On terrain, parks and woods come with the mesh.
            if lift.is_some() && g.what != Ground::Water {
                continue;
            }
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
                        if out(0) || out(1) {
                            continue;
                        }
                        let Some(lift) = lift else {
                            let ([px, py], [qx, qy]) = (place.ground(cam, a), place.ground(cam, b));
                            self.shores
                                .push(([px, py, 0.0], [qx, qy, 0.0], colors.water));
                            continue;
                        };
                        let at = |t: f32| {
                            let p = [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t];
                            let [x, y] = place.ground(cam, p);
                            [x, y, lift.z(p)]
                        };
                        let k = terrain::pieces(a, b);
                        for s in 0..k {
                            let (t0, t1) = (s as f32 / k as f32, (s + 1) as f32 / k as f32);
                            self.shores.push((at(t0), at(t1), colors.water));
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
                    sum += lift.z(p);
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
            let above = cam.dist * cam.sin_p - z0;
            if above > 0.0 {
                let plane = [
                    0.0,
                    cam.cos_p / (cam.f * above),
                    (cam.sin_p - cam.cy * cam.cos_p / cam.f) / above,
                ];
                self.layers
                    .fill_on_terrain(&self.rings[..n], plane, color, dens);
            }
        }
    }

    fn draw_ways(
        &mut self,
        cam: &Camera,
        scene: &Scene,
        place: Placement,
        lift: Option<Lift<'_>>,
        way: Way,
        color: u8,
    ) {
        let far = way_end(way);
        let mid = MID_WAYS.iter().position(|&m| m == way);
        for w in scene.ways.iter().filter(|w| w.what.way == way) {
            // Under the fog, major roads carry on to where the far ones
            // take over, and the mid band's ones thin out into it.
            let cut = if w.what.major {
                Some((road_fog(way), None))
            } else {
                mid.map(|k| (mid_fog(way), Some(k)))
            };
            let cut = cut.filter(|_| self.carry && lift.is_some());
            let on = cut.is_some();
            if !place.sees(cam, w.bounds, 0.0, if on { f32::MAX } else { far }) {
                continue;
            }
            for line in &w.rings {
                for pair in line.windows(2) {
                    let (a, b) = (pair[0], pair[1]);
                    let Some(lift) = lift else {
                        let (p, q) = (place.ground(cam, a), place.ground(cam, b));
                        self.ground_segment(cam, p, q, far, color);
                        continue;
                    };
                    // Cut to the grid, so the way follows the slope.
                    let at = |t: f32| {
                        let p = [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t];
                        let [x, y] = place.ground(cam, p);
                        [x, y, lift.z(p)]
                    };
                    let k = terrain::pieces(a, b);
                    for s in 0..k {
                        let (p, q) = (at(s as f32 / k as f32), at((s + 1) as f32 / k as f32));
                        let beyond =
                            cam.depth(p[1], p[2]).min(cam.depth(q[1], q[2])) > cam.dist * far;
                        if !(on && beyond) {
                            terrain::segment(cam, &mut self.layers, p, q, far, color);
                        } else if let (Some((cut, k)), Some((a, b))) =
                            (cut, terrain::clip(cam, p, q))
                        {
                            self.roads(k).push((a, b, color, cut));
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
        tile: &FarTile<'_>,
        roads: &[Shape<Way>],
        zoom: f64,
        colors: &Colors,
        fog: terrain::Fog,
    ) {
        let thick = fog.at(tile.nearest(cam).max(1.0));
        for r in roads
            .iter()
            .filter(|r| zoom >= r.what.min_zoom() && thick < road_fog(r.what))
        {
            let color = colors.way(r.what);
            let cut = road_fog(r.what);
            self.far_line(cam, tile, r.bounds, &r.rings, color, (cut, None));
        }
    }

    /// Queue the secondary and tertiary roads of a mid tile's scene that
    /// lie on it, as `far_ways` does the major ones.
    fn mid_ways(
        &mut self,
        cam: &Camera,
        tile: &FarTile<'_>,
        scene: &Scene,
        zoom: f64,
        colors: &Colors,
        fog: terrain::Fog,
    ) {
        let nearest = tile.nearest(cam).max(1.0);
        for w in scene.ways.iter().filter(|w| !w.what.major) {
            let way = w.what.way;
            let Some(k) = MID_WAYS.iter().position(|&m| m == way) else {
                continue;
            };
            let from = terrain::Fog {
                start: cam.dist * way_end(way),
                ..fog
            };
            let cut = mid_fog(way);
            if zoom >= way.min_zoom() && from.at(nearest) < cut {
                self.far_line(
                    cam,
                    tile,
                    w.bounds,
                    &w.rings,
                    colors.way(way),
                    (cut, Some(k)),
                );
            }
        }
    }

    /// Queue the part of a line (in the low-zoom tile's units) that lies
    /// on the far tile `tile`, on its terrain and the earth's curve.
    fn far_line(
        &mut self,
        cam: &Camera,
        tile: &FarTile<'_>,
        b: Bounds,
        rings: &[Vec<[f32; 2]>],
        color: u8,
        (cut, mid): (f32, Option<usize>),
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
                let at = |t: f32| {
                    let p = [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t];
                    let [x, y] = tile.place.ground(cam, p);
                    [x, y, tile.grid.at(p) - tile.pivot - tile.bend.drop(x, y)]
                };
                let k = terrain::pieces(a, b);
                for s in 0..k {
                    let (p, q) = (at(s as f32 / k as f32), at((s + 1) as f32 / k as f32));
                    if let Some((p, q)) = terrain::clip(cam, p, q) {
                        self.roads(mid).push((p, q, color, cut));
                    }
                }
            }
        }
    }

    /// Where a road past the near ones goes: the mid band's `k`th, or
    /// with `None` the major ones.
    fn roads(&mut self, k: Option<usize>) -> &mut Vec<Segment> {
        match k {
            Some(k) => &mut self.mid_roads[k],
            None => &mut self.far_roads,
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

    fn draw_building(
        &mut self,
        cam: &Camera,
        b: &Building,
        place: Placement,
        colors: &Colors,
        lz: f32,
        haze: Option<&dyn Fn(u8) -> u8>,
    ) {
        let (b_top, b_base) = (b.top + lz, b.base + lz);
        let far = if haze.is_some() { f32::MAX } else { cam.far };
        if !place.sees(cam, b.bounds, b.top, far) {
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
                let (dt, db) = (cam.depth(y, b_top), cam.depth(y, b_base));
                if dt < near {
                    return;
                }
                let top = cam.screen(x, y, b_top, dt);
                let base = cam.screen(x, y, b_base, db);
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
        let fade = match haze {
            // The fog pales them instead.
            Some(_) => 0.5,
            None => ((depth - FADE_FROM) / (FADE_TO - FADE_FROM)).clamp(0.0, 1.0),
        };
        let mut look = look(b, colors, depth, fade, x1 - x0, rise, self.heights);
        if let Some(haze) = haze {
            look = look.tinted(haze);
        }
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

        let above = cam.dist * cam.sin_p - b_top;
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
    use super::scene::Vertex;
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
            heading: 0.0,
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
        r.draw_building(
            &cam,
            &b,
            place,
            &Colors::new(&crate::theme::DARK),
            0.0,
            None,
        );
        for e in &r.edges {
            r.layers.edge(e);
        }
        (r, cam, b)
    }

    #[test]
    fn the_grid_cache_holds_a_full_turn_within_its_bytes() {
        let mut r = View3dRenderer::new();
        let built = std::cell::Cell::new(0);
        let ask = |keys: std::ops::Range<i32>, r: &mut View3dRenderer| {
            let mut source = |_: &TileKey| {
                built.set(built.get() + 1);
                Some(Grid::from_fn(|_| 0.0))
            };
            let mut source: GridSource<'_> = &mut source;
            for x in keys {
                r.grid(&TileKey::new(14, x, 0), &mut source);
            }
        };
        ask(0..600, &mut r);
        ask(0..600, &mut r);
        assert_eq!(built.get(), 600);
        ask(600..3000, &mut r);
        assert!(r.grid_bytes <= KEPT_GRID_BYTES);
        assert_eq!(
            r.grid_bytes,
            r.grids.iter().map(|(_, g)| g.bytes()).sum::<usize>()
        );
    }

    #[test]
    fn mid_roads_thin_out_from_their_near_end() {
        // Looking along the ground, the near range ends soonest.
        let cam = camera(200, 120);
        let seam = cam.dist * cam.far;
        let fog = |way| terrain::Fog {
            start: cam.dist * way_end(way),
            end: HORIZON_M,
        };
        for way in MID_WAYS {
            assert!(way_end(way) < cam.far, "{way:?}");
            assert!(fog(way).at(seam) > 0.0, "{way:?}");
        }
        assert!(fog(Way::Tertiary).at(seam * 1.05) >= mid_fog(Way::Tertiary));
        let secondary = fog(Way::Primary);
        assert!(secondary.at(seam * camera::MID_REACH) < mid_fog(Way::Primary));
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
