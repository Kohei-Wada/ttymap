//! What the 3D view keeps of tiles across frames.

use std::collections::{HashMap, HashSet};
use std::num::NonZeroUsize;
use std::sync::Arc;
use std::time::{Duration, Instant};

use lru::LruCache;

use super::super::renderer::Renderer;
use super::buildings::Footing;
use super::camera::{Anchor, Camera};
use super::cover::Cover;
use super::globe;
use super::scene::{self, Scene, Shape, Way};
use super::{GridSource, StandInSource};
use crate::map::terrain::grid::{Grid, N};
use crate::map::tile::TileKey;
use crate::map::tile::decode::DecodedTile;

/// Most bytes of scenes kept past those of the frame last drawn, which
/// are kept whatever they come to.
const KEPT_SCENE_BYTES: usize = 32 << 20;
/// Most bytes of light scenes kept past the frame before full ones are
/// dropped, about a turn's mid tiles over Tokyo.
const KEPT_LIGHT_BYTES: usize = 4 << 20;
/// Most bytes of terrain grids kept, about 1500 grids: a full turn sees
/// up to about 560 (Kawasaki at zoom 16), which then are each built once.
const KEPT_GRID_BYTES: usize = 8 << 20;
/// Most vector tiles the far ground reads its water and roads from in a
/// frame.
pub(super) const FAR_COVERS: usize = 24;
/// Stand-in scenes kept: a frame's near and mid tiles.
const STAND_INS: usize = 64;
/// How many times a frame's budget it may spend reading grids: each is
/// cheap, and without them nothing stands on the ground.
const GRID_BUDGETS: u32 = 4;
/// Provisional grids kept to draw while a frame has no time to read them.
const DRAFTS: usize = 256;

/// A kept full scene with its cover and grid, if kept too.
pub(super) type Held = (Arc<Scene>, Option<Arc<Cover>>, Option<Arc<Grid>>);

/// What the far ground reads from a low-zoom vector tile.
pub(super) struct FarCover {
    pub(super) water: Cover,
    pub(super) roads: Vec<Shape<Way>>,
}

/// A scene drawn in place of a tile not in yet, from the stand-in it
/// was built from, with its land cover.
struct StandIn {
    tile: Arc<DecodedTile>,
    scene: Arc<Scene>,
    cover: Arc<Cover>,
}

/// The scenes, grids and covers built from tiles, kept across frames.
pub(super) struct TileStore {
    /// Each scene with its bytes, by its tile and whether it is light.
    scenes: LruCache<(TileKey, bool), (Arc<Scene>, usize)>,
    scene_bytes: usize,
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
    /// The tiles what was drawn since [`Self::take_used`] is built from.
    used: HashSet<TileKey>,
    /// When the frame being drawn stops building, and how many builds
    /// it has made: at least one, so that the frames after finish.
    until: Option<(Instant, Instant)>,
    built: usize,
    grids_read: usize,
    /// The tiles whose scene, cover, stand-in, globe tile or far cover
    /// the frame put off.
    put_off: HashSet<TileKey>,
    /// The tiles whose grid the frame drew without reading it.
    grids_put_off: HashSet<TileKey>,
    /// Grids the frame had no time to read, and those the frame before
    /// had: each gets a turn before any is read again.
    owed: HashSet<TileKey>,
    owed_before: HashSet<TileKey>,
    /// Grids read since every one owed had its turn, not kept: their
    /// elevation is on its way.
    tried: HashSet<TileKey>,
    /// The last provisional grid of each tile, drawn while it is put off.
    drafts: LruCache<TileKey, Arc<Grid>>,
}

impl TileStore {
    pub(super) fn new() -> Self {
        TileStore {
            scenes: LruCache::unbounded(),
            scene_bytes: 0,
            grids: LruCache::unbounded(),
            grid_bytes: 0,
            covers: HashMap::new(),
            footings: HashMap::new(),
            far_covers: LruCache::new(NonZeroUsize::new(FAR_COVERS * 2).expect("nonzero")),
            globe_tiles: LruCache::new(NonZeroUsize::new(256).expect("nonzero")),
            stand_ins: LruCache::new(NonZeroUsize::new(STAND_INS).expect("nonzero")),
            used: HashSet::new(),
            until: None,
            built: 0,
            grids_read: 0,
            put_off: HashSet::new(),
            grids_put_off: HashSet::new(),
            owed: HashSet::new(),
            owed_before: HashSet::new(),
            tried: HashSet::new(),
            drafts: LruCache::new(NonZeroUsize::new(DRAFTS).expect("nonzero")),
        }
    }

