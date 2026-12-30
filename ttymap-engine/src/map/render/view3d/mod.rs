//! Bird's-eye 3D view. Each tile's geometry is extracted once into a
//! scene; a frame projects the scenes through a perspective camera.

mod blocks;
mod bridges;
pub use self::blocks::{KeptBlocks, SentBlocks};
mod buildings;
mod camera;
mod cover;
mod deck;
mod falling;
mod fog;
pub(crate) use self::camera::tile_zoom;
mod globe;
#[cfg(test)]
mod golden_tests;
mod ground;
#[cfg(test)]
mod hold_tests;
mod labels;
mod layers;
mod lens;
pub use self::lens::{Eye, Lens, Settled};
mod look;
mod marks;
mod pack;
mod place;
mod pool;
mod record;
mod relief;
pub use self::relief::{KeptGrids, Relief, SentGrids};
mod roads;
mod scene;
#[cfg(test)]
mod seam_tests;
mod sky;
mod stands;
mod store;
mod stream;
pub use self::sky::SkyLook;
mod terrain;
mod trees;
mod tunnel;
mod walls;
mod weather;
mod world;
pub use self::world::{Wall, Waterway, World};

use crate::theme::Color;
use std::collections::HashMap;
use std::sync::{Arc, OnceLock};

use self::buildings::{Corner, Footing, MidBuilding, mid_buildings};
use self::camera::{Anchor, CORNERS, Camera, Placement, SKYLINE_M, sight};
use self::cover::{Cover, Patch};
use self::fog::{Far, Fog};
use self::layers::{Bore, Haze, Layers, Outlines, Tints, ground_tops, grow_shapes, silhouettes};
use self::look::Colors;
use self::marks::Ground as MarkGround;
use self::place::Place;
use self::pool::Pool;
use self::record::{
    BUILDINGS, DECK_EDGES, Direct, GROUND, MID_ROADS, NEAR_TERRAIN, Out, Recorder, SLOTS, WAYS,
};
use self::roads::{BAND_DENS, Kerbs, plane_of, way_end};
use self::scene::{Scene, Way};
use self::store::{FAR_COVERS, FarCover, TileStore};
use self::terrain::{Curve, FarMesh, TileGround};
use super::frame::{MapCell, MapFrame};
use super::objects::Objects;
use super::overlay::{Overlays, UserPolyline};
use super::renderer::Renderer;
use crate::config::{Sky, Weather};
use crate::geo;
use crate::map::Alt;
use crate::map::camera::SINK_DISTANCES;
use crate::map::terrain::grid::Grid;
use crate::map::tile::TileKey;
use crate::map::tile::decode::DecodedTile;
use crate::map::{Held, View3d, Viewport};
use crate::theme::ColorPalette;
use crate::theme::palette::mix;

/// Highest and lowest the terrain may stand from the pivot, in metres,
/// while choosing the tiles in sight.
const RELIEF_REACH: f32 = 4500.0;
/// Nearest the near tiles may end when too many are in sight, in camera
/// distances: looking straight down, all the ground is at one depth.
const MIN_SEAM: f32 = 1.5;
/// A near tile's ground on terrain: its grid and land cover, once in.
#[derive(Clone)]
struct NearGround {
    place: Placement,
    grid: Option<Arc<Grid>>,
    cover: Option<Arc<Cover>>,
}

/// A far terrain tile in one frame, with the water and roads of the
/// low-zoom tile that covers it: that tile's cover, the far tile's key
/// and the low-zoom tile's.
#[derive(Clone)]
struct FarTile {
    place: Placement,
    grid: Arc<Grid>,
    /// Cells across and down its mesh.
    cells: [usize; 2],
    cover: Option<(Arc<FarCover>, TileKey, TileKey)>,
}

/// A mid tile in one frame, with its terrain and its scene.
#[derive(Clone)]
struct MidTile {
    place: Placement,
    grid: Arc<Grid>,
    /// Cells across and down the mesh of the far tile it is.
    cells: [usize; 2],
    scene: Arc<Scene>,
}

/// The tiles a frame draws, band by band, with what each carries.
#[derive(Clone)]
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
    /// The known bridges' ways in reach past the near tiles' decks.
    known: Arc<Vec<bridges::Known>>,
}

impl Bands {
    /// No tiles yet, on `terrain` or flat ground around `pivot`.
    fn new(terrain: bool, pivot: f32) -> Self {
        Bands {
            scenes: Vec::new(),
            grids: Vec::new(),
            footings: Vec::new(),
            ground: Vec::new(),
            far: Vec::new(),
            mid: Vec::new(),
            terrain,
            pivot,
            globe: None,
            known: Arc::default(),
        }
    }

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

/// Whether `a` and `b` hold the same tile data, never changed in place.
fn same<T: ?Sized>(a: &Option<Arc<T>>, b: &Option<Arc<T>>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => Arc::ptr_eq(a, b),
        (a, b) => a.is_none() && b.is_none(),
    }
}

/// Whether `a` and `b` are alike item by item by `eq`.
fn alike<T>(a: &[T], b: &[T], eq: impl Fn(&T, &T) -> bool) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(x, y)| eq(x, y))
}

/// Equal when the same tiles are placed alike.
impl PartialEq for Bands {
    fn eq(&self, o: &Self) -> bool {
        let Bands {
            scenes,
            grids,
            footings,
            ground,
            far,
            mid,
            terrain,
            pivot,
            globe,
            known: _,
        } = self;
        let near = |a: &NearGround, b: &NearGround| {
            let NearGround { place, grid, cover } = a;
            *place == b.place && same(grid, &b.grid) && same(cover, &b.cover)
        };
        let far_tile = |a: &FarTile, b: &FarTile| {
            let FarTile {
                place,
                grid,
                cells,
                cover,
            } = a;
            let cover = match (cover, &b.cover) {
                (Some((c, k, on)), Some((d, l, un))) => Arc::ptr_eq(c, d) && k == l && on == un,
                (c, d) => c.is_none() && d.is_none(),
            };
            *place == b.place && Arc::ptr_eq(grid, &b.grid) && *cells == b.cells && cover
        };
        let mid_tile = |a: &MidTile, b: &MidTile| {
            let MidTile {
                place,
                grid,
                cells,
                scene,
            } = a;
            *place == b.place
                && Arc::ptr_eq(grid, &b.grid)
                && *cells == b.cells
                && Arc::ptr_eq(scene, &b.scene)
        };
        alike(scenes, &o.scenes, |(a, p), (b, q)| {
            Arc::ptr_eq(a, b) && p == q
        }) && alike(grids, &o.grids, same)
            && alike(footings, &o.footings, same)
            && alike(ground, &o.ground, near)
            && alike(far, &o.far, far_tile)
            && alike(mid, &o.mid, mid_tile)
            && (*terrain, *pivot) == (o.terrain, o.pivot)
            && *globe == o.globe
    }
}

/// Hands out the terrain grid of a tile, or `None` while it is on its way.
pub(crate) type GridSource<'a> = &'a mut dyn FnMut(&TileKey) -> Option<Grid>;

/// Hands out what to draw in place of a tile not in yet: the part of a
/// coarser tile that covers it, the same while it comes from the same
/// tile. Never fetches.
pub(crate) type StandInSource<'a> = &'a mut dyn FnMut(&TileKey) -> Option<Arc<DecodedTile>>;

/// Rows of cells in a strip of the canvas: the threads take the strips
/// one by one, so those with more to draw are shared out.
const STRIP_ROWS: usize = 4;
/// A debug build draws afresh one in this many maps drawn from a kept one.
const CHECK_EVERY: u32 = 16;
/// Steps a cell darkens toward night in, so that 256 colors are looked
/// up once each.
const NIGHT_STEPS: f32 = 32.0;

