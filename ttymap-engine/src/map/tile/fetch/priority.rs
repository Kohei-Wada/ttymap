//! Fetch-queue priority for tile requests.
//!
//! Fields compare in declaration order. `aim` puts what the 3D view
//! looks at first; it is 0 for every tile of the flat map. Then
//! `zoom_diff`: any in-range-zoom tile is served before any stale-zoom
//! tile regardless of distance. Within the same `zoom_diff`, closer
//! tiles win.

#[derive(Debug, Clone, PartialEq, PartialOrd)]
pub struct TilePriority {
    pub aim: u32,
    pub zoom_diff: u32,
    pub distance_sq: f64,
}
