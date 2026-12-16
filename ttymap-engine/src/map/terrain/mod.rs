//! Elevation for the 3D view's terrain: AWS Terrain Tiles fetched,
//! cached and decoded off the render thread.

pub(crate) mod bare;
pub mod dem;
pub(crate) mod grid;
pub mod source;