/// Threads a 3D frame is drawn on: `TTYMAP_3D_THREADS`, else
/// [`default_threads`] of the cores.
fn threads() -> usize {
    static THREADS: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    *THREADS.get_or_init(|| {
        let cores = std::thread::available_parallelism().map_or(1, |n| n.get());
        std::env::var("TTYMAP_3D_THREADS")
            .ok()
            .and_then(|n| n.parse().ok())
            .unwrap_or(default_threads(cores))
            .max(1)
    })
}

/// Half the cores from 2 up to 4, then a quarter from 4 up to 8: more
/// costs a laptop CPU, not time, and the rest is left to the app.
/// 16 cores: 8 threads 3.5 cores 51-56 fps, 4 threads 2.4 cores 52-58 fps.
fn default_threads(cores: usize) -> usize {
    match cores {
        1 => 1,
        ..=9 => (cores / 2).max(2),
        _ => (cores / 4).clamp(4, 8),
    }
}

/// How the terrain is shaded in a frame, worked out once for every band.
#[derive(Clone, PartialEq)]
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
    weather: Option<&'a weather::Air<'a>>,
    /// Canvas row of the horizon, under which nothing is sky.
    horizon: f32,
    /// Where flat ground curving away under a high eye ends in each
    /// column of cells, in dot rows; empty when it ends level.
    rim: Vec<f32>,
    /// The earth's disk in each column of dots, seen from far out.
    disk: Vec<(f32, f32)>,
}

/// Everything a frame's map is drawn from, before what moves over it:
/// frames with equal ones draw the same map. Holding the frame's tiles,
/// it keeps another from being built where one of them was freed.
#[derive(PartialEq)]
struct Still {
    cam: Camera,
    bands: Bands,
    zoom: f64,
    colors: Colors,
    palette: ColorPalette,
    shading: Option<Shading>,
    horizon: f32,
    rim: Vec<f32>,
    disk: Vec<(f32, f32)>,
    heights: bool,
}

impl Still {
    /// What the map of `f` is drawn from; with `heights`, the tiles carry
    /// building heights.
    fn new(f: &Frame<'_>, heights: bool) -> Self {
        // The sky only `pack` lays in, on every frame.
        let Frame {
            cam,
            bands,
            zoom,
            colors,
            palette,
            shading,
            sky: _,
            weather: _,
            horizon,
            rim,
            disk,
        } = f;
        Still {
            cam: (*cam).clone(),
            bands: (*bands).clone(),
            zoom: *zoom,
            colors: (*colors).clone(),
            palette: **palette,
            shading: shading.cloned(),
            horizon: *horizon,
            rim: rim.clone(),
            disk: disk.clone(),
            heights,
        }
    }
}

impl Frame<'_> {
    /// What the map in `l` packs into, under the frame's weather.
    fn cells(&self, l: &Layers) -> Vec<MapCell> {
        let dots = l.dots();
        let mut cells = pack::cells(&dots, self.colors.bg, self.colors.face, self.sky);
        if let Some(air) = self.weather {
            weather::lay(&mut cells, &dots, air);
        }
        cells
    }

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

    /// Lay the terrain's land cover into `l`, before the ground is drawn.
    fn cover(&self, l: &mut Layers) {
        if self.shading.is_some() {
            l.cover_dots(self.colors.green, self.colors.wood, self.colors.water);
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
    /// Whether near low walls get their dots, and decks are drawn, in
    /// this frame: not from inside a building.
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
    /// Which cells of a tile may hold a building that shows.
    live: Vec<bool>,
    kerbs: Kerbs,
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
            live: self.live,
            kerbs: self.kerbs,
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
    /// Its map before what moves over it, kept while the camera stands still.
    kept: Layers,
}

/// What moves over the map, drawn last: the models, then the plugin lines.
struct Over<'a> {
    models: &'a (dyn Fn(&mut Layers) + Sync),
    lines: &'a (dyn Fn(&mut Layers) + Sync),
    /// Whether the models' shapes grow, which takes the strips they are
    /// in at once.
    grows: bool,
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
    store: TileStore,
    painters: Vec<Painter>,
    strips: Vec<Strip>,
    threads: usize,
    /// The threads past this one, once a frame needs them.
    pool: Option<Pool>,
    /// Elevation the camera turns around, kept while the grids near the
    /// center are on their way.
    pivot: f32,
    /// The floor of the road tunnel the eye stood in last frame.
    bore: Option<f32>,
    /// The road tunnels of the last eye's frame, and what they were made of.
    bores: Option<(BoresKey, Arc<tunnel::Bores>)>,
    pub(crate) sky: SkyLook,
    weather: weather::Eased,
    flown: falling::Flown,
    /// Longest a frame builds from tiles, or none to build all it needs.
    pub(crate) budget: Option<std::time::Duration>,
    /// The world's time a plugin set, the sky's in place of the frame's.
    pub(crate) clock: Option<f64>,
    /// Labels a model kept off, and when one was last near them.
    held: HashMap<String, f64>,
    /// The shades in 256 colors of models' faces by color, kept across frames.
    shades: HashMap<Color, [Color; marks::SHADES]>,
    /// Colors in 256 colors darkened toward night, by the night's color
    /// and the step, kept across frames.
    nights: HashMap<(Color, Color, u8), Color>,
    /// What the last frame's map was drawn from, and whether the strips
    /// keep that map.
    still: Option<Still>,
    kept: bool,
    /// Maps drawn from what was kept since it was kept.
    repaints: u32,
    #[cfg(test)]
    drawn: Option<(Camera, Anchor)>,
    /// The cells the last frame laid a star in, shown or hidden.
    #[cfg(test)]
    laid: Vec<usize>,
    kept_up: KeptUp,
}

/// How far the point a held camera circles was lifted off the height
/// held, kept from frame to frame.
#[derive(Default)]
struct KeptUp {
    /// The hold, where the map center was, the height the held pivot
    /// has come back to, and the lift over it the ground asked.
    last: Option<(Held, geo::LonLat, f32, f32)>,
}

impl KeptUp {
    /// For a camera held by `held`, over the anchor `at`, standing
    /// `dist` metres from its pivot: the height the pivot comes back to,
    /// from the held height toward `target` with distance moved, and the
    /// lift the frames before kept, coming down the same.
    fn kept(&self, held: Held, at: &Anchor, target: f32, dist: f32) -> (f32, f32) {
        match self.last {
            Some((was, at_was, base, lift)) if (was.m, was.lift) == (held.m, held.lift) => {
                let moved = at.place(at_was).map_or(f64::INFINITY, |[e, n]| e.hypot(n));
                let k = (-moved / (SINK_DISTANCES * f64::from(dist))).exp() as f32;
                (target + (base - target) * k, lift * k)
            }
            _ => (held.m as f32, 0.0),
        }
    }
}

