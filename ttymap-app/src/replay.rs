//! `ttymap replay`: drive an engine from a `--record` file and write its
//! frames at a fixed rate, as fast as the engine draws. Like `snap`, the
//! engine runs in this process without a render thread; each frame is a
//! waiting draw, so it has every tile it can get.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use clap::Args;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::widgets::Widget;
use ttymap_engine::Config as EngineConfig;
use ttymap_engine::ipc::EngineCommand;
use ttymap_engine::map::Viewport;
use ttymap_engine::map::render::canvas_size;
use ttymap_engine::map::render::frame::MapFrame;
use ttymap_engine::map::render::objects::ObjectOp;
use ttymap_engine::map::render::overlay::Overlays;
use ttymap_engine::map::render::pipeline::RenderPipeline;
use ttymap_engine::map::styler::Styler;
use ttymap_tui::frame_widget::MapFrameWidget;

use crate::record::{self, Recorded};

#[derive(Args)]
pub struct ReplayArgs {
    /// A file written by `ttymap --record`.
    pub file: PathBuf,

    /// A directory for the frames as numbered PNGs, or a video file
    /// (.mp4, .mkv, .mov, .webm) made with ffmpeg.
    #[arg(short, long)]
    pub output: PathBuf,

    /// Frames per second of the recording's time.
    #[arg(long, default_value_t = 30)]
    pub fps: u32,

    /// Frame size in terminal cells, COLSxROWS. Defaults to the
    /// recording's.
    #[arg(long, value_name = "COLSxROWS", value_parser = parse_size)]
    pub size: Option<(u16, u16)>,

    /// Give up waiting for one frame's tiles after this many
    /// milliseconds.
    #[arg(long, default_value_t = 30_000)]
    pub timeout_ms: u32,
}

/// What a replay drew.
#[derive(Debug, Default)]
struct Summary {
    frames: usize,
    /// Frames the engine drew; the others repeat the one before.
    drawn: usize,
    /// Frame numbers drawn without a tile that had not loaded.
    missing: Vec<usize>,
}

pub fn run(
    args: ReplayArgs,
    cache_root: Option<PathBuf>,
) -> Result<(), Box<dyn std::error::Error>> {
    if args.fps == 0 {
        return Err("replay: --fps must be at least 1".into());
    }
    let commands = record::read(&args.file).map_err(|e| format!("replay: {e}"))?;
    let mut out = Output::open(&args.output, args.fps)?;
    let started = Instant::now();
    let summary = replay(
        &commands,
        &Options {
            fps: args.fps,
            size: args.size,
            max_wait: Duration::from_millis(args.timeout_ms.into()),
        },
        cache_root.as_deref(),
        |n, frame| out.write(n, frame),
    )?;
    out.finish()?;
    eprintln!(
        "replay: {} frames ({:.1} s at {} fps), {} drawn, in {:.1} s",
        summary.frames,
        summary.frames as f64 / f64::from(args.fps),
        args.fps,
        summary.drawn,
        started.elapsed().as_secs_f64()
    );
    if let [first, ..] = summary.missing[..] {
        return Err(format!(
            "replay: {} frames drawn without every tile, the first frame {first}",
            summary.missing.len()
        )
        .into());
    }
    Ok(())
}

struct Options {
    fps: u32,
    size: Option<(u16, u16)>,
    max_wait: Duration,
}

struct Engine {
    pipeline: RenderPipeline,
    wake_rx: crossbeam_channel::Receiver<()>,
    config: EngineConfig,
}

struct Draw {
    time: f64,
    viewport: Viewport,
    overlays: Overlays,
}

/// Replay `commands`, handing each frame to `sink` with its number.
/// `cache_root` is the tile cache's directory, used when the recorded
/// config keeps tiles on disk.
fn replay(
    commands: &[Recorded],
    options: &Options,
    cache_root: Option<&Path>,
    mut sink: impl FnMut(usize, &MapFrame) -> Result<(), String>,
) -> Result<Summary, String> {
    let mut summary = Summary::default();
    let Some(start) = commands
        .iter()
        .find(|(_, c)| matches!(c, EngineCommand::Draw { .. }))
        .map(|(t, _)| *t)
    else {
        return Ok(summary);
    };
    let end = commands.last().map_or(start, |(t, _)| *t);
    let frames = (((end - start) * f64::from(options.fps)).floor() as usize).saturating_add(1);
    let size = options.size.map(|(c, r)| canvas_size(c, r));

    let mut engine: Option<Engine> = None;
    let mut draw: Option<Draw> = None;
    let mut last: Option<MapFrame> = None;
    let mut next = commands.iter().peekable();
    for n in 0..frames {
        let at = start + n as f64 / f64::from(options.fps);
        let mut changed = false;
        while let Some((_, command)) = next.next_if(|(t, _)| *t <= at) {
            changed = true;
            apply(command.clone(), &mut engine, &mut draw, size, cache_root)?;
        }
        if (changed || last.is_none())
            && let (Some(engine), Some(draw)) = (&mut engine, &draw)
        {
            let mut viewport = draw.viewport;
            if let Some((width, height)) = size {
                viewport.width = width;
                viewport.height = height;
            }
            let wake_rx = &engine.wake_rx;
            let (frame, _) = engine.pipeline.render_waiting(
                &viewport,
                &draw.overlays,
                draw.time,
                options.max_wait,
                |d| {
                    let _ = wake_rx.recv_timeout(d);
                },
            );
            if let Some(frame) = frame {
                summary.drawn += 1;
                last = Some(frame);
            }
        }
        let Some(frame) = &last else {
            continue;
        };
        if frame.missing > 0 {
            summary.missing.push(n);
        }
        sink(n, frame)?;
        summary.frames += 1;
    }
    Ok(summary)
}

