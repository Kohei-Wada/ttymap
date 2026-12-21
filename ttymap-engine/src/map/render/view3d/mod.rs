//! Bird's-eye 3D view. Each tile's geometry is extracted once into a
//! scene; a frame projects the scenes through a perspective camera.

mod blocks;
pub use self::blocks::{KeptBlocks, SentBlocks};
mod buildings;
mod camera;
mod cover;
mod fog;
pub(crate) use self::camera::tile_zoom;
mod globe;
#[cfg(test)]
mod golden_tests;
mod ground;
mod labels;
mod layers;
mod lens;
pub use self::lens::{Eye, KeptGrids, Lens, Relief, SentGrids, Wall};
mod look;
mod marks;
mod pack;
mod pool;
mod record;
mod roads;
mod scene;
#[cfg(test)]
mod seam_tests;
mod sky;
pub use self::sky::SkyLook;
mod terrain;
mod walls;

use crate::theme::Color;
use std::collections::HashMap;
use std::num::NonZeroUsize;
use std::sync::Arc;

use lru::LruCache;

use self::buildings::{Corner, Footing, MidBuilding, mid_buildings};
use self::camera::{Anchor, CORNERS, Camera, Placement, SKYLINE_M, sight};
use self::cover::{Cover, Patch};
use self::fog::{Far, Fog};
use self::layers::{Haze, Layers, Outlines, Tints, ground_tops, silhouettes};
use self::look::Colors;
use self::marks::Ground as MarkGround;
use self::pool::Pool;
use self::record::{
    BUILDINGS, Direct, EDGES, GROUND, MID_ROADS, NEAR_TERRAIN, Out, Recorder, SLOTS, WAYS,
};
use self::roads::way_end;
use self::scene::{Scene, Shape, Way};
use self::terrain::{Curve, FarMesh, TileGround};
use super::frame::{MapCell, MapFrame};
use super::objects::Objects;
use super::overlay::Overlays;
use super::renderer::Renderer;
use crate::geo;
use crate::map::Alt;
use crate::map::terrain::grid::Grid;
use crate::map::tile::TileKey;
use crate::map::tile::decode::DecodedTile;
use crate::map::{View3d, Viewport};
use crate::theme::ColorPalette;

/// Most bytes of scenes kept past those of the frame last drawn, which
/// are kept whatever they come to.
const KEPT_SCENE_BYTES: usize = 64 << 20;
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
    /// Cells across and down its mesh.
    cells: [usize; 2],
    cover: Option<(Arc<FarCover>, TileKey, TileKey)>,
}

/// A mid tile in one frame, with its terrain and its scene.
struct MidTile {
    place: Placement,
    grid: Arc<Grid>,
    /// Cells across and down the mesh of the far tile it is.
    cells: [usize; 2],
    scene: Arc<Scene>,
}

/// The tiles a frame draws, band by band, with what each carries.
struct Bands {
    /// The near tiles with a scene, and the grid under each on terrain.
    scenes: Vec<(Arc<Scene>, Placement)>,
    grids: Vec<Option<Arc<Grid>>>,
    footings: Vec<Option<Arc<Footing>>>,
    /// The ground of every near tile on terrain.
    ground: Vec<NearGround>,
    far: Vec<FarTile>,
    mid: Vec<MidTile>,
    /// Whether the ground stands at its elevation.
    terrain: bool,
    pivot: f32,
    /// Seen from far out, the earth as a ball past the seam.
    globe: Option<globe::Globe>,
}

impl Bands {
    /// The ground under the `i`th near scene, on terrain.
    fn lift<'a>(&'a self, cam: &'a Camera, i: usize) -> Option<TileGround<'a>> {
        self.terrain.then(|| TileGround {
            grid: self.grids[i].as_deref(),
            pivot: self.pivot,
            curve: Some(Curve::new(cam, self.scenes[i].1)),
            far: None,
        })
    }

    /// The ground of a mid or far tile placed at `place`, as its mesh
    /// of `cells` draws it.
    fn band<'a>(
        &self,
        cam: &'a Camera,
        grid: &'a Grid,
        place: Placement,
        cells: [usize; 2],
    ) -> TileGround<'a> {
        TileGround {
            grid: Some(grid),
            pivot: self.pivot,
            curve: Some(Curve::new(cam, place)),
            far: Some(FarMesh { cells }),
        }
    }

    /// The land cover of each terrain tile, near then far, as
    /// `Painter::mesh_terrain` numbers them.
    fn patches(&self) -> Vec<Option<Patch<'_>>> {
        let near = self
            .ground
            .iter()
            .map(|t| t.cover.as_deref().map(Patch::whole));
        let far = self.far.iter().map(|t| {
            t.cover
                .as_ref()
                .map(|(c, key, on)| Patch::of(&c.water, key, on))
        });
        near.chain(far).collect()
    }
}

/// Hands out the terrain grid of a tile, or `None` while it is on its way.
pub(crate) type GridSource<'a> = &'a mut dyn FnMut(&TileKey) -> Option<Grid>;

/// Hands out what to draw in place of a tile not in yet: the part of a
/// coarser tile that covers it, the same while it comes from the same
/// tile. Never fetches.
pub(crate) type StandInSource<'a> = &'a mut dyn FnMut(&TileKey) -> Option<Arc<DecodedTile>>;

/// A scene drawn in place of a tile not in yet, from the stand-in it
/// was built from, with its land cover.
struct StandIn {
    tile: Arc<DecodedTile>,
    scene: Arc<Scene>,
    cover: Arc<Cover>,
}

/// Stand-in scenes kept: a frame's near and mid tiles.
const STAND_INS: usize = 64;

/// Rows of cells in a strip of the canvas: the threads take the strips
/// one by one, so those with more to draw are shared out.
const STRIP_ROWS: usize = 4;

