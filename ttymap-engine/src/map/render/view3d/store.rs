//! What the 3D view keeps of tiles across frames.

use std::collections::HashMap;
use std::num::NonZeroUsize;
use std::sync::mpsc;
use std::sync::{Arc, Weak};

use lru::LruCache;

use super::super::renderer::Renderer;
use super::buildings::Footing;
use super::camera::{Anchor, Camera};
use super::cover::Cover;
use super::globe;
use super::roads::Cuts;
use super::scene::{self, Scene, Shape, Way};
use super::{GridSource, StandInSource};
use crate::map::terrain::grid::Grid;
use crate::map::tile::TileKey;
use crate::map::tile::decode::DecodedTile;

/// Most bytes of scenes kept past those of the frame last drawn, which
/// are kept whatever they come to.
const KEPT_SCENE_BYTES: usize = 64 << 20;
/// Most bytes of terrain grids kept, about 1500 grids: a full turn sees
/// up to about 560 (Kawasaki at zoom 16), which then are each built once.
const KEPT_GRID_BYTES: usize = 8 << 20;
/// Most vector tiles the far ground reads its water and roads from in a
/// frame.
pub(super) const FAR_COVERS: usize = 24;
/// Stand-in scenes kept: a frame's near and mid tiles.
const STAND_INS: usize = 64;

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
    /// Each scene with its bytes.
    scenes: LruCache<TileKey, (Arc<Scene>, usize)>,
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
    /// Footings whose ways are to be cut, and the scale, on a thread of
    /// their own so a frame a tile comes into is not held up.
    to_cut: mpsc::Sender<(Weak<Footing>, f32)>,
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
            to_cut: cutter(),
        }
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

    #[cfg(test)]
    pub(super) fn kept_scenes(&self) -> usize {
        self.scenes.len()
    }

    /// Whether the scene of tile `key` is kept.
    pub(super) fn has_scene(&self, key: &TileKey) -> bool {
        self.scenes.contains(key)
    }

    /// The terrain grid of tile `key`, kept unless provisional.
    pub(super) fn grid(&mut self, key: &TileKey, source: &mut GridSource<'_>) -> Option<Arc<Grid>> {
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

    /// The scene of tile `key`, built once and kept.
    pub(super) fn scene(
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

    /// The land cover of the kept scene `scene` of tile `key`, built once.
    pub(super) fn cover(&mut self, key: &TileKey, scene: &Scene) -> Arc<Cover> {
        self.covers
            .entry(key.clone())
            .or_insert_with(|| Arc::new(Cover::new(scene)))
            .clone()
    }

    /// The footing of `scene` on `grid` for tile `key`, kept while it
    /// reads them; a stand-in's is built each time. With it the cuts of
    /// its ways at `scale` if made yet; until then they are asked for,
    /// but never a stand-in's.
    pub(super) fn footing(
        &mut self,
        key: &TileKey,
        scene: &Arc<Scene>,
        grid: &Arc<Grid>,
        scale: f32,
        standing: bool,
    ) -> (Arc<Footing>, Option<Arc<Cuts>>) {
        if standing {
            return (Arc::new(Footing::new(scene.clone(), grid.clone())), None);
        }
        let f = match self.footings.get(key) {
            Some(f) if f.reads(scene, grid) => f.clone(),
            _ => {
                let f = Arc::new(Footing::new(scene.clone(), grid.clone()));
                self.footings.insert(key.clone(), f.clone());
                f
            }
        };
        let (cuts, ask) = f.ways(scale);
        if ask {
            let _ = self.to_cut.send((Arc::downgrade(&f), scale));
        }
        (f, cuts)
    }

    /// The scene of the stand-in for tile `key`, with its land cover,
    /// built once for each stand-in.
    pub(super) fn stand_in(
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
    pub(super) fn trim_scenes(&mut self, drawn: usize) {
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
    pub(super) fn far_cover(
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

/// A thread that cuts the ways of the footings sent to it, skipping
/// those dropped by then.
fn cutter() -> mpsc::Sender<(Weak<Footing>, f32)> {
    let (tx, rx) = mpsc::channel::<(Weak<Footing>, f32)>();
    std::thread::Builder::new()
        .name("cut-ways".into())
        .spawn(move || {
            while let Ok((f, scale)) = rx.recv() {
                if let Some(f) = f.upgrade() {
                    f.cut(Cuts::new(&f.scene, &f.grid, scale));
                }
            }
        })
        .expect("spawn the way cutter");
    tx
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
            r.cover(&key, &scene);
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
        let mut r = TileStore::new();
        let n = too_many(&mut r);
        assert_eq!(ask_scenes(&mut r, 0..n), n as usize - 1);
        assert!(r.scene_bytes > KEPT_SCENE_BYTES);
        assert_eq!(ask_scenes(&mut r, 0..n), 0);
        ask_scenes(&mut r, n..n + 1);
        assert!(r.scene_bytes <= KEPT_SCENE_BYTES);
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
}
