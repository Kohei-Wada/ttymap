//! Bird's-eye 3D view. Each tile's geometry is extracted once into a
//! scene; a frame projects the scenes through a perspective camera.

mod buildings;
mod camera;
mod cover;
mod fog;
pub(crate) use self::camera::tile_zoom;
#[cfg(test)]
mod golden_tests;
mod ground;
mod labels;
mod layers;
mod lens;
pub use self::lens::{Eye, Lens, Relief};
mod look;
mod marks;
mod pack;
mod roads;
mod scene;
mod terrain;

use crate::theme::Color;
use std::num::NonZeroUsize;
use std::sync::Arc;

use lru::LruCache;

use self::buildings::Corner;
use self::camera::{Anchor, CORNERS, Camera, Placement, SKYLINE_M, sight, tile_meters};
use self::cover::{Cover, Patch};
use self::fog::{Bend, Far, Fog};
use self::layers::{Edge, Layers, Segment};
use self::look::Colors;
use self::marks::Ground as MarkGround;
use self::scene::{Scene, Shape, Way};
use self::terrain::TileGround;
use super::frame::MapFrame;
use super::objects::Objects;
use super::overlay::Overlays;
use super::renderer::Renderer;
use crate::geo;
use crate::map::terrain::grid::Grid;
use crate::map::tile::TileKey;
use crate::map::tile::decode::DecodedTile;
use crate::map::{View3d, Viewport};
use crate::theme::ColorPalette;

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
/// Least distance the far terrain reaches from the camera, in metres:
/// farther than the sea's horizon from a low eye, for the mountains
/// beyond it.
pub(super) const HORIZON_M: f32 = 150_000.0;
/// Most vector tiles the far ground reads its water and roads from in a
/// frame.
const FAR_COVERS: usize = 24;
/// What the far ground reads from a low-zoom vector tile.
struct FarCover {
    water: Cover,
    roads: Vec<Shape<Way>>,
}

/// A near tile's ground on terrain: its grid and land cover, once in.
struct NearGround {
    place: Placement,
    grid: Option<Arc<Grid>>,
    cover: Option<Arc<Cover>>,
}

/// A far terrain tile in one frame, with the water and roads of the
/// low-zoom tile that covers it: that tile's cover, the far tile's key
/// and the low-zoom tile's.
struct FarTile {
    place: Placement,
    grid: Arc<Grid>,
    cover: Option<(Arc<FarCover>, TileKey, TileKey)>,
}

/// A mid tile in one frame, with its terrain and its scene.
struct MidTile {
    place: Placement,
    grid: Arc<Grid>,
    scene: Arc<Scene>,
}

/// The tiles a frame draws, band by band, with what each carries.
struct Bands {
    /// The near tiles with a scene, and the grid under each on terrain.
    scenes: Vec<(Arc<Scene>, Placement)>,
    grids: Vec<Option<Arc<Grid>>>,
    /// The ground of every near tile on terrain.
    ground: Vec<NearGround>,
    far: Vec<FarTile>,
    mid: Vec<MidTile>,
    /// Whether the ground stands at its elevation.
    terrain: bool,
    pivot: f32,
    /// How the ground past the near tiles drops with the earth's curve.
    curve: Bend,
}

