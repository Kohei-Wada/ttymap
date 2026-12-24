//! Map subsystem — domain state and the full map-rendering pipeline.
//!
//! `state.rs` / `action.rs` own the map viewport (center, zoom, running
//! flag) and the `MapAction` enum. The siblings are the implementation
//! machinery:
//!
//! - `tile/`    — MVT fetch + cache + decode
//! - `styler/`  — GL-style rules (dark / bright presets)
//! - `render/`  — render thread + pipeline + drawing primitives
//! - `area/`    — saved areas: what makes one whole, downloading it
//! - `engine`   — the pipeline with its tiles, driven by `EngineCommand`s
//!
//! Everything map-specific lives under this module; the UI consumes
//! `MapFrame` (from `render`) without knowing how it was produced.

pub mod action;
pub mod area;
pub mod camera;
pub mod engine;
pub mod flight;
pub mod render;
pub mod state;
pub mod styler;
pub mod terrain;
pub mod tile;

pub use action::{CameraChange, LookAt, MapAction};
pub use camera::{Alt, Held, View3d};
pub use engine::Engine;
pub use flight::FlyTo;
pub use state::{Driver, Ended, FollowMouse, MapState, MapStateOptions, Viewport};
