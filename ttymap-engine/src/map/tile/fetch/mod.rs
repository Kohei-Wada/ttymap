//! Tile fetch subsystem.
//!
//! Two trait layers, deliberately separate:
//!
//! - [`TileFetcher`] — small per-backend trait. Given a `TileKey`,
//!   return a tile (or an error). Backends only implement this; they
//!   don't see queues, workers, in-flight sets, or priority logic.
//! - [`TileFetchLane`] — facade the store (`MapStore`) sees.
//!   Exposes `enqueue` / `update_view` / `is_idle` / `attribution`.
//!   The generic [`lane::FetchLane<F>`] wraps any `TileFetcher` and
//!   provides this interface for free, so a backend is just one
//!   [`TileFetcher`] impl.
//!
//! Vector tiles come over [`http::HttpFetcher`] (MVT over HTTP from a
//! [`crate::map::tile::TileSource`]) into the store's fetcher in
//! `crate::map::tile::disk`; the DEM path in
//! `crate::map::terrain::source` brings its own [`TileFetcher`].

pub mod http;
pub mod lane;
pub mod priority;
pub mod queue;

pub use http::HttpFetcher;
pub use lane::{FetchLane, Undelivered};
pub use priority::TilePriority;

use std::fmt;

use queue::PriorityFn;

use crate::map::tile::key::TileKey;

/// Per-backend trait — "given a key, return a tile". Stays minimal so
/// backends only deal with their own protocol; the queue,
/// concurrency, dedup, and priority machinery lives in
/// [`FetchLane`].
pub trait TileFetcher: Send + Sync {
    /// What a fetch brings; a tile the source doesn't have
    /// ([`FetchError::Missing`]) arrives as the default.
    type Tile: Default + Send + 'static;

    fn fetch(&self, key: &TileKey) -> Result<Self::Tile, FetchError>;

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

    /// Enqueue a tile nobody waits for (prefetch). It is fetched like
    /// any other, but does not keep the lane from being idle until
    /// [`Self::enqueue`] asks for it too.
    fn enqueue_background(&self, key: &TileKey, priority: TilePriority) {
        self.enqueue(key, priority);
    }

    /// Let nobody wait for what the lane holds now, as if it had come
    /// through [`Self::enqueue_background`]: a draw that waits for its
    /// own tiles asks for them again after this.
    fn forget_waits(&self) {}

    /// Recompute queue priorities (typically after a viewport change).
    /// Backends without a meaningful priority order can no-op.
    fn update_view(&self, priority_fn: &dyn PriorityFn<TileKey, TilePriority>);

    /// Static attribution string — typically delegated to the wrapped
    /// `TileFetcher`.
    fn attribution(&self) -> &str;

    /// Whether the lane has finished every fetch someone waits for:
    /// none queued, in-flight or waiting for a retry but those of
    /// [`Self::enqueue_background`], and every fetched tile received
    /// by the cache (see [`Undelivered`]). Used by headless callers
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
