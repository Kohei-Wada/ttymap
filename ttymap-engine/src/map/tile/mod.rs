//! Tile subsystem — fetching, decoding, and caching.
//!
//! Three-layer pipeline (a tile flows left → right):
//!
//! ```text
//!   fetch::FetchLane<F>     decoder      cache::TileCache
//!   ───────────────────     ───────      ────────────────
//!   bytes from F (HTTP,     decode()     LRU memory store
//!   disk, mbtiles, …)
//! ```
//!
//! Modules:
//!   key.rs       — `TileKey` (z, x, y) universal address
//!   property.rs  — feature property value type and accessors
//!   source.rs    — named tile sources (endpoint + schema + attribution)
//!   maritime.rs  — fetched z0-z3 maritime boundaries for OpenFreeMap
//!   decode/      — pure protobuf → `DecodedTile` (geometry / tags / decompress)
//!   decoder.rs   — relay thread: bytes → `DecodedTile`, off the render thread
//!   cache.rs     — memory LRU + view state (orchestrator)
//!   fetch/       — backends that produce bytes (HTTP today, more later);
//!                  `TileFetcher` is per-backend, `FetchLane<F>` is generic
//!                  queue / workers / dedup / priority

pub mod cache;
pub mod decode;
pub mod decoder;
pub mod disk;
pub mod fetch;
pub mod key;
pub mod maritime;
pub mod property;
pub mod source;

pub use cache::TileCache;
pub use decode::Feature;
pub use key::TileKey;
pub use property::PropertyValue;
pub use source::TileSource;

use crate::config::Config;

/// Compose the tile subsystem from `config` and return the live
/// [`TileCache`] plus the decoder's `wake_rx` (used by the render
/// thread to know when a freshly-decoded tile arrived).
///
/// Wires the three-layer pipeline plus the optional disk fast path:
///
/// ```text
///                   ┌── render-thread disk fast path ──────────────────┐
///                   ▼                                                   │
///   FetchLane<F>  ──bytes──▶  decoder thread  ──DecodedTile──▶  TileCache
/// ```
///
/// where `F` is `DiskCachedFetcher<HttpFetcher>` when disk cache is
/// enabled, else just `HttpFetcher`. The fast path lets `TileCache`
/// read disk synchronously and push bytes directly to the decoder,
/// skipping the worker queue.
///
/// Backend dispatch happens here: a future MBTiles / PMTiles backend
/// would pick a different `TileFetcher`. `FetchLane` provides queue
/// / dedup / priority for any of them; `decoder::spawn_decoder` and
/// the cache are backend-agnostic.
pub fn build(
    config: &Config,
    cache_dir: Option<&std::path::Path>,
) -> Result<(TileCache, crossbeam_channel::Receiver<()>), crate::EngineError> {
    use std::fs;

    use crate::map::tile::cache::DiskFastPath;
    use crate::map::tile::decoder;
    use crate::map::tile::fetch::{DiskCachedFetcher, FetchLane, HttpFetcher, TileFetchLane};

    /// Worker count for the HTTP backend. HTTP is I/O-bound, so a
    /// small pool covers the typical visible-tile + prefetch fan-out
    /// without saturating the upstream.
    const HTTP_WORKERS: usize = 6;

    // Engine is IO-policy-free (#362): the caller resolves the XDG
    // cache root and passes it in. `config.cache.tiles == false`
    // means the caller passes `None`; we also tolerate
    // `cache_dir == None` from a caller that couldn't resolve a home
    // dir at all. Either way, no on-disk caching.
    // Each source gets its own directory so tiles of different
    // schemas never mix.
    let source = config.tile.source;
    let cache_root = cache_dir.filter(|_| config.cache.tiles);
    let budget = cache_root.map(|root| {
        let budget = disk::DiskBudget::new(
            root.to_path_buf(),
            (config.cache.disk_mb as u64).saturating_mul(1 << 20),
        );
        budget.start();
        budget
    });
    let cache_dir = if config.cache.tiles {
        match cache_dir.map(|d| d.join(source.name())) {
            Some(dir) => {
                fs::create_dir_all(&dir).map_err(|source| crate::EngineError::CacheDir {
                    path: dir.clone(),
                    source,
                })?;
                Some(dir)
            }
            None => None,
        }
    } else {
        None
    };

    let (bytes_tx, bytes_rx) = std::sync::mpsc::channel();
    let tile_dir = cache_dir
        .as_ref()
        .map(|root| disk::TileDir::new(fetch::http::initial_tile_dir(root)));
    let http = HttpFetcher::new(source, cache_dir.clone().zip(tile_dir.clone()))?;
    http.resolve_in_background();

    // The lane wraps an HTTP fetcher; if disk cache is enabled, layer
    // a `DiskCachedFetcher` decorator on top so worker-side hits
    // short-circuit the network and on miss we write through.
    let (lane, undelivered): (Box<dyn TileFetchLane>, _) = match tile_dir.clone() {
        Some(dir) => {
            let lane = FetchLane::new(
                DiskCachedFetcher::new(http, dir, budget.clone()),
                HTTP_WORKERS,
                bytes_tx.clone(),
            );
            let undelivered = lane.undelivered();
            (Box::new(lane), undelivered)
        }
        None => {
            let lane = FetchLane::new(http, HTTP_WORKERS, bytes_tx.clone());
            let undelivered = lane.undelivered();
            (Box::new(lane), undelivered)
        }
    };

    let (wake_tx, wake_rx) = crossbeam_channel::bounded::<()>(1);
    let (decoded_rx, _decoder_handle) = decoder::spawn_decoder_with_wake(bytes_rx, wake_tx.clone());
    let maritime = (source == TileSource::OpenFreeMap)
        .then(|| maritime::Maritime::new(cache_dir.clone(), wake_tx.clone()));

    // The render-thread fast path: on a memory miss the cache reads
    // and decodes the file synchronously, putting the tile into the
    // LRU in the same render frame. This restores pre-refactor disk-
    // hit responsiveness; HTTP fetches still flow through the slow
    // lane below.
    let disk_fast_path = tile_dir.map(|dir| DiskFastPath { dir });
    // Elevation for the 3D view's terrain; nothing is fetched until a
    // 3D frame asks for it.
    let dem = if config.render.terrain {
        use crate::map::terrain::source::{DIR, DemCache};
        match DemCache::new(cache_root.map(|root| root.join(DIR)), budget, wake_tx) {
            Ok(dem) => Some(dem),
            Err(e) => {
                log::warn!("terrain: no elevation client: {e}");
                None
            }
        }
    } else {
        None
    };

    Ok((
        TileCache::new(
            lane,
            decoded_rx,
            config.cache.memory_tiles,
            config.cache.memory_mb.saturating_mul(1 << 20),
            disk_fast_path,
        )
        .with_undelivered(undelivered)
        .with_maritime(maritime)
        .with_dem(dem),
        wake_rx,
    ))
}
