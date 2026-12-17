//! `ttymap snap` — headless single-frame renderer.
//!
//! Builds the same render pipeline the interactive app uses but runs
//! it **synchronously** on the main thread: no render thread, no
//! mpsc channels. A simple fetch-aware loop drives `pipeline.render`
//! and `pipeline.poll_tiles` until all visible tiles have arrived (or
//! the timeout hits), then serialises the final frame through
//! [`MapFrame::to_ansi`] or, with `--png`, [`MapFrame::to_png`], and
//! writes to stdout or a file.
//!
//! Exit status: the frame is always written, but snap fails (exit 1,
//! the missing tiles and the last fetch error on stderr) when it was
//! drawn without a map tile it needed, or, in 3D with terrain on,
//! without an elevation tile. A tile counts as missing when it had not
//! loaded by the time snap stopped: the fetch gave up after its
//! retries, or `--timeout-ms` ran out. A tile the source does not have
//! (HTTP 404) is drawn empty and is not missing. The low-zoom maritime
//! boundary overlay is not checked.

use std::fs;
use std::io::{self, Write};
use std::path::PathBuf;
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use clap::Args;

use ttymap_config::{self as config, AppDirs};
use ttymap_engine::config::{Sky, SkyTime};
use ttymap_engine::map::camera::{MAX_PITCH, MIN_PITCH, engine_pitch};
use ttymap_engine::map::render::frame::MapFrame;
use ttymap_engine::map::render::pipeline::{Gaps, RenderPipeline};
use ttymap_engine::map::styler::Styler;
use ttymap_engine::map::tile::TileKey;
use ttymap_engine::map::tile::TileSource;
use ttymap_engine::map::{MapState, MapStateOptions, View3d, Viewport};
use ttymap_engine::theme::ThemeId;

/// Polling step between tile checks. Short enough to feel responsive,
/// long enough to avoid busy-waiting the CPU while HTTP fetches run
/// on the tile-worker threads.
const POLL_STEP: Duration = Duration::from_millis(50);

#[derive(Args)]
pub struct SnapArgs {
    /// Center latitude.
    #[arg(long, allow_negative_numbers = true)]
    pub lat: Option<f64>,

    /// Center longitude.
    #[arg(long, allow_negative_numbers = true)]
    pub lon: Option<f64>,

    /// Zoom level (1–18, roughly). If omitted, uses the config /
    /// auto-zoom default.
    #[arg(long, short)]
    pub zoom: Option<f64>,

    /// Output width in terminal cells. Defaults to the current
    /// terminal width (80 if no TTY is attached).
    #[arg(long)]
    pub cols: Option<u16>,

    /// Output height in terminal cells. Defaults to the current
    /// terminal height (24 if no TTY is attached).
    #[arg(long)]
    pub rows: Option<u16>,

    /// Style preset (dark, bright). Defaults to the config value.
    #[arg(long)]
    pub style: Option<String>,

    /// Tile source (openfreemap). Defaults to the config value.
    #[arg(long)]
    pub source: Option<String>,

    /// Label language (e.g. "en", "ja"). Defaults to the config value.
    #[arg(long)]
    pub language: Option<String>,

    /// Write the output to this file instead of stdout.
    #[arg(long, short)]
    pub output: Option<PathBuf>,

    /// Draw a PNG instead of ANSI text, 8x16 pixels a cell.
    #[arg(long)]
    pub png: bool,

    /// With `--png`, draw each pixel N x N.
    #[arg(long, value_name = "N", default_value_t = 1, requires = "png",
          value_parser = clap::value_parser!(u8).range(1..=16))]
    pub scale: u8,

    /// Turn the flat map to face DEG degrees clockwise from north.
    #[arg(
        long,
        value_name = "DEG",
        allow_hyphen_values = true,
        value_parser = parse_heading,
        conflicts_with = "view3d"
    )]
    pub heading: Option<f64>,

    /// Draw in 3D, facing HEADING degrees from north and tilted PITCH
    /// degrees away from straight down (0 looks straight down).
    #[arg(long = "3d", value_name = "HEADING,PITCH", allow_hyphen_values = true)]
    pub view3d: Option<String>,

    /// Draw the 3D view's sky for this time: `2026-12-16T16:40+09:00`
    /// (or `Z` for UTC), `16:40`, solar time at the map's center today,
    /// or `morning`, `noon`, `evening` or `night` for that look, even
    /// where the config turns the sky off. Without it, the config's
    /// time, the clock unless set.
    #[arg(long, value_name = "TIME", value_parser = parse_time)]
    pub time: Option<Sky>,

    /// Give up after this many milliseconds if tiles never finish
    /// loading.
    #[arg(long, default_value_t = 10_000)]
    pub timeout_ms: u64,
}

