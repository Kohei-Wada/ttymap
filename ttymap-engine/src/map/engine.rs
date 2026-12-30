//! The engine: a render pipeline and the tiles it draws, built from
//! what an [`EngineCommand::Init`] carries and changed by the commands
//! that follow. The worker's render thread, `ttymap replay` and
//! `ttymap snap` all drive this one type, so a command means the same
//! in each.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use crossbeam_channel as cb;

use crate::config::Config;
use crate::ipc::EngineCommand;
use crate::map::Viewport;
use crate::map::render::frame::MapFrame;
use crate::map::render::objects::ObjectOp;
use crate::map::render::overlay::Overlays;
use crate::map::render::pipeline::{DrawMode, RenderPipeline};
use crate::map::styler::{Schema, Styler};
use crate::map::tile;
use crate::theme::{ColorOverrides, ThemeId};

pub struct Engine {
    pub(crate) pipeline: RenderPipeline,
    /// Pinged each time a tile reaches the store.
    pub(crate) wake_rx: cb::Receiver<()>,
    /// Schema of the tile source; a theme switch rebuilds the styler
    /// over it.
    pub(crate) schema: Schema,
    /// The user's own colors, kept across theme switches.
    pub(crate) colors: ColorOverrides,
    pub(crate) attribution: Option<String>,
}

/// What an [`EngineCommand::Draw`] asks for.
pub struct Draw {
    /// Handed back with the frame drawn for it.
    pub id: u64,
    /// Unix seconds the frame is drawn for.
    pub time: f64,
    /// The world's time the sky is drawn for, when a plugin set it.
    pub clock: Option<f64>,
    pub mode: DrawMode,
    pub viewport: Viewport,
    pub overlays: Overlays,
}

/// What a command leaves for its caller to act on. Drawing is the
/// caller's: the render thread keeps only the latest waiting `Draw`,
/// `replay` draws at its own rate.
pub enum Applied {
    /// A setting changed, so the view last drawn is stale.
    Changed,
    /// Nothing to draw until the next `Draw`.
    Kept,
    Draw(Box<Draw>),
    Shutdown,
}

impl Engine {
    /// Build the tile cache and the pipeline from the fields of an
    /// [`EngineCommand::Init`]. `cache_dir` of `None` keeps no tiles on
    /// disk; `areas_dir` holds the saved areas.
    pub fn new(
        config: &Config,
        cache_dir: Option<&Path>,
        areas_dir: Option<&Path>,
        width: usize,
        height: usize,
        theme: ThemeId,
    ) -> Result<Self, crate::EngineError> {
        let (tile_cache, wake_rx) = tile::build(config, cache_dir, areas_dir)?;
        let attribution = tile_cache.attribution();
        let schema = config.tile.source.schema();
        let colors = config.render.colors.clone();
        let styler = Arc::new(Styler::with_colors(theme, &colors, schema));
        let mut pipeline = RenderPipeline::new(
            tile_cache,
            styler,
            config.render.language.clone(),
            width,
            height,
        );
        pipeline.set_sky((&config.render).into());
        Ok(Self {
            pipeline,
            wake_rx,
            schema,
            colors,
            attribution,
        })
    }

    /// The tile source's attribution string.
    pub fn attribution(&self) -> Option<&str> {
        self.attribution.as_deref()
    }

    /// The world's time a `Draw` carries, for the frames drawn next.
    pub fn set_clock(&mut self, clock: Option<f64>) {
        self.pipeline.set_clock(clock);
    }

    /// The pipeline, to read what the last frame lacked.
    pub fn pipeline(&self) -> &RenderPipeline {
        &self.pipeline
    }

    /// Apply `command` to the pipeline. Settings and object changes
    /// take effect in the order applied and show in the next frame
    /// drawn; a `Draw` is handed back undrawn. A second `Init` is
    /// ignored.
    pub fn apply(&mut self, command: EngineCommand) -> Applied {
        let pipeline = &mut self.pipeline;
        match command {
            EngineCommand::Draw {
                id,
                time,
                clock,
                mode,
                viewport,
                overlays,
            } => {
                return Applied::Draw(Box::new(Draw {
                    id,
                    time,
                    clock,
                    mode,
                    viewport,
                    overlays,
                }));
            }
            EngineCommand::Init { .. } => return Applied::Kept,
            EngineCommand::Shutdown => return Applied::Shutdown,
            EngineCommand::Put { id, object } => {
                pipeline.apply_object(ObjectOp::Put { id, object });
                return Applied::Kept;
            }
            EngineCommand::Move { id, pose } => {
                pipeline.apply_object(ObjectOp::Move { id, pose });
                return Applied::Kept;
            }
            EngineCommand::Remove { id } => {
                pipeline.apply_object(ObjectOp::Remove { id });
                return Applied::Kept;
            }
            EngineCommand::Resize { width, height } => pipeline.resize(width, height),
            EngineCommand::SetTheme(theme) => pipeline.set_styler(Arc::new(Styler::with_colors(
                theme,
                &self.colors,
                self.schema,
            ))),
            EngineCommand::SetLabelsVisible(visible) => pipeline.set_labels_visible(visible),
            EngineCommand::SetSky(sky) => pipeline.set_sky_time(sky),
            EngineCommand::SetWeather(weather) => pipeline.set_weather(weather),
            EngineCommand::SetLayerVisible { layer, visible } => {
                pipeline.set_layer_visible(&layer, visible)
            }
        }
        Applied::Changed
    }

    /// Draw `viewport` for `time`, waiting up to `max` for its tiles.
    /// Returns the frame, `None` when no tile loaded, and whether the
    /// wait ran out.
    pub fn render_waiting(
        &mut self,
        viewport: &Viewport,
        overlays: &Overlays,
        time: f64,
        max: Duration,
    ) -> (Option<MapFrame>, bool) {
        let wake_rx = &self.wake_rx;
        self.pipeline
            .render_waiting(viewport, overlays, time, max, |d| {
                let _ = wake_rx.recv_timeout(d);
            })
    }
}