/// The height `h` of the ground over `pivot`.
fn over_pivot(h: Option<f32>, pivot: f32) -> Option<f32> {
    h.map(|h| h - pivot)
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
            store: TileStore::new(),
            painters: Vec::new(),
            strips: Vec::new(),
            threads: threads.max(1),
            pool: None,
            pivot: 0.0,
            bore: None,
            bores: None,
            sky: SkyLook::OFF,
            weather: weather::Eased::default(),
            flown: falling::Flown::default(),
            budget: None,
            clock: None,
            held: HashMap::new(),
            shades: HashMap::new(),
            nights: HashMap::new(),
            still: None,
            kept: false,
            repaints: 0,
            #[cfg(test)]
            drawn: None,
            #[cfg(test)]
            laid: Vec::new(),
            kept_up: KeptUp::default(),
        }
    }

    /// Ease to `weather` from the next frame on.
    pub(crate) fn set_weather(&mut self, weather: Weather) {
        self.weather.set(weather);
    }

    /// Drop the extracted scenes, which carry theme colors and leave out
    /// hidden layers.
    pub fn forget(&mut self) {
        self.store.forget();
        self.still = None;
        self.kept = false;
        for s in &mut self.strips {
            s.kept = Layers::default();
        }
    }

    /// Drop what was built from tile `key`, which has been replaced.
    pub fn forget_tile(&mut self, key: &TileKey) {
        self.store.forget_tile(key);
    }

    #[cfg(test)]
    pub fn forget_grids(&mut self) {
        self.store.forget_grids();
    }

    /// The tiles what was drawn since the last call is built from.
    pub fn take_used(&mut self) -> std::collections::HashSet<TileKey> {
        self.store.take_used()
    }

    /// The tiles anything kept is built from.
    pub fn sources(&self) -> std::collections::HashSet<TileKey> {
        self.store.sources()
    }

    #[cfg(test)]
    pub(crate) fn kept_scenes(&self) -> usize {
        self.store.kept_scenes()
    }

    /// The tiles the last frame put off building from, and those whose
    /// grid it drew without reading.
    pub(crate) fn put_off(
        &self,
    ) -> (
        &std::collections::HashSet<TileKey>,
        &std::collections::HashSet<TileKey>,
    ) {
        self.store.put_off()
    }

    /// Whether the last frame put off a build the next one may make.
    pub(crate) fn unfinished(&self) -> bool {
        self.store.unfinished()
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
        self.store.begin(self.budget);
        let (vp, view) = (f.vp, f.view);
        let (width, height) = (f.renderer.width(), f.renderer.height());
        let screen = (width, height, vp.aspect);
        let (probe, at, _) = camera::frame(vp.center, vp.zoom, view, screen, 0.0);
        let keep = kept(view.alt);
        let ground = terrain.as_mut().map(|source| {
            if keep == 0.0 {
                self.pivot = 0.0;
                return 0.0;
            }
            let c = geo::ll2tile(vp.center.lon, vp.center.lat, at.z);
            let grid = geo::tile_grid_size(at.z);
            if let Some(p) = terrain::pivot((c.x, c.y), probe.eye, |tx, ty| {
                (0..grid).contains(&ty).then_some(())?;
                self.store
                    .grid(&TileKey::new(at.z, tx.rem_euclid(grid), ty), source)
            }) {
                self.pivot = p;
            }
            self.pivot * keep
        });
        // An eye in a road tunnel stands over its floor, under the hill.
        let ground = match (self.bore, view.alt) {
            (Some(floor), Some(a))
                if a.eye && a.sea && (floor..=floor + tunnel::ROOF).contains(&(a.m as f32)) =>
            {
                self.pivot = floor;
                ground.map(|_| floor * keep)
            }
            _ => ground,
        };
        let held = vp.hold.filter(|_| view.alt.is_none() && !probe.eye);
        let rise = match (held, view.alt) {
            (Some(h), _) => ground.map_or(0.0, |g| h.m - f64::from(g)),
            (None, alt) => alt.map_or(0.0, |a| rise(a, ground)),
        };
        let (mut cam, at, zoom) = camera::frame(vp.center, vp.zoom, view, screen, rise as f32);
        let (bands, mut relief) =
            self.gather(f, at, &mut cam, &mut tile, &mut stand_in, &mut terrain);
        relief.rise = rise;
        relief.aspect = vp.aspect;
        relief.held = held;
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
        let relief = Arc::new(relief);
        let world = self.clock.unwrap_or(time);
        let (width, height) = (renderer.width(), renderer.height());
        let z = at.z;
        let truecolor = self.sky.truecolor;
        let mut palette = renderer.styler().palette().in_3d(truecolor);
        let eye = eye_height(&cam, bands.pivot);
        let (weather, easing) = self.weather.at(time);
        let skies = self.sky.when != Sky::Off;
        let look = weather::Look::new(&weather, eye).filter(|_| skies);
        let mut moving = easing && skies && weather::under(eye) > 0.0;
        let over = look.map_or(palette, |w| w.palette(&palette, truecolor));
        let air = look.and_then(|w| Some((w, sky::air(&self.sky, &over, vp.center, world)?)));
        if let Some((w, far)) = air.filter(|_| truecolor) {
            palette.sky = mix(palette.sky, far, w.gray);
        }
        let stands = falling::eye(&cam, vp.center, eye);
        let speed = self.flown.to(stands, time);
        let (palette, over) = (&palette, &over);
        let colors = Colors::new(palette);
        // The ground ends `reach` away, under the eye's level by its
        // height over that far and by the earth curving away.
        let dip = fog::dip(eye, cam.reach(bands.pivot), cam.earth());
        let eye = f64::from(eye);
        let paint =
            sky::Paint::new(&self.sky, over, &cam, dip, eye, vp.center, world).or_else(|| {
                let sky = &self.sky;
                bands
                    .globe
                    .as_ref()
                    .and_then(|_| sky::Paint::zenith(sky, over, &cam, eye, vp.center, world))
            });
        let mut paint = paint;
        if let Some(p) = paint.as_mut() {
            let turn = || match &bands.globe {
                Some(g) => g.rot(),
                None => globe::Globe::new(&cam, &at, bands.pivot).rot(),
            };
            p.stars(&self.sky, over, &cam, turn, dip, eye, vp.center, world);
        }
        #[cfg(test)]
        {
            self.laid = paint.as_ref().map_or_else(Vec::new, sky::Paint::laid);
        }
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
        let daylight = sky::Daylight::new(&self.sky, eye, vp.center, world);
        let disk = bands.globe.as_ref().map_or_else(Vec::new, |g| g.disk(&cam));
        let rim = if disk.is_empty() { rim } else { Vec::new() };
        let shading = shading(&mut cam, &bands, palette);
        let mut air = air.map(|(w, far)| weather::Air::new(&cam, w, far, palette, truecolor));
        let mut frame = Frame {
            cam: &cam,
            bands: &bands,
            zoom,
            colors: &colors,
            palette,
            shading: shading.as_ref(),
            sky: paint.as_ref(),
            weather: None,
            horizon,
            rim,
            disk,
        };
        let heights = z == geo::MAX_TILE_ZOOM;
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
        let shadowed = world::World::ground(z, relief.clone());
        let ground = MarkGround {
            place: Place {
                cam: &cam,
                relief: &relief,
                at,
                globe: bands.globe.as_ref(),
            },
            truecolor,
            shades: &shades,
            daylight,
            world: &shadowed,
            eye: cam.eye.then(|| marks::Eye {
                at: vp.center,
                high: relief.rise.max(f64::from(camera::EYE_CLEAR)),
                heading: view.heading,
            }),
        };
        let bores = cam.eye.then(|| self.bores(&relief, at.z));
        let bores = bores.filter(|b| !b.is_empty());
        let c = geo::ll2tile(vp.center.lon, vp.center.lat, at.z);
        let eye = (f64::from(relief.pivot) + relief.rise) as f32;
        let was = self.bore.is_some();
        self.bore = bores
            .as_ref()
            .and_then(|b| b.eye_floor([c.x, c.y], eye, was));
        let inside = self.bore.is_some();
        if let Some(air) = air.as_mut().filter(|_| !inside) {
            let falling = air.falling(stands, speed, time);
            if falling.any() {
                moving = true;
                air.fell = self.cast(&cam, &falling);
            }
        }
        frame.weather = air.as_ref();
        // Built once a strip has a bore to show, by the first that does.
        let seen = OnceLock::new();
        let seen = || {
            seen.get_or_init(|| {
                let bores = bores.as_deref().expect("a bore to show");
                bore_seen(
                    bores,
                    &cam,
                    &at,
                    vp.center,
                    &ground.place,
                    &colors,
                    truecolor,
                    inside,
                )
            })
        };
        let sextants = self.sky.blocks;
        let laid = ground.models(objects.models());
        let models = |l: &mut Layers| {
            l.sextants = sextants;
            if bores.is_some() && !inside {
                l.open_mouths();
            }
            l.bore = if inside { Bore::Inside } else { Bore::Outside };
            if bores.is_some() && l.bore_seen() {
                for (ring, plane, color) in &seen().1 {
                    l.fill_floor(ring, *plane, *color, BAND_DENS);
                }
            }
            l.bore = Bore::No;
            laid.fill(l);
        };
        let lines = |l: &mut Layers| {
            // From outside, a bore shows only through its mouths.
            l.bore = if inside { Bore::Inside } else { Bore::Outside };
            if bores.is_some() && l.bore_seen() {
                for line in &seen().0 {
                    ground.line(line, l);
                }
            }
            l.bore = Bore::No;
            for line in &f.overlays.lines {
                ground.line(line, l);
            }
        };
        let over = Over {
            models: &models,
            lines: &lines,
            grows: sextants && objects.models().any(|m| !m.faces.is_empty()),
        };
        let still = Still::new(&frame, heights);
        // Kept once two frames in a row draw the same map.
        let again = self.still.as_ref() == Some(&still);
        let mut cells = if inside {
            (self.kept, self.repaints) = (false, 0);
            self.draw_bore(&frame, &over)
        } else if again && self.kept {
            self.repaints += 1;
            // A debug build now and then draws the map afresh too.
            if cfg!(debug_assertions) && self.repaints % CHECK_EVERY == 1 {
                let fresh = self.draw_map(&frame, heights, &over, false);
                let cells = self.repaint(&frame, &over);
                assert!(fresh == cells, "the kept map is stale");
                cells
            } else {
                self.repaint(&frame, &over)
            }
        } else {
            (self.kept, self.repaints) = (again, 0);
            self.draw_map(&frame, heights, &over, again)
        };
        self.still = Some(still);
        let (cols, rows) = (width / 2, height / 4);
        if let Some(day) = daylight {
            let night = sky::night(palette, truecolor);
            let dots = self.strips.iter().flat_map(|s| s.layers.model_dots());
            let models = labels::Models::new(cols, rows, width, dots.copied());
            let own;
            let ball = match &bands.globe {
                Some(g) => g,
                None => {
                    own = globe::Globe::new(&cam, &at, bands.pivot);
                    &own
                }
            };
            for (i, cell) in cells.iter_mut().enumerate() {
                let (row, col) = (i / cols, i % cols);
                if models.at(row, col) {
                    continue;
                }
                let x = col as f32 * 2.0 + 1.0;
                let Some(up) = ball.up(&cam, x, row as f32 * 4.0 + 2.0) else {
                    continue;
                };
                let step = (day.dark(up) * NIGHT_STEPS).round() as u8;
                if step == 0 {
                    continue;
                }
                for c in [&mut cell.fg, &mut cell.bg] {
                    if *c == Color::NONE {
                        continue;
                    }
                    let t = f32::from(step) / NIGHT_STEPS;
                    *c = if truecolor {
                        mix(*c, night, t)
                    } else {
                        *self
                            .nights
                            .entry((*c, night, step))
                            .or_insert_with(|| mix(*c, night, t))
                    };
                }
            }
        }
        if objects.models().any(|m| m.shadow) {
            let dots = self.strips.iter().flat_map(|s| s.layers.shadow_dots());
            let models = self.strips.iter().flat_map(|s| s.layers.model_dots());
            let black = Color::Rgb([0, 0, 0]);
            pack::shadow(&mut cells, cols, width, dots, models.copied(), |c, t| {
                let step = (t * NIGHT_STEPS).round() as u8;
                if truecolor {
                    mix(c, black, t)
                } else {
                    *self
                        .nights
                        .entry((c, black, step))
                        .or_insert_with(|| mix(c, black, f32::from(step) / NIGHT_STEPS))
                }
            });
        }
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
                (air.is_none() || !truecolor).then_some((colors.bg, colors.face)),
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
            relief: Some(relief),
            credits: None,
            labels: placed,
            places: Vec::new(),
            street: None,
            missing: 0,
            render_ms: 0.0,
            inset: None,
            moving,
        }
    }

    /// The road tunnels drawn from `relief`, kept while what they are
    /// made of stays.
    fn bores(&mut self, relief: &Relief, z: u32) -> Arc<tunnel::Bores> {
        let key = (z, relief.bores_key());
        match &self.bores {
            Some((k, b)) if *k == key => b.clone(),
            _ => {
                let b = Arc::new(tunnel::Bores::new(relief, z));
                self.bores = Some((key, b.clone()));
                b
            }
        }
    }

    /// The frame with the eye in a road tunnel: no map, the hill all
    /// round, only what `over` draws, its bore's lines among them.
    fn draw_bore(&mut self, f: &Frame<'_>, over: &Over<'_>) -> Vec<MapCell> {
        let h = f.cam.h as usize;
        self.strips.resize_with(1, Strip::default);
        let l = &mut self.strips[0].layers;
        f.reset(l, 0..h);
        l.sky = 0;
        (over.models)(l);
        grow_shapes(&mut [&mut *l]);
        (over.lines)(l);
        // On the dark of a mouth's face, as seen through it from outside.
        let cells = pack::cells(&l.dots(), f.colors.face, f.colors.face, None);
        self.strips[0].cells.clone_from(&cells);
        cells
    }

    /// Draw the frame's map, with `over` drawing what comes in front last;
    /// the cells of the whole canvas. With `heights`, the tiles carry
    /// building heights; with `keep`, the strips keep the map.
    fn draw_map(
        &mut self,
        f: &Frame<'_>,
        heights: bool,
        over: &Over<'_>,
        keep: bool,
    ) -> Vec<MapCell> {
        if self.threads == 1 {
            self.draw_alone(f, heights, over, keep)
        } else {
            self.record(f, heights);
            self.paint(f, over, keep)
        }
    }

    /// What falls in the cells of `cam`'s canvas, each thread casting its
    /// share of the drops.
    fn cast(&mut self, cam: &Camera, falling: &falling::Falling) -> Vec<Vec<falling::Fell>> {
        let n = self.threads.max(1);
        let mut shares: Vec<_> = (0..n).map(|k| (k, Vec::new())).collect();
        if n == 1 {
            shares[0].1 = falling.cast(cam, (0, 1));
        } else {
            let pool = self.pool.get_or_insert_with(|| Pool::new(n - 1));
            share(pool, &mut shares, |(k, fell)| {
                *fell = falling.cast(cam, (*k, n))
            });
        }
        shares.into_iter().map(|(_, fell)| fell).collect()
    }

    /// The map the strips keep with `over` drawing what moves over it;
    /// the cells of the whole canvas.
    fn repaint(&mut self, f: &Frame<'_>, over: &Over<'_>) -> Vec<MapCell> {
        let mut cells = Vec::new();
        // Too little to share out: waking the threads costs more.
        for s in &mut self.strips {
            s.layers.clone_from(&s.kept);
            (over.models)(&mut s.layers);
        }
        let mut layers: Vec<_> = self.strips.iter_mut().map(|s| &mut s.layers).collect();
        grow_shapes(&mut layers);
        for s in &mut self.strips {
            (over.lines)(&mut s.layers);
            s.cells = f.cells(&s.layers);
            cells.extend_from_slice(&s.cells);
        }
        cells
    }

    /// Draw the frame on this thread alone, straight into one strip
    /// holding the whole canvas, with `over` drawing what comes in front
    /// last; its cells. With `heights`, the tiles carry building heights;
    /// with `keep`, the strip keeps the map.
    fn draw_alone(
        &mut self,
        f: &Frame<'_>,
        heights: bool,
        over: &Over<'_>,
        keep: bool,
    ) -> Vec<MapCell> {
        let (w, h) = (f.cam.w as usize, f.cam.h as usize);
        let (cam, bands, colors, sky) = (f.cam, f.bands, f.colors, f.palette.sky);
        let mids = f.mids(heights);
        self.strips.resize_with(1, Strip::default);
        self.painters.resize_with(1, Painter::default);
        let Strip {
            layers: l, kept, ..
        } = &mut self.strips[0];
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
        if bands.terrain {
            p.draw_trees(cam, bands, colors);
        }
        let d = &mut p.rec;
        record::play(&[&d.later], DECK_EDGES..SLOTS, 0, d.l, &patches, &mut tints);
        if keep {
            kept.clone_from(d.l);
        }
        (over.models)(d.l);
        grow_shapes(&mut [&mut *d.l]);
        (over.lines)(d.l);
        let cells = f.cells(d.l);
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
    /// comes in front last; the cells of the whole canvas. With `keep`,
    /// the strips keep the map.
    fn paint(&mut self, f: &Frame<'_>, over: &Over<'_>, keep: bool) -> Vec<MapCell> {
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
        let finish = |s: &mut Strip| {
            (over.lines)(&mut s.layers);
            s.cells = f.cells(&s.layers);
        };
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
            if keep {
                s.kept.clone_from(l);
            }
            (over.models)(l);
            // Shapes grow only over models' lines, each in a strip with shaped
            // dots: only those strips wait for them.
            if !over.grows || l.shaped_dots().is_empty() {
                finish(s);
            }
        });
        if over.grows {
            let mut layers: Vec<_> = self.strips.iter_mut().map(|s| &mut s.layers).collect();
            grow_shapes(&mut layers);
            for s in &mut self.strips {
                if !s.layers.shaped_dots().is_empty() {
                    finish(s);
                }
            }
        }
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
        let keep = kept(alt);
        let under = self.pivot * keep;
        let mut pivot = under;
        if let Some(source) = terrain.as_mut() {
            // An eye stands where it was put, over the ground.
            if !cam.eye {
                pivot = alt.map_or(under, |a| a.above_sea(f64::from(under)) as f32);
                let mut ground = |[east, north]: [f32; 2]| {
                    if keep == 0.0 {
                        return Some(0.0);
                    }
                    let (x, y) = at.tile(east, north);
                    let (tx, ty) = (x.floor(), y.floor());
                    (0.0..f64::from(grid)).contains(&ty).then_some(())?;
                    let key = TileKey::new(z, (tx as i32).rem_euclid(grid), ty as i32);
                    let g = self.store.grid(&key, source)?;
                    Some(g.at([(x - tx) as f32, (y - ty) as f32]) * keep)
                };
                match f.vp.hold.filter(|_| alt.is_none()) {
                    Some(h) => {
                        let lift0 = h.lift as f32;
                        let rest = cam
                            .clear_of(|p| over_pivot(ground(p), under))
                            .max(cam.sight_of(|p| over_pivot(ground(p), under)));
                        // Where the camera at rest would circle, with the
                        // lift it began the move with.
                        let target = under + rest - lift0;
                        let (base, kept) = self.kept_up.kept(h, &at, target, cam.dist);
                        // Seeing the pivot over the ground between takes
                        // the camera no higher than it would stand at rest.
                        let sight = cam
                            .sight_of(|p| over_pivot(ground(p), base))
                            .min(target - base + lift0);
                        let need = cam.clear_of(|p| over_pivot(ground(p), base)).max(sight) - lift0;
                        let up = need.max(kept);
                        pivot = base + up;
                        self.kept_up.last = Some((h, f.vp.center, base, up));
                        lift = lift0;
                        cam.raise(lift);
                    }
                    None => {
                        self.kept_up = KeptUp::default();
                        lift = cam.climb(|p| over_pivot(ground(p), pivot));
                    }
                }
                log::debug!("camera climbs {lift:.0} m");
            }
            let ground = under - pivot;
            (cam.zlo, cam.zhi) = (ground - RELIEF_REACH, ground + RELIEF_REACH);
        } else if !cam.eye {
            // A camera laid down level keeps over flat ground too.
            lift = cam.climb(|_| Some(0.0));
        }
        cam.set_sea(pivot.max(0.0));
        let share = globe::share(cam, pivot);
        if share == Some(1.0) {
            cam.end_near(globe::near_end(cam, cam.near_end, 1.0));
            let mut bands = Bands::new(false, pivot);
            let mut g = self.store.globe(cam, &at, pivot, renderer, tile);
            g.whole(cam);
            bands.globe = Some(g);
            let relief = Relief::new(renderer.width(), renderer.height(), cam.near_end, pivot);
            return (bands, relief);
        }

        // No near ground past the horizon: the earth hides it.
        let reach = cam.reach(pivot);
        let ahead = reach - cam.dist * cam.cos_p;
        let horizon = cam.depth(ahead, -pivot.max(0.0) - cam.bend().drop(0.0, ahead));
        if reach < cam.dist * cam.near_end && horizon > 0.0 {
            cam.end_near(cam.near_end.min(horizon / cam.dist));
        }
        if let Some(s) = share {
            cam.end_near(globe::near_end(cam, cam.near_end, s));
        }
        let tiles = sight(cam, &at, terrain.is_some().then(|| cam.reach(pivot)));
        if let Some(seam) = tiles.seam {
            cam.end_near(cam.near_end.min((seam / cam.dist).max(cam.seen(MIN_SEAM))));
        }
        let cam = &*cam;
        let near: Vec<_> = (tiles.near.into_iter())
            .map(|(tx, ty, place)| (TileKey::new(z, tx.rem_euclid(grid), ty), place))
            .collect();
        // Ask for the near tiles before the far ground's, so they load first.
        for (key, _) in &near {
            if !self.store.has_scene(key) {
                tile(key, &mut |_| {});
            }
        }
        let mut relief = Relief::new(renderer.width(), renderer.height(), cam.near_end, pivot);
        relief.lift = lift;
        let mut bands = Bands::new(terrain.is_some(), pivot);
        let mut g = Gather {
            store: &mut self.store,
            at,
            cam,
            renderer,
            tile,
            stand_in,
            bands: &mut bands,
            relief: &mut relief,
        };
        let keys: Vec<TileKey> = near.iter().map(|(key, _)| key.clone()).collect();
        // Near tiles first: a frame out of time builds the largest first.
        g.near(near, terrain.as_mut());
        if let Some(source) = terrain.as_mut().filter(|_| share.is_none()) {
            g.far(&tiles.far, source);
        }
        if let Some(source) = terrain.as_mut().filter(|_| share.is_none()) {
            g.mid(tiles.mid, z, source);
        }
        if let Some(source) = terrain
            .as_mut()
            .filter(|_| f.vp.hold.is_some_and(|h| h.settle))
        {
            self.settle_ground(cam, &at, &mut relief, source);
        }
        if share.is_none() {
            let held: Vec<TileKey> = keys
                .into_iter()
                .filter(|k| self.store.has_scene(k))
                .collect();
            bands.known = Arc::new(bridges::known(&at, cam.reach(pivot), &held));
        }
        self.store.trim_scenes(bands.scenes.len() + bands.mid.len());
        bands.globe = share.map(|_| self.store.globe(cam, &at, pivot, renderer, tile));
        (bands, relief)
    }
}

