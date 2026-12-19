//! Map subsystem — domain state and the full map-rendering pipeline.
//!
//! `state.rs` / `action.rs` own the map viewport (center, zoom, running
//! flag) and the `MapAction` enum. The siblings are the implementation
//! machinery:
//!
//! - `tile/`    — MVT fetch + cache + decode
//! - `styler/`  — GL-style rules (dark / bright presets)
//! - `render/`  — render thread + pipeline + drawing primitives
//!
//! Everything map-specific lives under this module; the UI consumes
//! `MapFrame` (from `render`) without knowing how it was produced.

pub mod action;
pub mod camera;
pub mod flight;
pub mod render;
pub mod state;
pub mod styler;
pub mod terrain;
pub mod tile;

pub use action::{CameraChange, LookAt, MapAction};
pub use camera::{Alt, View3d};
pub use flight::FlyTo;
pub use state::{Driver, Ended, FollowMouse, MapState, MapStateOptions, Viewport};

use std::sync::Arc;

use crate::config::Config;
use crate::map::render::frame::MapFrame;
use crate::map::render::pipeline::RenderPipeline;
use crate::map::render::thread::{RenderClient, RenderHandle};
use crate::map::styler::{Schema, Styler};
use crate::theme::{ColorOverrides, ThemeId};

/// Runtime handle to the map subsystem.
///
/// App stores one of these and interacts with the map only
/// through the methods below — never names `MapState`, the render
/// channel, the styler, or the underlying viewport machinery.
///
/// The owning [`RenderHandle`] is **not** in here — it lives in
/// `main`'s scope so its `Drop` (Shutdown + join) fires at the
/// composition root, peer to `InputHandle` / `FrameTimer`.
///
/// The active `ThemeId` is **not** stored here either — the theme is
/// an app-level concern owned by `App`. The map only consumes
/// it transiently to build a `Styler` when [`Self::set_theme`] is
/// called.
pub struct MapHandle {
    render_client: RenderClient,
    /// Schema of the active tile source; theme switches rebuild the
    /// styler over it.
    schema: Schema,
    /// The user's own colors, kept across theme switches.
    colors: ColorOverrides,
    /// Tile-source attribution string. The Lua subsystem reads this
    /// once at register time (passed to plugin shared state); main
    /// is the sole reader after construction.
    pub attribution: Option<String>,
}

impl MapHandle {
    // ── Mutations ──────────────────────────────────────────────────────

    /// Reallocate the render thread's canvas buffer for the new
    /// terminal size. The post-resize viewport reaches the engine via
    /// the following `request_draw` — `MapHandle` holds no camera
    /// state, so it does not recompute a centre/zoom here.
    pub fn resize(&self, width: usize, height: usize) {
        self.render_client.request_resize(width, height);
    }

    /// Switch the active theme on the render thread: build a fresh
    /// styler from `new_id` and ship it. The theme id itself is owned
    /// by the caller (App); the map only needs it transiently
    /// to construct a [`Styler`].
    pub fn set_theme(&self, new_id: ThemeId) {
        let styler = Arc::new(Styler::with_colors(new_id, &self.colors, self.schema));
        self.render_client.set_styler(styler);
    }

    /// Toggle tile-rendered text labels on the render thread.
    /// Caller is responsible for the follow-up [`Self::request_redraw`]
    /// — flipping the flag alone won't redraw the visible frame.
    pub fn set_labels_visible(&self, visible: bool) {
        self.render_client.set_labels_visible(visible);
    }

    /// Set the time the 3D view's sky is drawn for. Caller is
    /// responsible for the follow-up [`Self::request_redraw`].
    pub fn set_sky(&self, sky: crate::config::Sky) {
        self.render_client.set_sky(sky);
    }

    /// Show / hide one MVT source layer on the render thread.
    /// Caller is responsible for the follow-up [`Self::request_redraw`]
    /// — updating the hidden set alone won't redraw the visible frame.
    pub fn set_layer_visible(&self, layer: &str, visible: bool) {
        self.render_client.set_layer_visible(layer, visible);
    }

    /// Queue a fresh `RenderTask::Draw` at the supplied `viewport`,
    /// carrying any per-frame overlays the caller collected (e.g.
    /// Lua-pushed polylines drained from `overlay_sink`). The
    /// viewport is computed by the App — the engine holds no camera
    /// state of its own.
    /// `time` is the unix seconds the frame is drawn for.
    pub fn request_draw(
        &self,
        id: u64,
        time: f64,
        mode: render::pipeline::DrawMode,
        viewport: Viewport,
        overlays: render::overlay::Overlays,
    ) {
        self.render_client
            .request_draw(id, time, mode, viewport, overlays);
    }

    /// Change the objects kept between draws; the next draw shows it.
    pub fn apply_object(&self, op: render::objects::ObjectOp) {
        self.render_client.apply_object(op);
    }
}

/// Build the map subsystem: tile cache + render pipeline + render
/// thread + initial `MapState`. Returns `(RenderHandle, MapHandle)` —
/// main holds the owning thread guard for `Drop`-driven shutdown,
/// and hands the handle to `App::new`.
///
/// `theme_id` is consumed transiently to build the initial styler;
/// the map subsystem doesn't keep it. The active theme lives on
/// `App` since it crosses both map rendering and UI chrome.
pub fn build(
    config: &Config,
    cache_dir: Option<&std::path::Path>,
    width: usize,
    height: usize,
    frame_sink: impl FnMut(MapFrame, u64) -> bool + Send + 'static,
    on_panic: impl FnOnce(String) + Send + 'static,
    theme_id: ThemeId,
) -> Result<(RenderHandle, MapHandle), crate::EngineError> {
    log::info!("canvas size: {}x{}", width, height);

    let (tile_cache, wake_rx) = tile::build(config, cache_dir)?;
    let attribution = tile_cache.attribution();

    let schema = config.tile.source.schema();
    let colors = config.render.colors.clone();
    let styler = Arc::new(Styler::with_colors(theme_id, &colors, schema));

    let mut pipeline = RenderPipeline::new(
        tile_cache,
        styler,
        config.render.language.clone(),
        width,
        height,
    );
    pipeline.set_sky(config.render.sky_look());
    let render_handle = RenderHandle::spawn(pipeline, wake_rx, frame_sink, on_panic);
    let render_client = render_handle.client();

    Ok((
        render_handle,
        MapHandle {
            render_client,
            schema,
            colors,
            attribution,
        },
    ))
}
