//! Fetch-queue priority for tile requests.
//!
//! Fields compare in declaration order. `after_camera` puts the tiles
//! a 3D frame places its camera with first; it is false for every tile
//! of the flat map. Then `zoom_diff`: any in-range-zoom tile is served before any stale-zoom
//! tile regardless of distance. Within the same `zoom_diff`, closer
//! tiles win.

#[derive(Debug, Clone, PartialEq, PartialOrd)]
pub struct TilePriority {
    pub after_camera: bool,
    pub zoom_diff: u32,
    pub distance_sq: f64,
}
