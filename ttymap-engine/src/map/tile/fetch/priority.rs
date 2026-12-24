//! Fetch-queue priority for tile requests.
//!
//! Fields dominate by declaration order: a tile that is not there at all
//! is served before a refresh of one drawn from an older build, then
//! any in-range-zoom tile before any other-zoom tile regardless of
//! distance. Within the same `zoom_diff`, closer tiles win.

#[derive(Debug, Clone, PartialEq, PartialOrd)]
pub struct TilePriority {
    /// A newer copy of a tile that is already drawn.
    pub refresh: bool,
    pub zoom_diff: u32,
    pub distance_sq: f64,
}