pub fn run(args: SnapArgs, dirs: Option<AppDirs>) -> Result<(), Box<dyn std::error::Error>> {
    // snap is headless and doesn't activate plugins, so we use the
    // config-only init.lua entry (no bundled plugin requires).
    // `Config` carries every init.lua-tunable knob (cache / render);
    // plugins would just slow snap down.
    let view3d = args.view3d.as_deref().map(parse_view3d).transpose()?;
    let defaults = config::Config {
        dirs: dirs.clone(),
        ..Default::default()
    };
    let (mut config, problems) = ttymap_lua::read_init_lua_config_only(defaults);
    for problem in problems {
        eprintln!("ttymap: {problem}");
    }

    if let Some(lat) = args.lat {
        config.engine.map.lat = Some(lat);
    }
    if let Some(lon) = args.lon {
        config.engine.map.lon = Some(lon);
    }
    if let Some(z) = args.zoom {
        config.engine.map.zoom = Some(z);
    }
    if let Some(s) = args.style {
        config.engine.render.style = s;
    }
    if let Some(src) = args.source {
        if let Some(notice) = TileSource::removed_notice(&src) {
            eprintln!("ttymap: --source: {notice}");
        }
        config.engine.tile.source = TileSource::from_name(&src);
    }
    if let Some(lang) = args.language {
        config.engine.render.language = lang;
    }
    if let Some(time) = args.time {
        config.engine.render.sky = time;
    }

    // If --cols/--rows weren't given, default to the current
    // terminal size. Falls back to 80×24 when stdout isn't a TTY
    // (e.g. redirected to a file or run under `cron`).
    let (term_cols, term_rows) = crossterm::terminal::size().unwrap_or((80, 24));
    let cols = args.cols.unwrap_or(term_cols);
    let rows = args.rows.unwrap_or(term_rows);

    // 1 cell = 2×4 Braille sub-pixels.
    let (width, height) = ttymap_engine::map::render::canvas_size(cols, rows);

    // tile::build spawns 6 worker threads fetching tiles in
    // parallel — they run independently of us, so we can drive the
    // pipeline synchronously and just poll for completed tiles.
    let cache_dir = config.dirs.as_ref().map(|d| d.cache.clone());
    let (tile_cache, _wake_rx) =
        ttymap_engine::map::tile::build(&config.engine, cache_dir.as_deref())?;
    let theme_id = ThemeId::from_name(&config.engine.render.style);
    let styler = Arc::new(Styler::with_colors(
        theme_id,
        &config.engine.render.colors,
        config.engine.tile.source.schema(),
    ));
    let mut pipeline = RenderPipeline::new(
        tile_cache,
        styler,
        config.engine.render.language.clone(),
        width,
        height,
    );
    pipeline.set_sky(config.engine.render.sky_look());

    let map = MapState::new(
        MapStateOptions {
            initial_lon: config.engine.map.lon.unwrap_or(0.0),
            initial_lat: config.engine.map.lat.unwrap_or(0.0),
            initial_zoom: config.engine.map.zoom,
            zoom_step: config.engine.map.zoom_step,
            max_zoom: config.engine.map.max_zoom,
        },
        width,
        height,
    );

    let mut viewport = map.viewport();
    viewport.view3d = view3d;
    viewport.heading = view3d.map_or(args.heading.unwrap_or(0.0), |v| v.heading);
    let timeout = Duration::from_millis(args.timeout_ms);
    let (frame, timed_out) = wait_for_stable_frame(&mut pipeline, &viewport, timeout)?;
    let bytes = if args.png {
        frame.to_png(usize::from(args.scale))?
    } else {
        frame.to_ansi().into_bytes()
    };

    match args.output {
        Some(path) => fs::write(&path, bytes)?,
        None => io::stdout().write_all(&bytes)?,
    }
    let gaps = pipeline.gaps();
    if gaps.is_empty() {
        return Ok(());
    }
    let (tile_error, dem_error) = pipeline.last_fetch_errors();
    Err(incomplete(gaps, timed_out.then_some(timeout), tile_error, dem_error).into())
}

