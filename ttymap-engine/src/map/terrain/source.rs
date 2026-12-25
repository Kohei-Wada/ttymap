//! Fetch and cache AWS Terrain Tiles (Terrarium).
//!
//! DEM tiles reuse [`TileKey`] and the generic [`FetchLane`]: queueing, dedup,
//! retry with backoff, and a 404 arriving as no tile. Its workers read,
//! fetch and decode PNGs off the render thread and ping the render
//! thread's wake channel. Tiles are kept on disk through the tile
//! store's [`disk`] helpers, under `{cache}/terrarium/{z}/{x}-{y}.pbf`
//! (PNG bytes; the helpers name every file `.pbf`), inside the tile
//! disk budget; a 404 is remembered in memory only. A tile is asked of
//! the lane once until it arrives: the lane forgets it as it hands the
//! tile over, before the cache has polled it.

use std::collections::HashSet;
use std::num::NonZeroUsize;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::time::Duration;

use crossbeam_channel as cb;
use lru::LruCache;

use super::dem::{self, DemTile};
use crate::map::tile::disk::{self, DiskBudget};
use crate::map::tile::fetch::{
    FetchError, FetchLane, TileFetchLane, TileFetcher, TilePriority, Undelivered,
};
use crate::map::tile::key::TileKey;
use crate::shared::http::{FetchError as HttpError, HttpClient};

/// The short credit shown while terrain is drawn; the full list of
/// sources is in docs/3d-view.md.
pub const ATTRIBUTION: &str = "Terrain © Mapzen, USGS and others";
/// Directory under the cache root, inside the tile disk budget.
pub const DIR: &str = "terrarium";
const WORKERS: usize = 4;
/// Decoded tiles are 256 KiB each.
const MEMORY_TILES: usize = 64;

pub fn url(key: &TileKey) -> String {
    format!(
        "https://s3.amazonaws.com/elevation-tiles-prod/terrarium/{}/{}/{}.png",
        key.z, key.x, key.y
    )
}

pub(crate) struct DemFetcher {
    http: HttpClient,
    dir: Option<PathBuf>,
    areas: Option<crate::map::area::Areas>,
    budget: Option<Arc<DiskBudget>>,
    warned: AtomicBool,
}

impl TileFetcher for DemFetcher {
    type Tile = Option<Arc<DemTile>>;

    fn fetch(&self, key: &TileKey) -> Result<Self::Tile, FetchError> {
        let read = |dir: &std::path::Path| {
            disk::read_checked(&disk::tile_path(dir, key), |b| dem::decode(b).ok())
        };
        if let Some(tile) = self.dir.as_deref().and_then(read) {
            return Ok(Some(Arc::new(tile)));
        }
        let saved = self.areas.as_ref().map_or_else(Vec::new, |a| a.dem_dirs());
        let in_area =
            |d: &PathBuf| disk::read_saved(&disk::tile_path(d, key), |b| dem::decode(b).ok());
        // A tile saved empty is the source's answer: there is none.
        if let Some(tile) = saved.iter().find_map(in_area) {
            return Ok(tile.map(Arc::new));
        }
        let bytes = self.http.get_bytes(&url(key)).map_err(|e| match e {
            HttpError::Http(404) => FetchError::Missing,
            e => FetchError::Failed(e.to_string()),
        })?;
        let tile = match dem::decode(&bytes) {
            Ok(tile) => tile,
            Err(e) => {
                if !self.warned.swap(true, Ordering::Relaxed) {
                    log::warn!("DEM tile {key}: {e}");
                }
                return Ok(None);
            }
        };
        if let Some(dir) = &self.dir {
            disk::write_disk(dir, key, &bytes);
            if let Some(budget) = &self.budget {
                budget.note_write();
            }
        }
        Ok(Some(Arc::new(tile)))
    }

    fn attribution(&self) -> &str {
        ATTRIBUTION
    }
}

#[cfg(test)]
impl DemFetcher {
    /// Reads `areas` only, as the engine does after a cache miss.
    pub(crate) fn reading(areas: crate::map::area::Areas) -> Self {
        Self {
            http: HttpClient::with_timeout("dem", Duration::from_millis(1)),
            dir: None,
            areas: Some(areas),
            budget: None,
            warned: AtomicBool::new(false),
        }
    }
}

/// What the cache knows about one DEM tile.
pub enum Lookup {
    Ready(Arc<DemTile>),
    /// No data at the source (404, outside coverage).
    Missing,
    /// Requested, not here yet.
    Pending,
}