/// Threads a 3D frame is drawn on: `TTYMAP_3D_THREADS`, else half the
/// cores from 2 up to 8, leaving the rest to the app, the tiles and the
/// terminal. On 32 cores, 8 drew a frame in about two thirds the time of 4
/// for 8% more CPU.
fn threads() -> usize {
    static THREADS: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    *THREADS.get_or_init(|| {
        let cores = std::thread::available_parallelism().map_or(1, |n| n.get());
        std::env::var("TTYMAP_3D_THREADS")
            .ok()
            .and_then(|n| n.parse().ok())
            .unwrap_or(if cores == 1 {
                1
            } else {
                (cores / 2).clamp(2, 8)
            })
            .max(1)
    })
}

/// How the terrain is shaded in a frame, worked out once for every band.
struct Shading {
    colors: terrain::Colors,
    quiet: f32,
    far: Option<Far>,
    /// The fog past the near tiles, as `draw_ground` takes it.
    haze: Option<(Far, Fog, f32)>,
    /// Outlines of the near ground and of the far ground past its seam,
    /// if either gets any.
    outlines: Option<Outlines>,
}

/// A 3D frame asked for: the viewport, the view, the renderer, the
/// plugins' `overlays` drawn in front of the map, over the `objects`'
/// marks, the `objects`' models behind nearer terrain and buildings,
/// and the unix seconds `time` it is drawn for.
pub(crate) struct FrameRequest<'a> {
    pub(crate) vp: &'a Viewport,
    pub(crate) view: View3d,
    pub(crate) renderer: &'a Renderer,
    pub(crate) overlays: &'a Overlays,
    pub(crate) objects: &'a Objects,
    pub(crate) time: f64,
}

/// What every thread drawing a frame reads.
struct Frame<'a> {
    cam: &'a Camera,
    bands: &'a Bands,
    zoom: f64,
    colors: &'a Colors,
    palette: &'a ColorPalette,
    /// `None` on flat ground.
    shading: Option<&'a Shading>,
    sky: Option<&'a sky::Paint>,
    /// Canvas row of the horizon, under which nothing is sky.
    horizon: f32,
    /// Where flat ground curving away under a high eye ends in each
    /// column of cells, in dot rows; empty when it ends level.
    rim: Vec<f32>,
    /// The earth's disk in each column of dots, seen from far out.
    disk: Vec<(f32, f32)>,
}

impl Frame<'_> {
    /// The fog past the near tiles, if any far terrain is drawn.
    fn fog(&self) -> Option<Fog> {
        self.shading.and_then(|s| s.haze).map(|(_, fog, _)| fog)
    }

    /// The mid band's buildings, if the tiles carry building `heights`.
    fn mids(&self, heights: bool) -> Vec<MidBuilding> {
        self.fog()
            .filter(|_| heights)
            .map_or_else(Vec::new, |fog| mid_buildings(self.cam, self.bands, fog))
    }

    /// Clear `l` for rows `rows` of the canvas; on flat ground, the
    /// ground ends where the buildings do, or lower at the horizon.
    fn reset(&self, l: &mut Layers, rows: std::ops::Range<usize>) {
        let cam = self.cam;
        l.reset_strip(cam.w as usize, cam.h as usize, rows);
        l.terrain = self.shading.is_some();
        l.haze = Some(self.palette.sky);
        let end = if self.shading.is_some() {
            self.horizon
        } else {
            flat_end(cam).max(self.horizon)
        };
        let end = self.rim.iter().copied().fold(end, f32::min);
        l.sky = (end.max(0.0) as usize).min(cam.h as usize);
        l.rim.clone_from(&self.rim);
        l.disk.clone_from(&self.disk);
        if !self.disk.is_empty() {
            let top = self.disk.iter().map(|d| d.0).fold(cam.h, f32::min);
            l.sky = (top.max(0.0) as usize).min(cam.h as usize);
        }
        l.roll = cam
            .rolled()
            .filter(|_| self.disk.is_empty())
            .map(|r| (r, end));
    }

    /// Shade the terrain `l` holds and mark its outlines.
    fn shade(&self, l: &mut Layers) {
        if let Some(s) = self.shading {
            l.shade_dots(&s.colors, s.quiet, s.far);
            if let Some(o) = &s.outlines {
                l.outline(o);
            }
        }
    }

    /// Outline the terrain across the `strips` of the canvas; the top of
    /// the ground in each column, if the horizon needs it.
    fn silhouettes(&self, strips: &mut [&mut Layers]) -> Vec<Option<(usize, f32)>> {
        let Some(s) = self.shading else {
            return Vec::new();
        };
        if let Some(o) = &s.outlines {
            silhouettes(strips, s.colors.ridge, o);
        }
        if s.haze.is_some() {
            ground_tops(strips)
        } else {
            Vec::new()
        }
    }

    /// Dot the terrain's land cover into `l`, before the ground is drawn.
    fn cover(&self, l: &mut Layers) {
        if self.shading.is_some() {
            l.stipple_cover(self.colors.green, self.colors.wood);
        }
    }

    /// The far ground and the horizon under the fog, the ground's `tops`
    /// as `silhouettes` gives them.
    fn beyond(&self, l: &mut Layers, tops: &[Option<(usize, f32)>]) {
        let Some((far, fog, horizon)) = self.shading.and_then(|s| s.haze) else {
            return;
        };
        // Past the seam the ball is drawn instead.
        if self.bands.globe.is_some() {
            return;
        }
        let haze = Haze {
            water: self.colors.water,
            land: self.palette.terrain_low,
            sky: self.palette.sky,
        };
        // The near tiles' streets end short of the seam: the ground
        // between them would stay blank.
        let streets = self.cam.dist * way_end(self.cam, Way::Street);
        l.far_ground(far.seam.max(1.0 / streets), fog, &haze);
        l.horizon(tops, horizon * fog::HORIZON_SHARE, fog, &haze);
    }
}

