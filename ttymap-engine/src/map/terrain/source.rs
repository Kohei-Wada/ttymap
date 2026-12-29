//! Fetch and cache Mapterhorn terrain tiles.
//!
//! DEM tiles reuse [`TileKey`] and the generic [`FetchLane`]: queueing, dedup,
//! retry with backoff, and a 404 arriving as no tile. Its workers read,
//! fetch and decode WebPs off the render thread and ping the render
//! thread's wake channel. Tiles are kept on disk through the tile
//! store's [`disk`] helpers, under `{cache}/mapterhorn/{z}/{x}-{y}.pbf`
//! (WebP bytes; the helpers name every file `.pbf`), inside the tile
//! disk budget. A 404 is remembered in memory only, and answers for the
//! tiles under it too: deeper levels exist only where the data is finer.
//! A tile is asked of the lane once until it arrives: the lane forgets it
//! as it hands the tile over, before the cache has polled it.
//!
//! Where the server can't be reached, the AWS Terrain Tiles that older
//! ttymaps kept (`{cache}/terrarium`, and saved areas) stand in.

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
pub const ATTRIBUTION: &str = "Terrain © Mapterhorn and its sources";
/// Directory under the cache root, inside the tile disk budget.
pub const DIR: &str = "mapterhorn";
/// Where older ttymaps kept AWS Terrain Tiles, in the cache and in
/// saved areas: read, never written.
pub const OLD_DIR: &str = "terrarium";
const WORKERS: usize = 4;
/// Decoded tiles are 1 MiB each.
const MEMORY_TILES: usize = 16;

pub fn url(key: &TileKey) -> String {
    format!(
        "https://tiles.mapterhorn.com/{}/{}/{}.webp",
        key.z, key.x, key.y
    )
}

/// The tile at `key` put together from the old tiles under it in one of
/// `dirs`, if one holds all four.
fn from_old(dirs: &[PathBuf], key: &TileKey) -> Option<DemTile> {
    let quarter = |q: i32| {
        let k = TileKey::new(key.z + 1, key.x * 2 + q % 2, key.y * 2 + q / 2);
        dirs.iter().find_map(|d| {
            disk::read_saved(&disk::tile_path(d, &k), |b| dem::decode_old(b).ok()).flatten()
        })
    };
    let [nw, ne, sw, se] = [0, 1, 2, 3].map(quarter);
    Some(dem::from_old([nw?, ne?, sw?, se?]))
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
        let bytes = match self.http.get_bytes(&url(key)) {
            Ok(bytes) => bytes,
            Err(HttpError::Http(404)) => return Err(FetchError::Missing),
            Err(e) => {
                let mut old: Vec<PathBuf> =
                    self.dir.iter().map(|d| d.with_file_name(OLD_DIR)).collect();
                old.extend(
                    self.areas
                        .as_ref()
                        .map_or_else(Vec::new, |a| a.old_dem_dirs()),
                );
                return from_old(&old, key)
                    .map(|t| Some(Arc::new(t)))
                    .ok_or_else(|| FetchError::Failed(e.to_string()));
            }
        };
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
    /// None at the source, kept past the tiles' eviction.
    missing: HashSet<TileKey>,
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
            missing: HashSet::new(),
        }
    }

    /// The tile at `key`, requesting it on a miss. `distance_sq` (in
    /// tiles from the view centre) orders the fetch queue.
    pub fn lookup(&mut self, key: &TileKey, distance_sq: f64) -> Lookup {
        if self.known_missing(key) {
            return Lookup::Missing;
        }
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

    /// Whether the source has none of `key` or of a tile above it.
    fn known_missing(&self, key: &TileKey) -> bool {
        (0..=key.z).any(|up| {
            self.missing
                .contains(&TileKey::new(key.z - up, key.x >> up, key.y >> up))
        })
    }

    /// The tile at `key` if it is in memory, without asking for it.
    pub fn peek(&self, key: &TileKey) -> Lookup {
        if self.known_missing(key) {
            return Lookup::Missing;
        }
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
            if tile.is_none() {
                self.missing.insert(key.clone());
            }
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
    fn below_a_tile_the_source_lacks_nothing_is_asked() {
        let fetches = Arc::new(AtomicUsize::new(0));
        let (wake_tx, wake_rx) = cb::bounded(16);
        let mut dem = DemCache::with_fetcher(Counting(fetches.clone()), wake_tx);
        let key = TileKey::new(12, 3638, 1615);
        dem.lookup(&key, 0.0);
        wake_rx
            .recv_timeout(Duration::from_secs(60))
            .expect("delivered");
        dem.poll();
        for k in [
            key.clone(),
            TileKey::new(14, 14552, 6460),
            TileKey::new(13, 7277, 3231),
        ] {
            assert!(matches!(dem.lookup(&k, 0.0), Lookup::Missing), "{k}");
            assert!(matches!(dem.peek(&k), Lookup::Missing), "{k}");
        }
        std::thread::sleep(Duration::from_millis(50));
        assert_eq!(fetches.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn old_tiles_in_a_saved_area_stand_in_while_the_server_is_out_of_reach() {
        let root = std::env::temp_dir().join(format!("ttymap-dem-old-{}", std::process::id()));
        let area = root.join("a");
        std::fs::create_dir_all(&area).unwrap();
        std::fs::write(area.join(crate::map::area::META), b"{}").unwrap();
        let old = area.join(OLD_DIR);
        let key = TileKey::new(10, 909, 403);
        let ten = dem::tests::png(dem::OLD_TILE as u32, png::ColorType::Rgb, &[128, 10, 0]);
        for q in 0..3 {
            let k = TileKey::new(11, 1818 + q % 2, 806 + q / 2);
            disk::write_disk(&old, &k, &ten);
        }
        let fetcher = DemFetcher::reading(crate::map::area::Areas::open(root.clone()));
        let three = fetcher.fetch(&key);
        disk::write_disk(&old, &TileKey::new(11, 1819, 807), &ten);
        let four = fetcher.fetch(&key);
        let _ = std::fs::remove_dir_all(&root);

        assert!(matches!(three, Err(FetchError::Failed(_))));
        let Ok(Some(tile)) = four else {
            panic!("not put together")
        };
        assert!(tile.heights.iter().all(|&h| h == 10.0));
    }

    #[test]
    fn a_tile_on_disk_is_read_and_counts_as_used() {
        let dir = std::env::temp_dir().join(format!("ttymap-dem-read-{}", std::process::id()));
        let key = TileKey::new(10, 909, 403);
        let path = disk::tile_path(&dir, &key);
        disk::write_disk(&dir, &key, &dem::tests::webp(dem::TILE as u32, [128, 0, 0]));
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
