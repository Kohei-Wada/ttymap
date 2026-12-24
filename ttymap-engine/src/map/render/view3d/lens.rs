//! Screen positions of a 3D frame to the ground and back, with the
//! camera and terrain the frame's plugin marks were drawn with, and
//! the far terrain drawn past them.

use std::num::NonZeroUsize;
use std::sync::Arc;

use lru::LruCache;
use serde::{Deserialize, Serialize};

use super::blocks::{self, Blocks, FRAME_POINTS, KeptBlocks, SentBlocks};
use super::camera::{Anchor, Camera, center_row, tile_zoom};
use super::globe::{self, Globe};
use super::marks::Ground;
use super::terrain::{self, Curve, FarMesh, TileGround};
use crate::geo::{self, LonLat};
use crate::map::camera::{MAX_PITCH, MIN_PITCH};
use crate::map::terrain::grid::{Grid, N};
use crate::map::tile::TileKey;
use crate::map::{Held, View3d};

/// Steps a ray takes across the near ground before the crossing is
/// narrowed down.
const STEPS: usize = 256;
const BISECT: usize = 20;
/// Steps across the far terrain, each this share of its depth: about a
/// grid cell of the far tiles, which stand at least three of their
/// widths away.
const FAR_STEP: f32 = 1.0 / 64.0;
/// Grids of each kind an engine remembers having sent: a few times those
/// of one frame.
const SENT: usize = 256;
/// Samples of the ground on the way from the camera to a point, and how
/// far above the line between them the ground must stand to hide it.
const SIGHT_STEPS: usize = 128;
const SIGHT_SLACK_M: f32 = 1.0;

/// What a 3D frame was drawn on besides its view: its size in dots,
/// where its near ground ends, and the terrain under plugin marks.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Relief {
    pub(super) width: usize,
    pub(super) height: usize,
    /// How many times taller than wide a dot was.
    #[serde(default = "square")]
    pub(super) aspect: f64,
    /// Where the near ground ends, in camera distances.
    pub(super) near_end: f32,
    /// Elevation the camera turns around.
    pub(super) pivot: f32,
    /// Metres the camera climbed over the ground around it.
    pub(super) lift: f32,
    /// Metres the point the camera circled, or the eye, stood over the
    /// ground at the center.
    pub(super) rise: f64,
    /// Grids of the near tiles at the frame's tile zoom, by wrapped
    /// `(x, y)`, sorted; empty on flat ground.
    pub(super) grids: Vec<((i32, i32), NearGrid)>,
    /// Grids of the far terrain drawn past them, coarser with distance,
    /// by `(z, wrapped x, y)`, sorted, each with the cells across and
    /// down it was meshed with.
    #[serde(default)]
    pub(super) far_grids: Vec<((u32, i32, i32), FarGrid)>,
    /// The buildings of the near tiles with a scene, by wrapped `(x, y)`,
    /// sorted.
    #[serde(default)]
    pub(super) blocks: Vec<((i32, i32), blocks::Shared)>,
    /// The height the camera was held at through a pan, if it was.
    #[serde(default)]
    pub(super) held: Option<Held>,
}

fn square() -> f64 {
    1.0
}

type NearGrid = Shared<Arc<Grid>>;

/// A far tile's grid and the cells across and down it was meshed with.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct FarGrid {
    grid: Shared<Metres>,
    cells: [u8; 2],
}

/// A tile's grid as a frame carries it: left out when the parent has it
/// already.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct Shared<G> {
    id: u64,
    grid: Option<G>,
}

impl<G> Shared<G> {
    fn new(id: u64, grid: G) -> Self {
        Shared {
            id,
            grid: Some(grid),
        }
    }
}

/// The grids an engine has sent: the near ones, and the far ones, which
/// cross in whole metres.
pub struct SentGrids {
    near: LruCache<u64, ()>,
    far: LruCache<u64, ()>,
}

impl Default for SentGrids {
    fn default() -> Self {
        let n = NonZeroUsize::new(SENT).expect("nonzero");
        SentGrids {
            near: LruCache::new(n),
            far: LruCache::new(n),
        }
    }
}

impl SentGrids {
    /// Leave `shared` out if it was sent before.
    fn strip<G>(sent: &mut LruCache<u64, ()>, shared: &mut Shared<G>) {
        if sent.get(&shared.id).is_some() {
            shared.grid = None;
        } else {
            sent.put(shared.id, ());
        }
    }
}

/// The grids the parent was sent.
pub struct KeptGrids {
    near: LruCache<u64, Arc<Grid>>,
    far: LruCache<u64, Metres>,
}

impl Default for KeptGrids {
    fn default() -> Self {
        let n = NonZeroUsize::new(2 * SENT).expect("nonzero");
        KeptGrids {
            near: LruCache::new(n),
            far: LruCache::new(n),
        }
    }
}

impl KeptGrids {
    /// Keep what `shared` brings, or fill it in from what was kept.
    fn fill<G: Clone>(kept: &mut LruCache<u64, G>, shared: &mut Shared<G>) {
        match &shared.grid {
            Some(g) => {
                kept.put(shared.id, g.clone());
            }
            None => shared.grid = kept.get(&shared.id).cloned(),
        }
    }
}

/// A far tile's grid, sent in whole metres, two bytes each: half the
/// size of the heights it is drawn with.
#[derive(Clone, Debug)]
pub(super) struct Metres(Arc<Grid>);

impl Serialize for Metres {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let bytes: Vec<u8> = self
            .0
            .h
            .iter()
            .flat_map(|&h| (h.round().clamp(0.0, f32::from(u16::MAX)) as u16).to_le_bytes())
            .collect();
        s.serialize_bytes(&bytes)
    }
}

impl<'de> Deserialize<'de> for Metres {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct Bytes;
        impl serde::de::Visitor<'_> for Bytes {
            type Value = Metres;

            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                write!(f, "{} bytes of far terrain", 2 * (N + 1) * (N + 1))
            }

            fn visit_bytes<E: serde::de::Error>(self, v: &[u8]) -> Result<Metres, E> {
                if v.len() != 2 * (N + 1) * (N + 1) {
                    return Err(E::invalid_length(v.len(), &self));
                }
                let h: Vec<f32> = v
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|&b| f32::from(u16::from_le_bytes(b)))
                    .collect();
                Ok(Metres(Arc::new(Grid::new(h))))
            }
        }
        d.deserialize_bytes(Bytes)
    }
}

impl Relief {
    /// Flat ground under a frame `width` by `height` dots whose near
    /// ground ends `near_end` camera distances away.
    pub fn new(width: usize, height: usize, near_end: f32, pivot: f32) -> Self {
        Relief {
            width,
            height,
            aspect: 1.0,
            near_end,
            pivot,
            lift: 0.0,
            rise: 0.0,
            grids: Vec::new(),
            far_grids: Vec::new(),
            blocks: Vec::new(),
            held: None,
        }
    }

    pub(super) fn add_blocks(&mut self, key: &TileKey, blocks: &Arc<Blocks>) {
        let k = (key.x, key.y);
        if let Err(i) = self.blocks.binary_search_by(|(at, _)| at.cmp(&k)) {
            self.blocks
                .insert(i, (k, blocks::Shared::new(blocks.clone())));
        }
    }

    /// Leave out the buildings and grids sent before.
    pub fn strip_sent(&mut self, sent: &mut SentBlocks, grids: &mut SentGrids) {
        let mut budget = FRAME_POINTS;
        for (_, s) in &mut self.blocks {
            sent.strip(s, &mut budget);
        }
        for (_, s) in &mut self.grids {
            SentGrids::strip(&mut grids.near, s);
        }
        for (_, far) in &mut self.far_grids {
            SentGrids::strip(&mut grids.far, &mut far.grid);
        }
    }

    /// Fill in the buildings and grids left out from those kept.
    pub fn fill_kept(&mut self, kept: &mut KeptBlocks, grids: &mut KeptGrids) {
        for (_, s) in &mut self.blocks {
            kept.fill(s);
        }
        for (_, s) in &mut self.grids {
            KeptGrids::fill(&mut grids.near, s);
        }
        for (_, far) in &mut self.far_grids {
            KeptGrids::fill(&mut grids.far, &mut far.grid);
        }
    }

