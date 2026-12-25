//! The store's render side: tiles in memory, which of them are stale,
//! and the view that orders fetches.
//!
//! A memory miss is read from disk on a small pool of loader threads
//! (`super::disk` holds the layout and the build in use); a tile not
//! on disk goes to the fetch lane, whose workers decode it and write
//! it to disk (`super::disk::Fetch`). The flat view loads its visible
//! tiles on the loader threads in parallel and waits for them
//! ([`MapStore::load_tiles`]), so it still draws them in the same
//! frame; prefetch and the 3D view don't wait.

use std::collections::{HashMap, HashSet};
use std::num::NonZeroUsize;
use std::panic::{self, AssertUnwindSafe};
use std::path::PathBuf;
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use crossbeam_channel as cb;
use log::{debug, error, trace};
use lru::LruCache;

use super::decode::{DecodedTile, TileLayer};
use super::disk::{self, Builds};
use super::fetch::{TileFetchLane, TilePriority, Undelivered};
use super::key::TileKey;
use super::maritime::{self, Maritime};
use crate::map::terrain::source::DemCache;

/// A disk read job: the tile, the build directories to read it from
/// in order, and the build generation they belong to.
type LoadJob = (TileKey, Vec<PathBuf>, u64);
/// The decoded tile and whether it is an older build's, or `None` when
/// it isn't on disk (or is broken).
type Loaded = (TileKey, u64, Option<(Weighed, bool)>);

/// How long one [`MapStore::poll_completed`] takes tiles in, past the
/// first, so that a burst of them is spread over frames.
const INTAKE_BUDGET: Duration = Duration::from_millis(4);

/// A decoded tile and its [`DecodedTile::approx_bytes`], worked out on
/// the thread that made the tile.
pub struct Weighed {
    pub tile: DecodedTile,
    pub bytes: usize,
}

impl From<DecodedTile> for Weighed {
    fn from(tile: DecodedTile) -> Self {
        let bytes = tile.approx_bytes();
        Weighed { tile, bytes }
    }
}

impl Default for Weighed {
    fn default() -> Self {
        DecodedTile::empty().into()
    }
}

/// A tile back from the fetch lane or the disk loader, not yet taken in.
enum Landed {
    Fetched(TileKey, Weighed),
    Read(Loaded),
}

impl Landed {
    fn key(&self) -> &TileKey {
        match self {
            Landed::Fetched(key, _) | Landed::Read((key, _, _)) => key,
        }
    }
}

/// Threads that read and decode disk-resident tiles off the render
/// thread. Spawned on first use.
struct DiskLoader {
    jobs: cb::Sender<LoadJob>,
    done: cb::Receiver<Loaded>,
    /// Tiles handed to the threads and not yet back, each with
    /// whether a frame is waiting to draw it.
    pending: HashMap<TileKey, bool>,
}

impl DiskLoader {
    fn spawn(wake: Option<cb::Sender<()>>) -> Self {
        let threads = thread::available_parallelism().map_or(2, |n| (n.get() / 2).clamp(1, 4));
        let (jobs, job_rx) = cb::unbounded::<LoadJob>();
        let (done_tx, done) = cb::unbounded::<Loaded>();
        for _ in 0..threads {
            let job_rx = job_rx.clone();
            let done_tx = done_tx.clone();
            let wake = wake.clone();
            thread::Builder::new()
                .name("ttymap-tile-disk".into())
                .spawn(move || {
                    for (key, dirs, generation) in job_rx {
                        let decoded = panic::catch_unwind(AssertUnwindSafe(|| {
                            disk::read_newest(&dirs, &key).map(|(t, older)| (t.into(), older))
                        }))
                        .unwrap_or_else(|_| {
                            error!("cache: panic reading {} from disk", key);
                            None
                        });
                        if done_tx.send((key, generation, decoded)).is_err() {
                            return;
                        }
                        if let Some(wake) = &wake {
                            let _ = wake.try_send(());
                        }
                    }
                })
                .expect("spawn tile disk loader");
        }
        DiskLoader {
            jobs,
            done,
            pending: HashMap::new(),
        }
    }
}

pub struct MapStore {
    client: Box<dyn TileFetchLane>,
    /// Each entry carries its `approx_bytes`, summed in `memory_bytes`.
    memory_cache: LruCache<TileKey, (DecodedTile, usize)>,
    memory_bytes: usize,
    max_bytes: usize,
    current_z: u32,
    center_x: f64,
    center_y: f64,
    rx: mpsc::Receiver<(TileKey, Weighed)>,
    /// Tiles drained from `rx` and the disk loader that one
    /// [`Self::poll_completed`] had no time left to take in.
    landed: Vec<Landed>,
    /// The keys of the fetched ones in `landed`, not asked for again.
    landing: HashSet<TileKey>,
    intake_budget: Duration,
    /// The lane's count of tiles still on their way through `rx`.
    undelivered: Option<Undelivered>,
    /// The builds on disk; `None` without a disk cache.
    builds: Option<Builds>,
    disk_loader: Option<DiskLoader>,
    /// Pinged when a disk loader thread finishes a tile.
    wake: Option<cb::Sender<()>>,
    /// Tiles out of memory, freed on a thread of their own: a dense
    /// tile takes milliseconds to free.
    freeing: Option<cb::Sender<DecodedTile>>,
    /// `Builds::generation` the memory cache was filled under.
    disk_generation: u64,
    maritime: Option<Maritime>,
    maritime_tiles: maritime::Tiles,
    /// Bumped each time a tile drawn from comes, goes or is replaced.
    changes: u64,
    dem: Option<DemCache>,
    /// Tiles of another zoom a frame asked for with [`Self::want_tile`]:
    /// their arrival asks for a redraw.
    wanted: HashSet<TileKey>,
    /// Tiles drawn from an older build, until they arrive again.
    stale: HashSet<TileKey>,
    /// Disk misses sent to the fetch lane: not read from disk again
    /// until they come, or the file the lane writes is decoded twice.
    asked: HashSet<TileKey>,
    /// Stale tiles that arrived again since [`Self::take_replaced`]:
    /// what was built from them is out of date.
    replaced: Vec<TileKey>,
}

impl MapStore {
    /// Build a store around an injected `TileFetchLane` and the
    /// channel its tiles arrive on.
    ///
    /// `builds` is the disk cache's (`None` without one): memory
    /// misses are read from it before they are fetched.
    ///
    /// The memory LRU holds at most `cache_size` tiles and roughly
    /// `max_bytes` of decoded data, whichever binds first; the most
    /// recent tile is always kept even if it alone exceeds `max_bytes`.
    pub fn new(
        client: Box<dyn TileFetchLane>,
        rx: mpsc::Receiver<(TileKey, Weighed)>,
        cache_size: usize,
        max_bytes: usize,
        builds: Option<Builds>,
    ) -> Self {
        // `cache_size` may legitimately be configured to 0 by paranoid
        // users; clamp to 1 since `NonZeroUsize::new` rejects zero.
        let capacity = NonZeroUsize::new(cache_size.max(1)).unwrap();
        MapStore {
            client,
            memory_cache: LruCache::new(capacity),
            memory_bytes: 0,
            max_bytes,
            current_z: 0,
            center_x: 0.0,
            center_y: 0.0,
            rx,
            landed: Vec::new(),
            landing: HashSet::new(),
            intake_budget: INTAKE_BUDGET,
            undelivered: None,
            disk_generation: builds.as_ref().map_or(0, Builds::generation),
            builds,
            disk_loader: None,
            wake: None,
            freeing: None,
            maritime: None,
            maritime_tiles: maritime::Tiles::new(),
            changes: 0,
            dem: None,
            wanted: HashSet::new(),
            stale: HashSet::new(),
            asked: HashSet::new(),
            replaced: Vec::new(),
        }
    }