/// One of the threads that record a frame's drawing: its share of each
/// step's items, the calls it made, and its scratch space.
#[derive(Default)]
struct Painter<O = Recorder> {
    rec: O,
    /// This painter's share of each step's items: the `k`th of `n`.
    part: (usize, usize),
    /// Whether the tiles on screen carry building heights.
    heights: bool,
    /// Whether near low walls get their dots in this frame.
    marks: bool,
    next_id: u32,
    /// Where the edges of the buildings being drawn go.
    edges: usize,
    clipped: Vec<[f32; 2]>,
    /// A wall cut at the near plane, on screen.
    cuts: Vec<(f32, f32, f32)>,
    /// A wall's foot along the ground, on the turned ground.
    foot: Vec<[f32; 3]>,
    /// A polygon on the turned ground cut at one depth.
    slab: Vec<[f32; 3]>,
    stops: Vec<f32>,
    rings: Vec<Vec<(f32, f32)>>,
    walls: Vec<Vec<Corner>>,
    /// Ground outlines, drawn once every ground face is down.
    shores: Vec<([f32; 3], [f32; 3], Color)>,
    pts: Vec<Option<(f32, f32, f32)>>,
}

impl<O> Painter<O> {
    /// This painter's share of `n` items.
    fn mine(&self, n: usize) -> std::ops::Range<usize> {
        let (k, of) = self.part;
        n * k / of..n * (k + 1) / of
    }

    /// This painter drawing to `rec` instead, and where it drew before.
    fn to<P>(self, rec: P) -> (Painter<P>, O) {
        let p = Painter {
            rec,
            part: self.part,
            heights: self.heights,
            marks: self.marks,
            next_id: self.next_id,
            edges: self.edges,
            clipped: self.clipped,
            cuts: self.cuts,
            foot: self.foot,
            slab: self.slab,
            stops: self.stops,
            rings: self.rings,
            walls: self.walls,
            shores: self.shores,
            pts: self.pts,
        };
        (p, self.rec)
    }
}

/// One strip of rows of the canvas, the `k`th, and the cells it packs
/// into.
#[derive(Default)]
struct Strip {
    k: usize,
    rows: std::ops::Range<usize>,
    layers: Layers,
    cells: Vec<MapCell>,
}

/// Run `f` on each item on the `pool`'s threads and this one, each
/// taking the next item once done with one.
fn share<T: Send>(pool: &Pool, items: &mut [T], f: impl Fn(&mut T) + Sync) {
    let next = std::sync::Mutex::new(items.iter_mut());
    pool.run(&|| {
        while let Some(item) = next.lock().map_or(None, |mut items| items.next()) {
            f(item);
        }
    });
}

pub struct View3dRenderer {
    /// Each scene with its bytes.
    scenes: LruCache<TileKey, (Arc<Scene>, usize)>,
    scene_bytes: usize,
    painters: Vec<Painter>,
    strips: Vec<Strip>,
    threads: usize,
    /// The threads past this one, once a frame needs them.
    pool: Option<Pool>,
    grids: LruCache<TileKey, Arc<Grid>>,
    grid_bytes: usize,
    /// The land cover and the footing of kept scenes, dropped with them.
    covers: HashMap<TileKey, Arc<Cover>>,
    footings: HashMap<TileKey, Arc<Footing>>,
    /// Water and roads of the far ground, by the low-zoom tile they
    /// come from.
    far_covers: LruCache<TileKey, Arc<FarCover>>,
    globe_tiles: LruCache<TileKey, Arc<globe::GlobeTile>>,
    stand_ins: LruCache<TileKey, StandIn>,
    /// Elevation the camera turns around, kept while the grids near the
    /// center are on their way.
    pivot: f32,
    pub(crate) sky: SkyLook,
    /// Labels a model kept off, and when one was last near them.
    held: HashMap<String, f64>,
    /// The shades in 256 colors of models' faces by color, kept across frames.
    shades: HashMap<Color, [Color; marks::SHADES]>,
    #[cfg(test)]
    drawn: Option<(Camera, Anchor)>,
}

impl Default for View3dRenderer {
    fn default() -> Self {
        Self::new()
    }
}

impl View3dRenderer {
    pub fn new() -> Self {
        Self::with_threads(threads())
    }

    /// A renderer drawing each frame on up to `threads` threads.
    fn with_threads(threads: usize) -> Self {
        View3dRenderer {
            scenes: LruCache::unbounded(),
            scene_bytes: 0,
            painters: Vec::new(),
            strips: Vec::new(),
            threads: threads.max(1),
            pool: None,
            grids: LruCache::unbounded(),
            grid_bytes: 0,
            covers: HashMap::new(),
            footings: HashMap::new(),
            far_covers: LruCache::new(NonZeroUsize::new(FAR_COVERS * 2).expect("nonzero")),
            globe_tiles: LruCache::new(NonZeroUsize::new(256).expect("nonzero")),
            stand_ins: LruCache::new(NonZeroUsize::new(STAND_INS).expect("nonzero")),
            pivot: 0.0,
            sky: SkyLook::OFF,
            held: HashMap::new(),
            shades: HashMap::new(),
            #[cfg(test)]
            drawn: None,
        }
    }