pub struct DemCache {
    lane: Box<dyn TileFetchLane>,
    undelivered: Undelivered,
    rx: mpsc::Receiver<(TileKey, Option<Arc<DemTile>>)>,
    tiles: LruCache<TileKey, Option<Arc<DemTile>>>,
    /// Asked of the lane and not arrived yet.
    asked: HashSet<TileKey>,
}

impl DemCache {
    /// `dir` is the DEM disk-cache directory (`None`: memory only);
    /// `wake` is pinged after each tile lands in the channel.
    /// `areas` are read after `dir`, before fetching.
    pub fn new(
        dir: Option<PathBuf>,
        areas: Option<crate::map::area::Areas>,
        budget: Option<Arc<DiskBudget>>,
        wake: cb::Sender<()>,
    ) -> Self {
        let http = HttpClient::with_timeout("dem", Duration::from_secs(10));
        let warned = AtomicBool::new(false);
        Self::with_fetcher(
            DemFetcher {
                http,
                dir,
                areas,
                budget,
                warned,
            },
            wake,
        )
    }

    fn with_fetcher(
        fetcher: impl TileFetcher<Tile = Option<Arc<DemTile>>> + 'static,
        wake: cb::Sender<()>,
    ) -> Self {
        let (tx, rx) = mpsc::channel();
        let lane = FetchLane::new(fetcher, WORKERS, tx, Some(wake));
        let undelivered = lane.undelivered();
        Self {
            lane: Box::new(lane),
            undelivered,
            rx,
            tiles: LruCache::new(NonZeroUsize::new(MEMORY_TILES).expect("nonzero")),
            asked: HashSet::new(),
        }
    }

    /// The tile at `key`, requesting it on a miss. `distance_sq` (in
    /// tiles from the view centre) orders the fetch queue.
    pub fn lookup(&mut self, key: &TileKey, distance_sq: f64) -> Lookup {
        if self.tiles.contains(key) {
            return match self.tiles.get(key) {
                Some(Some(t)) => Lookup::Ready(t.clone()),
                _ => Lookup::Missing,
            };
        }
        if !self.asked.insert(key.clone()) {
            return Lookup::Pending;
        }
        self.lane.enqueue(
            key,
            TilePriority {
                refresh: false,
                zoom_diff: 0,
                distance_sq,
            },
        );
        Lookup::Pending
    }

    /// The tile at `key` if it is in memory, without asking for it.
    pub fn peek(&self, key: &TileKey) -> Lookup {
        match self.tiles.peek(key) {
            Some(Some(t)) => Lookup::Ready(t.clone()),
            Some(None) => Lookup::Missing,
            None => Lookup::Pending,
        }
    }

    /// Drain decoded arrivals. True if any arrived.
    pub fn poll(&mut self) -> bool {
        let mut any = false;
        while let Ok((key, tile)) = self.rx.try_recv() {
            self.undelivered.received();
            self.asked.remove(&key);
            self.tiles.put(key, tile);
            any = true;
        }
        // An idle lane holds nothing more: what is still asked was dropped
        // from a full queue or given up after retries, so ask again.
        if self.lane.is_idle() {
            self.asked.clear();
        }
        any
    }

    pub fn is_idle(&self) -> bool {
        self.lane.is_idle()
    }

    /// See [`TileFetchLane::forget_waits`]. A frame asks again for
    /// what it still lacks.
    pub fn forget_waits(&mut self) {
        self.lane.forget_waits();
        self.asked.clear();
    }