impl View3dRenderer {
    /// Hand the frame of a held camera about to be put back on the
    /// ground the grids a camera at rest there reads, in sight or not:
    /// about the eye, and down the line of sight to far past the center.
    fn settle_ground(
        &mut self,
        cam: &Camera,
        at: &Anchor,
        relief: &mut Relief,
        source: &mut GridSource<'_>,
    ) {
        const AROUND: f64 = 2.0;
        const MOST: f64 = 8.0;
        let back = cam.dist * cam.cos_p;
        let points = [-back, 0.0, SETTLE_AHEAD * cam.dist].map(|y| {
            let [east, north] = cam.unturn([0.0, y]);
            at.tile(east, north)
        });
        let (x0, x1) = points
            .iter()
            .fold((f64::MAX, f64::MIN), |(a, b), p| (a.min(p.0), b.max(p.0)));
        let (y0, y1) = points
            .iter()
            .fold((f64::MAX, f64::MIN), |(a, b), p| (a.min(p.1), b.max(p.1)));
        let (cx, cy) = (points[0].0, points[0].1);
        let clamp = |v: f64, c: f64| v.clamp(c - MOST, c + MOST);
        let grid = geo::tile_grid_size(at.z);
        let (xs, xe) = (
            clamp(x0 - AROUND, cx).floor() as i32,
            clamp(x1 + AROUND, cx).floor() as i32,
        );
        let (ys, ye) = (
            clamp(y0 - AROUND, cy).floor() as i32,
            clamp(y1 + AROUND, cy).floor() as i32,
        );
        for ty in ys.max(0)..=ye.min(grid - 1) {
            for tx in xs..=xe {
                let key = TileKey::new(at.z, tx.rem_euclid(grid), ty);
                if let Some(g) = self.store.grid(&key, source) {
                    relief.add(&key, &g);
                }
            }
        }
    }
}

