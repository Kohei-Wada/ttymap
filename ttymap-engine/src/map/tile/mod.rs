//! Tile subsystem — fetching, decoding, and keeping tiles.
//!
//! One store keeps the map's tiles: [`store::MapStore`] holds them in
//! memory with what is stale and reads the disk on its loader
//! threads; [`disk`] holds the build in use, the layout and the
//! budget, and the fetcher whose workers bring tiles over HTTP,
//! decode them once and write them to disk.
//!
//! Modules:
//!   key.rs       — `TileKey` (z, x, y) universal address
//!   property.rs  — feature property value type and accessors
//!   source.rs    — named tile sources (endpoint + schema + attribution)
//!   maritime.rs  — fetched z0-z3 maritime boundaries for OpenFreeMap
//!   decode/      — pure protobuf → `DecodedTile` (geometry / tags / decompress)
//!   store.rs     — memory LRU, staleness, disk loaders + view state
//!   disk.rs      — builds, on-disk layout, budget, the store's fetcher
//!   fetch/       — the source over HTTP, and `FetchLane<F>`: generic
//!                  queue / workers / dedup / priority / retry

pub mod decode;
pub mod disk;
pub mod fetch;
pub mod key;
pub mod maritime;
pub mod property;
pub mod source;
pub mod store;

pub use decode::Feature;
pub use key::TileKey;
pub use property::{PropertyValue, Props};
pub use source::TileSource;
pub use store::MapStore;

use crate::config::Config;

/// Compose the tile subsystem from `config` and return the live
/// [`MapStore`] plus the wake channel its arrivals ping (the render
/// thread waits on it). Saved areas under `areas_dir` are read when
/// the disk cache is on.
pub fn build(
    config: &Config,
    cache_dir: Option<&std::path::Path>,
    areas_dir: Option<&std::path::Path>,
) -> Result<(MapStore, crossbeam_channel::Receiver<()>), crate::EngineError> {
    use crate::map::tile::fetch::{FetchLane, HttpFetcher};

    /// Worker count for the HTTP backend. HTTP is I/O-bound, so a
    /// small pool covers the typical visible-tile + prefetch fan-out
    /// without saturating the upstream.
    const HTTP_WORKERS: usize = 6;

    // Engine is IO-policy-free (#362): the caller resolves the XDG
    // cache root and passes it in, `None` without a disk cache. Each
    // source gets its own directory so tiles of different schemas
    // never mix.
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
    let source_dir = cache_root.map(|d| d.join(source.name()));
    if let Some(dir) = &source_dir {
        std::fs::create_dir_all(dir).map_err(|e| crate::EngineError::CacheDir {
            path: dir.clone(),
            source: e,
        })?;
    }

    let areas = areas_dir
        .filter(|_| cache_root.is_some())
        .map(|d| crate::map::area::Areas::open(d.to_path_buf()));
    let builds =
        disk::Builds::open(HttpFetcher::new(source), source_dir.clone()).with_areas(areas.clone());
    builds.resolve_in_background();
    let (wake_tx, wake_rx) = crossbeam_channel::bounded::<()>(1);
    let (tx, rx) = std::sync::mpsc::channel();
    let fetch = disk::Fetch {
        builds: builds.clone(),
        budget: budget.clone(),
    };
    let lane = FetchLane::new(fetch, HTTP_WORKERS, tx, Some(wake_tx.clone()));
    let undelivered = lane.undelivered();
    let maritime = (source == TileSource::OpenFreeMap)
        .then(|| maritime::Maritime::new(source_dir.clone(), areas.clone(), wake_tx.clone()));
    // Elevation for the 3D view's terrain; nothing is fetched until a
    // 3D frame asks for it.
    let dem = if config.render.terrain {
        use crate::map::terrain::source::{DIR, DemCache};
        Some(DemCache::new(
            cache_root.map(|root| root.join(DIR)),
            areas,
            budget,
            wake_tx.clone(),
        ))
    } else {
        None
    };

    Ok((
        MapStore::new(
            Box::new(lane),
            rx,
            config.cache.memory_tiles,
            config.cache.memory_mb.saturating_mul(1 << 20),
            source_dir.map(|_| builds),
        )
        .with_wake(wake_tx)
        .with_undelivered(undelivered)
        .with_maritime(maritime)
        .with_dem(dem),
        wake_rx,
    ))
}