    fn blocks(&self, x: i32, y: i32) -> Option<&Blocks> {
        let i = self
            .blocks
            .binary_search_by(|(at, _)| at.cmp(&(x, y)))
            .ok()?;
        self.blocks[i].1.blocks.as_deref()
    }

    /// Metres above sea of the ground the buildings of near tile `x`,
    /// `y` stand on at `p` (tile units): as drawn, the grid's, else flat
    /// at the pivot.
    fn footing(&self, x: i32, y: i32, p: [f32; 2]) -> f32 {
        self.grid(x, y).map_or(self.pivot, |g| g.at(p))
    }

    pub(super) fn add(&mut self, key: &TileKey, grid: &Arc<Grid>) {
        let k = (key.x, key.y);
        if let Err(i) = self.grids.binary_search_by(|(at, _)| at.cmp(&k)) {
            self.grids
                .insert(i, (k, Shared::new(grid.id(), grid.clone())));
        }
    }

    pub(super) fn add_far(&mut self, key: &TileKey, grid: &Arc<Grid>, [u, v]: [usize; 2]) {
        let k = (key.z, key.x, key.y);
        if let Err(i) = self.far_grids.binary_search_by(|(at, _)| at.cmp(&k)) {
            let far = FarGrid {
                grid: Shared::new(grid.id(), Metres(grid.clone())),
                cells: [u as u8, v as u8],
            };
            self.far_grids.insert(i, (k, far));
        }
    }

    fn grid(&self, x: i32, y: i32) -> Option<&Grid> {
        let i = self
            .grids
            .binary_search_by(|(at, _)| at.cmp(&(x, y)))
            .ok()?;
        self.grids[i].1.grid.as_deref()
    }

    /// A far tile's grid and the cells across and down it was meshed with.
    fn far_grid(&self, z: u32, x: i32, y: i32) -> Option<(&Grid, [usize; 2])> {
        let i = self
            .far_grids
            .binary_search_by(|(at, _)| at.cmp(&(z, x, y)))
            .ok()?;
        let FarGrid { grid, cells } = &self.far_grids[i].1;
        Some((&grid.grid.as_ref()?.0, cells.map(usize::from)))
    }

    /// Metres above the ground at the map center of the ground `east`
    /// and `north` metres from it: flat where a grid is missing, like
    /// the ground drawn there. Marks stand this high plus their own
    /// altitude.
    pub(super) fn height(&self, at: &Anchor, east: f32, north: f32) -> f32 {
        self.near(at, east, north).unwrap_or(0.0)
    }

    /// As [`Relief::height`], but `None` where no grid is in.
    fn near(&self, at: &Anchor, east: f32, north: f32) -> Option<f32> {
        if self.grids.is_empty() {
            return None;
        }
        let (x, y) = at.tile(east, north);
        let (tx, ty) = (x.floor(), y.floor());
        let size = geo::tile_grid_size(at.z);
        if !(tx.is_finite() && (0.0..f64::from(size)).contains(&ty)) {
            return None;
        }
        let ground = TileGround {
            grid: Some(self.grid((tx as i32).rem_euclid(size), ty as i32)?),
            pivot: self.pivot,
            curve: None,
            far: None,
        };
        Some(ground.lift([(x - tx) as f32, (y - ty) as f32]))
    }
}

/// Where a 3D frame's camera stands and how wide it sees.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Eye {
    pub at: LonLat,
    /// Metres above sea level.
    pub alt: f64,
    /// Degrees the frame spans across.
    pub fov: f64,
    /// Where the point the camera circles lies down the map, as a
    /// fraction of its height from the top.
    pub row: f64,
    /// Degrees below level it can look down to at least: negative for
    /// an eye, which looks up.
    pub min_look_down: f64,
}

/// The first building in the way of a path: metres along it, its roof
/// in metres above sea, and the bearing in degrees its wall faces.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Wall {
    pub distance: f64,
    pub top: f32,
    pub facing: f64,
}

/// Metres the eye may stand off where it stood for a camera put back
/// on the ground to count as standing there.
/// Where a line of sight meets the ground: how far ahead of the eye,
/// how far below it, and the point.
type Meeting = (f32, f32, LonLat);

const SETTLED_M: f64 = 0.1;

/// A camera circling the ground that shows the picture a frame showed.
#[derive(Clone, Copy, Debug)]
pub struct Settled {
    pub center: LonLat,
    pub zoom: f64,
    /// The engine's pitch: 90 looks straight down.
    pub pitch: f64,
    /// Metres the eye stands higher than it stood, where the camera
    /// cannot stand where it stood; less than [`SETTLED_M`] otherwise.
    pub jump: f64,
}

/// Maps a 3D frame's screen, in braille dots, to the ground and back.
pub struct Lens {
    cam: Camera,
    zoom: f64,
    view: View3d,
    at: Anchor,
    relief: Arc<Relief>,
    /// Zooms of the far grids, finest first.
    far_zooms: Vec<u32>,
    /// Highest ground in the frame above the pivot, in metres; `None`
    /// on flat ground.
    top: Option<f32>,
    /// How many times farther from the center the camera stands than
    /// its view alone puts it.
    farther: f32,
    /// The ball the frame drew past its seam, seen from far out.
    globe: Option<Globe>,
}

impl Lens {
    /// The lens of a frame drawn at `center` and `zoom` from `view`.
    pub fn new(center: LonLat, zoom: f64, view: View3d, relief: Arc<Relief>) -> Self {
        let (width, height) = (relief.width, relief.height);
        let screen = (width, height, relief.aspect);
        let (mut cam, at, _) = super::camera::frame(center, zoom, view, screen, relief.rise as f32);
        let stood = cam.dist;
        cam.raise(relief.lift);
        cam.near_end = relief.near_end;
        cam.set_sea(relief.pivot.max(0.0));
        let z = at.z;
        let mut far_zooms: Vec<u32> = relief
            .far_grids
            .iter()
            .map(|((z, _, _), _)| *z)
            .filter(|&t| t <= z)
            .collect();
        far_zooms.dedup();
        far_zooms.reverse();
        let top = relief
            .grids
            .iter()
            .filter_map(|(_, g)| Some(g.grid.as_ref()?.hi))
            .chain(
                relief
                    .far_grids
                    .iter()
                    .filter_map(|(_, g)| Some(g.grid.grid.as_ref()?.0.hi)),
            )
            .reduce(f32::max)
            .map(|hi| hi - relief.pivot);
        let globe =
            globe::share(&mut cam, relief.pivot).map(|_| Globe::new(&cam, &at, relief.pivot));
        Lens {
            farther: cam.dist / stood,
            globe,
            cam,
            zoom,
            view,
            at,
            relief,
            far_zooms,
            top,
        }
    }

    /// How many times farther from the map center the camera stands
    /// than its view alone puts it: more than 1 where it climbed over
    /// the ground, and the ground at the center draws that much smaller.
    pub fn farther(&self) -> f64 {
        f64::from(self.farther)
    }

    /// Whether the camera was put at its eye (`eye = true`) rather than
    /// circling a point.
    pub fn placed(&self) -> bool {
        self.cam.eye
    }

    /// For a camera put at its eye, the metres of ground one cell spans
    /// across the screen's center, the ground taken flat at the pivot;
    /// `None` where the center shows sky, the ray level, up or past
    /// where the ground ends.
    pub fn eye_meters_per_cell(&self) -> Option<f64> {
        let cam = &self.cam;
        if cam.sin_p <= 0.0 {
            return None;
        }
        let depth = cam.eye_z() / cam.sin_p;
        (depth <= cam.reach(self.relief.pivot)).then(|| f64::from(2.0 * depth / cam.f))
    }

    /// Metres above sea of the point the camera circled, and how many
    /// metres it climbed over the ground around it.
    pub fn pivot(&self) -> (f32, f32) {
        (self.relief.pivot, self.relief.lift)
    }