/// The error for a frame drawn with `gaps`.
fn incomplete(
    gaps: &Gaps,
    timed_out: Option<Duration>,
    tile_error: Option<String>,
    dem_error: Option<String>,
) -> String {
    let mut parts = Vec::new();
    for (keys, what, error) in [
        (&gaps.tiles, "map", tile_error),
        (&gaps.terrain, "terrain", dem_error),
    ] {
        if keys.is_empty() {
            continue;
        }
        let mut part = format!("{} {what} tiles missing ({})", keys.len(), key_list(keys));
        if let Some(e) = error {
            part.push_str(&format!(", last error: {e}"));
        }
        parts.push(part);
    }
    let mut message = format!("snap: the map is incomplete: {}", parts.join("; "));
    if let Some(t) = timed_out {
        message.push_str(&format!(
            "; gave up after {}ms (--timeout-ms)",
            t.as_millis()
        ));
    }
    message
}

fn key_list(keys: &[TileKey]) -> String {
    const SHOWN: usize = 5;
    let mut list: Vec<String> = keys.iter().take(SHOWN).map(ToString::to_string).collect();
    if keys.len() > SHOWN {
        list.push(format!("and {} more", keys.len() - SHOWN));
    }
    list.join(", ")
}

fn parse_heading(s: &str) -> Result<f64, String> {
    s.trim()
        .parse::<f64>()
        .ok()
        .filter(|a| a.is_finite())
        .ok_or_else(|| "--heading wants degrees".to_string())
}

/// `--time`: `YYYY-MM-DDTHH:MM[:SS]` with `Z` or `+HH:MM` / `-HH:MM`,
/// `HH:MM`, solar time at the map's center today, or one of the sky's
/// looks.
fn parse_time(spec: &str) -> Result<Sky, String> {
    if let Some(look) = SkyTime::from_word(spec) {
        return Ok(Sky::Look(look));
    }
    let wants = || {
        format!(
            "--time wants 2026-12-16T16:40+09:00, 16:40, morning, noon, evening or night, got {spec:?}"
        )
    };
    let num = |s: &str| s.parse::<i64>().ok();
    let clock = |s: &str| -> Option<i64> {
        let mut parts = s.split(':');
        let (h, m) = (num(parts.next()?)?, num(parts.next()?)?);
        let sec = parts.next().map_or(Some(0), num)?;
        ((0..24).contains(&h)
            && (0..60).contains(&m)
            && (0..60).contains(&sec)
            && parts.next().is_none())
        .then_some(h * 3600 + m * 60 + sec)
    };
    let Some((date, rest)) = spec.split_once('T') else {
        return clock(spec)
            .filter(|t| t % 60 == 0 && spec.len() <= 5)
            .map(|t| Sky::SolarTime((t / 60) as u16))
            .ok_or_else(wants);
    };
    let mut ymd = date.split('-').map(num);
    let (Some(Some(y)), Some(Some(mo)), Some(Some(d)), None) =
        (ymd.next(), ymd.next(), ymd.next(), ymd.next())
    else {
        return Err(wants());
    };
    if !(1..=12).contains(&mo) || !(1..=31).contains(&d) {
        return Err(wants());
    }
    let (time, offset) = if let Some(time) = rest.strip_suffix('Z') {
        (time, 0)
    } else {
        let at = rest.rfind(['+', '-']).ok_or_else(wants)?;
        let sign = if rest[at..].starts_with('-') { -1 } else { 1 };
        (
            &rest[..at],
            sign * clock(&rest[at + 1..]).ok_or_else(wants)?,
        )
    };
    let time = clock(time).ok_or_else(wants)?;
    Ok(Sky::At(days_from_civil(y, mo, d) * 86_400 + time - offset))
}