/// Camera distances past the center the frame of a held camera about to
/// be put back on the ground hands grids out to: where its line of sight
/// may meet the ground.
const SETTLE_AHEAD: f32 = 4.0;

/// What gathers a frame's tiles into its bands: the tiles kept, what
/// hands out those not kept, and the bands and relief it fills.
struct Gather<'a, 's, T> {
    store: &'a mut TileStore,
    at: Anchor,
    cam: &'a Camera,
    renderer: &'a Renderer,
    tile: &'a mut T,
    stand_in: &'a mut Option<StandInSource<'s>>,
    bands: &'a mut Bands,
    relief: &'a mut Relief,
}

impl<T: FnMut(&TileKey, &mut dyn FnMut(&DecodedTile))> Gather<'_, '_, T> {
    /// Draw the held scene of tile `key` at `place`, on its own ground
    /// if its grid and cover are held: whether it is.
    fn place_held(
        &mut self,
        key: &TileKey,
        (scene, cover, g): store::Held,
        place: Placement,
    ) -> bool {
        let footing = (g.as_ref()).map(|g| self.store.footing(key, &scene, g, true));
        let grounded = match (&g, cover) {
            (Some(g), Some(cover)) => {
                self.bands.ground.push(NearGround {
                    place,
                    grid: Some(g.clone()),
                    cover: Some(cover),
                });
                true
            }
            _ => false,
        };
        self.bands.scenes.push((scene, place));
        self.bands.grids.push(g);
        self.bands.footings.push(footing);
        grounded
    }