impl Bands {
    /// The ground under the `i`th near scene, on terrain.
    fn lift(&self, i: usize) -> Option<TileGround<'_>> {
        self.terrain.then(|| TileGround {
            grid: self.grids[i].as_deref(),
            pivot: self.pivot,
            bend: None,
        })
    }

    /// The ground of a mid or far tile.
    fn band<'a>(&self, grid: &'a Grid) -> TileGround<'a> {
        TileGround {
            grid: Some(grid),
            pivot: self.pivot,
            bend: Some(self.curve),
        }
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
    shores: Vec<([f32; 3], [f32; 3], Color)>,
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
    /// `overlays` are drawn in front of the map, over the `objects`'
    /// marks, and the `objects`' models behind nearer terrain and
    /// buildings.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn draw(
        &mut self,
        vp: &Viewport,
        view: View3d,
        renderer: &Renderer,
        overlays: &Overlays,
        objects: &Objects,
        mut tile: impl FnMut(&TileKey, bool, &mut dyn FnMut(&DecodedTile)),
        mut terrain: Option<GridSource<'_>>,
    ) -> MapFrame {
        let (width, height) = (renderer.width(), renderer.height());
        let mut z = tile_zoom(vp.zoom, width);
        let mut cam = Camera::new(vp, view, width, height, z);
        let mut zoom = vp.zoom;
        if let Some(source) = terrain.as_mut() {
            let center = geo::ll2tile(vp.center.lon, vp.center.lat, z);
            let grid = geo::tile_grid_size(z);
            if let Some(p) = terrain::pivot((center.x, center.y), |tx, ty| {
                (0..grid).contains(&ty).then_some(())?;
                self.grid(&TileKey::new(z, tx.rem_euclid(grid), ty), source)
            }) {
                self.pivot = p;
            }
            if let Some(alt) = view.alt {
                cam.stand_over(alt as f32 - self.pivot);
                zoom = cam.ground_zoom(vp.zoom);
                z = tile_zoom(zoom, width);
            }
        }
        let center = geo::ll2tile(vp.center.lon, vp.center.lat, z);
        let at = Anchor {
            cx: center.x,
            cy: center.y,
            z,
            tile_m: tile_meters(vp, z),
        };
        let (bands, relief) =
            self.gather(at, view.alt, &mut cam, renderer, &mut tile, &mut terrain);

        let palette = renderer.styler().palette();
        let colors = Colors::new(palette);
        self.layers.reset(width, height);
        self.edges.clear();
        self.heights = z == geo::MAX_TILE_ZOOM;
        self.next_id = 1;
        let haze = self.draw_terrain(&mut cam, &bands, &colors, palette);
        self.draw_ground(&cam, &bands, &colors, haze, palette);
        let fog = haze.map(|(_, fog, _)| fog);
        self.draw_roads(&cam, &bands, zoom, &colors, fog, palette.sky);
        self.draw_buildings(&cam, &bands, &colors, fog, palette.sky);
        for e in &self.edges {
            self.layers.edge(e);
        }
        let ground = MarkGround {
            cam: &cam,
            relief: &relief,
            at,
        };
        for model in objects.models() {
            ground.model(model, &mut self.layers);
        }
        for line in &overlays.lines {
            ground.line(line, &mut self.layers);
        }

        let (cols, rows) = (width / 2, height / 4);
        let mut cells = pack::cells(&self.layers.dots(), colors.bg);
        let mut placed = Vec::new();
        if renderer.labels_visible() {
            let z = |i: usize, p: [f32; 2]| bands.lift(i).map_or(0.0, |g| g.lift(p));
            let labels = labels::project(&cam, &bands.scenes, zoom, &z);
            placed = labels::place(&labels, &at, &mut cells, cols, rows, colors.bg);
        }
        for mark in objects.marks().chain(&overlays.marks) {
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
            labels: placed,
            missing: 0,
        }
    }

    /// The tiles in sight of `cam` around `at`, band by band, with their
    /// scenes, grids and land cover, and the relief under them. With
    /// `terrain`, sets how high the ground may stand; the near range
    /// ends sooner when too many tiles are in sight.
    fn gather(
        &mut self,
        at: Anchor,
        alt: Option<f64>,
        cam: &mut Camera,
        renderer: &Renderer,
        tile: &mut impl FnMut(&TileKey, bool, &mut dyn FnMut(&DecodedTile)),
        terrain: &mut Option<GridSource<'_>>,
    ) -> (Bands, Relief) {
        let z = at.z;
        let grid = geo::tile_grid_size(z);
        let mut lift = 0.0;
        let mut pivot = self.pivot;
        if let Some(source) = terrain.as_mut() {
            pivot = alt.map_or(self.pivot, |a| a as f32);
            let ground = self.pivot - pivot;
            (cam.zlo, cam.zhi) = (ground - RELIEF_REACH, ground + RELIEF_REACH);
            lift = cam.climb(|[east, north]| {
                let (x, y) = at.tile(east, north);
                let (tx, ty) = (x.floor(), y.floor());
                (0.0..f64::from(grid)).contains(&ty).then_some(())?;
                let key = TileKey::new(z, (tx as i32).rem_euclid(grid), ty as i32);
                let g = self.grid(&key, source)?;
                Some(g.at([(x - tx) as f32, (y - ty) as f32]) - pivot)
            });
            log::debug!("camera climbs {lift:.0} m");
        }

        let mut scenes = Vec::new();
        let mut grids = Vec::new();
        let mut ground = Vec::new();
        let tiles = sight(
            cam,
            at.cx,
            at.cy,
            z,
            at.tile_m,
            terrain.is_some().then(|| cam.reach(pivot)),
        );
        if let Some(seam) = tiles.seam {
            cam.near_end = cam.near_end.min((seam / cam.dist).max(cam.seen(MIN_SEAM)));
            cam.haze = cam.haze.min(cam.near_end);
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
        let mut relief = Relief::new(renderer.width(), renderer.height(), cam.near_end, pivot);
        relief.lift = lift;
        relief.rise = cam.rise;
        let mut far = Vec::new();
        if let Some(source) = terrain.as_mut() {
            let mut asked = Vec::new();
            for (key, place, _) in &tiles {
                if let Some(g) = self.grid(key, source) {
                    relief.add_far(key, &g);
                    let on = cover::cover_key(key);
                    if !asked.contains(&on) && asked.len() < FAR_COVERS {
                        asked.push(on.clone());
                    }
                    let cover = if asked.contains(&on) {
                        self.far_cover(&on, renderer, tile)
                    } else {
                        None
                    };
                    far.push(FarTile {
                        place: *place,
                        grid: g,
                        cover: cover.map(|c| (c, key.clone(), on)),
                    });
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
            let scene = self.scene(&key, true, renderer, tile);
            if terrain.is_some() {
                let cover = scene.as_ref().map(|s| match self.covers.get(&key) {
                    Some(c) => c.clone(),
                    None => {
                        let c = Arc::new(Cover::new(s));
                        self.covers.put(key.clone(), c.clone());
                        c
                    }
                });
                ground.push(NearGround {
                    place,
                    grid: g.clone(),
                    cover,
                });
            }
            if let Some(scene) = scene {
                scenes.push((scene, place));
                grids.push(g);
            }
        }
        // The ground past the near tiles drops with the earth's curve.
        let curve = cam.bend();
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
                        let [x, y] = place.ground(cam, c);
                        curve.drop(x, y)
                    })
                    .into_iter()
                    .fold(0.0, f32::max);
                let lo = g.lo - pivot - drop;
                if !place.shows(cam, lo, g.hi - pivot + SKYLINE_M) {
                    continue;
                }
                if let Some(scene) = self.scene(&key, false, renderer, tile) {
                    mid.push(MidTile {
                        place,
                        grid: g,
                        scene,
                    });
                }
            }
            log::debug!("mid band: {} tiles drawn", mid.len());
        }
        let bands = Bands {
            scenes,
            grids,
            ground,
            far,
            mid,
            terrain: terrain.is_some(),
            pivot,
            curve,
        };
        (bands, relief)
    }

    /// Mesh the terrain and shade it, and work out the fog past the near
    /// tiles: the far terrain's span, the fog and the sea's horizon, if
    /// any far terrain is drawn. On flat ground, end the ground where the
    /// buildings do.
    fn draw_terrain(
        &mut self,
        cam: &mut Camera,
        bands: &Bands,
        colors: &Colors,
        palette: &ColorPalette,
    ) -> Option<(Far, Fog, f32)> {
        if !bands.terrain {
            // The ground ends where the buildings do.
            let end = cam.cy - cam.f * cam.sin_p * (1.0 - 1.0 / cam.near_end) / cam.cos_p.max(1e-4);
            self.layers.sky = (end.max(0.0) as usize).min(cam.h as usize);
            return None;
        }
        let pivot = bands.pivot;
        let (mut lo, mut hi) = (f32::MAX, f32::MIN);
        for g in bands.ground.iter().filter_map(|t| t.grid.as_ref()) {
            (lo, hi) = (lo.min(g.lo), hi.max(g.hi));
        }
        let (lo, hi) = if lo <= hi { (lo, hi) } else { (pivot, pivot) };
        (cam.zlo, cam.zhi) = ((lo - pivot).min(0.0), (hi - pivot).max(0.0));
        let mut pts = std::mem::take(&mut self.pts);
        for t in &bands.ground {
            let tile = TileGround {
                grid: t.grid.as_deref(),
                pivot,
                bend: None,
            };
            terrain::mesh(
                cam,
                t.place,
                tile,
                t.cover.as_deref().map(Patch::whole),
                &mut self.layers,
                &mut pts,
            );
        }
        let seam = cam.dist * cam.haze;
        for t in &bands.far {
            terrain::mesh(
                cam,
                t.place,
                bands.band(&t.grid),
                t.cover
                    .as_ref()
                    .map(|(c, key, on)| Patch::of(&c.water, key, on)),
                &mut self.layers,
                &mut pts,
            );
        }
        self.pts = pts;
        let reach = cam.reach(pivot);
        let far = (!bands.far.is_empty()).then_some(Far {
            seam: 1.0 / seam,
            horizon: 1.0 / reach,
        });
        let eye = pivot.max(0.0) + cam.dist * cam.sin_p;
        let horizon = fog::horizon(eye);
        let haze = far.map(|f| {
            (
                f,
                Fog {
                    start: seam,
                    end: horizon,
                },
                horizon,
            )
        });
        let tc = terrain::Colors::new(palette);
        let ways = bands
            .scenes
            .iter()
            .map(|(s, _)| s.ways.len())
            .sum::<usize>() as f32
            / bands.scenes.len().max(1) as f32;
        let quiet = terrain::quiet(hi - lo, cam.ground_dist(), ways);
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
        haze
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
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geo::LonLat;

    pub(super) fn camera(width: usize, height: usize) -> Camera {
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
            alt: None,
        };
        Camera::new(&vp, view, width, height, tile_zoom(vp.zoom, width))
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
}
