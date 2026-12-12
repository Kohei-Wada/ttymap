//! Tile fetch subsystem.
//!
//! Two trait layers, deliberately separate:
//!
//! - [`TileFetcher`] — small per-backend trait. Given a `TileKey`,
//!   return bytes (or an error). Backends only implement this; they
//!   don't see queues, workers, in-flight sets, or priority logic.
//! - [`TileFetchLane`] — facade the orchestrator (`TileCache`) sees.
//!   Exposes `enqueue` / `update_view` / `is_idle` / `attribution`.
//!   The generic [`lane::FetchLane<F>`] wraps any `TileFetcher` and
//!   provides this interface for free, so adding a new backend is
//!   just one [`TileFetcher`] impl.
//!
//! Today the only backend is [`http::HttpFetcher`] (MVT over HTTP
//! from a [`crate::map::tile::TileSource`]). When a second backend lands (mbtiles,
//! pmtiles, local dirs), route selection (from config or from the
//! file extension of a user-supplied path) lives here.

pub mod disk_cached;
pub mod http;
pub mod lane;
pub mod priority;
pub mod queue;

pub use disk_cached::DiskCachedFetcher;
pub use http::HttpFetcher;
pub use lane::{FetchLane, Undelivered};
pub use priority::TilePriority;

use std::fmt;

use queue::PriorityFn;

use crate::map::tile::key::TileKey;

/// Per-backend trait — "given a key, return bytes". Stays minimal so
/// new backends only deal with their own protocol; the queue,
/// concurrency, dedup, and priority machinery lives in
/// [`FetchLane`].
pub trait TileFetcher: Send + Sync {
    /// Fetch the bytes of `key`. Backends are free to do disk-cache
    /// reads, HTTP, sqlite queries, etc. The returned bytes are
    /// forwarded raw to the decoder.
    fn fetch(&self, key: &TileKey) -> Result<Vec<u8>, FetchError>;

    /// Static attribution string for this source — shown by the
    /// attribution overlay. OSM-derived sources return
    /// `"© OpenStreetMap contributors"`.
    fn attribution(&self) -> &str;
}

/// Facade trait the orchestrator consumes via `Box<dyn TileFetchLane>`.
/// Implemented generically by `FetchLane<F>` for any
/// `F: TileFetcher`.
pub trait TileFetchLane: Send + Sync {
    /// Enqueue a tile for fetching. Implementations dedup against
    /// in-flight / already-queued work.
    fn enqueue(&self, key: &TileKey, priority: TilePriority);

    /// Recompute queue priorities (typically after a viewport change).
    /// Backends without a meaningful priority order can no-op.
    fn update_view(&self, priority_fn: &dyn PriorityFn<TileKey, TilePriority>);

    /// Static attribution string — typically delegated to the wrapped
    /// `TileFetcher`.
    fn attribution(&self) -> &str;

    /// Whether the lane has finished all outstanding fetches: queue
    /// empty, nothing in-flight, and every fetched tile received by the
    /// cache (see [`Undelivered`]). Used by headless callers
    /// (`ttymap snap`) to decide when a frame is safe to commit.
    fn is_idle(&self) -> bool;

    /// The most recent failed fetch's error, if any fetch has failed.
    fn last_error(&self) -> Option<String> {
        None
    }
}

/// Errors a `TileFetcher` may report. The lane caches `Missing` as an
/// empty tile and retries `Failed` with backoff, so a transient
/// failure never sticks as a hole in the map.
#[derive(Debug)]
pub enum FetchError {
    /// The source has no tile at this key (e.g. HTTP 404). Definitive.
    Missing,
    /// Anything else: network, server error, unresolved endpoint.
    Failed(String),
}

impl fmt::Display for FetchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Missing => f.write_str("tile not found"),
            Self::Failed(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for FetchError {}