    /// The far terrain tiles `tiles` whose grid is in, each with the
    /// water and roads of the low-zoom tile over it, if among the first
    /// `FAR_COVERS` of those and in.
    fn far(&mut self, tiles: &[(TileKey, Placement, f32)], source: &mut GridSource<'_>) {
        let (cam, pivot) = (self.cam, self.bands.pivot);
        // The ground past the near tiles drops with the earth's curve.
        let curve = cam.bend();
        let mut asked = Vec::new();
        for (key, place, _) in tiles {
            if let Some(g) = self.store.grid(key, source) {
                let cells = terrain::cells(cam, *place, &g, pivot, curve);
                self.relief.add_far(key, &g, cells);
                let on = cover::cover_key(key);
                if !asked.contains(&on) && asked.len() < FAR_COVERS {
                    asked.push(on.clone());
                }
                let cover = if asked.contains(&on) {
                    self.store.far_cover(&on, self.renderer, self.tile)
                } else {
                    None
                };
                self.bands.far.push(FarTile {
                    place: *place,
                    grid: g,
                    cells,
                    cover: cover.map(|c| (c, key.clone(), on)),
                });
            }
        }
        log::debug!(
            "far terrain: {} tiles, {} drawn",
            tiles.len(),
            self.bands.far.len()
        );
    }

    /// The near tiles `near` with a scene, or a stand-in's, and on
    /// `terrain` the ground of each.
    fn near(&mut self, near: Vec<(TileKey, Placement)>, mut terrain: Option<&mut GridSource<'_>>) {
        let mut drawn = Vec::new();
        let mut bare = Vec::new();
        let [east, north] = self.cam.unturn([0.0, -self.cam.dist * self.cam.cos_p]);
        for (key, place) in near {
            let g = (terrain.as_mut()).and_then(|source| self.store.grid(&key, source));
            if let Some(g) = &g {
                self.relief.add(&key, g);
            }
            let scene = self.store.scene(&key, false, self.renderer, self.tile);
            let part = match (&scene, self.stand_in.as_mut()) {
                (None, Some(source)) => self.store.stand_in(&key, self.renderer, source),
                _ => None,
            };
            if terrain.is_some() {
                let cover = match (&scene, &part) {
                    (Some(s), _) => self.store.cover(&key, s),
                    (None, Some((_, c))) => Some(c.clone()),
                    (None, None) => None,
                };
                if let Some(c) = &cover
                    && place.near(east, north, stands::FAR_M)
                    && c.trees.any()
                {
                    self.relief.add_trees(&key, &c.trees);
                }
                self.bands.ground.push(NearGround {
                    place,
                    grid: g.clone(),
                    cover,
                });
            }
            let standing = part.is_some();
            match &scene {
                None if part.is_none() => bare.push((key.clone(), self.bands.ground.len())),
                _ => drawn.push(key.clone()),
            }
            if let Some(scene) = scene.or(part.map(|(s, _)| s)) {
                // A stand-in has no buildings to stand on its grid.
                let footing = (g.as_ref()).map(|g| self.store.footing(&key, &scene, g, standing));
                self.relief.add_blocks(&key, &scene.blocks);
                self.bands.scenes.push((scene, place));
                self.bands.grids.push(g);
                self.bands.footings.push(footing);
            }
        }
        self.held_in_place(&drawn, bare);
    }