    /// Start a frame that builds for at most `budget`, or with none
    /// all it needs: what it has no time for is drawn from what is
    /// kept, or left out, and built in the frames after.
    pub(super) fn begin(&mut self, budget: Option<Duration>) {
        let now = Instant::now();
        self.until = budget.map(|b| (now + b, now + b * GRID_BUDGETS));
        self.built = 0;
        self.grids_read = 0;
        self.put_off.clear();
        self.grids_put_off.clear();
        self.owed_before = std::mem::take(&mut self.owed);
        if self.owed_before.is_empty() {
            self.tried.clear();
        }
    }

    /// Whether the frame has no time left to build.
    fn spent(&self) -> bool {
        self.built > 0 && self.until.is_some_and(|(t, _)| Instant::now() >= t)
    }

    /// Whether the frame has no time left to read grids.
    fn grids_spent(&self) -> bool {
        self.grids_read > 0 && self.until.is_some_and(|(_, t)| Instant::now() >= t)
    }

    /// The tiles the frame put off building from, and those whose grid
    /// it drew without reading.
    pub(super) fn put_off(&self) -> (&HashSet<TileKey>, &HashSet<TileKey>) {
        (&self.put_off, &self.grids_put_off)
    }

    /// Whether the frame put off a build the next one may make.
    pub(super) fn unfinished(&self) -> bool {
        !self.put_off.is_empty() || !self.owed.is_empty()
    }

    /// Ask for tile `key` without building from it, putting the build
    /// off if it is in.
    fn put_off_tile(
        &mut self,
        key: &TileKey,
        tile: &mut impl FnMut(&TileKey, &mut dyn FnMut(&DecodedTile)),
    ) {
        let mut came = false;
        tile(key, &mut |_| came = true);
        if came {
            self.put_off.insert(key.clone());
        }
    }

    /// The tiles what was drawn since the last call is built from.
    pub(super) fn take_used(&mut self) -> HashSet<TileKey> {
        std::mem::take(&mut self.used)
    }

    /// The tiles anything kept is built from.
    pub(super) fn sources(&self) -> HashSet<TileKey> {
        self.scenes
            .iter()
            .map(|((k, _), _)| k)
            .chain(self.far_covers.iter().map(|(k, _)| k))
            .chain(self.globe_tiles.iter().map(|(k, _)| k))
            .cloned()
            .collect()
    }

    /// Drop all but the grids: what is built from vector tiles carries
    /// theme colors and leaves out hidden layers.
    pub(super) fn forget(&mut self) {
        self.scenes.clear();
        self.scene_bytes = 0;
        self.covers.clear();
        self.footings.clear();
        self.far_covers.clear();
        self.globe_tiles.clear();
        self.stand_ins.clear();
    }

    /// Drop what was built from tile `key`, which has been replaced:
    /// its scene, cover, footing, far cover and globe tile.
    pub(super) fn forget_tile(&mut self, key: &TileKey) {
        for light in [false, true] {
            if let Some((_, bytes)) = self.scenes.pop(&(key.clone(), light)) {
                self.scene_bytes -= bytes;
            }
        }
        self.covers.remove(key);
        self.footings.remove(key);
        self.far_covers.pop(key);
        self.globe_tiles.pop(key);
    }

    #[cfg(test)]
    pub(super) fn forget_grids(&mut self) {
        self.grids.clear();
        self.grid_bytes = 0;
    }

    #[cfg(test)]
    pub(super) fn kept_scenes(&self) -> usize {
        self.scenes.len()
    }

    /// Whether the full scene of tile `key` is kept.
    pub(super) fn has_scene(&self, key: &TileKey) -> bool {
        self.scenes.contains(&(key.clone(), false))
    }