    /// The height the camera was held at through a pan, if it was.
    pub fn held(&self) -> Option<Held> {
        self.relief.held
    }

    /// The camera circling the ground that shows this frame's picture
    /// from where its eye stands, once it climbed over the ground there
    /// as a camera at rest does; `None` for an eye, and where the
    /// screen's center meets no near ground.
    ///
    /// The center is where the screen's center meets the ground, at the
    /// row a camera at the new pitch puts the center on; the pitch is
    /// the one, nearest the one the camera looks down at, whose climb
    /// lifts the eye back to where it stood. Where no pitch does, the
    /// one that leaves the eye least higher.
    pub fn settle(&self) -> Option<Settled> {
        let cam = &self.cam;
        if cam.eye || self.relief.grids.is_empty() {
            return None;
        }
        let looks = f64::from(cam.sin_p)
            .asin()
            .to_degrees()
            .clamp(MIN_PITCH, MAX_PITCH);
        let mut hits: Vec<((f32, u32), Option<Meeting>)> = Vec::new();
        // The ground a camera at rest circles is averaged over its own
        // tiles: meet it at the tile zoom the new zoom draws at.
        let mut miss = |pitch: f64| -> Option<(f64, Settled)> {
            let row = cam.h * center_row(pitch) as f32;
            let mut z = self.at.z;
            let mut out = None;
            for _ in 0..3 {
                let hit = match hits.iter().find(|(k, _)| *k == (row, z)) {
                    Some((_, hit)) => *hit,
                    None => {
                        let hit = self.meet(row, z);
                        hits.push(((row, z), hit));
                        hit
                    }
                };
                let (back, up, center) = hit?;
                let (settled, eye) = self.rest(center, pitch, back)?;
                out = Some((eye - f64::from(up), settled));
                let drawn = tile_zoom(settled.zoom, self.relief.width);
                if drawn == z {
                    break;
                }
                z = drawn;
            }
            out
        };
        let (first, at) = miss(looks)?;
        if first.abs() < SETTLED_M {
            return Some(Settled { jump: first, ..at });
        }
        // Downward if the eye would stand too high, else upward; then
        // the other way, where the ground ahead turns the miss back.
        let ahead = if first > 0.0 { -1.0 } else { 1.0 };
        let mut best = (first, at, looks);
        let mut found = None;
        'search: for step in [ahead, -ahead] {
            let (mut was, mut pitch) = (looks, looks);
            while (MIN_PITCH..=MAX_PITCH).contains(&(pitch + step)) {
                pitch += step;
                let Some((g, at)) = miss(pitch) else { continue };
                if g.abs() < best.0.abs() {
                    best = (g, at, pitch);
                }
                if g.signum() != first.signum() {
                    found = Some((was, pitch));
                    break 'search;
                }
                was = pitch;
            }
        }
        let Some((mut lo, mut hi)) = found else {
            let (jump, at, _) = best;
            return Some(Settled { jump, ..at });
        };
        for _ in 0..BISECT {
            let mid = 0.5 * (lo + hi);
            match miss(mid) {
                Some((g, at)) => {
                    if g.abs() < best.0.abs() {
                        best = (g, at, mid);
                    }
                    if g.signum() == first.signum() {
                        lo = mid;
                    } else {
                        hi = mid;
                    }
                }
                None => break,
            }
        }
        let (jump, at, _) = best;
        Some(Settled { jump, ..at })
    }

    /// Where the eye's line through the screen's center column at `row`
    /// dots first meets the ground the camera would circle: how far
    /// ahead of the eye, how far under it, in metres, and where.
    fn meet(&self, row: f32, z: u32) -> Option<Meeting> {
        const STEP: f32 = 0.01;
        const FARTHEST: f32 = 8.0;
        let cam = &self.cam;
        let [_, ahead, up] = cam.ray(cam.w / 2.0, row);
        if up >= 0.0 || ahead <= 0.0 {
            return None;
        }
        let back = cam.dist * cam.cos_p;
        let eye = self.relief.pivot + cam.eye_z();
        let ground = |t: f32| {
            let [east, north] = cam.unturn([0.0, t - back]);
            let (x, y) = self.at.tile(east, north);
            let ll = geo::tile2ll(x, y, self.at.z);
            let h = self.pivot_at(ll, z)?;
            Some((eye + t * up / ahead - h, h, ll))
        };
        let (mut lo, mut hi) = (0.0, STEP * cam.dist);
        loop {
            if ground(hi)?.0 <= 0.0 {
                break;
            }
            lo = hi;
            hi += STEP * cam.dist;
            if hi > FARTHEST * cam.dist {
                return None;
            }
        }
        for _ in 0..BISECT {
            let mid = 0.5 * (lo + hi);
            if ground(mid)?.0 > 0.0 {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        let (_, h, center) = ground(hi)?;
        Some((hi, eye - h, center))
    }

    /// A camera at rest circling the ground at `center` at `pitch`,
    /// standing `back` metres behind it, and how high over that ground
    /// its eye stands once it climbed.
    fn rest(&self, center: LonLat, pitch: f64, back: f32) -> Option<(Settled, f64)> {
        let view = View3d {
            pitch,
            alt: None,
            ..self.view
        };
        let screen = (self.relief.width, self.relief.height, self.relief.aspect);
        let dist = f64::from(back) / pitch.to_radians().cos();
        let (probe, _, _) = super::camera::frame(center, self.zoom, view, screen, 0.0);
        let zoom = self.zoom + (f64::from(probe.dist) / dist).log2();
        let (mut cam, at, _) = super::camera::frame(center, zoom, view, screen, 0.0);
        let pivot = self.pivot_at(center, tile_zoom(zoom, self.relief.width))?;
        let size = f64::from(geo::tile_grid_size(at.z));
        cam.climb(|[east, north]| {
            let (x, y) = at.tile(east, north);
            Some(self.elevation(geo::tile2ll(x.rem_euclid(size), y, at.z))? - pivot)
        });
        let eye = f64::from(cam.dist * cam.sin_p);
        let settled = Settled {
            center,
            zoom,
            pitch,
            jump: 0.0,
        };
        Some((settled, eye))
    }

    /// The point a camera at rest at `center` circles, drawn on tiles
    /// at zoom `z`, over the ground of this frame.
    fn pivot_at(&self, center: LonLat, z: u32) -> Option<f32> {
        let size = f64::from(geo::tile_grid_size(z));
        let c = geo::ll2tile(center.lon, center.lat, z);
        terrain::pivot_of((c.x, c.y), false, |x, y| {
            (0.0..size).contains(&y).then_some(())?;
            self.elevation(geo::tile2ll(x.rem_euclid(size), y, z))
        })
    }

    /// Where the camera stands, after any climb over the ground.
    pub fn eye(&self) -> Eye {
        let cam = &self.cam;
        let [east, north] = cam.unturn([0.0, -cam.dist * cam.cos_p]);
        let (x, y) = self.at.tile(east, north);
        let grid = f64::from(geo::tile_grid_size(self.at.z));
        Eye {
            at: geo::tile2ll(x.rem_euclid(grid), y, self.at.z),
            alt: f64::from(self.relief.pivot + cam.eye_z()),
            fov: 2.0 * f64::from(cam.w / 2.0 / cam.f).atan().to_degrees(),
            row: f64::from(cam.cy / cam.h),
            min_look_down: if cam.eye {
                crate::map::camera::MIN_EYE_PITCH
            } else {
                crate::map::camera::MIN_PITCH
            },
        }
    }

    /// Metres above sea level of the terrain the frame was drawn on at
    /// `ll`: a near tile's, else a far tile's in whole metres. `None`
    /// where the frame has no terrain.
    pub fn elevation(&self, ll: LonLat) -> Option<f32> {
        let z = self.at.z;
        let t = geo::ll2tile(ll.lon, ll.lat, z);
        let size = geo::tile_grid_size(z);
        if !(t.x.is_finite() && (0.0..f64::from(size)).contains(&t.y)) {
            return None;
        }
        let at = |x: f64, y: f64| [(x - x.floor()) as f32, (y - y.floor()) as f32];
        let near = (t.x.floor() as i32).rem_euclid(size);
        if let Some(g) = self.relief.grid(near, t.y.floor() as i32) {
            return Some(g.at(at(t.x, t.y)));
        }
        self.far_zooms.iter().find_map(|&zt| {
            let s = f64::from(1u32 << (z - zt));
            let (x, y) = (t.x / s, t.y / s);
            let wrap = (x.floor() as i32).rem_euclid(geo::tile_grid_size(zt));
            let (g, cells) = self.relief.far_grid(zt, wrap, y.floor() as i32)?;
            Some(g.on(cells, at(x, y)))
        })
    }

    /// Metres above sea of the roof of the building drawn over `ll`,
    /// the highest there: `Some(None)` over open ground, a courtyard
    /// too, and `None` where the frame has no buildings.
    pub fn roof(&self, ll: LonLat) -> Option<Option<f32>> {
        let z = self.at.z;
        let t = geo::ll2tile(ll.lon, ll.lat, z);
        let size = geo::tile_grid_size(z);
        if !(t.x.is_finite() && (0.0..f64::from(size)).contains(&t.y)) {
            return None;
        }
        let (tx, ty) = (t.x.floor(), t.y.floor());
        let (x, y) = ((tx as i32).rem_euclid(size), ty as i32);
        let blocks = self.relief.blocks(x, y)?;
        Some(blocks.roof([t.x - tx, t.y - ty], |p| self.relief.footing(x, y, p)))
    }

    /// The first building whose roof stands above `alt` (metres above
    /// sea) that a disc `width` metres across meets going `distance`
    /// metres along `heading` (degrees) from `ll`: `Some(None)` when the
    /// path is clear as far as buildings are in, `None` where the frame
    /// has none at its start.
    pub fn wall(
        &self,
        ll: LonLat,
        alt: f32,
        heading: f64,
        distance: f64,
        width: f64,
    ) -> Option<Option<Wall>> {
        let z = self.at.z;
        let t = geo::ll2tile(ll.lon, ll.lat, z);
        let size = geo::tile_grid_size(z);
        if !(t.x.is_finite() && (0.0..f64::from(size)).contains(&t.y)) {
            return None;
        }
        self.relief
            .blocks((t.x.floor() as i32).rem_euclid(size), t.y.floor() as i32)?;
        let m = geo::tile_meters(ll.lat, z);
        let h = heading.to_radians();
        let u = [h.sin(), -h.cos()];
        let (len, r) = (distance.max(0.0) / m, width.max(0.0) / 2.0 / m);
        let e = [t.x + u[0] * len, t.y + u[1] * len];
        let tiles = |a: f64, b: f64| (a.min(b) - r).floor() as i32..=(a.max(b) + r).floor() as i32;
        let mut best: Option<super::blocks::Hit> = None;
        for ty in tiles(t.y, e[1]) {
            if !(0..size).contains(&ty) {
                continue;
            }
            for tx in tiles(t.x, e[0]) {
                let x = tx.rem_euclid(size);
                let Some(blocks) = self.relief.blocks(x, ty) else {
                    continue;
                };
                let s = [t.x - f64::from(tx), t.y - f64::from(ty)];
                let limit = best.map_or(len, |b| b.t);
                if let Some(hit) =
                    blocks.wall(s, u, limit, r, alt, |p| self.relief.footing(x, ty, p))
                {
                    best = Some(hit);
                }
            }
        }
        Some(best.map(|b| {
            Wall {
                distance: b.t * m,
                top: b.top,
                facing: b.normal[0]
                    .atan2(-b.normal[1])
                    .to_degrees()
                    .rem_euclid(360.0),
            }
        }))
    }

    /// Whether terrain stands between the camera and a point `alt`
    /// metres above the ground at `ll` (above the sea with `sea`),
    /// buildings left out.
    pub fn hidden(&self, ll: LonLat, alt: f32, sea: bool) -> bool {
        if let Some(g) = &self.globe {
            let near = self.marks().near(ll, alt, sea);
            if near.is_none_or(|p| self.cam.depth(p[1], p[2]) >= g.seam) {
                return g.place(ll, alt).is_none();
            }
        }
        let Some([east, north]) = self.at.place(ll) else {
            return false;
        };
        let (east, north) = (east as f32, north as f32);
        let cam = &self.cam;
        let up = if sea {
            self.marks().over_sea(east, north, alt)
        } else {
            alt + self.marks().height(east, north)
        };
        let [x, y] = cam.turn(east, north);
        let (back, eye) = (-cam.dist * cam.cos_p, cam.eye_z());
        (1..SIGHT_STEPS).any(|i| {
            let s = i as f32 / SIGHT_STEPS as f32;
            let [e, n] = cam.unturn([x * s, back + (y - back) * s]);
            self.relief
                .near(&self.at, e, n)
                .is_some_and(|h| h - self.marks().drop(e, n) > eye + (up - eye) * s + SIGHT_SLACK_M)
        })
    }

    /// Height above the pivot of the terrain drawn at `east`, `north`
    /// (metres from the center) past where the near ground ends: a near
    /// tile's, or a far tile's as its mesh draws it, dropped with the
    /// earth's curve. `None` where nothing is drawn.
    fn far_height(&self, east: f32, north: f32) -> Option<f32> {
        let (x, y) = self.at.tile(east, north);
        let size = geo::tile_grid_size(self.at.z);
        if !(x.is_finite() && (0.0..f64::from(size)).contains(&y)) {
            return None;
        }
        let (tx, ty) = (x.floor(), y.floor());
        let at = |tx: f64, ty: f64, x: f64, y: f64| [(x - tx) as f32, (y - ty) as f32];
        if let Some(g) = self.relief.grid((tx as i32).rem_euclid(size), ty as i32) {
            let ground = TileGround {
                grid: Some(g),
                pivot: self.relief.pivot,
                curve: None,
                far: None,
            };
            return Some(ground.lift(at(tx, ty, x, y)) - self.marks().drop(east, north));
        }
        for &zt in &self.far_zooms {
            let s = f64::from(1u32 << (self.at.z - zt));
            let (x, y) = (x / s, y / s);
            let (tx, ty) = (x.floor(), y.floor());
            let wrap = (tx as i32).rem_euclid(geo::tile_grid_size(zt));
            if let Some((g, cells)) = self.relief.far_grid(zt, wrap, ty as i32) {
                let place = self.at.placement(zt, tx, ty);
                let ground = TileGround {
                    grid: Some(g),
                    pivot: self.relief.pivot,
                    curve: Some(Curve::new(&self.cam, place)),
                    far: Some(FarMesh { cells }),
                };
                return Some(ground.z(at(tx, ty, x, y)));
            }
        }
        None
    }

    /// Where a point `alt` metres above the ground (the sea with `sea`)
    /// lands, in dots, as a plugin mark there is drawn; `None` behind the
    /// camera, off screen or, without `sea`, past where the near ground
    /// ends.
    pub fn screen(&self, ll: LonLat, alt: f32, sea: bool) -> Option<(f32, f32)> {
        self.marks().at(ll, alt, sea)
    }

    fn marks(&self) -> Ground<'_> {
        Ground {
            cam: &self.cam,
            relief: &self.relief,
            at: self.at,
            truecolor: false,
            shades: &[],
            globe: self.globe.as_ref(),
            daylight: None,
            eye: None,
        }
    }

    /// The ground seen at a screen point in dots: where the ray through
    /// it first meets the terrain the marks stand on, ignoring
    /// buildings, or past them the far terrain as drawn. `None` for the
    /// sky; on flat ground, also past where the near ground ends. Seen
    /// from far out, past it the ball.
    pub fn ground(&self, x: f32, y: f32) -> Option<LonLat> {
        self.near_ground(x, y)
            .or_else(|| self.globe.as_ref()?.hit(&self.cam, x, y))
    }

    fn near_ground(&self, x: f32, y: f32) -> Option<LonLat> {
        let cam = &self.cam;
        let (u, v) = cam.unroll(x, y);
        let (kx, ky) = (u / cam.f, v / cam.fy);
        // The ray at depth `d`, turned: across, ahead, up.
        let at = |d: f32| {
            let a = ky * d;
            let back = d - cam.dist;
            [
                kx * d,
                a * cam.sin_p + back * cam.cos_p,
                a * cam.cos_p - back * cam.sin_p + cam.zp,
            ]
        };
        let above = |d: f32| {
            let p = at(d);
            let [east, north] = cam.unturn([p[0], p[1]]);
            p[2] - self.marks().height(east, north)
        };
        let (near, far) = (cam.near(), cam.dist * cam.near_end);
        let reach = cam.reach(self.relief.pivot);
        if near >= far || above(near) <= 0.0 {
            return None;
        }
        let step = (far - near) / STEPS as f32;
        let hit =
            cross(near, (1..=STEPS).map(|i| near + step * i as f32), above).or_else(|| {
                let past = |d: f32| {
                    let p = at(d);
                    let [east, north] = cam.unturn([p[0], p[1]]);
                    self.far_height(east, north)
                        .map_or(f32::INFINITY, |h| p[2] - h)
                };
                // The ray's height is `rise * d + (its height at 0)`;
                // skip to where it comes down to the highest ground.
                let top = self.top?;
                let rise = ky * cam.cos_p - cam.sin_p;
                let base = cam.eye_z();
                let from = if base + rise * far <= top {
                    far
                } else if rise < 0.0 {
                    (top - base) / rise
                } else {
                    return None;
                };
                let steps = std::iter::successors(Some(from), |d| Some(d * (1.0 + FAR_STEP)))
                    .skip(1)
                    .take_while(|&d| d <= reach);
                cross(from, steps, past)
            })?;
        let p = at(hit);
        let [east, north] = cam.unturn([p[0], p[1]]);
        let (tx, ty) = self.at.tile(east, north);
        let grid = f64::from(geo::tile_grid_size(self.at.z));
        if !(0.0..grid).contains(&ty) {
            return None;
        }
        let ll = geo::tile2ll(tx.rem_euclid(grid), ty, self.at.z);
        Some(ll)
    }
}