    /// Report each arrival on `rx` to the lane feeding it, so the lane
    /// isn't idle while a tile is still on its way.
    pub fn with_undelivered(mut self, undelivered: Undelivered) -> Self {
        self.undelivered = Some(undelivered);
        self
    }

    /// Wake the render loop when a tile read in the background lands,
    /// and when the tile build changes.
    pub fn with_wake(mut self, wake: cb::Sender<()>) -> Self {
        if let Some(builds) = &self.builds {
            builds.wake_on_move(wake.clone());
        }
        self.wake = Some(wake);
        self
    }

    /// Attach the low-zoom maritime overlay (OpenFreeMap only).
    pub fn with_maritime(mut self, maritime: Option<Maritime>) -> Self {
        self.maritime = maritime;
        self
    }

    pub fn with_dem(mut self, dem: Option<DemCache>) -> Self {
        self.dem = dem;
        self
    }

    pub fn dem_mut(&mut self) -> Option<&mut DemCache> {
        self.dem.as_mut()
    }

    /// Whether the 3D view draws terrain.
    pub fn has_dem(&self) -> bool {
        self.dem.is_some()
    }

    /// Load the maritime overlay if this source has one. Tiles read
    /// from the disk cache are available on return.
    pub fn request_maritime(&mut self) {
        if let Some(m) = &self.maritime {
            m.request();
            if let Some(tiles) = m.take() {
                self.maritime_tiles = tiles;
                self.changes += 1;
            }
        }
    }

    /// A memory-resident tile, without touching LRU order or fetching.
    pub fn peek_tile(&self, key: &TileKey) -> Option<&DecodedTile> {
        self.memory_cache.peek(key).map(|(t, _)| t)
    }

    /// How many times a tile in memory came, went or was replaced: the
    /// tiles `peek_tile` and `maritime_layer` give are the same while it stays.
    pub fn changes(&self) -> u64 {
        self.changes
    }

    /// The overlay's `boundary` layer for `key`, once loaded.
    pub fn maritime_layer(&self, key: &TileKey) -> Option<&TileLayer> {
        self.maritime_tiles.get(key)
    }

    /// Update view state. Reprioritizes any queued fetch entries.
    pub fn set_view(&mut self, center_lon: f64, center_lat: f64, z: u32) {
        if z != self.current_z {
            // Wanted for the last zoom's frames, or never delivered.
            self.wanted.clear();
        }
        self.current_z = z;
        let center = crate::geo::ll2tile(center_lon, center_lat, z);
        self.center_x = center.x;
        self.center_y = center.y;

        let cx = self.center_x;
        let cy = self.center_y;
        let cz = self.current_z;
        // Modular distance is computed in `cz`-space (matching cx/cy)
        // so the antimeridian wrap is correct for same-z keys. Cross-z
        // scoring is approximate but `zoom_diff` already dominates the
        // composite priority.
        let grid_size = crate::geo::tile_grid_size(cz);
        let stale = &self.stale;

        self.client.update_view(&|key: &TileKey| TilePriority {
            refresh: stale.contains(key),
            zoom_diff: key.z.abs_diff(cz),
            distance_sq: crate::geo::tile_distance_sq(key.x, key.y, cx, cy, grid_size),
        });
    }

    /// Whether the fetch backend has finished all outstanding work.
    /// `true` means the queue is empty, no tiles are in-flight and every
    /// fetched tile has been taken in by [`Self::poll_completed`] —
    /// there will be no more tile arrivals without a new request.
    pub fn is_fetch_idle(&self) -> bool {
        self.landed.is_empty()
            && self.client.is_idle()
            && self
                .disk_loader
                .as_ref()
                .is_none_or(|l| l.pending.is_empty())
            && !self.maritime.as_ref().is_some_and(Maritime::is_loading)
            && self.dem.as_ref().is_none_or(DemCache::is_idle)
    }

    /// Let nobody wait for the fetches asked for so far; see
    /// [`TileFetchLane::forget_waits`].
    pub fn forget_waits(&mut self) {
        self.client.forget_waits();
        if let Some(dem) = &mut self.dem {
            dem.forget_waits();
        }
    }

    /// The latest error of a failed tile fetch.
    pub fn last_fetch_error(&self) -> Option<String> {
        self.client.last_error()
    }

    /// The latest error of a failed elevation fetch.
    pub fn last_dem_error(&self) -> Option<String> {
        self.dem.as_ref().and_then(DemCache::last_error)
    }

    /// Active tile backend's attribution string (typically
    /// "© OpenStreetMap …"). `None` when the backend has nothing to
    /// display. Single source of truth so `App` and the Lua bridge
    /// don't fork the lookup against the inner fetcher's value
    /// directly.
    pub fn attribution(&self) -> Option<String> {
        let s = self.client.attribution();
        (!s.is_empty()).then(|| s.to_string())
    }

    /// The tile build the source is on. It changes when a new build
    /// resolves: every tile in memory is then stale, and so is
    /// anything built from earlier tiles (see [`Self::mark_stale`]).
    pub fn generation(&mut self) -> u64 {
        self.follow_build();
        self.disk_generation
    }

    fn follow_build(&mut self) {
        if let Some(builds) = &self.builds
            && builds.generation() != self.disk_generation
        {
            self.disk_generation = builds.generation();
            debug!(
                "cache: tile build changed, {} tiles in memory are stale",
                self.memory_cache.len()
            );
            self.stale
                .extend(self.memory_cache.iter().map(|(k, _)| k.clone()));
        }
    }

    /// Note that what was built from the tiles `keys` comes from an
    /// older build: their new copies replace it when they come.
    pub fn mark_stale(&mut self, keys: impl IntoIterator<Item = TileKey>) {
        self.stale.extend(keys);
    }