fn apply(
    command: EngineCommand,
    engine: &mut Option<Engine>,
    draw: &mut Option<Draw>,
    size: Option<(usize, usize)>,
    cache_root: Option<&Path>,
) -> Result<(), String> {
    if let EngineCommand::Init {
        config,
        width,
        height,
        theme,
        ..
    } = command
    {
        let (width, height) = size.unwrap_or((width, height));
        let cache_dir = cache_root.filter(|_| config.cache.tiles);
        let (tile_cache, wake_rx) = ttymap_engine::map::tile::build(&config, cache_dir)
            .map_err(|e| format!("replay: cannot start the engine: {e}"))?;
        let styler = Arc::new(Styler::with_colors(
            theme,
            &config.render.colors,
            config.tile.source.schema(),
        ));
        let mut pipeline = RenderPipeline::new(
            tile_cache,
            styler,
            config.render.language.clone(),
            width,
            height,
        );
        pipeline.set_sky(config.render.sky_look());
        *engine = Some(Engine {
            pipeline,
            wake_rx,
            config,
        });
        return Ok(());
    }
    if let EngineCommand::Shutdown = command {
        *engine = None;
        return Ok(());
    }
    let Some(engine) = engine else {
        return Ok(());
    };
    let pipeline = &mut engine.pipeline;
    match command {
        EngineCommand::Resize { width, height } => {
            if size.is_none() {
                pipeline.resize(width, height);
            }
        }
        EngineCommand::SetTheme(theme) => pipeline.set_styler(Arc::new(Styler::with_colors(
            theme,
            &engine.config.render.colors,
            engine.config.tile.source.schema(),
        ))),
        EngineCommand::SetLabelsVisible(visible) => pipeline.set_labels_visible(visible),
        EngineCommand::SetSky(sky) => pipeline.set_sky_time(sky),
        EngineCommand::SetLayerVisible { layer, visible } => {
            pipeline.set_layer_visible(&layer, visible)
        }
        EngineCommand::Put { id, object } => pipeline.apply_object(ObjectOp::Put { id, object }),
        EngineCommand::Move { id, pose } => pipeline.apply_object(ObjectOp::Move { id, pose }),
        EngineCommand::Remove { id } => pipeline.apply_object(ObjectOp::Remove { id }),
        EngineCommand::Draw {
            time,
            viewport,
            overlays,
            ..
        } => {
            *draw = Some(Draw {
                time,
                viewport,
                overlays,
            })
        }
        EngineCommand::Init { .. } | EngineCommand::Shutdown => {}
    }
    Ok(())
}

/// A frame as a PNG, as `ttymap ctl screen --png` draws the screen.
fn png(frame: &MapFrame) -> Result<Vec<u8>, String> {
    let area = Rect::new(0, 0, frame.cols, frame.rows);
    let mut buffer = Buffer::empty(area);
    MapFrameWidget(frame).render(area, &mut buffer);
    crate::app::screen::png(&buffer).map_err(|e| format!("replay: {e}"))
}

enum Output {
    Pngs(PathBuf),
    Video(Child, PathBuf),
}

impl Output {
    fn open(path: &Path, fps: u32) -> Result<Self, String> {
        let video = path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| ["mp4", "mkv", "mov", "webm"].contains(&e));
        if !video {
            std::fs::create_dir_all(path).map_err(|e| format!("{}: {e}", path.display()))?;
            return Ok(Self::Pngs(path.to_path_buf()));
        }
        let child = Command::new("ffmpeg")
            .args(["-y", "-loglevel", "error", "-f", "image2pipe", "-framerate"])
            .arg(fps.to_string())
            .args(["-c:v", "png", "-i", "-", "-pix_fmt", "yuv420p"])
            .arg(path)
            .stdin(Stdio::piped())
            .spawn()
            .map_err(|e| {
                format!(
                    "replay: cannot run ffmpeg for {}: {e}; give a directory to write PNGs",
                    path.display()
                )
            })?;
        Ok(Self::Video(child, path.to_path_buf()))
    }

    fn write(&mut self, n: usize, frame: &MapFrame) -> Result<(), String> {
        let png = png(frame)?;
        match self {
            Self::Pngs(dir) => {
                let path = dir.join(format!("{n:06}.png"));
                std::fs::write(&path, png).map_err(|e| format!("{}: {e}", path.display()))
            }
            Self::Video(child, path) => {
                let written = child
                    .stdin
                    .as_mut()
                    .ok_or("replay: ffmpeg has no stdin")?
                    .write_all(&png);
                match written {
                    Ok(()) => Ok(()),
                    Err(e) => match child.wait() {
                        Ok(status) if !status.success() => {
                            Err(format!("replay: ffmpeg for {} {status}", path.display()))
                        }
                        _ => Err(format!("replay: ffmpeg for {}: {e}", path.display())),
                    },
                }
            }
        }
    }

    fn finish(self) -> Result<(), String> {
        let Self::Video(mut child, path) = self else {
            return Ok(());
        };
        drop(child.stdin.take());
        match child.wait() {
            Ok(status) if status.success() => Ok(()),
            Ok(status) => Err(format!("replay: ffmpeg for {} {status}", path.display())),
            Err(e) => Err(format!("replay: ffmpeg for {}: {e}", path.display())),
        }
    }
}

fn parse_size(spec: &str) -> Result<(u16, u16), String> {
    spec.split_once('x')
        .and_then(|(c, r)| Some((c.parse().ok()?, r.parse().ok()?)))
        .filter(|&(c, r)| c > 0 && r > 0)
        .ok_or_else(|| format!("--size wants COLSxROWS, got {spec:?}"))
}