/// The first depth past `from` where `above` turns to 0 or less, found
/// at the first of `steps` there and narrowed down.
fn cross(from: f32, steps: impl Iterator<Item = f32>, above: impl Fn(f32) -> f32) -> Option<f32> {
    let mut lo = from;
    let mut hi = None;
    for d in steps {
        if above(d) <= 0.0 {
            hi = Some(d);
            break;
        }
        lo = d;
    }
    let mut hi = hi?;
    for _ in 0..BISECT {
        let mid = (lo + hi) / 2.0;
        if above(mid) > 0.0 {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    Some(hi)
}

#[cfg(test)]
mod tests {
    use super::super::HORIZON_M;
    use super::super::camera::{Placement, tile_zoom};
    use super::*;

    const W: usize = 400;
    const H: usize = 240;
    const CENTER: LonLat = LonLat {
        lon: 139.6917,
        lat: 35.6896,
    };

    fn lens(heading: f64, pitch: f64, zoom: f64, relief: Relief) -> Lens {
        Lens::new(
            CENTER,
            zoom,
            View3d {
                heading,
                pitch,
                alt: None,
                ..View3d::default()
            },
            Arc::new(relief),
        )
    }

    fn flat() -> Relief {
        Relief::new(W, H, 3.0, 0.0)
    }

    /// A ridge running north–south a little east of the center, on
    /// every tile around it, over ground 200 m below the pivot.
    fn hilly(zoom: f64) -> Relief {
        let z = tile_zoom(zoom, W);
        let c = geo::ll2tile(CENTER.lon, CENTER.lat, z);
        let mut r = Relief::new(W, H, 3.0, 300.0);
        let (bx, by) = (c.x.floor() as i32, c.y.floor() as i32);
        for ty in by - 8..=by + 8 {
            for tx in bx - 8..=bx + 8 {
                let g = Grid::from_fn(|[u, _]| {
                    let east = f64::from(tx) + f64::from(u) - c.x - 0.3;
                    100.0 + 400.0 * (-(east * east) / 0.02).exp() as f32
                });
                r.add(&TileKey::new(z, tx, ty), &Arc::new(g));
            }
        }
        r
    }

    fn close(a: (f32, f32), b: (f32, f32), dots: f32) -> bool {
        (a.0 - b.0).abs() <= dots && (a.1 - b.1).abs() <= dots
    }

    fn round_trips(lens: &Lens) -> usize {
        let mut n = 0;
        for j in 0..24 {
            for i in 0..40 {
                let (x, y) = (i as f32 * 10.0 + 5.0, j as f32 * 10.0 + 5.0);
                let Some(ll) = lens.ground(x, y) else {
                    continue;
                };
                let back = back(lens, ll).expect("seen ground is on screen");
                assert!(close(back, (x, y), 0.05), "{x},{y} → {ll:?} → {back:?}");
                n += 1;
            }
        }
        n
    }

    #[test]
    fn screen_to_ground_and_back_on_flat_ground() {
        for heading in [0.0, 37.0, 200.0, 315.0] {
            for pitch in [12.0, 35.0, 60.0, 90.0] {
                let n = round_trips(&lens(heading, pitch, 15.3, flat()));
                assert!(n > 300, "{heading} {pitch}: {n}");
            }
        }
    }

    #[test]
    fn screen_to_ground_and_back_on_terrain() {
        for heading in [0.0, 80.0, 250.0] {
            for pitch in [14.0, 35.0, 55.0, 90.0] {
                for zoom in [13.4, 15.0] {
                    let n = round_trips(&lens(heading, pitch, zoom, hilly(zoom)));
                    assert!(n > 200, "{heading} {pitch} {zoom}: {n}");
                }
            }
        }
    }

    #[test]
    fn the_pivot_is_the_center_and_the_sky_has_no_ground() {
        let l = lens(30.0, 35.0, 15.0, flat());
        let (x, y) = l.screen(CENTER, 0.0, false).expect("center");
        assert!(close((x, y), (W as f32 / 2.0, l.cam.cy), 0.01));
        let ll = l.ground(x, y).expect("ground at the center");
        assert!((ll.lon - CENTER.lon).abs() < 1e-7 && (ll.lat - CENTER.lat).abs() < 1e-7);
        let low = lens(30.0, 12.0, 15.0, flat());
        assert_eq!(
            low.ground(W as f32 / 2.0, 0.5),
            None,
            "low pitch looks at the sky"
        );
    }

    #[test]
    fn a_climbed_camera_draws_the_center_smaller_by_how_much_farther_it_stands() {
        let view = View3d {
            heading: 30.0,
            pitch: 20.0,
            alt: None,
            ..View3d::default()
        };
        let mut relief = flat();
        relief.lift = 400.0;
        let l = Lens::new(CENTER, 15.0, view, Arc::new(relief));
        assert!(l.farther() > 1.0);
        let (x, y) = l.screen(CENTER, 0.0, false).expect("center");
        assert!(close((x, y), (W as f32 / 2.0, l.cam.cy), 0.01));
        // A cell is two dots; the frame turns 30° from north, so step
        // along its x axis on the ground.
        let m = 10.0;
        let (s, c) = 30f64.to_radians().sin_cos();
        let east = LonLat {
            lon: CENTER.lon + m * c / (111_320.0 * CENTER.lat.to_radians().cos()),
            lat: CENTER.lat - m * s / 111_320.0,
        };
        let (ex, _) = l.screen(east, 0.0, false).expect("on screen");
        let got = 2.0 * m / f64::from(ex - x);
        let want = crate::map::camera::meters_per_cell(CENTER.lat, 15.0, Some(view)) * l.farther();
        assert!((got / want - 1.0).abs() < 1e-2, "{got} vs {want}");
    }

    #[test]
    fn an_eye_put_high_takes_the_scale_of_the_ground_it_looks_at() {
        let eye = |high: f32, pitch: f64| {
            let mut relief = flat();
            relief.rise = f64::from(high);
            let alt = crate::map::Alt {
                m: f64::from(high),
                sea: true,
                eye: true,
            };
            let view = View3d {
                heading: 30.0,
                pitch,
                alt: Some(alt),
                ..View3d::default()
            };
            Lens::new(CENTER, 12.0, view, Arc::new(relief))
        };
        let down = eye(400_000.0, 90.0);
        assert!(down.placed() && !lens(30.0, 35.0, 15.0, flat()).placed());
        let mpc = down.eye_meters_per_cell().expect("the ground below");
        let (x, y) = down.screen(CENTER, 0.0, false).expect("center");
        let m = 10_000.0;
        let (s, c) = 30f64.to_radians().sin_cos();
        let east = LonLat {
            lon: CENTER.lon + m * c / (111_320.0 * CENTER.lat.to_radians().cos()),
            lat: CENTER.lat - m * s / 111_320.0,
        };
        let (ex, ey) = down.screen(east, 0.0, false).expect("on screen");
        let got = 2.0 * m / f64::from((ex - x).hypot(ey - y));
        assert!((got / mpc - 1.0).abs() < 1e-2, "{got} vs {mpc}");
        assert!(eye(400_000.0, 30.0).eye_meters_per_cell().is_some());
        // Level, a little down past where the ground ends, and up.
        for pitch in [0.0, 5.0, -20.0] {
            assert_eq!(eye(400_000.0, pitch).eye_meters_per_cell(), None, "{pitch}");
        }
    }

    #[test]
    fn an_eye_put_high_stands_where_it_was_put_and_faces_its_heading() {
        for (high, heading, pitch) in [
            (12_500.0, 60.0, 4.0),
            (430_000.0, 60.0, 4.0),
            (430_000.0, 135.0, 10.0),
            (430_000.0, 300.0, -10.0),
        ] {
            let mut relief = flat();
            relief.rise = f64::from(high);
            let alt = crate::map::Alt {
                m: f64::from(high),
                sea: true,
                eye: true,
            };
            let view = View3d {
                heading,
                pitch,
                alt: Some(alt),
                ..View3d::default()
            };
            let l = Lens::new(CENTER, 12.0, view, Arc::new(relief));
            let (m, _) = walk(CENTER, l.eye().at);
            assert!(m < 1.0, "{high} m up, heading {heading}: {m} m off");
            // A point 200 m ahead on the heading, as high, is in the middle.
            let (s, c) = heading.to_radians().sin_cos();
            let ahead = LonLat {
                lon: CENTER.lon + 200.0 * s / (111_320.0 * CENTER.lat.to_radians().cos()),
                lat: CENTER.lat + 200.0 * c / 111_320.0,
            };
            let at = l.screen(ahead, high, true);
            let (x, _) =
                at.unwrap_or_else(|| panic!("{high} m up, heading {heading}: not on screen"));
            assert!(
                (x - W as f32 / 2.0).abs() < 2.0,
                "{high} m up, heading {heading}: x {x}"
            );
        }
    }

    #[test]
    fn a_ridge_hides_the_ground_behind_it() {
        // Looking east at the ridge: the ray meets its near slope, not
        // the lower ground behind it that a flat ground would give.
        let zoom = 14.0;
        let hills = lens(90.0, 30.0, zoom, hilly(zoom));
        let plain = lens(90.0, 30.0, zoom, flat());
        let (x, y) = (W as f32 / 2.0, hills.cam.cy * 0.6);
        let (Some(a), Some(b)) = (hills.ground(x, y), plain.ground(x, y)) else {
            panic!("ground in sight");
        };
        assert!((a.lon - b.lon).abs() > 1e-4, "{a:?} {b:?}");
    }

    /// Metres from `a` to `b` on the ground, and the bearing to `b`.
    fn walk(a: LonLat, b: LonLat) -> (f64, f64) {
        let k = a.lat.to_radians().cos();
        let (east, north) = ((b.lon - a.lon) * k * 111_320.0, (b.lat - a.lat) * 111_320.0);
        (
            east.hypot(north),
            east.atan2(north).to_degrees().rem_euclid(360.0),
        )
    }

    #[test]
    fn the_eye_stands_back_from_the_center_opposite_the_heading() {
        let l = lens(30.0, 35.0, 15.0, flat());
        let eye = l.eye();
        let (back, up) = (l.cam.dist * l.cam.cos_p, l.cam.dist * l.cam.sin_p);
        let (m, bearing) = walk(CENTER, eye.at);
        assert!((m / f64::from(back) - 1.0).abs() < 1e-3, "{m} vs {back}");
        assert!((bearing - 210.0).abs() < 0.1, "{bearing}");
        assert!((eye.alt - f64::from(up)).abs() < 1e-3);
        assert!((eye.fov - 45.0).abs() < 1e-4, "{}", eye.fov);

        let mut high = Relief::new(W, H, 3.0, 300.0);
        high.lift = 400.0;
        let lifted = lens(30.0, 35.0, 15.0, high).eye();
        assert!((lifted.alt - (300.0 + 400.0 + f64::from(up))).abs() < 1e-2);
        let (m, _) = walk(CENTER, lifted.at);
        assert!(
            (m / f64::from(back) - 1.0).abs() < 1e-3,
            "climbs straight up"
        );
    }

    #[test]
    fn elevation_reads_the_near_and_far_terrain_and_nothing_else() {
        let zoom = 14.0;
        let z = tile_zoom(zoom, W);
        let c = geo::ll2tile(CENTER.lon, CENTER.lat, z);
        let l = lens(90.0, 30.0, zoom, hilly(zoom));
        let ridge = geo::tile2ll(c.x + 0.3, c.y, z);
        let got = l.elevation(ridge).expect("on a near tile");
        assert!((got - 500.0).abs() < 10.0, "{got}");
        let plain = geo::tile2ll(c.x + 2.3, c.y, z);
        assert!((l.elevation(plain).unwrap() - 100.0).abs() < 1.0);
        assert_eq!(
            l.elevation(geo::tile2ll(c.x + 20.0, c.y, z)),
            None,
            "no tile in"
        );
        assert_eq!(lens(90.0, 30.0, zoom, flat()).elevation(CENTER), None);

        let height = range(z, 10.0, 25_000.0);
        let far = far_lens(0.0, 14.0, zoom, &height);
        let (s, c) = 10f32.to_radians().sin_cos();
        let (x, y) = far.at.tile(25_000.0 * s, 25_000.0 * c);
        let peak = far.elevation(geo::tile2ll(x, y, z)).expect("far terrain");
        assert!(
            (peak - height(x, y)).abs() < 60.0,
            "{peak} vs {}",
            height(x, y)
        );
    }

    #[test]
    fn a_ridge_hides_what_lies_on_the_ground_behind_it() {
        let zoom = 14.0;
        let z = tile_zoom(zoom, W);
        let c = geo::ll2tile(CENTER.lon, CENTER.lat, z);
        let l = lens(90.0, 30.0, zoom, hilly(zoom));
        let behind = geo::tile2ll(c.x + 0.6, c.y, z);
        assert!(l.screen(behind, 0.0, false).is_some(), "drawn as a mark");
        assert!(l.hidden(behind, 0.0, false));
        assert!(!l.hidden(behind, 3000.0, false), "high above the ridge");
        assert!(
            !l.hidden(geo::tile2ll(c.x + 0.3, c.y, z), 0.0, false),
            "the crest"
        );
        assert!(!l.hidden(CENTER, 0.0, false));
        let plain = lens(90.0, 30.0, zoom, flat());
        assert!(!plain.hidden(behind, 0.0, false));
    }

    #[test]
    fn altitude_raises_and_terrain_lifts_a_point() {
        let l = lens(0.0, 35.0, 15.0, flat());
        let (_, y0) = l.screen(CENTER, 0.0, false).unwrap();
        let (_, y1) = l.screen(CENTER, 300.0, false).unwrap();
        assert!(y1 < y0 - 10.0);
        let behind = LonLat {
            lon: CENTER.lon,
            lat: CENTER.lat - 0.2,
        };
        assert_eq!(l.screen(behind, 0.0, false), None);
    }

    /// Mountains: a peak 2000 m high about `ahead` metres from the
    /// center at `bearing` degrees, over ground 100 m high; at `(x, y)`
    /// in tile units at zoom `z`.
    fn range(z: u32, bearing: f64, ahead: f64) -> impl Fn(f64, f64) -> f32 {
        let c = geo::ll2tile(CENTER.lon, CENTER.lat, z);
        let tile_m = geo::EARTH_CIRCUMFERENCE_M * CENTER.lat.to_radians().cos()
            / f64::from(geo::tile_grid_size(z));
        let b = bearing.to_radians();
        let (px, py) = (
            c.x + ahead * b.sin() / tile_m,
            c.y - ahead * b.cos() / tile_m,
        );
        move |x, y| {
            let d = (x - px).hypot(y - py) * tile_m / 6_000.0;
            100.0 + 1900.0 * (-d * d).exp() as f32
        }
    }

    /// A lens on terrain from `height`, with near and far tiles chosen
    /// as a frame draws them, out to the horizon.
    fn far_lens(heading: f64, pitch: f64, zoom: f64, height: &dyn Fn(f64, f64) -> f32) -> Lens {
        far_tiles(heading, pitch, zoom, height).0
    }

    /// The far tiles drawn in a frame: where each lies, its mesh and its
    /// grid.
    type FarTiles = Vec<(Placement, [usize; 2], Arc<Grid>)>;

    /// [`far_lens`], and the far tiles the frame meshed.
    fn far_tiles(
        heading: f64,
        pitch: f64,
        zoom: f64,
        height: &dyn Fn(f64, f64) -> f32,
    ) -> (Lens, FarTiles) {
        let view = View3d {
            heading,
            pitch,
            alt: None,
            ..View3d::default()
        };
        let probe = lens(heading, pitch, zoom, flat());
        let mut cam = probe.cam;
        let z = probe.at.z;
        (cam.zlo, cam.zhi) = (-4500.0, 4500.0);
        cam.near_end = Camera::new(CENTER.lat, zoom, view, W, H, z).near_end;
        let tiles = super::super::camera::sight(&cam, &probe.at, Some(cam.reach(300.0)));
        if let Some(seam) = tiles.seam {
            cam.near_end = cam.near_end.min((seam / cam.dist).max(1.5));
        }
        let mut r = Relief::new(W, H, cam.near_end, 300.0);
        let grid = geo::tile_grid_size(z);
        for (tx, ty, _) in &tiles.near {
            let g = Grid::from_fn(|[u, v]| {
                height(f64::from(*tx) + f64::from(u), f64::from(*ty) + f64::from(v))
            });
            r.add(&TileKey::new(z, tx.rem_euclid(grid), *ty), &Arc::new(g));
        }
        let mut far = Vec::new();
        for (key, place, _) in &tiles.far {
            let s = f64::from(1u32 << (z - key.z));
            let g = Grid::from_fn(|[u, v]| {
                height(
                    (f64::from(key.x) + f64::from(u)) * s,
                    (f64::from(key.y) + f64::from(v)) * s,
                )
            });
            let g = Arc::new(g);
            let cells = super::super::terrain::cells(&cam, *place, &g, 300.0, cam.bend());
            r.add_far(key, &g, cells);
            far.push((*place, cells, g));
        }
        assert!(!r.far_grids.is_empty());
        (Lens::new(CENTER, zoom, view, Arc::new(r)), far)
    }

    #[test]
    fn the_far_ground_is_read_as_the_frame_meshed_it() {
        let zoom = 14.0;
        let z = tile_zoom(zoom, W);
        let (l, far) = far_tiles(30.0, 15.0, zoom, &range(z, 40.0, 25_000.0));
        assert!(far.iter().any(|t| t.1 != [N, N]), "some far tile is coarse");
        let mut read = 0;
        for (place, cells, g) in &far {
            let drawn = TileGround {
                grid: Some(g),
                pivot: 300.0,
                curve: Some(Curve::new(&l.cam, *place)),
                far: Some(FarMesh { cells: *cells }),
            };
            for uv in [[0.3, 0.6], [0.71, 0.13], [0.5, 0.5]] {
                let [x, y] = place.ground(&l.cam, uv);
                let [east, north] = l.cam.unturn([x, y]);
                let Some(h) = l.far_height(east, north) else {
                    continue;
                };
                // Whole metres, as far grids cross the pipe.
                assert!(
                    (h - drawn.z(uv)).abs() <= 0.5,
                    "{uv:?}: {h} {}",
                    drawn.z(uv)
                );
                read += 1;
            }
        }
        assert!(read > 100, "{read}");
    }

    /// Where a point on the ground found by `ground` shows on screen,
    /// near or far.
    fn back(l: &Lens, ll: LonLat) -> Option<(f32, f32)> {
        let [east, north] = l.at.place(ll)?.map(|m| m as f32);
        let [x, y] = l.cam.turn(east, north);
        let near = l.marks().height(east, north);
        if l.cam.depth(y, near) <= l.cam.dist * l.cam.near_end {
            return l.screen(ll, 0.0, false);
        }
        let z = l.far_height(east, north)?;
        Some(l.cam.screen(x, y, z, l.cam.depth(y, z)))
    }

    #[test]
    fn screen_to_far_ground_and_back() {
        let mut sky = 0;
        for heading in [0.0, 70.0, 190.0, 300.0] {
            for pitch in [12.0, 18.0, 25.0] {
                let zoom = 14.0;
                let z = tile_zoom(zoom, W);
                let l = far_lens(heading, pitch, zoom, &range(z, heading + 10.0, 25_000.0));
                let mut far = 0;
                for j in 0..24 {
                    for i in 0..40 {
                        let (x, y) = (i as f32 * 10.0 + 5.0, j as f32 * 10.0 + 5.0);
                        let Some(ll) = l.ground(x, y) else {
                            sky += 1;
                            continue;
                        };
                        let b = back(&l, ll).expect("seen ground is on screen");
                        assert!(
                            close(b, (x, y), 0.05),
                            "{heading} {pitch} {x},{y} → {ll:?} → {b:?}"
                        );
                        let near = l.screen(ll, 0.0, false).is_some();
                        far += usize::from(!near);
                    }
                }
                assert!(far > 50, "{heading} {pitch}: far {far}");
            }
        }
        assert!(sky > 0);
    }

    #[test]
    fn a_high_eye_finds_the_ground_out_to_the_sea_horizon() {
        let l = far_lens(0.0, 12.0, 10.0, &|_, _| 300.0);
        let eye = 300.0 + l.cam.dist * l.cam.sin_p;
        let sea = super::super::fog::horizon(eye, l.cam.earth());
        assert!(sea > 2.0 * HORIZON_M, "{eye} m: {sea} m");
        assert_eq!(l.cam.reach(300.0), sea);
        let x = l.cam.w / 2.0;
        let top = (0..l.cam.h as usize)
            .map(|y| y as f32 + 0.5)
            .find_map(|y| l.ground(x, y))
            .expect("ground below the horizon");
        let [east, north] = l.at.place(top).expect("placed").map(|m| m as f32);
        let [_, ahead] = l.cam.turn(east, north);
        let d = ahead + l.cam.dist * l.cam.cos_p;
        assert!(
            d > HORIZON_M && (d - sea).abs() < 0.2 * sea,
            "{d} m, sea {sea} m"
        );
    }

    #[test]
    fn a_far_peak_stands_in_front_of_the_ground_behind_it() {
        let zoom = 14.0;
        let z = tile_zoom(zoom, W);
        let peak = range(z, 0.0, 25_000.0);
        let hills = far_lens(0.0, 15.0, zoom, &peak);
        let plain = far_lens(0.0, 15.0, zoom, &|_, _| 100.0);
        // Up the middle of the screen, the plain gives way to the peak.
        let (mut peaks, mut sky) = (0, 0);
        for j in 0..H / 4 {
            let y = j as f32 * 4.0 + 2.0;
            let (a, b) = (
                hills.ground(W as f32 / 2.0, y),
                plain.ground(W as f32 / 2.0, y),
            );
            match (a, b) {
                (Some(a), Some(b)) => {
                    // Nearer than the plain's ground at the same cell.
                    if (a.lat - b.lat).abs() > 1e-3 {
                        assert!(a.lat < b.lat, "{y}: {a:?} {b:?}");
                        peaks += 1;
                    }
                }
                (Some(_), None) => peaks += 1,
                (None, Some(_)) => panic!("{y}: the peak hides nothing"),
                (None, None) => sky += 1,
            }
        }
        assert!(peaks > 0 && sky > 0, "peaks {peaks}, sky {sky}");
    }

    #[test]
    fn far_ground_survives_the_trip_over_the_pipe() {
        let zoom = 14.0;
        let z = tile_zoom(zoom, W);
        let l = far_lens(30.0, 15.0, zoom, &range(z, 40.0, 30_000.0));
        let bytes = postcard::to_stdvec(&*l.relief).unwrap();
        let r: Relief = postcard::from_bytes(&bytes).unwrap();
        assert_eq!(r.far_grids.len(), l.relief.far_grids.len());
        let piped = Lens::new(
            CENTER,
            zoom,
            View3d {
                heading: 30.0,
                pitch: 15.0,
                alt: None,
                ..View3d::default()
            },
            Arc::new(r),
        );
        let mut far = 0;
        for i in 0..40 {
            let (x, y) = (i as f32 * 10.0 + 5.0, H as f32 * 0.3);
            let (a, b) = (l.ground(x, y), piped.ground(x, y));
            assert_eq!(a.is_some(), b.is_some(), "{x},{y}");
            if let (Some(a), Some(b)) = (a, b) {
                // Heights sent in whole metres move the ground a little.
                assert!((a.lat - b.lat).abs() < 2e-3 && (a.lon - b.lon).abs() < 2e-3);
                far += 1;
            }
        }
        assert!(far > 0);
    }

    /// A frame's grids cross to the parent once: a later frame comes
    /// without them and reads the same ground from those kept.
    #[test]
    fn grids_cross_once_and_the_ground_reads_the_same() {
        let zoom = 14.0;
        let z = tile_zoom(zoom, W);
        let view = View3d {
            heading: 30.0,
            pitch: 15.0,
            alt: None,
            ..View3d::default()
        };
        let l = far_lens(30.0, 15.0, zoom, &range(z, 40.0, 30_000.0));
        let read = |relief: Relief| {
            let lens = Lens::new(CENTER, zoom, view, Arc::new(relief));
            let mut out = Vec::new();
            for j in 0..24 {
                for i in 0..40 {
                    let at = lens.ground(i as f32 * 10.0 + 5.0, j as f32 * 10.0 + 5.0);
                    let high = at.and_then(|ll| lens.elevation(ll));
                    out.push((at.map(|ll| (ll.lon, ll.lat)), high));
                }
            }
            out
        };
        let whole = postcard::to_stdvec(&*l.relief).unwrap();
        let want = read(postcard::from_bytes(&whole).unwrap());
        let highs = want.iter().filter(|(_, high)| high.is_some()).count();
        assert!(highs > 100, "{highs}");

        let (mut sent, mut kept) = (SentBlocks::default(), KeptBlocks::default());
        let (mut sent_grids, mut kept_grids) = (SentGrids::default(), KeptGrids::default());
        let mut sizes = Vec::new();
        for _ in 0..3 {
            let mut relief = (*l.relief).clone();
            relief.strip_sent(&mut sent, &mut sent_grids);
            let wire = postcard::to_stdvec(&relief).unwrap();
            sizes.push(wire.len());
            let mut relief: Relief = postcard::from_bytes(&wire).unwrap();
            relief.fill_kept(&mut kept, &mut kept_grids);
            assert_eq!(read(relief), want);
        }
        // Tiles with the same heights share a grid in the first already.
        assert!(sizes[0] <= whole.len(), "{sizes:?}");
        assert!(
            sizes[1] * 20 < sizes[0] && sizes[2] == sizes[1],
            "{sizes:?}"
        );
    }

    /// A grid whose heights changed crosses again.
    #[test]
    fn a_tile_with_new_heights_crosses_again() {
        let key = TileKey::new(14, 3, 5);
        let (mut sent, mut kept) = (SentBlocks::default(), KeptBlocks::default());
        let (mut sent_grids, mut kept_grids) = (SentGrids::default(), KeptGrids::default());
        for high in [10.0, 10.0, 20.0] {
            let mut relief = flat();
            relief.add(&key, &Arc::new(Grid::from_fn(|_| high)));
            relief.strip_sent(&mut sent, &mut sent_grids);
            let wire = postcard::to_stdvec(&relief).unwrap();
            let mut relief: Relief = postcard::from_bytes(&wire).unwrap();
            relief.fill_kept(&mut kept, &mut kept_grids);
            assert_eq!(relief.grid(3, 5).map(|g| g.at([0.5, 0.5])), Some(high));
        }
    }

    #[test]
    fn ground_wraps_the_antimeridian() {
        let center = LonLat {
            lon: 179.9999,
            lat: 10.0,
        };
        let l = Lens::new(
            center,
            15.0,
            View3d {
                heading: 90.0,
                pitch: 40.0,
                alt: None,
                ..View3d::default()
            },
            Arc::new(flat()),
        );
        let ll = l.ground(W as f32 / 2.0, l.cam.cy * 0.8).expect("ground");
        assert!((-180.0..180.0).contains(&ll.lon), "{ll:?}");
        let back = l.screen(ll, 0.0, false).expect("on screen");
        assert!(close(back, (W as f32 / 2.0, l.cam.cy * 0.8), 0.05));
    }

    #[test]
    fn screen_to_ground_and_back_through_a_banked_or_wider_lens() {
        for (fov, roll, aspect) in [
            (45.0, 30.0, 1.0),
            (90.0, -75.0, 1.0),
            (20.0, 180.0, 1.0),
            (100.0, 0.0, 1.0),
            (45.0, 30.0, 1.2),
            (60.0, 0.0, 1.1),
        ] {
            let view = View3d {
                heading: 37.0,
                pitch: 35.0,
                fov,
                roll,
                ..View3d::default()
            };
            let relief = Relief { aspect, ..flat() };
            let l = Lens::new(CENTER, 15.3, view, Arc::new(relief));
            let n = round_trips(&l);
            assert!(n > 100, "{fov} {roll} {aspect}: {n}");
            // The point the camera circles stays where it was.
            let (x, y) = l.screen(CENTER, 0.0, false).expect("center");
            assert!(close((x, y), (W as f32 / 2.0, l.cam.cy), 0.01));
        }
    }

    #[test]
    fn look_at_puts_the_point_at_the_center_of_an_eyes_screen() {
        let at = crate::map::LookAt {
            lon: CENTER.lon + 0.004,
            lat: CENTER.lat + 0.003,
            alt: 180.0,
        };
        let (heading, pitch) = crate::map::camera::aim(CENTER, 2.0, &at);
        assert!(pitch < -15.0, "{pitch}");
        let view = View3d {
            heading: heading.expect("a bearing"),
            pitch,
            alt: Some(crate::map::Alt {
                m: 2.0,
                sea: false,
                eye: true,
            }),
            ..View3d::default()
        };
        let mut relief = flat();
        relief.rise = 2.0;
        let l = Lens::new(CENTER, 15.0, view, Arc::new(relief));
        let ll = LonLat {
            lon: at.lon,
            lat: at.lat,
        };
        let seen = l.screen(ll, 180.0, false).expect("in view");
        assert!(
            close(seen, (W as f32 / 2.0, H as f32 / 2.0), 0.5),
            "{seen:?}"
        );
    }
}