    /// The full scene of tile `key` with its cover and grid, while a
    /// frame with a budget keeps them: drawn in place of finer tiles it
    /// had no time to build.
    pub(super) fn held(&mut self, key: &TileKey) -> Option<Held> {
        self.until?;
        let scene = self.scenes.get(&(key.clone(), false))?.0.clone();
        self.used.insert(key.clone());
        let grid = self.grids.peek(key).cloned();
        Some((scene, self.covers.get(key).cloned(), grid))
    }

    /// The terrain grid of tile `key`, kept unless provisional.
    pub(super) fn grid(&mut self, key: &TileKey, source: &mut GridSource<'_>) -> Option<Arc<Grid>> {
        if let Some(g) = self.grids.get(key) {
            return Some(g.clone());
        }
        let budget = self.until.is_some();
        if budget {
            let had_turn = self.tried.contains(key);
            if self.grids_spent() || (had_turn && !self.owed_before.is_empty()) {
                if !had_turn {
                    self.owed.insert(key.clone());
                }
                self.grids_put_off.insert(key.clone());
                if let Some(g) = self.drafts.get(key) {
                    return Some(g.clone());
                }
                let g = Arc::new(self.borrowed(key)?);
                self.drafts.put(key.clone(), g.clone());
                return Some(g);
            }
            self.grids_read += 1;
        }
        let Some(g) = source(key) else {
            if budget {
                self.tried.insert(key.clone());
            }
            return None;
        };
        let g = Arc::new(g);
        if g.provisional {
            if budget {
                self.tried.insert(key.clone());
                self.drafts.put(key.clone(), g.clone());
            }
            return Some(g);
        }
        self.tried.remove(key);
        self.drafts.pop(key);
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

    /// A grid for tile `key` sampled from the kept grids of the tile
    /// it is part of, at most three zooms up, or of all its parts one
    /// or two zooms down: drawn, not kept, while it is put off.
    fn borrowed(&self, key: &TileKey) -> Option<Grid> {
        let w = N + 1;
        let corner = |k: usize| [(k % w) as f32 / N as f32, (k / w) as f32 / N as f32];
        let up = (1..=3.min(key.z)).find_map(|d| {
            let g = self.grids.peek(&key.ancestor(d))?;
            let (ox, oy) = key.offset_in_ancestor(d);
            let s = (1u32 << d) as f32;
            Some(
                (0..w * w)
                    .map(|k| {
                        let [u, v] = corner(k);
                        g.at([(ox as f32 + u) / s, (oy as f32 + v) / s])
                    })
                    .collect::<Vec<f32>>(),
            )
        });
        let h = up.or_else(|| {
            (1..=2).find_map(|d| {
                let n = 1i32 << d;
                let parts = (0..n * n)
                    .map(|p| {
                        let k = TileKey::new(key.z + d, n * key.x + p % n, n * key.y + p / n);
                        self.grids.peek(&k)
                    })
                    .collect::<Option<Vec<_>>>()?;
                Some(
                    (0..w * w)
                        .map(|k| {
                            let [u, v] = corner(k).map(|c| n as f32 * c);
                            let (i, j) = ((u as i32).min(n - 1), (v as i32).min(n - 1));
                            parts[(j * n + i) as usize].at([u - i as f32, v - j as f32])
                        })
                        .collect(),
                )
            })
        })?;
        let mut g = Grid::new(h);
        g.provisional = true;
        Some(g)
    }

    /// The scene of tile `key`, built once and kept; for the mid band,
    /// `light`, the light one unless the full one is kept.
    pub(super) fn scene(
        &mut self,
        key: &TileKey,
        light: bool,
        renderer: &Renderer,
        tile: &mut impl FnMut(&TileKey, &mut dyn FnMut(&DecodedTile)),
    ) -> Option<Arc<Scene>> {
        self.used.insert(key.clone());
        let full = (key.clone(), false);
        if light && let Some((s, _)) = self.scenes.get(&full) {
            return Some(s.clone());
        }
        let at = (key.clone(), light);
        if let Some((s, _)) = self.scenes.get(&at) {
            return Some(s.clone());
        }
        if self.spent() {
            self.put_off_tile(key, tile);
            return None;
        }
        let mut built = None;
        tile(key, &mut |t| {
            built = Some(if light {
                Scene::light(t, renderer, key)
            } else {
                Scene::at(t, renderer, key)
            })
        });
        let s = Arc::new(built?);
        self.built += 1;
        self.stand_ins.pop(key);
        let bytes = s.bytes();
        self.scene_bytes += bytes;
        self.scenes.put(at, (s.clone(), bytes));
        Some(s)
    }

    /// The land cover of the kept scene `scene` of tile `key`, built
    /// once; none while the frame has no time to build it.
    pub(super) fn cover(&mut self, key: &TileKey, scene: &Scene) -> Option<Arc<Cover>> {
        if let Some(c) = self.covers.get(key) {
            return Some(c.clone());
        }
        if self.spent() {
            self.put_off.insert(key.clone());
            return None;
        }
        self.built += 1;
        let c = Arc::new(Cover::new(key, scene));
        // Counted with its scene, so that `KEPT_SCENE_BYTES` bounds it too.
        if let Some((_, bytes)) = self.scenes.peek_mut(&(key.clone(), false)) {
            *bytes += c.bytes();
            self.scene_bytes += c.bytes();
        }
        self.covers.insert(key.clone(), c.clone());
        Some(c)
    }

    /// The footing of `scene` on `grid` for tile `key`, kept while it
    /// reads them; a stand-in's is built each time.
    pub(super) fn footing(
        &mut self,
        key: &TileKey,
        scene: &Arc<Scene>,
        grid: &Arc<Grid>,
        standing: bool,
    ) -> Arc<Footing> {
        match self.footings.get(key) {
            _ if standing => Arc::new(Footing::new(scene.clone(), grid.clone())),
            Some(f) if f.reads(scene, grid) => f.clone(),
            _ => {
                let f = Arc::new(Footing::new(scene.clone(), grid.clone()));
                self.footings.insert(key.clone(), f.clone());
                f
            }
        }
    }

    /// The scene of the stand-in for tile `key`, with its land cover,
    /// built once for each stand-in; the one kept while the frame has
    /// no time to build.
    pub(super) fn stand_in(
        &mut self,
        key: &TileKey,
        renderer: &Renderer,
        source: &mut StandInSource<'_>,
    ) -> Option<(Arc<Scene>, Arc<Cover>)> {
        if self.spent() {
            let kept = (self.stand_ins.get(key)).map(|s| (s.scene.clone(), s.cover.clone()));
            if kept.is_none() {
                self.put_off.insert(key.clone());
            }
            return kept;
        }
        let tile = source(key)?;
        if let Some(s) = self.stand_ins.get(key)
            && Arc::ptr_eq(&s.tile, &tile)
        {
            return Some((s.scene.clone(), s.cover.clone()));
        }
        self.built += 1;
        let scene = Arc::new(Scene::at(&tile, renderer, key));
        let cover = Arc::new(Cover::new(key, &scene));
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
    /// `KEPT_SCENE_BYTES` past those of the `drawn` used last, which are
    /// kept: a frame's own scenes, and those just out of it, are not
    /// built again for the next. Light scenes go last while they come
    /// to `KEPT_LIGHT_BYTES` or less: a turn sees each mid tile again.
    pub(super) fn trim_scenes(&mut self, drawn: usize) {
        let frame: usize = self.scenes.iter().take(drawn).map(|(_, (_, b))| b).sum();
        let mut lights: usize = (self.scenes.iter().skip(drawn))
            .filter(|((_, light), _)| *light)
            .map(|(_, (_, b))| b)
            .sum();
        while self.scene_bytes > frame + KEPT_SCENE_BYTES {
            let past = self.scenes.len().saturating_sub(drawn);
            let Some(at) = (self.scenes.iter().rev().take(past))
                .find(|((_, light), _)| !light || lights > KEPT_LIGHT_BYTES)
                .map(|(at, _)| at.clone())
            else {
                break;
            };
            let Some((_, bytes)) = self.scenes.pop(&at) else {
                break;
            };
            self.scene_bytes -= bytes;
            let (key, light) = at;
            if light {
                lights -= bytes;
            } else {
                self.covers.remove(&key);
                self.footings.remove(&key);
            }
        }
        log::debug!(
            "kept scenes: {}, {} bytes; frame {drawn}, {frame} bytes",
            self.scenes.len(),
            self.scene_bytes,
        );
    }

    /// The ball past the seam as `cam` sees it, with the tiles in so far.
    pub(super) fn globe(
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
                k = k.ancestor(1);
                if let Some(t) = self.globe_tiles.get(&k).cloned() {
                    self.used.insert(k.clone());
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
        self.used.insert(key.clone());
        if let Some(t) = self.globe_tiles.get(key) {
            return Some(t.clone());
        }
        if self.spent() {
            self.put_off_tile(key, tile);
            return None;
        }
        let mut built = None;
        tile(key, &mut |t| {
            built = Some(Arc::new(globe::GlobeTile::new(key, t, renderer)))
        });
        let t = built?;
        self.built += 1;
        self.globe_tiles.put(key.clone(), t.clone());
        Some(t)
    }

    /// The water and roads of the far ground from the low-zoom tile
    /// `key`, asked for without holding up the frame.
    pub(super) fn far_cover(
        &mut self,
        key: &TileKey,
        renderer: &Renderer,
        tile: &mut impl FnMut(&TileKey, &mut dyn FnMut(&DecodedTile)),
    ) -> Option<Arc<FarCover>> {
        self.used.insert(key.clone());
        if let Some(c) = self.far_covers.get(key) {
            return Some(c.clone());
        }
        if self.spent() {
            self.put_off_tile(key, tile);
            return None;
        }
        let mut built = None;
        tile(key, &mut |t| {
            built = Some(Arc::new(FarCover {
                water: Cover::water(t, renderer),
                roads: scene::major_roads(t, renderer),
            }))
        });
        let c = built?;
        self.built += 1;
        self.far_covers.put(key.clone(), c.clone());
        Some(c)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_grid_cache_holds_a_full_turn_within_its_bytes() {
        let mut r = TileStore::new();
        let built = std::cell::Cell::new(0);
        let ask = |keys: std::ops::Range<i32>, r: &mut TileStore| {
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
    fn ask_scenes(r: &mut TileStore, keys: std::ops::Range<i32>) -> usize {
        ask(r, keys, false)
    }

    /// Ask `r` for the scenes of tiles `keys`, light ones on a row of
    /// their own, as one frame does, and return how many it built.
    fn ask(r: &mut TileStore, keys: std::ops::Range<i32>, light: bool) -> usize {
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
            let key = TileKey::new(14, x, i32::from(light));
            let scene = r.scene(&key, light, &renderer, &mut tile).expect("a scene");
            if !light {
                r.cover(&key, &scene);
            }
        }
        r.trim_scenes(drawn);
        built
    }

    /// Scenes of Shinjuku that come to more than the bytes kept.
    fn too_many(r: &mut TileStore) -> i32 {
        ask_scenes(r, 0..1);
        (KEPT_SCENE_BYTES / r.scene_bytes) as i32 + 2
    }

    #[test]
    fn kept_scenes_stay_within_their_bytes() {
        let mut r = TileStore::new();
        let n = too_many(&mut r);
        let one = r.scene_bytes;
        for x in 1..n {
            ask_scenes(&mut r, x..x + 1);
            assert!(r.scene_bytes <= one + KEPT_SCENE_BYTES, "{}", r.scene_bytes);
        }
        assert!(r.scenes.len() > 1);
        assert_eq!(
            r.scene_bytes,
            r.scenes
                .iter()
                .map(|((k, _), (s, _))| s.bytes() + r.covers[k].bytes())
                .sum::<usize>()
        );
        assert_eq!(r.covers.len(), r.scenes.len());
        assert!(r.covers.keys().all(|k| r.has_scene(k)));
        assert_eq!(ask_scenes(&mut r, n - 1..n), 0, "the last is kept");
        assert_eq!(ask_scenes(&mut r, 0..1), 1, "the first is not");
    }

    #[test]
    fn a_frames_scenes_are_kept_past_the_bytes() {
        let mut r = TileStore::new();
        let n = too_many(&mut r);
        let one = r.scene_bytes;
        assert_eq!(ask_scenes(&mut r, 0..n), n as usize - 1);
        assert!(r.scene_bytes > KEPT_SCENE_BYTES);
        assert_eq!(ask_scenes(&mut r, 0..n), 0);
        ask_scenes(&mut r, n..n + 1);
        assert!(r.scene_bytes <= one + KEPT_SCENE_BYTES);
    }

    #[test]
    fn light_scenes_past_a_frame_are_kept_before_full_ones_within_their_bytes() {
        let mut r = TileStore::new();
        let n = too_many(&mut r);
        ask(&mut r, 0..1, true);
        let light = light_bytes(&r);
        let lights = (KEPT_LIGHT_BYTES / light) as i32;
        for x in 1..lights + 8 {
            ask(&mut r, x..x + 1, true);
        }
        for x in 1..n {
            ask_scenes(&mut r, x..x + 1);
        }
        assert_eq!(ask(&mut r, lights + 7..lights + 8, true), 0);
        let kept = r.scenes.iter().filter(|((_, l), _)| *l).count() as i32;
        assert!(kept <= lights && kept > lights - 8, "{kept} of {lights}");
        assert!(light_bytes(&r) <= KEPT_LIGHT_BYTES);
        assert_eq!(ask(&mut r, 0..1, true), 1, "the first light is not kept");
    }

    /// Bytes of the light scenes `r` keeps.
    fn light_bytes(r: &TileStore) -> usize {
        r.scenes
            .iter()
            .filter(|((_, l), _)| *l)
            .map(|(_, (_, b))| b)
            .sum()
    }

    #[test]
    fn a_scene_just_out_of_a_frame_over_the_bytes_is_kept() {
        let mut r = TileStore::new();
        let n = too_many(&mut r);
        ask_scenes(&mut r, 0..n);
        assert_eq!(ask_scenes(&mut r, 1..n + 1), 1);
        assert_eq!(ask_scenes(&mut r, 0..n), 0);
    }

    #[test]
    fn the_mid_band_builds_a_light_scene_only_while_no_full_one_is_kept() {
        use crate::map::styler::{Schema, Styler};
        const SHINJUKU: &[u8] =
            include_bytes!("../../../../tests/fixtures/shinjuku-14-14549-6451.pbf");
        let decoded = crate::map::tile::decode::decode(SHINJUKU);
        let styler = Arc::new(Styler::new(
            crate::theme::ThemeId::Dark,
            Schema::OpenMapTiles,
        ));
        let renderer = Renderer::new(styler, "en".to_string(), 200, 120);
        let built = std::cell::Cell::new(0);
        let mut tile = |_: &TileKey, f: &mut dyn FnMut(&DecodedTile)| {
            built.set(built.get() + 1);
            f(&decoded)
        };
        let mut ask = |r: &mut TileStore, key: &TileKey, light| {
            r.scene(key, light, &renderer, &mut tile).expect("a scene")
        };
        let (a, b) = (TileKey::new(14, 0, 0), TileKey::new(14, 1, 0));
        let mut r = TileStore::new();
        let light = ask(&mut r, &a, true);
        assert!(Arc::ptr_eq(&light, &ask(&mut r, &a, true)));
        assert!(!r.has_scene(&a), "a light scene is not the near tile's");
        let full = ask(&mut r, &a, false);
        assert!(light.buildings.len() < full.buildings.len());
        assert!(Arc::ptr_eq(&full, &ask(&mut r, &a, true)));
        let kept = ask(&mut r, &b, false);
        assert!(Arc::ptr_eq(&kept, &ask(&mut r, &b, true)));
        assert_eq!(built.get(), 3);
        r.cover(&a, &full);
        assert_eq!(
            r.scene_bytes,
            light.bytes() + full.bytes() + kept.bytes() + r.covers[&a].bytes()
        );
        r.forget_tile(&a);
        assert_eq!(r.kept_scenes(), 1);
        assert_eq!(r.scene_bytes, kept.bytes());
    }

    #[test]
    fn a_provisional_grid_is_drawn_and_read_again() {
        let mut r = TileStore::new();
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

    /// Each form built from Shinjuku's tile asks for its tile again
    /// once that tile has been replaced, and not before.
    mod a_replaced_tile {
        use super::*;
        use crate::map::styler::{Schema, Styler};

        const SHINJUKU: &[u8] =
            include_bytes!("../../../../tests/fixtures/shinjuku-14-14549-6451.pbf");
        const KEY: TileKey = TileKey {
            z: 14,
            x: 14549,
            y: 6451,
        };

        fn renderer() -> Renderer {
            let styler = Arc::new(Styler::new(
                crate::theme::ThemeId::Dark,
                Schema::OpenMapTiles,
            ));
            Renderer::new(styler, "en".to_string(), 200, 120)
        }

        /// Build a form with `build` twice around `forget_tile(KEY)`,
        /// returning how often its tile was read each time.
        fn reads(
            mut build: impl FnMut(
                &mut TileStore,
                &Renderer,
                &mut dyn FnMut(&TileKey, &mut dyn FnMut(&DecodedTile)),
            ),
        ) -> [usize; 3] {
            let decoded = crate::map::tile::decode::decode(SHINJUKU);
            let renderer = renderer();
            let mut r = TileStore::new();
            let read = std::cell::Cell::new(0);
            let mut tile = |_: &TileKey, f: &mut dyn FnMut(&DecodedTile)| {
                read.set(read.get() + 1);
                f(&decoded)
            };
            let mut counts = [0; 3];
            for (i, forget) in [false, false, true].into_iter().enumerate() {
                if forget {
                    r.forget_tile(&KEY);
                }
                read.set(0);
                build(&mut r, &renderer, &mut tile);
                counts[i] = read.get();
            }
            counts
        }

        #[test]
        fn its_scene_is_built_again() {
            let counts = reads(|r, renderer, tile| {
                let mut tile = |k: &TileKey, f: &mut dyn FnMut(&DecodedTile)| tile(k, f);
                r.scene(&KEY, false, renderer, &mut tile);
            });
            assert_eq!(counts, [1, 0, 1]);
        }

        #[test]
        fn its_far_cover_is_built_again() {
            let counts = reads(|r, renderer, tile| {
                let mut tile = |k: &TileKey, f: &mut dyn FnMut(&DecodedTile)| tile(k, f);
                r.far_cover(&KEY, renderer, &mut tile);
            });
            assert_eq!(counts, [1, 0, 1]);
        }

        #[test]
        fn its_globe_tile_is_built_again() {
            let counts = reads(|r, renderer, tile| {
                let mut tile = |k: &TileKey, f: &mut dyn FnMut(&DecodedTile)| tile(k, f);
                r.globe_tile(&KEY, renderer, &mut tile);
            });
            assert_eq!(counts, [1, 0, 1]);
        }

        #[test]
        fn its_cover_and_footing_are_built_again() {
            let decoded = crate::map::tile::decode::decode(SHINJUKU);
            let renderer = renderer();
            let mut r = TileStore::new();
            let grid = Arc::new(Grid::from_fn(|_| 0.0));
            let build = |r: &mut TileStore| {
                let mut tile = |_: &TileKey, f: &mut dyn FnMut(&DecodedTile)| f(&decoded);
                let scene = r.scene(&KEY, false, &renderer, &mut tile).expect("a scene");
                let cover = r.cover(&KEY, &scene).expect("a cover");
                (cover, r.footing(&KEY, &scene, &grid, false))
            };
            let (cover, footing) = build(&mut r);
            let (same_cover, same_footing) = build(&mut r);
            assert!(Arc::ptr_eq(&cover, &same_cover) && Arc::ptr_eq(&footing, &same_footing));
            r.forget_tile(&KEY);
            let (new_cover, new_footing) = build(&mut r);
            assert!(!Arc::ptr_eq(&cover, &new_cover));
            assert!(!Arc::ptr_eq(&footing, &new_footing));
        }
    }
}