    /// Drop the extracted scenes, which carry theme colors and leave out
    /// hidden layers.
    pub fn forget(&mut self) {
        self.scenes.clear();
        self.scene_bytes = 0;
        self.covers.clear();
        self.footings.clear();
        self.far_covers.clear();
        self.globe_tiles.clear();
        self.stand_ins.clear();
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
        if g.provisional {
            return Some(g);
        }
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

    /// Draw the frame `f`. `tile` hands the decoded tile for a key to
    /// its callback, or requests the tile and returns without calling
    /// it; a near or mid tile not in is drawn from `stand_in`, if any.
    /// With `terrain`, the ground stands at its elevation; without, it
    /// is flat.
    pub(crate) fn draw(
        &mut self,
        f: &FrameRequest<'_>,
        mut tile: impl FnMut(&TileKey, &mut dyn FnMut(&DecodedTile)),
        mut stand_in: Option<StandInSource<'_>>,
        mut terrain: Option<GridSource<'_>>,
    ) -> MapFrame {
        let (vp, view) = (f.vp, f.view);
        let (width, height) = (f.renderer.width(), f.renderer.height());
        let screen = (width, height, vp.aspect);
        let (probe, at, _) = camera::frame(vp.center, vp.zoom, view, screen, 0.0);
        let ground = terrain.as_mut().map(|source| {
            let c = geo::ll2tile(vp.center.lon, vp.center.lat, at.z);
            let grid = geo::tile_grid_size(at.z);
            if let Some(p) = terrain::pivot((c.x, c.y), probe.eye, |tx, ty| {
                (0..grid).contains(&ty).then_some(())?;
                self.grid(&TileKey::new(at.z, tx.rem_euclid(grid), ty), source)
            }) {
                self.pivot = p;
            }
            self.pivot
        });
        let rise = view.alt.map_or(0.0, |a| rise(a, ground));
        let (mut cam, at, zoom) = camera::frame(vp.center, vp.zoom, view, screen, rise);
        let (bands, mut relief) =
            self.gather(f, at, &mut cam, &mut tile, &mut stand_in, &mut terrain);
        relief.rise = rise;
        relief.aspect = vp.aspect;
        self.finish(f, cam, at, zoom, bands, relief)
    }

    /// Draw the frame `f` that `gather` gathered.
    fn finish(
        &mut self,
        f: &FrameRequest<'_>,
        mut cam: Camera,
        at: Anchor,
        zoom: f64,
        bands: Bands,
        relief: Relief,
    ) -> MapFrame {
        let (vp, view, renderer, objects, time) = (f.vp, f.view, f.renderer, f.objects, f.time);
        let (width, height) = (renderer.width(), renderer.height());
        let z = at.z;
        let palette = &renderer.styler().palette().in_3d(self.sky.truecolor);
        let colors = Colors::new(palette);
        // The ground ends `reach` away, under the eye's level by its
        // height over that far and by the earth curving away.
        let dip = fog::dip(
            eye_height(&cam, bands.pivot),
            cam.reach(bands.pivot),
            cam.earth(),
        );
        let eye = f64::from(eye_height(&cam, bands.pivot));
        let paint =
            sky::Paint::new(&self.sky, palette, &cam, dip, eye, vp.center, time).or_else(|| {
                let sky = &self.sky;
                bands
                    .globe
                    .as_ref()
                    .and_then(|_| sky::Paint::zenith(sky, palette, &cam, eye, vp.center, time))
            });
        let horizon = sky::horizon(&cam, dip, f64::from(cam.w / 2.0));
        let end = flat_end(&cam);
        let rim = if bands.terrain || cam.rolled().is_some() || horizon <= end {
            Vec::new()
        } else {
            (0..cam.w as usize / 2)
                .map(|c| {
                    let u = f64::from(c as f32 * 2.0 + 1.0 - cam.w / 2.0);
                    sky::horizon(&cam, dip, u).max(end)
                })
                .collect()
        };
        let disk = bands.globe.as_ref().map_or_else(Vec::new, |g| g.disk(&cam));
        let rim = if disk.is_empty() { rim } else { Vec::new() };
        let shading = shading(&mut cam, &bands, palette);
        let frame = Frame {
            cam: &cam,
            bands: &bands,
            zoom,
            colors: &colors,
            palette,
            shading: shading.as_ref(),
            sky: paint.as_ref(),
            horizon,
            rim,
            disk,
        };
        let heights = z == geo::MAX_TILE_ZOOM;
        let truecolor = self.sky.truecolor;
        let mut shades: Vec<(Color, [Color; marks::SHADES])> = Vec::new();
        for m in objects
            .models()
            .filter(|m| !truecolor && !m.faces.is_empty())
        {
            for &color in std::iter::once(&m.color).chain(m.face_colors.iter()) {
                if shades.iter().all(|(c, _)| *c != color) {
                    let tones = self
                        .shades
                        .entry(color)
                        .or_insert_with(|| marks::shades(color));
                    shades.push((color, *tones));
                }
            }
        }
        let ground = MarkGround {
            cam: &cam,
            relief: &relief,
            at,
            truecolor,
            shades: &shades,
            globe: bands.globe.as_ref(),
        };
        let sextants = self.sky.blocks;
        let over = |l: &mut Layers| {
            l.sextants = sextants;
            for faces in [true, false] {
                for model in objects.models() {
                    ground.model(model, l, faces);
                }
            }
            l.grow_shapes();
            for line in &f.overlays.lines {
                ground.line(line, l);
            }
        };
        let mut cells = if self.threads == 1 {
            self.draw_alone(&frame, heights, over)
        } else {
            self.record(&frame, heights);
            self.paint(&frame, over)
        };
        let (cols, rows) = (width / 2, height / 4);
        if objects.models().any(|m| !m.faces.is_empty()) {
            let dots = self.strips.iter().flat_map(|s| s.layers.shaped_dots());
            pack::halo(&mut cells, cols, width, dots.copied(), colors.water);
        }
        let mut placed = Vec::new();
        if renderer.labels_visible() {
            let z = |i: usize, p: [f32; 2], turned: [f32; 2]| {
                terrain::z_at(&cam, bands.scenes[i].1, bands.lift(&cam, i), p, turned)
            };
            let mut labels = labels::project(&cam, &bands.scenes, zoom, &z);
            if let Some(g) = &bands.globe {
                labels.retain(|l| l.depth < g.seam);
                g.labels(&cam, &at, zoom, &mut labels);
                labels::sort(&mut labels);
            }
            let dots = self.strips.iter().flat_map(|s| s.layers.model_dots());
            let models = labels::Models::new(cols, rows, width, dots.copied());
            placed = labels::place(
                &labels,
                &at,
                &mut cells,
                (colors.bg, colors.face),
                &models,
                &mut self.held,
                time,
            );
        }
        for mark in objects.marks().chain(&f.overlays.marks) {
            ground.mark(mark, &mut cells, cols, colors.bg);
        }
        #[cfg(test)]
        {
            self.drawn = Some((cam.clone(), at));
        }
        MapFrame {
            cells,
            cols: cols as u16,
            rows: rows as u16,
            center: vp.center,
            zoom: vp.zoom,
            heading: view.heading,
            view3d: Some(view),
            aspect: vp.aspect,
            relief: Some(Arc::new(relief)),
            credits: None,
            labels: placed,
            places: Vec::new(),
            missing: 0,
            render_ms: 0.0,
            inset: None,
        }
    }

    /// Draw the frame on this thread alone, straight into one strip
    /// holding the whole canvas, with `over` drawing what comes in front
    /// last; its cells. With `heights`, the tiles carry building heights.
    fn draw_alone(
        &mut self,
        f: &Frame<'_>,
        heights: bool,
        over: impl Fn(&mut Layers),
    ) -> Vec<MapCell> {
        let (w, h) = (f.cam.w as usize, f.cam.h as usize);
        let (cam, bands, colors, sky) = (f.cam, f.bands, f.colors, f.palette.sky);
        let mids = f.mids(heights);
        self.strips.resize_with(1, Strip::default);
        self.painters.resize_with(1, Painter::default);
        let l = &mut self.strips[0].layers;
        f.reset(l, 0..h);
        let patches = bands.patches();
        let (p, mut later) = std::mem::take(&mut self.painters[0]).to(());
        later.reset(w, h, h);
        let (mut p, ()) = p.to(Direct {
            l,
            patches: &patches,
            later,
        });
        (p.part, p.heights, p.next_id) = ((0, 1), heights, 1);
        p.marks = !walls::inside(cam, bands);
        if bands.terrain {
            p.mesh_terrain(cam, bands);
        }
        f.shade(p.rec.l);
        let tops = f.silhouettes(&mut [&mut *p.rec.l]);
        f.cover(p.rec.l);
        p.draw_ground(cam, bands, colors);
        f.beyond(p.rec.l, &tops);
        p.draw_roads(cam, bands, f.zoom, colors, f.fog());
        let mut tints = Tints::new(sky);
        let d = &mut p.rec;
        record::play(
            &[&d.later],
            MID_ROADS..BUILDINGS,
            0,
            d.l,
            &patches,
            &mut tints,
        );
        p.draw_buildings(f, &mids);
        let d = &mut p.rec;
        record::play(&[&d.later], EDGES..SLOTS, 0, d.l, &patches, &mut tints);
        over(d.l);
        let cells = pack::cells(&d.l.dots(), colors.bg, colors.face, f.sky);
        let (p, d) = p.to(());
        self.painters[0] = p.to(d.later).0;
        cells
    }

    /// Record the frame's drawing on the threads, each painter its share.
    /// With `heights`, the tiles carry building heights.
    fn record(&mut self, f: &Frame<'_>, heights: bool) {
        let (fog, mids) = (f.fog(), f.mids(heights));
        let (w, h) = (f.cam.w as usize, f.cam.h as usize);
        // More shares than threads, so those that take longer are shared out.
        let shares = self.threads * 2;
        let marks = !walls::inside(f.cam, f.bands);
        self.painters.resize_with(shares, Painter::default);
        for (k, p) in self.painters.iter_mut().enumerate() {
            p.rec.reset(w, h, STRIP_ROWS * 4);
            p.part = (k, shares);
            p.heights = heights;
            p.marks = marks;
            // Apart from the other painters' buildings.
            p.next_id = (k as u32) << 24 | 1;
        }
        let pool = self.pool.get_or_insert_with(|| Pool::new(self.threads - 1));
        share(pool, &mut self.painters, |p| p.record(f, fog, &mids));
    }

    /// Play what the painters recorded into the strips, on the threads,
    /// with the terrain's shading and outlines, and `over` drawing what
    /// comes in front last; the cells of the whole canvas.
    fn paint(&mut self, f: &Frame<'_>, over: impl Fn(&mut Layers) + Sync) -> Vec<MapCell> {
        let (w, h) = (f.cam.w as usize, f.cam.h as usize);
        let rows = STRIP_ROWS * 4;
        self.strips
            .resize_with(h.div_ceil(rows).max(1), Strip::default);
        for (k, s) in self.strips.iter_mut().enumerate() {
            s.k = k;
            s.rows = (k * rows).min(h)..((k + 1) * rows).min(h);
        }
        let recs: Vec<&Recorder> = self.painters.iter().map(|p| &p.rec).collect();
        let pool = self.pool.as_ref().expect("recorded on the pool");
        let patches = f.bands.patches();
        let sky = f.palette.sky;
        let mut tops = Vec::new();
        if f.shading.is_some() {
            share(pool, &mut self.strips, |s| {
                f.reset(&mut s.layers, s.rows.clone());
                let mut tints = Tints::new(sky);
                record::play(
                    &recs,
                    NEAR_TERRAIN..GROUND,
                    s.k,
                    &mut s.layers,
                    &patches,
                    &mut tints,
                );
                f.shade(&mut s.layers);
            });
            let mut layers: Vec<_> = self.strips.iter_mut().map(|s| &mut s.layers).collect();
            tops = f.silhouettes(&mut layers);
        }
        share(pool, &mut self.strips, |s| {
            let (k, l) = (s.k, &mut s.layers);
            let mut tints = Tints::new(sky);
            if f.shading.is_none() {
                f.reset(l, s.rows.clone());
            }
            f.cover(l);
            record::play(&recs, GROUND..WAYS, k, l, &patches, &mut tints);
            f.beyond(l, &tops);
            record::play(&recs, WAYS..SLOTS, k, l, &patches, &mut tints);
            over(l);
            s.cells = pack::cells(&s.layers.dots(), f.colors.bg, f.colors.face, f.sky);
        });
        let mut cells = Vec::with_capacity(w / 2 * (h / 4));
        for s in &self.strips {
            cells.extend_from_slice(&s.cells);
        }
        cells
    }

    /// The tiles in sight of `cam` around `at`, band by band, with their
    /// scenes, grids and land cover, and the relief under them. With
    /// `terrain`, sets how high the ground may stand; the near range
    /// ends sooner when too many tiles are in sight.
    fn gather(
        &mut self,
        f: &FrameRequest<'_>,
        at: Anchor,
        cam: &mut Camera,
        tile: &mut impl FnMut(&TileKey, &mut dyn FnMut(&DecodedTile)),
        stand_in: &mut Option<StandInSource<'_>>,
        terrain: &mut Option<GridSource<'_>>,
    ) -> (Bands, Relief) {
        let (alt, renderer) = (f.view.alt, f.renderer);
        let z = at.z;
        let grid = geo::tile_grid_size(z);
        let mut lift = 0.0;
        let mut pivot = self.pivot;
        if let Some(source) = terrain.as_mut() {
            // An eye stands where it was put, over the ground.
            if !cam.eye {
                pivot = alt.map_or(self.pivot, |a| a.above_sea(f64::from(self.pivot)) as f32);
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
            let ground = self.pivot - pivot;
            (cam.zlo, cam.zhi) = (ground - RELIEF_REACH, ground + RELIEF_REACH);
        } else if !cam.eye {
            // A camera laid down level keeps over flat ground too.
            lift = cam.climb(|_| Some(0.0));
        }
        cam.set_sea(pivot.max(0.0));
        let share = globe::share(cam, pivot);
        if share == Some(1.0) {
            cam.near_end = globe::near_end(cam, cam.near_end, 1.0);
            cam.haze = cam.haze.min(cam.near_end);
            let mut g = self.globe(cam, &at, pivot, renderer, tile);
            g.whole(cam);
            let relief = Relief::new(renderer.width(), renderer.height(), cam.near_end, pivot);
            let bands = Bands {
                scenes: Vec::new(),
                grids: Vec::new(),
                footings: Vec::new(),
                ground: Vec::new(),
                far: Vec::new(),
                mid: Vec::new(),
                terrain: false,
                pivot,
                globe: Some(g),
            };
            return (bands, relief);
        }

        let mut scenes = Vec::new();
        let mut grids = Vec::new();
        let mut footings = Vec::new();
        let mut ground = Vec::new();
        // No near ground past the horizon: the earth hides it.
        let reach = cam.reach(pivot);
        let ahead = reach - cam.dist * cam.cos_p;
        let horizon = cam.depth(ahead, -pivot.max(0.0) - cam.bend().drop(0.0, ahead));
        if reach < cam.dist * cam.near_end && horizon > 0.0 {
            cam.near_end = cam.near_end.min(horizon / cam.dist);
            cam.haze = cam.haze.min(cam.near_end);
        }
        if let Some(s) = share {
            cam.near_end = globe::near_end(cam, cam.near_end, s);
            cam.haze = cam.haze.min(cam.near_end);
        }
        let tiles = sight(cam, &at, terrain.is_some().then(|| cam.reach(pivot)));
        if let Some(seam) = tiles.seam {
            cam.near_end = cam.near_end.min((seam / cam.dist).max(cam.seen(MIN_SEAM)));
            cam.haze = cam.haze.min(cam.near_end);
        }
        let (near, tiles, mids) = (tiles.near, tiles.far, tiles.mid);
        // Ask for the near tiles before the far ground's, so they load first.
        for (tx, ty, _) in &near {
            let key = TileKey::new(z, tx.rem_euclid(grid), *ty);
            if !self.scenes.contains(&key) {
                tile(&key, &mut |_| {});
            }
        }
        let mut relief = Relief::new(renderer.width(), renderer.height(), cam.near_end, pivot);
        relief.lift = lift;
        // The ground past the near tiles drops with the earth's curve.
        let curve = cam.bend();
        let mut far = Vec::new();
        if let Some(source) = terrain.as_mut().filter(|_| share.is_none()) {
            let mut asked = Vec::new();
            for (key, place, _) in &tiles {
                if let Some(g) = self.grid(key, source) {
                    let cells = terrain::cells(cam, *place, &g, pivot, curve);
                    relief.add_far(key, &g, cells);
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
                        cells,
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
            let scene = self.scene(&key, renderer, tile);
            let part = match (&scene, stand_in.as_mut()) {
                (None, Some(source)) => self.stand_in(&key, renderer, source),
                _ => None,
            };
            if terrain.is_some() {
                let cover = match (&scene, &part) {
                    (Some(s), _) => Some(match self.covers.get(&key) {
                        Some(c) => c.clone(),
                        None => {
                            let c = Arc::new(Cover::new(s));
                            self.covers.insert(key.clone(), c.clone());
                            c
                        }
                    }),
                    (None, Some((_, c))) => Some(c.clone()),
                    (None, None) => None,
                };
                ground.push(NearGround {
                    place,
                    grid: g.clone(),
                    cover,
                });
            }
            let standing = part.is_some();
            if let Some(scene) = scene.or(part.map(|(s, _)| s)) {
                // A stand-in has no buildings to stand on its grid.
                let footing = g.as_ref().map(|g| match self.footings.get(&key) {
                    _ if standing => Arc::new(Footing::new(scene.clone(), g.clone())),
                    Some(f) if f.reads(&scene, g) => f.clone(),
                    _ => {
                        let f = Arc::new(Footing::new(scene.clone(), g.clone()));
                        self.footings.insert(key.clone(), f.clone());
                        f
                    }
                });
                relief.add_blocks(&key, &scene.blocks);
                scenes.push((scene, place));
                grids.push(g);
                footings.push(footing);
            }
        }
        let mut mid = Vec::new();
        if let Some(source) = terrain.as_mut().filter(|_| share.is_none()) {
            for (key, place) in mids {
                let Some(g) = self.grid(&key, source) else {
                    continue;
                };
                // Meshed as the far tile it also is.
                let cells = terrain::cells(cam, place, &g, pivot, curve);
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
                let scene = self.scene(&key, renderer, tile).or_else(|| {
                    let source = stand_in.as_mut()?;
                    Some(self.stand_in(&key, renderer, source)?.0)
                });
                if let Some(scene) = scene {
                    mid.push(MidTile {
                        place,
                        grid: g,
                        cells,
                        scene,
                    });
                }
            }
            log::debug!("mid band: {} tiles drawn", mid.len());
        }
        self.trim_scenes(scenes.len() + mid.len());
        let globe = share.map(|_| self.globe(cam, &at, pivot, renderer, tile));
        let bands = Bands {
            scenes,
            grids,
            footings,
            ground,
            far,
            mid,
            terrain: terrain.is_some(),
            pivot,
            globe,
        };
        (bands, relief)
    }

    /// The scene of tile `key`, built once and kept.
    fn scene(
        &mut self,
        key: &TileKey,
        renderer: &Renderer,
        tile: &mut impl FnMut(&TileKey, &mut dyn FnMut(&DecodedTile)),
    ) -> Option<Arc<Scene>> {
        if let Some((s, _)) = self.scenes.get(key) {
            return Some(s.clone());
        }
        let mut built = None;
        tile(key, &mut |t| built = Some(Scene::new(t, renderer)));
        let s = Arc::new(built?);
        self.stand_ins.pop(key);
        let bytes = s.bytes();
        self.scene_bytes += bytes;
        self.scenes.put(key.clone(), (s.clone(), bytes));
        Some(s)
    }

    /// The scene of the stand-in for tile `key`, with its land cover,
    /// built once for each stand-in.
    fn stand_in(
        &mut self,
        key: &TileKey,
        renderer: &Renderer,
        source: &mut StandInSource<'_>,
    ) -> Option<(Arc<Scene>, Arc<Cover>)> {
        let tile = source(key)?;
        if let Some(s) = self.stand_ins.get(key)
            && Arc::ptr_eq(&s.tile, &tile)
        {
            return Some((s.scene.clone(), s.cover.clone()));
        }
        let scene = Arc::new(Scene::new(&tile, renderer));
        let cover = Arc::new(Cover::new(&scene));
        self.stand_ins.put(
            key.clone(),
            StandIn {
                tile,
                scene: scene.clone(),
                cover: cover.clone(),
            },
        );
        Some((scene, cover))
    }

    /// Drop the scenes used longest ago while they come to more than
    /// `KEPT_SCENE_BYTES`, but none of the `drawn` used last: a frame's
    /// own scenes are not built again for the next.
    fn trim_scenes(&mut self, drawn: usize) {
        while self.scene_bytes > KEPT_SCENE_BYTES && self.scenes.len() > drawn {
            let Some((key, (_, bytes))) = self.scenes.pop_lru() else {
                break;
            };
            self.scene_bytes -= bytes;
            self.covers.remove(&key);
            self.footings.remove(&key);
        }
        log::debug!(
            "kept scenes: {}, {} bytes; frame {drawn}, {} bytes",
            self.scenes.len(),
            self.scene_bytes,
            self.scenes
                .iter()
                .take(drawn)
                .map(|(_, (_, b))| b)
                .sum::<usize>(),
        );
    }

    /// The ball past the seam as `cam` sees it, with the tiles in so far.
    fn globe(
        &mut self,
        cam: &Camera,
        at: &Anchor,
        pivot: f32,
        renderer: &Renderer,
        tile: &mut impl FnMut(&TileKey, &mut dyn FnMut(&DecodedTile)),
    ) -> globe::Globe {
        let mut g = globe::Globe::new(cam, at, pivot);
        for key in g.pick(cam, at.z) {
            if let Some(t) = self.globe_tile(&key, renderer, tile) {
                g.tiles.push((key, t));
                continue;
            }
            // Until it comes, the coarser tile it is part of, if kept.
            let mut k = key;
            while k.z > 3 {
                k = TileKey::new(k.z - 1, k.x / 2, k.y / 2);
                if let Some(t) = self.globe_tiles.get(&k).cloned() {
                    if !g.tiles.iter().any(|(o, _)| *o == k) {
                        g.tiles.push((k, t));
                    }
                    break;
                }
            }
        }
        log::debug!("globe: {} tiles", g.tiles.len());
        g
    }

    /// The ball's tile `key`, asked for without holding up the frame.
    fn globe_tile(
        &mut self,
        key: &TileKey,
        renderer: &Renderer,
        tile: &mut impl FnMut(&TileKey, &mut dyn FnMut(&DecodedTile)),
    ) -> Option<Arc<globe::GlobeTile>> {
        if let Some(t) = self.globe_tiles.get(key) {
            return Some(t.clone());
        }
        let mut built = None;
        tile(key, &mut |t| {
            built = Some(Arc::new(globe::GlobeTile::new(key, t, renderer)))
        });
        let t = built?;
        self.globe_tiles.put(key.clone(), t.clone());
        Some(t)
    }

    /// The water and roads of the far ground from the low-zoom tile
    /// `key`, asked for without holding up the frame.
    fn far_cover(
        &mut self,
        key: &TileKey,
        renderer: &Renderer,
        tile: &mut impl FnMut(&TileKey, &mut dyn FnMut(&DecodedTile)),
    ) -> Option<Arc<FarCover>> {
        if let Some(c) = self.far_covers.get(key) {
            return Some(c.clone());
        }
        let mut built = None;
        tile(key, &mut |t| {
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

/// Metres the point the camera circles, or an eye, stands over the
/// ground at the map center, `alt` up over `ground` where terrain is
/// drawn. Without terrain the camera circles the flat ground.
fn rise(alt: Alt, ground: Option<f32>) -> f32 {
    match ground {
        Some(g) if alt.sea => alt.m as f32 - g,
        None if !alt.eye => 0.0,
        _ => alt.m as f32,
    }
}

/// Canvas row of dots where the flat near ground ends.
fn flat_end(cam: &Camera) -> f32 {
    if cam.eye {
        cam.ground_end()
    } else {
        cam.cy - cam.fy * cam.sin_p * (1.0 - 1.0 / cam.near_end) / cam.cos_p.max(1e-4)
    }
}

/// Metres the eye stands over the sea, the ground it turns around
/// `pivot` metres up.
fn eye_height(cam: &Camera, pivot: f32) -> f32 {
    pivot.max(0.0) + cam.eye_z()
}

/// How the terrain is shaded in a frame, and the fog past the near
/// tiles: the far terrain's span, the fog and the sea's horizon, if any
/// far terrain is drawn. `None` on flat ground.
fn shading(cam: &mut Camera, bands: &Bands, palette: &ColorPalette) -> Option<Shading> {
    if !bands.terrain {
        return None;
    }
    let pivot = bands.pivot;
    let (mut lo, mut hi) = (f32::MAX, f32::MIN);
    for g in bands.ground.iter().filter_map(|t| t.grid.as_ref()) {
        (lo, hi) = (lo.min(g.lo), hi.max(g.hi));
    }
    let (lo, hi) = if lo <= hi { (lo, hi) } else { (pivot, pivot) };
    (cam.zlo, cam.zhi) = ((lo - pivot).min(0.0), (hi - pivot).max(0.0));
    let seam = cam.dist * cam.haze;
    let reach = cam.reach(pivot);
    let far = (!bands.far.is_empty()).then_some(Far {
        seam: 1.0 / seam,
        horizon: 1.0 / reach,
    });
    let eye = eye_height(cam, pivot);
    let horizon = fog::horizon(eye, cam.earth());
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
    let near = terrain::ridges(quiet);
    let outlines = (near.is_some() || far.is_some()).then_some(Outlines {
        near,
        far: far.map(|f| (f, terrain::FAR_RIDGES)),
        ball: bands.globe.is_some(),
    });
    Some(Shading {
        colors: terrain::Colors::new(palette),
        quiet,
        far,
        haze,
        outlines,
    })
}

impl<O: Out> Painter<O> {
    /// Record this painter's share of the frame's drawing under the
    /// `fog`, with the mid band's buildings `mids`.
    fn record(&mut self, f: &Frame<'_>, fog: Option<Fog>, mids: &[MidBuilding]) {
        let (cam, bands, colors) = (f.cam, f.bands, f.colors);
        if bands.terrain {
            self.mesh_terrain(cam, bands);
        }
        self.draw_ground(cam, bands, colors);
        self.draw_roads(cam, bands, f.zoom, colors, fog);
        self.draw_buildings(f, mids);
    }

    /// Mesh this painter's share of the near and far terrain tiles.
    fn mesh_terrain(&mut self, cam: &Camera, bands: &Bands) {
        let pivot = bands.pivot;
        let mut pts = std::mem::take(&mut self.pts);
        self.rec.set_slot(record::NEAR_TERRAIN);
        for i in self.mine(bands.ground.len()) {
            let t = &bands.ground[i];
            let tile = TileGround {
                grid: t.grid.as_deref(),
                pivot,
                curve: Some(Curve::new(cam, t.place)),
                far: None,
            };
            terrain::mesh(cam, t.place, tile, i as u32, &mut self.rec, &mut pts);
        }
        self.rec.set_slot(record::FAR_TERRAIN);
        for i in self.mine(bands.far.len()) {
            let t = &bands.far[i];
            let cover = (bands.ground.len() + i) as u32;
            terrain::mesh(
                cam,
                t.place,
                bands.band(cam, &t.grid, t.place, t.cells),
                cover,
                &mut self.rec,
                &mut pts,
            );
        }
        self.pts = pts;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geo::LonLat;

    pub(super) fn camera(width: usize, height: usize) -> Camera {
        let vp = Viewport {
            aspect: 1.0,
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
            ..View3d::default()
        };
        Camera::new(
            vp.center.lat,
            vp.zoom,
            view,
            width,
            height,
            tile_zoom(vp.zoom, width),
        )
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

    /// Ask `r` for the scenes of tiles `keys`, each Shinjuku's, as one
    /// frame does, and return how many it built.
    fn ask_scenes(r: &mut View3dRenderer, keys: std::ops::Range<i32>) -> usize {
        use crate::map::styler::{Schema, Styler};
        const SHINJUKU: &[u8] =
            include_bytes!("../../../../tests/fixtures/shinjuku-14-14549-6451.pbf");
        let decoded = crate::map::tile::decode::decode(SHINJUKU);
        let styler = Arc::new(Styler::new(
            crate::theme::ThemeId::Dark,
            Schema::OpenMapTiles,
        ));
        let renderer = Renderer::new(styler, "en".to_string(), 200, 120);
        let mut built = 0;
        let mut tile = |_: &TileKey, f: &mut dyn FnMut(&DecodedTile)| {
            built += 1;
            f(&decoded)
        };
        let drawn = keys.len();
        for x in keys {
            let key = TileKey::new(14, x, 0);
            let scene = r.scene(&key, &renderer, &mut tile).expect("a scene");
            r.covers.insert(key, Arc::new(Cover::new(&scene)));
        }
        r.trim_scenes(drawn);
        built
    }

    /// Scenes of Shinjuku that come to more than the bytes kept.
    fn too_many(r: &mut View3dRenderer) -> i32 {
        ask_scenes(r, 0..1);
        (KEPT_SCENE_BYTES / r.scene_bytes) as i32 + 2
    }

    #[test]
    fn kept_scenes_stay_within_their_bytes() {
        let mut r = View3dRenderer::new();
        let n = too_many(&mut r);
        for x in 1..n {
            ask_scenes(&mut r, x..x + 1);
            assert!(r.scene_bytes <= KEPT_SCENE_BYTES, "{}", r.scene_bytes);
        }
        assert!(r.scenes.len() > 1);
        assert_eq!(
            r.scene_bytes,
            r.scenes.iter().map(|(_, (s, _))| s.bytes()).sum::<usize>()
        );
        assert_eq!(r.covers.len(), r.scenes.len());
        assert!(r.covers.keys().all(|k| r.scenes.contains(k)));
        assert_eq!(ask_scenes(&mut r, n - 1..n), 0, "the last is kept");
        assert_eq!(ask_scenes(&mut r, 0..1), 1, "the first is not");
    }

    #[test]
    fn a_frames_scenes_are_kept_past_the_bytes() {
        let mut r = View3dRenderer::new();
        let n = too_many(&mut r);
        assert_eq!(ask_scenes(&mut r, 0..n), n as usize - 1);
        assert!(r.scene_bytes > KEPT_SCENE_BYTES);
        assert_eq!(ask_scenes(&mut r, 0..n), 0);
        ask_scenes(&mut r, n..n + 1);
        assert!(r.scene_bytes <= KEPT_SCENE_BYTES);
    }

    #[test]
    fn a_provisional_grid_is_drawn_and_read_again() {
        let mut r = View3dRenderer::new();
        let built = std::cell::Cell::new(0);
        let mut source = |_: &TileKey| {
            built.set(built.get() + 1);
            let mut g = Grid::from_fn(|_| 0.0);
            g.provisional = built.get() == 1;
            Some(g)
        };
        let mut source: GridSource<'_> = &mut source;
        let key = TileKey::new(14, 0, 0);
        for _ in 0..3 {
            assert!(r.grid(&key, &mut source).is_some());
        }
        assert_eq!(built.get(), 2);
    }
}