    /// For the near tiles `bare`, each with the count of near grounds
    /// up to its own, with nothing to draw: the held scene of the tile
    /// they are part of, up to three zooms coarser, where no tile of it
    /// in `drawn` has one, else those of all its parts one or two zooms
    /// finer; each on its own ground if its grid is held too.
    fn held_in_place(&mut self, drawn: &[TileKey], bare: Vec<(TileKey, usize)>) {
        let grid = geo::tile_grid_size(self.at.z);
        // Each held tile placed, and whether on its own ground.
        let mut placed: Vec<(TileKey, bool)> = Vec::new();
        let mut covered = Vec::new();
        for (key, ground) in bare {
            // The tile's column unwrapped as the near tiles are, around the center.
            let wraps = ((self.at.cx - f64::from(key.x)) / f64::from(grid)).round() as i32;
            let ux = key.x + wraps * grid;
            let mut found = false;
            for d in 1..=3.min(key.z) {
                let up = key.ancestor(d);
                if let Some(&(_, grounded)) = placed.iter().find(|(k, _)| *k == up) {
                    if grounded {
                        covered.push(ground);
                    }
                    break;
                }
                if drawn.iter().any(|k| k.ancestor(d) == up) {
                    continue;
                }
                let Some(held) = self.store.held(&up) else {
                    continue;
                };
                let place = self.at.placement(up.z, f64::from(ux >> d), f64::from(up.y));
                let grounded = self.place_held(&up, held, place);
                if grounded {
                    covered.push(ground);
                }
                placed.push((up, grounded));
                found = true;
                break;
            }
            for d in 1..=2 {
                if found {
                    break;
                }
                let n = 1i32 << d;
                let parts: Option<Vec<_>> = (0..n * n)
                    .map(|p| {
                        let k = TileKey::new(key.z + d, n * key.x + p % n, n * key.y + p / n);
                        Some((self.store.held(&k)?, p))
                    })
                    .collect();
                let Some(parts) = parts else { continue };
                let s = f64::from(n);
                let fine = Anchor::new(self.at.cx * s, self.at.cy * s, self.at.z + d);
                let mut all = true;
                for (held, p) in parts {
                    let k = TileKey::new(key.z + d, n * key.x + p % n, n * key.y + p / n);
                    let (x, y) = (n * ux + p % n, k.y);
                    let place = fine.placement(k.z, f64::from(x), f64::from(y));
                    all &= self.place_held(&k, held, place);
                }
                if all {
                    covered.push(ground);
                }
                found = true;
            }
        }
        // Under held tiles' ground, the bare tiles' own goes.
        let mut i = 0;
        self.bands.ground.retain(|_| {
            i += 1;
            !covered.contains(&i)
        });
    }

