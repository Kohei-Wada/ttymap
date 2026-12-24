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
use ttymap_engine::ipc::EngineCommand;
use ttymap_engine::map::engine::{Applied, Draw, Engine};
use ttymap_engine::map::render::canvas_size;
use ttymap_tui::screen::Screen;

use ratatui::layout::Rect;
use ttymap_engine::map::render::frame::MapFrame;
use ttymap_tui::grid::Grid;

use crate::record::{self, OverReader, Recording};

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
    dirs: Option<ttymap_config::AppDirs>,
) -> Result<(), Box<dyn std::error::Error>> {
    if args.fps == 0 {
        return Err("replay: --fps must be at least 1".into());
    }
    let recording = record::read(&args.file).map_err(|e| format!("replay: {e}"))?;
    if !recording.has_over {
        eprintln!(
            "replay: {} was recorded before ttymap recorded what it draws over the map; \
             replaying the map alone",
            args.file.display()
        );
    }
    let mut out = Output::open(&args.output, args.fps)?;
    let started = Instant::now();
    let summary = replay(
        &recording,
        &Options {
            fps: args.fps,
            size: args.size,
            max_wait: Duration::from_millis(args.timeout_ms.into()),
        },
        dirs.as_ref(),
        |n, screen| out.write(n, screen),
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

/// Replay `recording`, handing each frame to `sink` with its number:
/// the engine's map with the cells drawn over it at the same time laid
/// over it. `dirs` gives the tile cache, used when the recorded config
/// keeps tiles on disk, and the saved areas.
fn replay(
    recording: &Recording,
    options: &Options,
    dirs: Option<&ttymap_config::AppDirs>,
    mut sink: impl FnMut(usize, &Screen) -> Result<(), String>,
) -> Result<Summary, String> {
    let commands = &recording.commands;
    let mut summary = Summary::default();
    let Some(start) = commands
        .iter()
        .find(|(_, c)| matches!(c, EngineCommand::Draw { .. }))
        .map(|(t, _)| *t)
    else {
        return Ok(summary);
    };
    let end = commands
        .last()
        .map(|(t, _)| *t)
        .into_iter()
        .chain(recording.over.last().map(|(t, _)| *t))
        .fold(start, f64::max);
    let frames = (((end - start) * f64::from(options.fps)).floor() as usize).saturating_add(1);
    let size = options.size.map(|(c, r)| canvas_size(c, r));

    let mut engine: Option<Engine> = None;
    let mut draw: Option<Draw> = None;
    let mut map: Option<Arc<MapFrame>> = None;
    let mut over = OverReader::default();
    let mut last: Option<Screen> = None;
    let mut next = commands.iter().peekable();
    let mut next_over = recording.over.iter().peekable();
    for n in 0..frames {
        let at = start + n as f64 / f64::from(options.fps);
        let mut changed = false;
        while let Some((_, command)) = next.next_if(|(t, _)| *t <= at) {
            changed = true;
            apply(command.clone(), &mut engine, &mut draw, size, dirs)?;
        }
        let mut over_changed = false;
        while let Some((_, change)) = next_over.next_if(|(t, _)| *t <= at) {
            over_changed = true;
            over.apply(change)
                .map_err(|e| format!("replay: the cells over the map: {e}"))?;
        }
        if (changed || map.is_none())
            && let (Some(engine), Some(draw)) = (&mut engine, &draw)
        {
            let mut viewport = draw.viewport;
            if let Some((width, height)) = size {
                viewport.width = width;
                viewport.height = height;
            }
            engine.set_clock(draw.clock);
            let (frame, _) =
                engine.render_waiting(&viewport, &draw.overlays, draw.time, options.max_wait);
            if let Some(frame) = frame {
                summary.drawn += 1;
                map = Some(Arc::new(frame));
            }
        }
        if let Some(map) = &map
            && (changed || over_changed || last.is_none())
        {
            last = Some(screen(map, over.grid()));
        }
        let Some(screen) = &last else {
            continue;
        };
        if screen.map.as_ref().is_some_and(|m| m.missing > 0) {
            summary.missing.push(n);
        }
        sink(n, screen)?;
        summary.frames += 1;
    }
    Ok(summary)
}

/// `map` with `over` laid over it, as the live screen composes them.
/// Cells outside the map's size, as when `--size` differs from the
/// recording's, are left out.
fn screen(map: &Arc<MapFrame>, over: Option<&Grid>) -> Screen {
    let area = Rect::new(0, 0, map.cols, map.rows);
    let mut screen = Screen::of_map(Arc::clone(map));
    match over {
        Some(over) if over.area() == area => screen.over = over.clone(),
        Some(over) => {
            for (x, y, cell) in over.drawn() {
                screen.over.set(x, y, Some(cell.clone()));
            }
        }
        None => {}
    }
    screen
}

fn apply(
    command: EngineCommand,
    engine: &mut Option<Engine>,
    draw: &mut Option<Draw>,
    size: Option<(usize, usize)>,
    dirs: Option<&ttymap_config::AppDirs>,
) -> Result<(), String> {
    match command {
        EngineCommand::Init {
            config,
            width,
            height,
            theme,
            ..
        } => {
            let (width, height) = size.unwrap_or((width, height));
            let cache_dir = dirs
                .map(|d| d.cache.as_path())
                .filter(|_| config.cache.tiles);
            let areas_dir = dirs.map(ttymap_config::AppDirs::areas);
            let built = Engine::new(
                &config,
                cache_dir,
                areas_dir.as_deref(),
                width,
                height,
                theme,
            )
            .map_err(|e| format!("replay: cannot start the engine: {e}"))?;
            *engine = Some(built);
        }
        EngineCommand::Shutdown => *engine = None,
        EngineCommand::Resize { .. } if size.is_some() => {}
        command => {
            if let Some(engine) = engine
                && let Applied::Draw(asked) = engine.apply(command)
            {
                *draw = Some(*asked);
            }
        }
    }
    Ok(())
}

/// A screen as a PNG, as `ttymap ctl screen --png` draws it.
fn png(screen: &Screen) -> Result<Vec<u8>, String> {
    crate::app::screen::png(&screen.to_buffer()).map_err(|e| format!("replay: {e}"))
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

    fn write(&mut self, n: usize, screen: &Screen) -> Result<(), String> {
        let png = png(screen)?;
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

/// `COLSxROWS`, as `replay --size` and `--headless --size` take it.
pub fn parse_size(spec: &str) -> Result<(u16, u16), String> {
    spec.split_once('x')
        .and_then(|(c, r)| Some((c.parse().ok()?, r.parse().ok()?)))
        .filter(|&(c, r)| c > 0 && r > 0)
        .ok_or_else(|| format!("--size wants COLSxROWS, got {spec:?}"))
}
