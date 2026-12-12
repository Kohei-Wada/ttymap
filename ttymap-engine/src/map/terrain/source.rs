//! Fetch and cache AWS Terrain Tiles (Terrarium).
//!
//! DEM tiles reuse [`TileKey`] and the generic [`FetchLane`]: queueing, dedup,
//! retry with backoff, and a 404 arriving as an empty body. A relay
//! thread decodes PNGs off the render thread and pings the render
//! thread's wake channel. Tiles are kept on disk under
//! `{cache}/terrarium/{z}/{x}-{y}.pbf` (PNG bytes; the shared [`disk`]
//! helpers name every file `.pbf`), inside the tile disk budget; a 404
//! is remembered in memory only.

use std::num::NonZeroUsize;
use std::path::PathBuf;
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

struct DemFetcher {
    http: HttpClient,
    dir: Option<PathBuf>,
    budget: Option<Arc<DiskBudget>>,
}

impl TileFetcher for DemFetcher {
    fn fetch(&self, key: &TileKey) -> Result<Vec<u8>, FetchError> {
        if let Some(bytes) = self.dir.as_deref().and_then(|d| disk::read_disk(d, key)) {
            return Ok(bytes);
        }
        let bytes = self.http.get_bytes(&url(key)).map_err(|e| match e {
            HttpError::Http(404) => FetchError::Missing,
            e => FetchError::Failed(e.to_string()),
        })?;
        if let Some(dir) = &self.dir {
            disk::write_disk(dir, key, &bytes);
            if let Some(budget) = &self.budget {
                budget.note_write();
            }
        }
        Ok(bytes)
    }

    fn attribution(&self) -> &str {
        ATTRIBUTION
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
}

impl DemCache {
    /// `dir` is the DEM disk-cache directory (`None`: memory only);
    /// `wake` is pinged after each tile lands in the channel.
    pub fn new(
        dir: Option<PathBuf>,
        budget: Option<Arc<DiskBudget>>,
        wake: cb::Sender<()>,
    ) -> Result<Self, crate::EngineError> {
        let http = HttpClient::with_timeout("dem", Duration::from_secs(10))?;
        let (bytes_tx, bytes_rx) = mpsc::channel::<(TileKey, Vec<u8>)>();
        let lane = FetchLane::new(DemFetcher { http, dir, budget }, WORKERS, bytes_tx);
        let undelivered = lane.undelivered();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || relay(bytes_rx, tx, wake));
        Ok(Self {
            lane: Box::new(lane),
            undelivered,
            rx,
            tiles: LruCache::new(NonZeroUsize::new(MEMORY_TILES).expect("nonzero")),
        })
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
        self.lane.enqueue(
            key,
            TilePriority {
                zoom_diff: 0,
                distance_sq,
            },
        );
        Lookup::Pending
    }

    /// Drain decoded arrivals. True if any arrived.
    pub fn poll(&mut self) -> bool {
        let mut any = false;
        while let Ok((key, tile)) = self.rx.try_recv() {
            self.undelivered.received();
            self.tiles.put(key, tile);
            any = true;
        }
        any
    }

    pub fn is_idle(&self) -> bool {
        self.lane.is_idle()
    }
}

fn relay(
    rx: mpsc::Receiver<(TileKey, Vec<u8>)>,
    tx: mpsc::Sender<(TileKey, Option<Arc<DemTile>>)>,
    wake: cb::Sender<()>,
) {
    let mut warned = false;
    for (key, bytes) in rx {
        let tile = if bytes.is_empty() {
            None
        } else {
            match dem::decode(&bytes) {
                Ok(t) => Some(Arc::new(t)),
                Err(e) => {
                    if !warned {
                        warned = true;
                        log::warn!("DEM tile {key}: {e}");
                    }
                    None
                }
            }
        };
        if tx.send((key, tile)).is_err() {
            return;
        }
        let _ = wake.try_send(());
    }
}