    pub fn last_error(&self) -> Option<String> {
        self.lane.last_error()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// Counts fetches; every tile is missing at the source.
    struct Counting(Arc<AtomicUsize>);

    impl TileFetcher for Counting {
        type Tile = Option<Arc<DemTile>>;

        fn fetch(&self, _: &TileKey) -> Result<Self::Tile, FetchError> {
            self.0.fetch_add(1, Ordering::SeqCst);
            Err(FetchError::Missing)
        }

        fn attribution(&self) -> &str {
            ""
        }
    }

    #[test]
    fn a_tile_is_fetched_once_while_it_is_on_its_way() {
        let fetches = Arc::new(AtomicUsize::new(0));
        let (wake_tx, wake_rx) = cb::bounded(16);
        let mut dem = DemCache::with_fetcher(Counting(fetches.clone()), wake_tx);
        let key = TileKey::new(11, 1818, 806);
        assert!(matches!(dem.lookup(&key, 0.0), Lookup::Pending));
        // The lane has handed the tile over and forgotten it, but it has
        // not been polled yet: frames drawn now still look it up.
        wake_rx
            .recv_timeout(Duration::from_secs(60))
            .expect("delivered");
        for _ in 0..20 {
            assert!(matches!(dem.lookup(&key, 0.0), Lookup::Pending));
            std::thread::sleep(Duration::from_millis(2));
        }
        assert!(dem.poll());
        assert!(matches!(dem.lookup(&key, 0.0), Lookup::Missing));
        std::thread::sleep(Duration::from_millis(50));
        assert_eq!(fetches.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn a_tile_looked_up_again_after_forget_waits_is_waited_for() {
        let gate = Arc::new(std::sync::Mutex::new(()));
        let (wake_tx, _wake_rx) = cb::bounded(16);
        let mut dem = DemCache::with_fetcher(
            Gated {
                gate: gate.clone(),
                seen: Default::default(),
            },
            wake_tx,
        );
        let key = TileKey::new(11, 1818, 806);
        let _held = gate.lock().expect("gate");
        dem.lookup(&key, 0.0);
        dem.forget_waits();
        assert!(dem.is_idle());
        dem.lookup(&key, 0.0);
        assert!(!dem.is_idle());
    }

    /// Waits for the gate on every fetch and counts fetches per tile.
    struct Gated {
        gate: Arc<std::sync::Mutex<()>>,
        seen: Arc<std::sync::Mutex<Vec<TileKey>>>,
    }

    impl TileFetcher for Gated {
        type Tile = Option<Arc<DemTile>>;

        fn fetch(&self, key: &TileKey) -> Result<Self::Tile, FetchError> {
            drop(self.gate.lock().expect("gate"));
            self.seen.lock().expect("seen").push(key.clone());
            Err(FetchError::Missing)
        }

        fn attribution(&self) -> &str {
            ""
        }
    }

    #[test]
    fn a_tile_dropped_from_a_full_queue_is_asked_again() {
        let gate = Arc::new(std::sync::Mutex::new(()));
        let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
        let (wake_tx, _wake_rx) = cb::bounded(64);
        let mut dem = DemCache::with_fetcher(
            Gated {
                gate: gate.clone(),
                seen: seen.clone(),
            },
            wake_tx,
        );
        let keys: Vec<_> = (0..40).map(|x| TileKey::new(11, x, 806)).collect();
        let held = gate.lock().expect("gate");
        for (i, k) in keys.iter().enumerate() {
            dem.lookup(k, i as f64);
        }
        drop(held);
        let deadline = std::time::Instant::now() + Duration::from_secs(60);
        // Arrivals count as delivered once polled.
        loop {
            dem.poll();
            if dem.is_idle() {
                break;
            }
            assert!(std::time::Instant::now() < deadline, "lane never idled");
            std::thread::sleep(Duration::from_millis(10));
        }
        let count = |k: &TileKey| {
            seen.lock()
                .expect("seen")
                .iter()
                .filter(|s| *s == k)
                .count()
        };
        let last = keys
            .iter()
            .find(|k| count(k) == 0)
            .expect("a tile fell off the full queue");
        assert!(matches!(dem.lookup(last, 0.0), Lookup::Pending));
        let deadline = std::time::Instant::now() + Duration::from_secs(60);
        while count(last) == 0 {
            assert!(std::time::Instant::now() < deadline, "not asked again");
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(keys.iter().all(|k| count(k) <= 1), "{:?}", seen.lock());
    }

    #[test]
    fn a_tile_on_disk_is_read_and_counts_as_used() {
        let dir = std::env::temp_dir().join(format!("ttymap-dem-read-{}", std::process::id()));
        let key = TileKey::new(10, 909, 403);
        let path = disk::tile_path(&dir, &key);
        let png = dem::tests::png(256, png::ColorType::Rgb, &[128, 0, 0]);
        disk::write_disk(&dir, &key, &png);
        let long_ago = std::time::SystemTime::now() - Duration::from_secs(7 * 86400);
        let file = std::fs::File::options().write(true).open(&path).unwrap();
        file.set_modified(long_ago).unwrap();
        let fetcher = DemFetcher {
            http: HttpClient::with_timeout("dem", Duration::from_millis(1)),
            dir: Some(dir.clone()),
            areas: None,
            budget: None,
            warned: AtomicBool::new(false),
        };

        let tile = fetcher.fetch(&key);
        let used = std::fs::metadata(&path).unwrap().modified().unwrap();
        let _ = std::fs::remove_dir_all(&dir);

        assert!(matches!(tile, Ok(Some(_))));
        assert!(used > long_ago, "a read must count as a use for eviction");
    }
}