    /// Fetch again behind the stale ones of `keys`, the tiles a frame
    /// used, after every tile missing altogether and without anyone
    /// waiting for them.
    pub fn refresh_in_view<'a>(&mut self, keys: impl IntoIterator<Item = &'a TileKey>) {
        self.drain();
        for key in keys {
            if self.stale.contains(key) && !self.landing.contains(key) {
                self.enqueue(key.clone(), false);
            }
        }
    }

    /// The tiles that arrived in place of a stale copy since the last
    /// call.
    pub fn take_replaced(&mut self) -> Vec<TileKey> {
        std::mem::take(&mut self.replaced)
    }

    /// Note where `key` was read from: an older build's copy is
    /// fetched again behind if a frame wants it; the current build's
    /// replaces a stale one.
    fn read_from_disk(&mut self, key: &TileKey, older: bool, wanted: bool) {
        if older {
            self.stale.insert(key.clone());
            if wanted {
                self.enqueue(key.clone(), false);
            }
        } else if self.stale.remove(key) {
            self.replaced.push(key.clone());
        }
    }

    /// Take decoded-tile arrivals into the memory LRU, those a frame
    /// draws first, for at most [`INTAKE_BUDGET`]; what is left wakes
    /// the render loop again. Returns true if any current-zoom tile
    /// came in or the tile build changed (i.e. the render thread
    /// should redraw).
    pub fn poll_completed(&mut self) -> bool {
        // A new build: the next frame marks what it draws stale.
        let mut any_new = self
            .builds
            .as_ref()
            .is_some_and(|b| b.generation() != self.disk_generation);
        if let Some(tiles) = self.maritime.as_ref().and_then(Maritime::take) {
            self.maritime_tiles = tiles;
            self.changes += 1;
            any_new = true;
        }
        if let Some(dem) = &mut self.dem {
            any_new |= dem.poll();
        }
        self.drain();
        if let Some(l) = &self.disk_loader {
            self.landed.extend(l.done.try_iter().map(Landed::Read));
        }
        let z = self.current_z;
        let wanted = &self.wanted;
        self.landed
            .sort_by_key(|l| !(l.key().z.abs_diff(z) <= 1 || wanted.contains(l.key())));
        let start = Instant::now();
        let mut landed = std::mem::take(&mut self.landed).into_iter();
        for l in landed.by_ref() {
            any_new |= self.take_in(l);
            if start.elapsed() >= self.intake_budget {
                break;
            }
        }
        self.landed.extend(landed);
        if !self.landed.is_empty()
            && let Some(wake) = &self.wake
        {
            let _ = wake.try_send(());
        }
        any_new
    }

    /// [`Self::poll_completed`] until nothing that landed is left.
    #[cfg(test)]
    pub(crate) fn poll_all(&mut self) -> bool {
        let mut any_new = self.poll_completed();
        while !self.landed.is_empty() {
            any_new |= self.poll_completed();
        }
        any_new
    }

    /// Move what the lane sent into `landed`, so that it isn't asked
    /// for again.
    fn drain(&mut self) {
        while let Ok((key, tile)) = self.rx.try_recv() {
            if let Some(u) = &self.undelivered {
                u.received();
            }
            self.landing.insert(key.clone());
            self.landed.push(Landed::Fetched(key, tile));
        }
    }

    /// Put a landed tile in memory. Returns true if a frame waits for it.
    fn take_in(&mut self, landed: Landed) -> bool {
        let (key, tile) = match landed {
            Landed::Read(loaded) => return self.accept_loaded(loaded),
            Landed::Fetched(key, tile) => (key, tile),
        };
        self.landing.remove(&key);
        self.asked.remove(&key);
        let mut any_new = key.z.abs_diff(self.current_z) <= 1 || self.wanted.remove(&key);
        if any_new {
            trace!(
                "poll_completed: {} ({} layers)",
                key,
                tile.tile.layers.len()
            );
        }
        if self.stale.remove(&key) {
            self.replaced.push(key.clone());
            any_new = true;
        }
        self.insert(key, tile);
        any_new
    }

    /// Take a tile back from the disk loader. Returns true if a frame
    /// was waiting for it. A tile that isn't on disk goes to the
    /// fetch lane; one read before the build changed is the older
    /// build's.
    fn accept_loaded(&mut self, (key, generation, decoded): Loaded) -> bool {
        let wanted = self
            .disk_loader
            .as_mut()
            .and_then(|l| l.pending.remove(&key))
            .unwrap_or(false);
        let moved = generation != self.disk_generation;
        match decoded {
            Some((decoded, older)) => {
                debug!(
                    "cache: disk hit {} ({} layers)",
                    key,
                    decoded.tile.layers.len()
                );
                self.read_from_disk(&key, older || moved, wanted);
                self.insert(key, decoded);
                wanted
            }
            None => {
                if wanted {
                    self.wanted.insert(key.clone());
                }
                self.asked.insert(key.clone());
                self.enqueue(key, wanted);
                false
            }
        }
    }

    /// Hand `key` to the disk loader unless it is already there or
    /// has landed. Returns false when there is no disk cache to read
    /// from, or the tile is on its way from the lane.
    fn load_in_background(&mut self, key: &TileKey, wanted: bool) -> bool {
        if self.landing.contains(key) {
            if wanted {
                self.wanted.insert(key.clone());
            }
            return true;
        }
        if self.asked.contains(key) {
            return false;
        }
        let Some(dirs) = self
            .builds
            .as_ref()
            .map(Builds::read_order)
            .filter(|d| !d.is_empty())
        else {
            return false;
        };
        let generation = self.disk_generation;
        let wake = self.wake.clone();
        let loader = self
            .disk_loader
            .get_or_insert_with(|| DiskLoader::spawn(wake));
        match loader.pending.get_mut(key) {
            Some(w) => *w |= wanted,
            None => {
                if loader.jobs.send((key.clone(), dirs, generation)).is_err() {
                    return false;
                }
                loader.pending.insert(key.clone(), wanted);
            }
        }
        true
    }

    /// Ask for a tile without waiting for it: a memory miss is read
    /// from disk on the loader threads, or fetched when it isn't on
    /// disk. It lands in the cache on a later [`Self::poll_completed`]
    /// without asking for a redraw.
    pub fn request_tile(&mut self, z: u32, x: i32, y: i32) {
        let key = TileKey::new(z, x, y);
        self.follow_build();
        self.drain();
        if self.memory_cache.contains(&key) || self.load_in_background(&key, false) {
            return;
        }
        self.enqueue(key, false);
    }

    /// A tile in memory, or `None` after asking for it like
    /// [`Self::request_tile`]; unlike there, its arrival asks for a
    /// redraw.
    pub fn want_tile(&mut self, key: &TileKey) -> Option<&DecodedTile> {
        self.follow_build();
        self.drain();
        if self.memory_cache.contains(key) {
            return self.memory_cache.get(key).map(|(t, _)| t);
        }
        if !self.load_in_background(key, true) {
            self.wanted.insert(key.clone());
            self.enqueue(key.clone(), true);
        }
        None
    }

    /// The tiles of a frame that waits for them: those in memory
    /// become the most recently used, the disk-resident ones are read
    /// in parallel on the loader threads and waited for, and the rest
    /// go to the fetch lane.
    pub fn load_tiles(&mut self, keys: &[TileKey]) {
        self.follow_build();
        self.drain();
        let mut waiting = 0;
        for key in keys {
            if self.memory_cache.get(key).is_some() {
                continue;
            }
            if self.load_in_background(key, true) {
                waiting += 1;
            } else {
                self.enqueue(key.clone(), true);
            }
        }
        if waiting == 0 {
            return;
        }
        // Those an earlier poll had no time for.
        let (mine, rest) = std::mem::take(&mut self.landed)
            .into_iter()
            .partition(|l| keys.contains(l.key()));
        self.landed = rest;
        for l in mine {
            self.take_in(l);
        }
        while keys.iter().any(|k| {
            self.disk_loader
                .as_ref()
                .is_some_and(|l| l.pending.contains_key(k))
        }) {
            let Some(Ok(loaded)) = self.disk_loader.as_ref().map(|l| l.done.recv()) else {
                break;
            };
            self.accept_loaded(loaded);
        }
    }

    /// Insert as MRU, then evict least-recently-used tiles until both
    /// the count and the byte budget hold.
    fn insert(&mut self, key: TileKey, Weighed { tile, bytes: size }: Weighed) {
        self.changes += 1;
        // `push` hands back the replaced value for an existing key, or
        // the LRU entry it evicted at count capacity.
        if let Some((_, (old, bytes))) = self.memory_cache.push(key, (tile, size)) {
            self.memory_bytes -= bytes;
            self.free(old);
        }
        self.memory_bytes += size;
        while self.memory_bytes > self.max_bytes && self.memory_cache.len() > 1 {
            let Some((evicted, (old, freed))) = self.memory_cache.pop_lru() else {
                break;
            };
            self.memory_bytes -= freed;
            self.free(old);
            debug!(
                "cache: evicted {} ({} KiB) to stay under {} MiB",
                evicted,
                freed / 1024,
                self.max_bytes >> 20
            );
        }
    }

    fn free(&mut self, tile: DecodedTile) {
        let freeing = self.freeing.get_or_insert_with(|| {
            let (tx, rx) = cb::unbounded::<DecodedTile>();
            thread::Builder::new()
                .name("ttymap-tile-free".into())
                .spawn(move || rx.into_iter().for_each(drop))
                .expect("spawn tile free thread");
            tx
        });
        let _ = freeing.send(tile);
    }

    /// Send `key` to the fetch lane; `wanted` says a frame waits for it.
    fn enqueue(&self, key: TileKey, wanted: bool) {
        let grid_size = crate::geo::tile_grid_size(self.current_z);
        let priority = TilePriority {
            refresh: self.stale.contains(&key),
            zoom_diff: key.z.abs_diff(self.current_z),
            distance_sq: crate::geo::tile_distance_sq(
                key.x,
                key.y,
                self.center_x,
                self.center_y,
                grid_size,
            ),
        };
        if wanted {
            self.client.enqueue(&key, priority);
        } else {
            self.client.enqueue_background(&key, priority);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use super::super::fetch::queue::PriorityFn;
    use super::*;

    /// What a frame drawing `key` gets: memory, else disk, else asked for.
    fn get<'a>(cache: &'a mut MapStore, key: &TileKey) -> Option<&'a DecodedTile> {
        cache.load_tiles(std::slice::from_ref(key));
        cache.peek_tile(key)
    }

    /// A no-op `TileFetchLane` that swallows everything. Suitable
    /// for tests that exercise cache state without checking dispatch.
    struct NoopLane;
    impl TileFetchLane for NoopLane {
        fn enqueue(&self, _: &TileKey, _: TilePriority) {}
        fn update_view(&self, _: &dyn PriorityFn<TileKey, TilePriority>) {}
        fn attribution(&self) -> &str {
            "noop"
        }
        fn is_idle(&self) -> bool {
            true
        }
    }

    /// Regression for issue #105. The doc comment / data-structure
    /// names promise LRU eviction, but the implementation used FIFO
    /// (insertion order) — a hot tile that was hit between inserts
    /// got evicted at the same time as cold ones. Under true LRU,
    /// recent access promotes the tile to MRU and protects it.
    #[test]
    fn lru_eviction_keeps_recently_accessed_tile() {
        // cache_size = 2. Inject A, B as empty `DecodedTile`s through
        // the arrival channel. Hit A (LRU bumps it to MRU). Insert C.
        // With LRU, B is evicted; A survives. With FIFO, A (oldest
        // insert) is evicted regardless of the hit.
        let (tx, rx) = mpsc::channel();
        let mut cache = MapStore::new(Box::new(NoopLane), rx, 2, usize::MAX, None);

        let a = TileKey::new(0, 0, 0);
        let b = TileKey::new(0, 1, 0);
        let c = TileKey::new(0, 2, 0);

        tx.send((a.clone(), DecodedTile::empty().into())).unwrap();
        tx.send((b.clone(), DecodedTile::empty().into())).unwrap();
        cache.poll_all();

        // Access A: bumps to MRU under LRU.
        assert!(get(&mut cache, &a).is_some());

        tx.send((c.clone(), DecodedTile::empty().into())).unwrap();
        cache.poll_all();

        assert!(
            get(&mut cache, &a).is_some(),
            "recently-accessed tile A must survive when C displaces \
             the LRU entry (B), not the most-recently-touched one"
        );
    }

    #[test]
    fn a_wanted_tile_of_another_zoom_asks_for_a_redraw() {
        let (tx, rx) = mpsc::channel();
        let mut cache = MapStore::new(Box::new(NoopLane), rx, 8, usize::MAX, None);
        cache.set_view(139.7, 35.7, 14);
        let (far, other) = (TileKey::new(9, 454, 201), TileKey::new(9, 455, 201));
        assert!(cache.want_tile(&far).is_none());
        cache.request_tile(other.z, other.x, other.y);
        tx.send((other.clone(), DecodedTile::empty().into()))
            .unwrap();
        assert!(
            !cache.poll_completed(),
            "a prefetch five zooms off does not"
        );
        tx.send((far.clone(), DecodedTile::empty().into())).unwrap();
        assert!(cache.poll_completed());
        assert!(cache.want_tile(&far).is_some());
        // Once in, it is no longer waited for.
        tx.send((far.clone(), DecodedTile::empty().into())).unwrap();
        assert!(!cache.poll_completed());
    }

    fn sample_tile() -> DecodedTile {
        super::super::decode::decode(include_bytes!("../../../benches/fixtures/z14.pbf"))
    }

    #[test]
    fn byte_budget_evicts_lru_tiles() {
        let size = sample_tile().approx_bytes();
        let (tx, rx) = mpsc::channel();
        let mut cache = MapStore::new(Box::new(NoopLane), rx, 512, size * 5 / 2, None);

        let keys: Vec<_> = (0..3).map(|x| TileKey::new(14, x, 0)).collect();
        for k in &keys {
            tx.send((k.clone(), sample_tile().into())).unwrap();
        }
        cache.poll_all();

        assert_eq!(
            cache.memory_cache.len(),
            2,
            "third tile must push out the first"
        );
        assert!(!cache.memory_cache.contains(&keys[0]));
        assert_eq!(cache.memory_bytes, 2 * size);
    }

    #[test]
    fn replacing_a_tile_does_not_double_count() {
        let size = sample_tile().approx_bytes();
        let (tx, rx) = mpsc::channel();
        let mut cache = MapStore::new(Box::new(NoopLane), rx, 512, usize::MAX, None);
        let key = TileKey::new(14, 1, 1);
        tx.send((key.clone(), sample_tile().into())).unwrap();
        tx.send((key, sample_tile().into())).unwrap();
        cache.poll_all();
        assert_eq!(cache.memory_bytes, size);
    }

    #[test]
    fn count_eviction_releases_bytes() {
        let size = sample_tile().approx_bytes();
        let (tx, rx) = mpsc::channel();
        let mut cache = MapStore::new(Box::new(NoopLane), rx, 2, usize::MAX, None);
        for x in 0..5 {
            tx.send((TileKey::new(14, x, 0), sample_tile().into()))
                .unwrap();
        }
        cache.poll_all();
        assert_eq!(cache.memory_bytes, 2 * size);
    }

    #[test]
    fn oversized_tile_is_still_kept() {
        let (tx, rx) = mpsc::channel();
        let mut cache = MapStore::new(Box::new(NoopLane), rx, 512, 1, None);
        let key = TileKey::new(14, 1, 1);
        tx.send((key.clone(), sample_tile().into())).unwrap();
        cache.poll_completed();
        assert!(get(&mut cache, &key).is_some());
    }

    /// Regression for #465: `ttymap snap` stops at the first idle
    /// check, so the store must not report idle while a fetched tile
    /// is still between the lane and `poll_completed`.
    #[test]
    fn fetch_is_not_idle_while_a_tile_is_on_its_way() {
        use std::time::Duration;

        use super::super::fetch::{FetchError, FetchLane, TileFetcher};

        struct EmptyFetcher;
        impl TileFetcher for EmptyFetcher {
            type Tile = Weighed;

            fn fetch(&self, _: &TileKey) -> Result<Weighed, FetchError> {
                Ok(Weighed::default())
            }
            fn attribution(&self) -> &str {
                ""
            }
        }

        let (tx, rx) = mpsc::channel();
        let (wake_tx, wake_rx) = cb::bounded(1);
        let lane = FetchLane::new(EmptyFetcher, 1, tx, Some(wake_tx));
        let undelivered = lane.undelivered();
        let mut cache =
            MapStore::new(Box::new(lane), rx, 4, usize::MAX, None).with_undelivered(undelivered);

        assert!(get(&mut cache, &TileKey::new(1, 0, 0)).is_none());
        wake_rx
            .recv_timeout(Duration::from_secs(60))
            .expect("lane should deliver the tile");
        assert!(!cache.is_fetch_idle(), "tile is not drained yet");
        assert!(cache.poll_completed());
        assert!(cache.is_fetch_idle());
        assert!(get(&mut cache, &TileKey::new(1, 0, 0)).is_some());
    }

    /// Proves `MapStore` drives its backend purely through the
    /// `TileFetchLane` trait: cache misses dispatch to the injected
    /// lane, with no HTTP or worker threads involved.
    #[test]
    fn test_cache_misses_dispatch_through_injected_client() {
        struct RecordingLane(Arc<Mutex<Vec<TileKey>>>);
        impl TileFetchLane for RecordingLane {
            fn enqueue(&self, key: &TileKey, _: TilePriority) {
                self.0.lock().unwrap().push(key.clone());
            }
            fn update_view(&self, _: &dyn PriorityFn<TileKey, TilePriority>) {}
            fn attribution(&self) -> &str {
                "mock"
            }
            fn is_idle(&self) -> bool {
                true
            }
        }

        let log = Arc::new(Mutex::new(Vec::<TileKey>::new()));
        let client: Box<dyn TileFetchLane> = Box::new(RecordingLane(log.clone()));
        let (_tx, rx) = mpsc::channel();
        let mut cache = MapStore::new(client, rx, 64, usize::MAX, None);

        get(&mut cache, &TileKey::new(3, 1, 2));
        get(&mut cache, &TileKey::new(3, 5, 6));

        assert_eq!(
            *log.lock().unwrap(),
            vec![TileKey::new(3, 1, 2), TileKey::new(3, 5, 6)],
        );
    }

    /// Memory hit short-circuits the lane: a tile already inserted
    /// via the arrival channel must not result in another `enqueue`.
    #[test]
    fn memory_hit_does_not_dispatch_to_lane() {
        struct CountingLane(Arc<Mutex<usize>>);
        impl TileFetchLane for CountingLane {
            fn enqueue(&self, _: &TileKey, _: TilePriority) {
                *self.0.lock().unwrap() += 1;
            }
            fn update_view(&self, _: &dyn PriorityFn<TileKey, TilePriority>) {}
            fn attribution(&self) -> &str {
                ""
            }
            fn is_idle(&self) -> bool {
                true
            }
        }

        let calls = Arc::new(Mutex::new(0usize));
        let client: Box<dyn TileFetchLane> = Box::new(CountingLane(calls.clone()));
        let (tx, rx) = mpsc::channel();
        let mut cache = MapStore::new(client, rx, 4, usize::MAX, None);

        let key = TileKey::new(2, 1, 1);
        tx.send((key.clone(), DecodedTile::empty().into())).unwrap();
        cache.poll_completed();

        for _ in 0..3 {
            assert!(get(&mut cache, &key).is_some());
        }
        assert_eq!(
            *calls.lock().unwrap(),
            0,
            "memory-hit path must not enqueue"
        );
    }

    /// A tile that's already on disk is read, decoded and in memory
    /// when `load_tiles` returns, so the frame that asked draws it;
    /// nothing reaches the fetch lane.
    #[test]
    fn a_disk_resident_tile_is_there_in_the_same_frame() {
        use std::time::{SystemTime, UNIX_EPOCH};

        struct CountingLane(Arc<Mutex<usize>>);
        impl TileFetchLane for CountingLane {
            fn enqueue(&self, _: &TileKey, _: TilePriority) {
                *self.0.lock().unwrap() += 1;
            }
            fn update_view(&self, _: &dyn PriorityFn<TileKey, TilePriority>) {}
            fn attribution(&self) -> &str {
                ""
            }
            fn is_idle(&self) -> bool {
                true
            }
        }

        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("ttymap-cache-fastpath-{}", nanos));
        std::fs::create_dir_all(&dir).unwrap();

        let key = TileKey::new(3, 1, 2);
        super::disk::write_disk(
            &dir,
            &key,
            include_bytes!("../../../benches/fixtures/z14.pbf"),
        );

        let enqueue_calls = Arc::new(Mutex::new(0usize));
        let client: Box<dyn TileFetchLane> = Box::new(CountingLane(enqueue_calls.clone()));

        let (_decoded_tx, decoded_rx) = mpsc::channel();
        let mut cache = MapStore::new(
            client,
            decoded_rx,
            4,
            usize::MAX,
            Some(Builds::new(Some(dir.clone()))),
        );

        assert!(
            get(&mut cache, &key).is_some(),
            "disk-resident tile must be available in the same call"
        );
        // No worker dispatch.
        assert_eq!(
            *enqueue_calls.lock().unwrap(),
            0,
            "disk hit must not dispatch to the worker queue"
        );

        // Cleanup
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Records each key sent to the lane, whether a frame waits for it
    /// and whether it is a refresh.
    struct RefreshLane(Arc<Mutex<Vec<(TileKey, bool, bool)>>>);
    impl TileFetchLane for RefreshLane {
        fn enqueue(&self, key: &TileKey, p: TilePriority) {
            self.0.lock().unwrap().push((key.clone(), true, p.refresh));
        }
        fn enqueue_background(&self, key: &TileKey, p: TilePriority) {
            self.0.lock().unwrap().push((key.clone(), false, p.refresh));
        }
        fn update_view(&self, _: &dyn PriorityFn<TileKey, TilePriority>) {}
        fn attribution(&self) -> &str {
            ""
        }
        fn is_idle(&self) -> bool {
            true
        }
    }

    #[test]
    fn a_new_build_keeps_the_tiles_and_refreshes_those_in_view() {
        let (tx, rx) = mpsc::channel();
        let tile_dir = Builds::new(Some(std::env::temp_dir().join("ttymap-no-such-build-a")));
        let log = Arc::new(Mutex::new(Vec::new()));
        let mut cache = MapStore::new(
            Box::new(RefreshLane(log.clone())),
            rx,
            8,
            usize::MAX,
            Some(tile_dir.clone()),
        );
        let (seen, away) = (TileKey::new(1, 0, 0), TileKey::new(1, 1, 0));
        for key in [&seen, &away] {
            tx.send((key.clone(), sample_tile().into())).unwrap();
        }
        cache.poll_all();
        let before = cache.generation();

        assert!(tile_dir.set(std::env::temp_dir().join("ttymap-no-such-build-b")));
        assert!(cache.poll_completed(), "a new build asks for a frame");

        assert_ne!(cache.generation(), before);
        assert!(!cache.poll_completed(), "once");
        assert!(get(&mut cache, &seen).is_some(), "still drawn");
        assert!(cache.peek_tile(&away).is_some());
        assert!(
            log.lock().unwrap().is_empty(),
            "nothing fetched before a frame uses it"
        );

        cache.refresh_in_view([&seen]);
        assert_eq!(*log.lock().unwrap(), [(seen.clone(), false, true)]);

        tx.send((seen.clone(), DecodedTile::empty().into()))
            .unwrap();
        log.lock().unwrap().clear();
        cache.refresh_in_view([&seen]);
        assert!(log.lock().unwrap().is_empty(), "nor while its copy lands");
        assert!(cache.poll_completed());
        assert_eq!(cache.take_replaced(), std::slice::from_ref(&seen));
        assert!(get(&mut cache, &seen).is_some_and(|t| t.layers.is_empty()));
        log.lock().unwrap().clear();
        cache.refresh_in_view([&seen, &away]);
        assert_eq!(
            *log.lock().unwrap(),
            [(away.clone(), false, true)],
            "a refreshed tile is not fetched again"
        );
    }

    #[test]
    fn a_refresh_comes_after_every_missing_tile() {
        let refresh = TilePriority {
            refresh: true,
            zoom_diff: 0,
            distance_sq: 0.0,
        };
        let missing = TilePriority {
            refresh: false,
            zoom_diff: 3,
            distance_sq: 1e9,
        };
        assert!(missing < refresh);
    }

    #[test]
    fn a_prefetched_tile_of_an_older_build_waits_for_a_frame_to_refresh() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("ttymap-cache-prefetch-{nanos}"));
        let key = TileKey::new(3, 1, 2);
        let fixture = include_bytes!("../../../benches/fixtures/z14.pbf");
        super::disk::write_disk(&root.join("b1"), &key, fixture);
        std::fs::create_dir_all(root.join("b2")).unwrap();
        let log = Arc::new(Mutex::new(Vec::new()));
        let (_tx, rx) = mpsc::channel();
        let (wake_tx, wake_rx) = cb::bounded(1);
        let mut cache = MapStore::new(
            Box::new(RefreshLane(log.clone())),
            rx,
            8,
            usize::MAX,
            Some(Builds::versioned(root.clone(), Some(root.join("b2")))),
        )
        .with_wake(wake_tx);

        cache.request_tile(key.z, key.x, key.y);
        wake_rx
            .recv_timeout(std::time::Duration::from_secs(60))
            .expect("read");
        cache.poll_completed();
        assert!(cache.peek_tile(&key).is_some());
        assert!(log.lock().unwrap().is_empty());
        cache.refresh_in_view([&key]);
        assert_eq!(*log.lock().unwrap(), [(key.clone(), false, true)]);

        // The current build's copy, written by another fetch, replaces it.
        super::disk::write_disk(&root.join("b2"), &key, fixture);
        let mut fresh = MapStore::new(
            Box::new(RefreshLane(log.clone())),
            mpsc::channel().1,
            8,
            usize::MAX,
            Some(Builds::versioned(root.clone(), Some(root.join("b2")))),
        );
        fresh.mark_stale([key.clone()]);
        assert!(get(&mut fresh, &key).is_some());
        assert_eq!(fresh.take_replaced(), std::slice::from_ref(&key));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_failing_refresh_keeps_the_tile_and_does_not_keep_the_fetch_busy() {
        use super::super::fetch::{FetchError, FetchLane, TileFetcher};
        struct Offline;
        impl TileFetcher for Offline {
            type Tile = Weighed;

            fn fetch(&self, _: &TileKey) -> Result<Weighed, FetchError> {
                Err(FetchError::Failed("offline".into()))
            }
            fn attribution(&self) -> &str {
                ""
            }
        }
        let (tx, _rx) = mpsc::channel();
        let lane = FetchLane::new(Offline, 1, tx, None);
        let (tx, rx) = mpsc::channel();
        let tile_dir = Builds::new(Some(std::env::temp_dir().join("ttymap-no-such-build-g")));
        let mut cache = MapStore::new(Box::new(lane), rx, 8, usize::MAX, Some(tile_dir.clone()));
        let key = TileKey::new(1, 0, 0);
        tx.send((key.clone(), sample_tile().into())).unwrap();
        cache.poll_completed();
        assert!(tile_dir.set(std::env::temp_dir().join("ttymap-no-such-build-h")));
        cache.generation();

        cache.refresh_in_view([&key]);
        std::thread::sleep(std::time::Duration::from_millis(200));
        assert!(cache.is_fetch_idle(), "nobody waits for a refresh");
        assert!(!cache.poll_completed(), "a failure asks for no redraw");
        assert!(cache.last_fetch_error().is_some(), "it failed");
        assert!(
            cache.peek_tile(&key).is_some_and(|t| !t.layers.is_empty()),
            "the old copy stays"
        );
    }

    /// A tile not on disk goes to the lane, not silently dropped.
    #[test]
    fn a_disk_miss_goes_to_the_lane() {
        use std::time::{SystemTime, UNIX_EPOCH};

        struct RecordingLane(Arc<Mutex<Vec<TileKey>>>);
        impl TileFetchLane for RecordingLane {
            fn enqueue(&self, key: &TileKey, _: TilePriority) {
                self.0.lock().unwrap().push(key.clone());
            }
            fn update_view(&self, _: &dyn PriorityFn<TileKey, TilePriority>) {}
            fn attribution(&self) -> &str {
                ""
            }
            fn is_idle(&self) -> bool {
                true
            }
        }

        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("ttymap-cache-fastpath-miss-{}", nanos));
        std::fs::create_dir_all(&dir).unwrap();

        let log = Arc::new(Mutex::new(Vec::new()));
        let client: Box<dyn TileFetchLane> = Box::new(RecordingLane(log.clone()));

        let (_decoded_tx, decoded_rx) = mpsc::channel();
        let mut cache = MapStore::new(
            client,
            decoded_rx,
            4,
            usize::MAX,
            Some(Builds::new(Some(dir.clone()))),
        );

        let key = TileKey::new(3, 9, 9);
        assert!(get(&mut cache, &key).is_none());

        let recorded = log.lock().unwrap().clone();
        assert_eq!(recorded, vec![key], "disk miss must reach the lane");

        let _ = std::fs::remove_dir_all(&dir);
    }

    struct RecordingLane(Arc<Mutex<Vec<TileKey>>>);
    impl TileFetchLane for RecordingLane {
        fn enqueue(&self, key: &TileKey, _: TilePriority) {
            self.0.lock().unwrap().push(key.clone());
        }
        fn update_view(&self, _: &dyn PriorityFn<TileKey, TilePriority>) {}
        fn attribution(&self) -> &str {
            ""
        }
        fn is_idle(&self) -> bool {
            true
        }
    }

    /// A cache over a fresh disk directory holding `on_disk`, plus
    /// the log of keys it sends to the fetch lane.
    fn cache_with_disk(
        name: &str,
        on_disk: &[TileKey],
    ) -> (MapStore, Arc<Mutex<Vec<TileKey>>>, std::path::PathBuf) {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("ttymap-cache-{name}-{nanos}"));
        std::fs::create_dir_all(&dir).unwrap();
        for key in on_disk {
            super::disk::write_disk(
                &dir,
                key,
                include_bytes!("../../../benches/fixtures/z14.pbf"),
            );
        }
        let log = Arc::new(Mutex::new(Vec::new()));
        let (_tx, rx) = mpsc::channel();
        let cache = MapStore::new(
            Box::new(RecordingLane(log.clone())),
            rx,
            16,
            usize::MAX,
            Some(Builds::new(Some(dir.clone()))),
        );
        (cache, log, dir)
    }

    /// Records each key sent to the lane and whether a frame waits for it.
    struct BackgroundLane(Arc<Mutex<Vec<(TileKey, bool)>>>);
    impl TileFetchLane for BackgroundLane {
        fn enqueue(&self, key: &TileKey, _: TilePriority) {
            self.0.lock().unwrap().push((key.clone(), true));
        }
        fn enqueue_background(&self, key: &TileKey, _: TilePriority) {
            self.0.lock().unwrap().push((key.clone(), false));
        }
        fn update_view(&self, _: &dyn PriorityFn<TileKey, TilePriority>) {}
        fn attribution(&self) -> &str {
            ""
        }
        fn is_idle(&self) -> bool {
            true
        }
    }

    #[test]
    fn a_tile_only_an_older_build_has_is_drawn_and_fetched_behind() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("ttymap-cache-older-{nanos}"));
        let (near, far, newer) = (
            TileKey::new(3, 1, 2),
            TileKey::new(3, 5, 5),
            TileKey::new(3, 6, 6),
        );
        let fixture = include_bytes!("../../../benches/fixtures/z14.pbf");
        for key in [&near, &far, &newer] {
            super::disk::write_disk(&root.join("b1"), key, fixture);
        }
        super::disk::write_disk(&root.join("b2"), &newer, fixture);
        std::fs::create_dir_all(root.join("b2")).unwrap();
        let log = Arc::new(Mutex::new(Vec::new()));
        let (tx, rx) = mpsc::channel();
        let mut cache = MapStore::new(
            Box::new(BackgroundLane(log.clone())),
            rx,
            16,
            usize::MAX,
            Some(Builds::versioned(root.clone(), Some(root.join("b2")))),
        );

        assert!(get(&mut cache, &near).is_some());
        cache.load_tiles(&[far.clone(), newer.clone()]);
        assert!(cache.peek_tile(&far).is_some() && cache.peek_tile(&newer).is_some());
        let mut sent = log.lock().unwrap().clone();
        sent.sort_by_key(|(k, _)| k.x);
        assert_eq!(
            sent,
            [(near.clone(), false), (far.clone(), false)],
            "older build's tiles are fetched again, nobody waiting; the current one's are not"
        );

        assert!(cache.take_replaced().is_empty());
        tx.send((near.clone(), DecodedTile::empty().into()))
            .unwrap();
        assert!(cache.poll_completed(), "the new copy asks for a redraw");
        assert_eq!(cache.take_replaced(), std::slice::from_ref(&near));
        assert!(cache.take_replaced().is_empty());

        let _ = std::fs::remove_dir_all(&root);
    }

    /// A frame asks for two tiles, the build changes, the frame asks
    /// again, then the reads come back: the one on disk is drawn and
    /// fetched again behind, the other is fetched.
    #[test]
    fn a_tile_read_while_the_build_changes_is_not_lost() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("ttymap-cache-moved-{nanos}"));
        let (on_disk, missing) = (TileKey::new(3, 1, 2), TileKey::new(3, 2, 2));
        let fixture = include_bytes!("../../../benches/fixtures/z14.pbf");
        super::disk::write_disk(&root.join("b1"), &on_disk, fixture);
        let builds = Builds::versioned(root.clone(), Some(root.join("b1")));
        let log = Arc::new(Mutex::new(Vec::new()));
        let (wake_tx, wake_rx) = cb::bounded(1);
        let mut cache = MapStore::new(
            Box::new(BackgroundLane(log.clone())),
            mpsc::channel().1,
            8,
            usize::MAX,
            Some(builds.clone()),
        )
        .with_wake(wake_tx);

        for key in [&on_disk, &missing] {
            assert!(cache.want_tile(key).is_none());
        }
        assert!(builds.set(root.join("b2")));
        for key in [&on_disk, &missing] {
            assert!(cache.want_tile(key).is_none(), "{key} is still being read");
        }
        while !cache.is_fetch_idle() {
            let _ = wake_rx.recv_timeout(Duration::from_secs(60));
            cache.poll_completed();
        }

        assert!(
            cache.peek_tile(&on_disk).is_some(),
            "the older build's copy is drawn"
        );
        let mut sent = log.lock().unwrap().clone();
        sent.sort_by_key(|(k, _)| k.x);
        assert_eq!(sent, [(on_disk, false), (missing, true)]);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Prefetch must not read or decode on the calling thread: the
    /// tile lands on a later poll, without asking for a redraw.
    #[test]
    fn a_burst_lands_over_several_polls_the_tiles_in_view_first() {
        let (tx, rx) = mpsc::channel();
        let (wake_tx, wake_rx) = cb::bounded(1);
        let mut cache =
            MapStore::new(Box::new(NoopLane), rx, 8, usize::MAX, None).with_wake(wake_tx);
        cache.intake_budget = Duration::ZERO;
        cache.set_view(139.7, 35.7, 14);
        let far = TileKey::new(9, 454, 201);
        let near = [TileKey::new(14, 14552, 6451), TileKey::new(14, 14553, 6451)];
        for key in [&far, &near[0], &near[1]] {
            tx.send((key.clone(), DecodedTile::empty().into())).unwrap();
        }

        for (i, key) in near.iter().enumerate() {
            assert!(cache.poll_completed(), "{key} asks for a redraw");
            assert!(cache.peek_tile(key).is_some());
            assert!(cache.peek_tile(&far).is_none(), "{i}: the far tile waits");
            assert!(wake_rx.try_recv().is_ok(), "{i}: the rest wakes the loop");
            assert!(!cache.is_fetch_idle());
        }
        assert!(!cache.poll_completed());
        assert!(cache.peek_tile(&far).is_some());
        assert!(wake_rx.try_recv().is_err(), "nothing is left");
        assert!(cache.is_fetch_idle());
    }

    #[test]
    fn a_landed_tile_is_not_asked_for_again() {
        let log = Arc::new(Mutex::new(Vec::new()));
        let (tx, rx) = mpsc::channel();
        let mut cache = MapStore::new(
            Box::new(RecordingLane(log.clone())),
            rx,
            8,
            usize::MAX,
            None,
        );
        cache.intake_budget = Duration::ZERO;
        cache.set_view(139.7, 35.7, 14);
        let keys = [TileKey::new(14, 14552, 6451), TileKey::new(14, 14553, 6451)];
        for key in &keys {
            tx.send((key.clone(), DecodedTile::empty().into())).unwrap();
        }
        cache.poll_completed();
        let unpolled = TileKey::new(14, 14554, 6451);
        tx.send((unpolled.clone(), DecodedTile::empty().into()))
            .unwrap();

        assert!(cache.want_tile(&keys[1]).is_none());
        assert!(cache.want_tile(&unpolled).is_none());
        cache.load_tiles(&keys);
        assert!(log.lock().unwrap().is_empty());
        assert!(
            keys.iter().all(|k| cache.peek_tile(k).is_some()),
            "a waiting frame takes it in"
        );
    }

    #[test]
    fn a_waiting_frame_takes_the_disk_tiles_a_poll_left() {
        let keys = [TileKey::new(3, 1, 2), TileKey::new(3, 2, 2)];
        let (mut cache, _, dir) = cache_with_disk("left", &keys);
        cache.intake_budget = Duration::ZERO;
        for key in &keys {
            cache.request_tile(key.z, key.x, key.y);
        }
        while cache.disk_loader.as_ref().unwrap().done.len() < keys.len() {
            thread::sleep(Duration::from_millis(1));
        }
        cache.poll_completed();
        assert_eq!(cache.landed.len(), 1, "one is left for later");

        cache.load_tiles(&keys);
        assert!(keys.iter().all(|k| cache.peek_tile(k).is_some()));
        assert!(cache.is_fetch_idle());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn request_tile_reads_disk_in_the_background() {
        use std::time::Duration;

        let key = TileKey::new(3, 1, 2);
        let (cache, log, dir) = cache_with_disk("request", std::slice::from_ref(&key));
        let (wake_tx, wake_rx) = cb::bounded(1);
        let mut cache = cache.with_wake(wake_tx);

        cache.request_tile(key.z, key.x, key.y);
        assert!(!cache.is_fetch_idle(), "the tile is still being read");

        wake_rx
            .recv_timeout(Duration::from_secs(60))
            .expect("loader should wake the render loop");
        assert!(
            !cache.poll_completed(),
            "a prefetched tile must not trigger a redraw"
        );
        assert!(cache.peek_tile(&key).is_some());
        assert!(cache.is_fetch_idle());
        assert!(
            log.lock().unwrap().is_empty(),
            "disk hit must not reach the lane"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn request_tile_sends_disk_misses_to_the_lane() {
        use std::time::{Duration, Instant};

        let (mut cache, log, dir) = cache_with_disk("request-miss", &[]);
        let key = TileKey::new(3, 9, 9);
        cache.request_tile(key.z, key.x, key.y);

        let deadline = Instant::now() + Duration::from_secs(60);
        while log.lock().unwrap().is_empty() && Instant::now() < deadline {
            cache.poll_completed();
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(*log.lock().unwrap(), vec![key]);
        assert!(cache.is_fetch_idle());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_disk_miss_is_not_read_again_while_the_lane_fetches_it() {
        use std::time::{Duration, Instant};

        let (mut cache, log, dir) = cache_with_disk("asked", &[]);
        let key = TileKey::new(3, 9, 9);
        cache.request_tile(key.z, key.x, key.y);
        let deadline = Instant::now() + Duration::from_secs(60);
        while log.lock().unwrap().is_empty() && Instant::now() < deadline {
            cache.poll_completed();
            std::thread::sleep(Duration::from_millis(1));
        }
        // The lane writes the file before its tile comes.
        super::disk::write_disk(
            &dir,
            &key,
            include_bytes!("../../../benches/fixtures/z14.pbf"),
        );

        cache.request_tile(key.z, key.x, key.y);
        assert!(cache.disk_loader.as_ref().unwrap().pending.is_empty());
        assert_eq!(*log.lock().unwrap(), vec![key.clone(), key]);

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// #790: a prefetched tile whose fetch keeps failing is nobody's to
    /// wait for, until a frame asks for it.
    #[test]
    fn a_failing_prefetched_tile_does_not_keep_the_fetch_busy() {
        use std::time::{Duration, Instant};

        use super::super::fetch::{FetchError, FetchLane, TileFetcher};

        struct FailingFetcher;
        impl TileFetcher for FailingFetcher {
            type Tile = Weighed;

            fn fetch(&self, _: &TileKey) -> Result<Weighed, FetchError> {
                Err(FetchError::Failed("refused".into()))
            }
            fn attribution(&self) -> &str {
                ""
            }
        }

        let (tx, _rx) = mpsc::channel();
        let lane = FetchLane::new(FailingFetcher, 1, tx, None);
        let (_tx, rx) = mpsc::channel();
        let mut cache = MapStore::new(Box::new(lane), rx, 16, usize::MAX, None);

        cache.request_tile(3, 1, 2);
        let deadline = Instant::now() + Duration::from_secs(60);
        while cache.last_fetch_error().is_none() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(cache.last_fetch_error().is_some(), "the fetch was tried");
        assert!(cache.is_fetch_idle(), "nobody waits for a prefetched tile");

        assert!(get(&mut cache, &TileKey::new(3, 1, 2)).is_none());
        assert!(!cache.is_fetch_idle(), "a frame waits for it now");
    }

    /// The flat view's visible tiles: every disk-resident one is in
    /// memory when `load_tiles` returns, the rest go to the lane.
    #[test]
    fn load_tiles_waits_for_disk_tiles_and_fetches_the_rest() {
        let on_disk: Vec<_> = (0..4).map(|x| TileKey::new(5, x, 3)).collect();
        let (mut cache, log, dir) = cache_with_disk("load", &on_disk);
        let missing = TileKey::new(5, 9, 3);
        // A tile already handed over by prefetch is waited for too.
        cache.request_tile(on_disk[0].z, on_disk[0].x, on_disk[0].y);

        let mut keys = on_disk.clone();
        keys.push(missing.clone());
        cache.load_tiles(&keys);

        for key in &on_disk {
            assert!(cache.peek_tile(key).is_some(), "{key} must be loaded");
        }
        assert!(cache.peek_tile(&missing).is_none());
        assert_eq!(*log.lock().unwrap(), vec![missing]);
        assert!(cache.is_fetch_idle());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