/// Days from 1970-01-01 to the proleptic Gregorian date `y-m-d`.
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn parse_view3d(spec: &str) -> Result<View3d, String> {
    let wants = || "--3d wants HEADING,PITCH".to_string();
    let (heading, pitch) = spec.split_once(',').ok_or_else(wants)?;
    let angle = |s: &str| {
        s.trim()
            .parse::<f64>()
            .ok()
            .filter(|a| a.is_finite())
            .ok_or_else(wants)
    };
    Ok(View3d {
        heading: angle(heading)?,
        // The interactive app's tilt range.
        pitch: engine_pitch(angle(pitch)?).clamp(MIN_PITCH, MAX_PITCH),
        alt: None,
    })
}

/// Drive the pipeline until all visible tiles have been fetched and
/// drawn, or `timeout` elapses. True with the frame if it did.
///
/// The first `pipeline.render` call queues up tile fetches as a side
/// effect of `tile_cache::set_view`; subsequent iterations poll for
/// completed tiles and redraw when any arrive. We stop as soon as
/// `pipeline.is_tile_fetch_idle()` reports the backend has drained
/// both its queue and its in-flight set — at that point no further
/// tile arrivals are possible without another request.
fn wait_for_stable_frame(
    pipeline: &mut RenderPipeline,
    viewport: &Viewport,
    timeout: Duration,
) -> io::Result<(MapFrame, bool)> {
    let deadline = Instant::now() + timeout;

    // First render: probably empty (no tiles yet) but kicks off the
    // tile fetches by calling `tile_cache::set_view` internally.
    let mut last_frame = pipeline.render(viewport, &Default::default());
    let mut timed_out = false;

    loop {
        if Instant::now() >= deadline {
            timed_out = true;
            break;
        }

        if pipeline.poll_tiles()
            && let Some(f) = pipeline.render(viewport, &Default::default())
        {
            last_frame = Some(f);
        }

        if pipeline.is_tile_fetch_idle() {
            // Drain any tiles that landed between our last poll_tiles
            // and the idle check. A redraw may ask for more tiles, so
            // only an idle check after a quiet poll finalises.
            if pipeline.poll_tiles() {
                if let Some(f) = pipeline.render(viewport, &Default::default()) {
                    last_frame = Some(f);
                }
                continue;
            }
            break;
        }

        thread::sleep(POLL_STEP);
    }

    last_frame.map(|f| (f, timed_out)).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::TimedOut,
            format!(
                "no tiles loaded within {:?}; check network or raise --timeout-ms",
                timeout
            ),
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn view3d_takes_heading_and_pitch() {
        let v = parse_view3d("-30, 55").unwrap();
        assert_eq!((v.heading, v.user_pitch()), (-30.0, 55.0));
    }

    #[test]
    fn heading_takes_finite_degrees() {
        assert_eq!(parse_heading("-30"), Ok(-30.0));
        assert_eq!(parse_heading(" 200.5"), Ok(200.5));
        for bad in ["", "east", "nan", "inf"] {
            assert!(parse_heading(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn view3d_pitch_stays_in_the_app_range() {
        assert_eq!(parse_view3d("0,-30").unwrap().pitch, MAX_PITCH);
        assert_eq!(parse_view3d("0,90").unwrap().pitch, MIN_PITCH);
    }

    #[test]
    fn view3d_rejects_anything_else() {
        for bad in ["", "30", "30,", "30,35,b", "a,35", "nan,35", "0,inf"] {
            assert_eq!(
                parse_view3d(bad).unwrap_err(),
                "--3d wants HEADING,PITCH",
                "{bad}"
            );
        }
    }

    #[test]
    fn time_takes_an_offset_or_a_solar_time() {
        // 2026-12-16 07:40 UTC.
        let t = Sky::At(1_797_406_800);
        assert_eq!(parse_time("2026-12-16T16:40+09:00"), Ok(t));
        assert_eq!(parse_time("2026-12-16T07:40Z"), Ok(t));
        assert_eq!(parse_time("2026-12-16T07:40:00Z"), Ok(t));
        assert_eq!(parse_time("2026-12-15T21:40-10:00"), Ok(t));
        assert_eq!(parse_time("16:40"), Ok(Sky::SolarTime(16 * 60 + 40)));
        assert_eq!(parse_time("evening"), Ok(Sky::Look(SkyTime::Evening)));
        assert!(parse_time("dusk").is_err());
        for bad in [
            "16:40:30",
            "24:00",
            "2026-13-01T00:00Z",
            "2026-12-16T16:40",
            "dusk",
        ] {
            assert!(parse_time(bad).is_err(), "{bad}");
        }
    }
}