    /// The mid tiles `mids` whose grid is in and whose ground may show,
    /// with a scene or a stand-in's: a light one unless it may soon be
    /// one of the near tiles, at zoom `z`.
    fn mid(&mut self, mids: Vec<(TileKey, Placement)>, z: u32, source: &mut GridSource<'_>) {
        let (cam, pivot) = (self.cam, self.bands.pivot);
        let curve = cam.bend();
        for (key, place) in mids {
            let Some(g) = self.store.grid(&key, source) else {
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
            let nearest = CORNERS
                .map(|c| cam.depth(place.ground(cam, c)[1], 0.0))
                .into_iter()
                .fold(f32::MAX, f32::min);
            let scene = self
                .store
                .scene(
                    &key,
                    !comes_near(&key, z, nearest, cam),
                    self.renderer,
                    self.tile,
                )
                .or_else(|| {
                    let source = self.stand_in.as_mut()?;
                    Some(self.store.stand_in(&key, self.renderer, source)?.0)
                });
            if let Some(scene) = scene {
                self.bands.mid.push(MidTile {
                    place,
                    grid: g,
                    cells,
                    scene,
                });
            }
        }
        log::debug!("mid band: {} tiles drawn", self.bands.mid.len());
    }
}

/// Near ranges within which a mid tile of the near tiles' zoom gets its
/// full scene: built only once it came near, with its cover and footing,
/// it slowed that frame of a flight.
const SOON: f32 = 1.2;

/// Whether the mid tile `key`, its nearest corner `nearest` metres deep,
/// may soon be one of the near tiles, at zoom `z`.
fn comes_near(key: &TileKey, z: u32, nearest: f32, cam: &Camera) -> bool {
    key.z == z && nearest < SOON * cam.near_end * cam.dist
}

/// Metres up from which the ground under the camera fades to the sea,
/// and past which no grid is read for it: above every aircraft's
/// ceiling but the shuttle's, and three times the highest ground.
const FAR_ABOVE: (f64, f64) = (20_000.0, 30_000.0);

/// How much of the ground's height under the camera counts at `alt`:
/// all of it low, none far above it.
fn kept(alt: Option<Alt>) -> f32 {
    let Some(a) = alt else { return 1.0 };
    let t = ((a.m - FAR_ABOVE.0) / (FAR_ABOVE.1 - FAR_ABOVE.0)).clamp(0.0, 1.0);
    (1.0 - t * t * (3.0 - 2.0 * t)) as f32
}

/// Metres the point the camera circles, or an eye, stands over the
/// ground at the map center, `alt` up over `ground` where terrain is
/// drawn. Without terrain the camera circles the flat ground.
fn rise(alt: Alt, ground: Option<f32>) -> f64 {
    match ground {
        Some(g) if alt.sea => alt.m - f64::from(g),
        None if !alt.eye => 0.0,
        _ => alt.m,
    }
}

/// Metres of a road tunnel's bore drawn round an eye in it.
const BORE_SEEN_M: f64 = 400.0;

/// The lines of the bores within `BORE_SEEN_M` of `center` as
/// `UserPolyline`s over the ground, lamps lit, and the quads of their
/// floors.
#[allow(clippy::too_many_arguments)]
fn bore_seen(
    bores: &tunnel::Bores,
    cam: &Camera,
    at: &Anchor,
    center: geo::LonLat,
    place: &Place<'_>,
    colors: &Colors,
    truecolor: bool,
    inside: bool,
) -> (Vec<UserPolyline>, Vec<Floor>) {
    let c = geo::ll2tile(center.lon, center.lat, at.z);
    let unit = 1.0 / geo::tile_meters(center.lat, at.z);
    let (wall, lamp, mouth) = if truecolor {
        (
            Color::Rgb([96, 96, 104]),
            Color::Rgb([255, 214, 140]),
            Color::Rgb([214, 232, 246]),
        )
    } else {
        (
            Color::Indexed(240),
            Color::Indexed(222),
            Color::Indexed(153),
        )
    };
    let (floors, seen): (Vec<_>, Vec<_>) = bores
        .seen([c.x, c.y], BORE_SEEN_M * unit, !inside)
        .into_iter()
        .partition(|s| s.kind == tunnel::Kind::Floor);
    let floors = floors
        .iter()
        .filter_map(|q| {
            let mut quad = [[0.0; 3]; 4];
            for (k, p) in q.points.iter().enumerate() {
                let [east, north] = at.place(geo::tile2ll(p[0], p[1], at.z))?;
                let (east, north) = (east as f32, north as f32);
                let [x, y] = cam.turn(east, north);
                quad[k] = [x, y, place.over_sea(east, north, p[2] as f32)];
            }
            let way = self::scene::WAYS.get(usize::from(q.way)).copied()?;
            floor_on_screen(cam, &quad, colors.way(way))
        })
        .collect();
    let lines = seen.into_iter().map(|seen| {
        let (coords, alts) = seen
            .points
            .iter()
            .filter_map(|p| {
                let ll = geo::tile2ll(p[0], p[1], at.z);
                let [east, north] = at.place(ll)?;
                let (east, north) = (east as f32, north as f32);
                let up = place.over_sea(east, north, p[2] as f32);
                Some((ll, up - place.height(east, north)))
            })
            .unzip();
        UserPolyline {
            coords,
            color: match seen.kind {
                tunnel::Kind::Wall => wall,
                tunnel::Kind::Lamp => lamp,
                tunnel::Kind::Mouth | tunnel::Kind::Floor => mouth,
            },
            alts,
            halo: false,
        }
    });
    (lines.collect(), floors)
}

/// The zoom of road tunnels and, by `Relief::bores_key`, what they are
/// made of.
type BoresKey = (u32, Vec<(i32, i32, u64, u64)>);

/// A quad of a bore's floor on the screen, clipped at the near plane,
/// its inverse depth's plane, and its road's color.
type Floor = ([Vec<(f32, f32)>; 1], [f32; 3], Color);

/// A bore's floor quad on the turned ground, its z over the pivot, on the
/// screen, of its road's `color`.
fn floor_on_screen(cam: &Camera, quad: &[[f32; 3]; 4], color: Color) -> Option<Floor> {
    let near = cam.near();
    let mut ring: Vec<[f32; 3]> = Vec::with_capacity(6);
    for k in 0..4 {
        let (a, b) = (quad[k], quad[(k + 1) % 4]);
        let (da, db) = (cam.depth(a[1], a[2]), cam.depth(b[1], b[2]));
        if da >= near {
            ring.push(a);
        }
        if (da < near) != (db < near) {
            ring.push(camera::cross_near(a, b, da, db, near));
        }
    }
    if ring.len() < 3 {
        return None;
    }
    let scr: Vec<(f32, f32, f32)> = ring
        .iter()
        .map(|p| {
            let d = cam.depth(p[1], p[2]).max(near);
            let (x, y) = cam.screen(p[0], p[1], p[2], d);
            (x, y, 1.0 / d)
        })
        .collect();
    let plane = plane_of(&scr)?;
    Some((
        [scr.iter().map(|&(x, y, _)| (x, y)).collect()],
        plane,
        color,
    ))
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
        if bands.terrain {
            self.draw_trees(cam, bands, colors);
        }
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

    /// Frames of Shinjuku with its tile for every key, on hills, each
    /// drawn by `r` until it has built all it needs; how many it took
    /// and the last.
    fn built_out(r: &mut View3dRenderer) -> (usize, MapFrame) {
        let bytes = include_bytes!("../../../../tests/fixtures/shinjuku-14-14549-6451.pbf");
        let tile = crate::map::tile::decode::decode(bytes);
        let styler = crate::map::styler::Styler::new(
            crate::theme::ThemeId::Dark,
            crate::map::styler::Schema::OpenMapTiles,
        );
        let renderer = Renderer::new(Arc::new(styler), "en".to_string(), 200, 120);
        let vp = Viewport {
            aspect: 1.0,
            center: LonLat {
                lon: 139.6917,
                lat: 35.6896,
            },
            zoom: 14.5,
            width: 200,
            height: 120,
            heading: 0.0,
            view3d: None,
            hold: None,
        };
        let objects = Objects::default();
        let overlays = Overlays::default();
        let ask = FrameRequest {
            vp: &vp,
            view: View3d {
                pitch: 60.0,
                ..View3d::default()
            },
            renderer: &renderer,
            overlays: &overlays,
            objects: &objects,
            time: 0.0,
        };
        let mut grid = |k: &TileKey| {
            let (x, y) = (f64::from(k.x), f64::from(k.y));
            Some(Grid::from_fn(|[u, v]| {
                (((x + f64::from(u)) * 0.7).sin() * ((y + f64::from(v)) * 0.9).cos()) as f32 * 300.0
            }))
        };
        let mut frames = 0;
        loop {
            frames += 1;
            let frame = r.draw(&ask, |_, f| f(&tile), None, Some(&mut grid));
            if !r.unfinished() {
                return (frames, frame);
            }
            assert!(frames < 2000, "never finished");
        }
    }

    #[test]
    fn a_frame_out_of_time_builds_one_form_and_the_frames_after_finish_alike() {
        let (frames, whole) = built_out(&mut View3dRenderer::new());
        assert_eq!(frames, 1, "with no budget a frame builds all it needs");
        let mut r = View3dRenderer::new();
        r.budget = Some(std::time::Duration::ZERO);
        let (frames, last) = built_out(&mut r);
        assert!(
            frames > 20,
            "one scene, cover or far cover a frame: {frames}"
        );
        assert!(r.put_off().0.is_empty() && r.put_off().1.is_empty());
        assert!(last.cells == whole.cells, "the picture once all is built");
    }

    #[test]
    fn a_frame_takes_half_the_cores_up_to_4_then_a_quarter_up_to_8() {
        for (cores, threads) in [(1, 1), (2, 2), (4, 2), (8, 4), (16, 4), (24, 6), (32, 8)] {
            assert_eq!(default_threads(cores), threads, "{cores} cores");
        }
    }

    #[test]
    fn a_mid_tile_of_the_near_zoom_just_past_the_near_range_comes_near_soon() {
        let cam = camera(200, 120);
        let end = cam.near_end * cam.dist;
        let key = TileKey::new(15, 30, 30);
        assert!(comes_near(&key, 15, end * 1.1, &cam));
        assert!(!comes_near(&key, 15, end * 1.3, &cam));
        assert!(!comes_near(&key, 16, end * 1.1, &cam));
    }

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
            hold: None,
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

    /// The same cases each run.
    pub(super) struct Rng(pub(super) u64);

    impl Rng {
        pub(super) fn unit(&mut self) -> f32 {
            self.0 = self
                .0
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            (self.0 >> 40) as f32 / (1u64 << 24) as f32
        }

        pub(super) fn within(&mut self, lo: f32, hi: f32) -> f32 {
            lo + (hi - lo) * self.unit()
        }
    }

    /// A frame's camera of any kind, from anywhere between the poles'
    /// circles and up to where the ball takes over, and the near tiles
    /// around it.
    pub(super) fn somewhere(rng: &mut Rng) -> (Camera, Vec<Placement>) {
        use super::camera::frame;
        use crate::geo::LonLat;
        use crate::map::camera::Alt;
        let center = LonLat {
            lon: f64::from(rng.within(-180.0, 180.0)),
            lat: f64::from(rng.within(-72.0, 72.0)),
        };
        let eye = rng.unit() < 0.4;
        let view = crate::map::View3d {
            heading: f64::from(rng.within(0.0, 360.0)),
            pitch: f64::from(if eye {
                rng.within(-90.0, 90.0)
            } else {
                rng.within(12.0, 90.0)
            }),
            alt: eye.then_some(Alt {
                m: 0.0,
                sea: false,
                eye: true,
            }),
            fov: f64::from(rng.within(30.0, 110.0)),
            roll: f64::from(if rng.unit() < 0.5 {
                0.0
            } else {
                rng.within(-80.0, 80.0)
            }),
        };
        let size = (
            rng.within(40.0, 400.0) as usize,
            rng.within(20.0, 240.0) as usize,
        );
        let zoom = f64::from(rng.within(5.0, 19.0));
        let rise = if rng.unit() < 0.5 {
            0.0
        } else {
            rng.within(1.0, 4000.0)
        };
        let (mut cam, at, _) = frame(center, zoom, view, (size.0, size.1, 1.0), rise);
        cam.set_ball(if rng.unit() < 0.7 { 0.0 } else { rng.unit() });
        (cam.zlo, cam.zhi) = (rng.within(-800.0, 0.0), rng.within(0.0, 3000.0));
        let zt = at.z.min(14);
        let k = f64::from(1u32 << (at.z - zt));
        let (x, y) = ((at.cx / k).floor(), (at.cy / k).floor());
        let tiles = (-2..=2)
            .flat_map(|i| (-2..=2).map(move |j| (f64::from(i), f64::from(j))))
            .map(|(i, j)| at.placement(zt, x + i, y + j))
            .collect();
        (cam, tiles)
    }
}
