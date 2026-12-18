use clap::{CommandFactory, Parser};
use ttymap_app::app::App;
use ttymap_app::app::frame_timer::FrameTimer;
use ttymap_cli::Command as Subcommand;
use ttymap_config::{AppDirs, Config};
use ttymap_engine::map::tile::TileSource;
use ttymap_shared::event::{Event, Level};
use ttymap_tui::app_event::AppEvent;
use ttymap_tui::input::thread::InputHandle;

#[derive(clap::Subcommand)]
enum Command {
    #[command(flatten)]
    Cli(Subcommand),

    /// Draw a `--record` file's frames as PNGs or a video (headless).
    Replay(Box<ttymap_app::replay::ReplayArgs>),
}

#[derive(Parser)]
#[command(
    name = "ttymap",
    about = "The world in your terminal. Pan it, tilt it into 3D, fly over it, and script all of it in Lua.",
    long_about = "The world in your terminal. Pan it, tilt it into 3D, fly over it, and script all of it in Lua.\n\n\
        Keys: h j k l or a mouse drag pan, a and z zoom, 3 tilts into 3D, f flies,\n\
        : opens every command, ? lists every key, q quits.\n\n\
        Settings and your plugins: init.lua in ttymap's config directory, ~/.config/ttymap/ on Linux.\n\
        Docs: https://kohei-wada.github.io/ttymap/",
    version
)]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,

    /// Initial latitude
    #[arg(long, allow_negative_numbers = true)]
    lat: Option<f64>,

    /// Initial longitude
    #[arg(long, allow_negative_numbers = true)]
    lon: Option<f64>,

    /// Initial zoom level
    #[arg(long, short)]
    zoom: Option<f64>,

    /// Run Lua after init.lua, for example
    /// 'require("plugin.bookmark").open("home")'
    #[arg(short = 'c', value_name = "LUA", allow_hyphen_values = true)]
    startup: Option<String>,

    /// Style preset (dark, bright)
    #[arg(long)]
    style: Option<String>,

    /// Tile source (openfreemap)
    #[arg(long)]
    source: Option<String>,

    /// Hide UI chrome: info readouts, scale bar, compass, attribution
    #[arg(long)]
    no_ui: bool,

    /// Run without a terminal: nothing is drawn to one and no keys are
    /// read. Drive it with `--listen` and `ttymap ctl`.
    #[arg(long)]
    headless: bool,

    /// The screen size in cells for `--headless`, COLSxROWS.
    #[arg(long, value_name = "COLSxROWS", requires = "headless",
          value_parser = ttymap_app::replay::parse_size, default_value = "80x24")]
    size: (u16, u16),

    /// Write every command sent to the map engine, with its time, to
    /// FILE for `ttymap replay`. It holds every place the camera went.
    #[arg(long, value_name = "FILE")]
    record: Option<std::path::PathBuf>,

    /// Write debug logs to ~/.local/state/ttymap/ttymap.log. Optional
    /// level argument: `--log` alone is `debug`; `--log info` /
    /// `--log trace` etc. select an explicit level. Without the flag
    /// no logger is installed (log macros become no-ops).
    #[arg(long, value_name = "LEVEL", num_args = 0..=1, default_missing_value = "debug")]
    log: Option<String>,

    /// Write every terminal event and the inputs ttymap makes of it,
    /// with its time, to ~/.local/state/ttymap/keys.log.
    #[arg(long)]
    key_log: bool,

    /// Take JSON requests (`ttymap ctl`), one per line, on a Unix socket
    /// (default: $TTYMAP_LISTEN, else $XDG_RUNTIME_DIR/ttymap.sock).
    /// Off unless given.
    #[cfg(unix)]
    #[arg(long, value_name = "PATH", num_args = 0..=1)]
    listen: Option<Option<std::path::PathBuf>>,

    /// Let the socket's `lua` method (`ttymap ctl lua`) run any Lua it
    /// is sent. Off unless given.
    #[cfg(unix)]
    #[arg(long, requires = "listen")]
    listen_lua: bool,
}

fn main() {
    let cli = Cli::parse();

    if cli.command.is_some() && cli.startup.is_some() {
        Cli::command()
            .error(
                clap::error::ErrorKind::ArgumentConflict,
                "-c cannot be used with a subcommand",
            )
            .exit();
    }

    // Nobody's terminal limits a headless screen's colors; an explicit
    // COLORTERM still sets them.
    if cli.headless && std::env::var_os("COLORTERM").is_none() {
        // SAFETY: no other thread runs yet.
        unsafe { std::env::set_var("COLORTERM", "truecolor") };
    }

    // Engine-worker is the headless subprocess role. It owns tile
    // cache + render thread + MapState; it doesn't load Lua and
    // needs XDG paths only for the log file (cache_dir comes via the
    // parent's Init message). Dispatch early so a missing / unresolvable runtime
    // never blocks the worker from booting.
    if matches!(cli.command, Some(Command::Cli(Subcommand::EngineWorker))) {
        // stderr is the TUI's screen, so a failed init just leaves the worker unlogged.
        if let Some(level) = cli.log.as_deref() {
            let _ = ttymap_app::logging::init_worker(level, AppDirs::resolve().as_ref());
        }
        ttymap_engine::run_as_subprocess();
    }

    // The control client needs neither the Lua runtime nor the XDG dirs.
    #[cfg(unix)]
    if let Some(Command::Cli(Subcommand::Ctl(args))) = cli.command {
        if let Err(e) = ttymap_cli::ctl::run(args) {
            eprintln!("ttymap ctl: {e}");
            std::process::exit(1);
        }
        return;
    }

    // Resolve XDG dirs once for the program (#362). All subsequent
    // consumers (logging, runtime path, lua http / storage, tile
    // cache) read from this single source rather than each calling
    // `ProjectDirs::from("", "", "ttymap")` independently.
    let dirs = AppDirs::resolve();

    // Logging is opt-in via `--log [LEVEL]`. Without the flag no
    // logger is registered and the `log::*!` macros are no-ops.
    // When set, logs land in ~/.local/state/ttymap/ttymap.log
    // (truncated on each launch, so debug sessions don't accumulate).
    // Init failure (state-dir missing, file open denied, logger
    // already installed by something earlier in the process) is
    // surfaced on stderr — the alternative was silent failure where
    // `--log` had no observable effect and no error to grep for.
    if let Some(level) = cli.log.as_deref()
        && let Err(e) = ttymap_app::logging::init(level, dirs.as_ref())
    {
        eprintln!("ttymap: --log requested but logging init failed: {e}");
    }

    // A replay takes everything it draws from the recording.
    if let Some(Command::Replay(args)) = cli.command {
        if let Err(e) = ttymap_app::replay::run(*args, dirs.map(|d| d.cache)) {
            eprintln!("ttymap {e}");
            std::process::exit(1);
        }
        return;
    }

    // Resolve runtime path before any Lua state spins up. Both the
    // interactive app and the `snap` subcommand reach for it; doing
    // this once at the top means we fail fast with a single error
    // message rather than hitting the same wall in two places.
    let runtime_path = match ttymap_lua::resolve_runtime_path(dirs.as_ref()) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("ttymap: {}", e);
            std::process::exit(1);
        }
    };
    ttymap_lua::set_runtime_path(runtime_path);

    // Subcommands run a single task and exit without booting the full
    // interactive app.
    if let Some(Command::Cli(cmd)) = cli.command {
        if let Err(e) = cmd.run(dirs) {
            eprintln!("error: {e}");
            std::process::exit(1);
        }
        return;
    }

    if let Err(e) = run_event_loop(cli, dirs) {
        eprintln!("Error: {e}");
        std::process::exit(1);
    }
}

/// Composition root: builds the event channel, every subsystem
/// (map / Lua), spawns the off-thread input / frame-timer peers,
/// then hands control to `App::run`. Every thread handle joins
/// in its `Drop` impl, so teardown is just RAII at end of scope.
fn run_event_loop(cli: Cli, dirs: Option<AppDirs>) -> Result<(), Box<dyn std::error::Error>> {
    // Pre-stamp resolved XDG dirs on the seed Config so every
    // subsystem (lua storage / http, engine cache, ...) that reads
    // `config.dirs` during `build_subsystem` sees the same values.
    // `read_back` clones `defaults` and overrides only `opt.*`
    // fields, so dirs flows through transparently.
    //
    // `Config::default()` is the app-side seed — it ships Berlin
    // for the initial viewport (engine itself has no opinion).
    let defaults = Config {
        dirs: dirs.clone(),
        ..Default::default()
    };

    // Lua bootstrap runs first — `build_subsystem` creates the VM,
    // installs the API, and runs the init.lua chain (which `require`s
    // every bundled plugin). The tile cache spins up next; its
    // attribution string is fed back into the Lua-side shared cell
    // via `set_attribution` so `ttymap.tile.attribution()` returns
    // the live value.
    let (lua_subsystem, mut config, keymap) =
        match ttymap_lua::build_subsystem(defaults, cli.startup.as_deref()) {
            Ok(built) => built,
            Err(e) => {
                eprintln!("ttymap: -c: {e}");
                std::process::exit(1);
            }
        };

    if let Some(v) = cli.lat {
        config.map.lat = Some(v);
    }
    if let Some(v) = cli.lon {
        config.map.lon = Some(v);
    }
    if let Some(v) = cli.zoom {
        config.map.zoom = Some(v);
    }
    if let Some(v) = cli.style {
        // Unknown values get normalised to "dark" by the styler's
        // fallback at construction time; just hand the raw string in.
        config.engine.render.style = v;
    }
    let source_notice = cli.source.as_deref().and_then(TileSource::removed_notice);
    if let Some(v) = cli.source {
        config.engine.tile.source = TileSource::from_name(&v);
    }
    if cli.no_ui {
        config.runtime.show_ui = false;
    }

    log::info!(
        "starting ttymap: lat={:?}, lon={:?}",
        config.map.lat,
        config.map.lon
    );

    let (event_tx, event_rx) = std::sync::mpsc::channel();
    if let Some(notice) = source_notice {
        log::warn!("--source: {notice}");
        let _ = event_tx.send(AppEvent::Bus(Event::Notify {
            message: format!("--source: {notice}"),
            level: Level::Warn,
        }));
    }

    #[cfg(unix)]
    let _control = match cli.listen {
        Some(path) => {
            let path = path
                .or_else(ttymap_app::control::default_socket_path)
                .ok_or("--listen: no PATH given and neither $TTYMAP_LISTEN nor $XDG_RUNTIME_DIR is set")?;
            Some(
                ttymap_app::control::ControlListener::bind(
                    path.clone(),
                    event_tx.clone(),
                    cli.listen_lua,
                )
                .map_err(|e| format!("--listen {}: {e}", path.display()))?,
            )
        }
        None => None,
    };

    // Active theme — owned by App, consumed by the map only at
    // construction (initial styler) and on theme switch.
    let theme_id = ttymap_tui::theme::ThemeId::from_name(&config.engine.render.style);

    // Engine doesn't depend on crossterm; the binary owns the
    // terminal-size probe and hands cols/rows to the engine
    // subprocess via the Init handshake.
    let (cols, rows) = if cli.headless {
        cli.size
    } else {
        crossterm::terminal::size().unwrap_or((80, 24))
    };

    // Spawn the engine as a `ttymap engine-worker` child. The same
    // binary becomes a headless engine in that role (argv-dispatched
    // at the top of `main`), talks to us over stdin/stdout, and
    // streams MapFrames back onto the AppEvent channel via
    // EngineHandle's reader thread. `EngineHandle::Drop` does the
    // cooperative shutdown + child reap at end of scope.
    //
    // `cache_dir` flows in via the Init handshake (#362) — engine
    // itself never resolves XDG paths. `cache.tiles == false` and
    // a missing AppDirs both surface as None here.
    let cache_dir = config
        .dirs
        .as_ref()
        .filter(|_| config.engine.cache.tiles)
        .map(|d| d.cache.clone());
    let (width, height) = ttymap_engine::map::render::canvas_size(cols, rows);
    let recorder = cli
        .record
        .as_deref()
        .map(|path| {
            ttymap_app::record::Recorder::create(path)
                .map_err(|e| format!("--record {}: {e}", path.display()))
        })
        .transpose()?;
    let map = ttymap_app::engine_handle::EngineHandle::spawn(
        &config.engine,
        cache_dir,
        width,
        height,
        theme_id,
        event_tx.clone(),
        recorder,
    )?;

    // App owns the only camera (see the field doc on `App::map_state`).
    let map_state = ttymap_engine::map::state::MapState::new(
        ttymap_engine::map::state::MapStateOptions {
            initial_lon: config.map.lon.unwrap_or(0.0),
            initial_lat: config.map.lat.unwrap_or(0.0),
            initial_zoom: config.map.zoom,
            zoom_step: config.map.zoom_step,
            max_zoom: config.map.max_zoom,
        },
        width,
        height,
    );

    let lua = lua_subsystem;
    lua.handle.set_attribution(map.attribution.clone());

    // Palette is a built-in (not a plugin): wrap the live Lua
    // registry as a `PaletteIndex` and let `palette::install`
    // build a `CommandSeed` around it, then append the `:`
    // activation to a fresh built-ins Vec. Must run after every
    // plugin's register call so the seed sees them.
    let mut builtin_activations: Vec<ttymap_tui::compositor::Activation> = Vec::new();
    let palette_index: std::rc::Rc<dyn ttymap_tui::compositor::PaletteIndex> =
        std::rc::Rc::new(ttymap_lua::LuaActivationIndex::new(lua.registry.clone()));
    ttymap_tui::palette::install(&keymap, &mut builtin_activations, palette_index);

    let mut app = App::new(
        config,
        keymap,
        theme_id,
        map_state,
        map,
        builtin_activations,
        lua,
    );

    if cli.headless {
        let mut terminal = ttymap_app::terminal::headless(cols, rows);
        let _frame_timer = FrameTimer::spawn(event_tx.clone(), app.poll_timeout());
        log::info!("headless event loop started at {cols}x{rows}");
        return app
            .run(&mut terminal, &event_rx, &event_tx)
            .map_err(Into::into);
    }

    let mut terminal = ttymap_app::terminal::init()?;
    crossterm::execute!(std::io::stdout(), crossterm::event::EnableMouseCapture)?;
    // Push the kitty keyboard protocol's DISAMBIGUATE flag so
    // C-j arrives as `Char('j') + CONTROL` instead of being
    // collapsed onto `Enter` (= ASCII LF = legacy C-j). Required
    // for the C-j / C-k focus-cycle keybind to be distinct from
    // Enter (palette submit, plugin "jump"). REPORT_EVENT_TYPES adds
    // the releases a plugin key's `on_release` waits for, and focus
    // reports let go of held keys when the terminal loses focus. If
    // the terminal doesn't speak the protocol the push is a no-op; we
    // ignore the error so non-supporting terminals still boot.
    let kitty_pushed = crossterm::execute!(
        std::io::stdout(),
        crossterm::event::PushKeyboardEnhancementFlags(
            crossterm::event::KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES
                | crossterm::event::KeyboardEnhancementFlags::REPORT_EVENT_TYPES
        )
    )
    .is_ok();
    let _ = crossterm::execute!(std::io::stdout(), crossterm::event::EnableFocusChange);

    let key_log = match cli.key_log.then_some(dirs.as_ref()).flatten() {
        Some(d) => {
            std::fs::create_dir_all(&d.state)?;
            Some(std::fs::File::create(d.state.join("keys.log"))?)
        }
        None => None,
    };
    let _input = InputHandle::spawn(event_tx.clone(), app.poll_timeout(), key_log);
    let _frame_timer = FrameTimer::spawn(event_tx.clone(), app.poll_timeout());

    log::info!("event loop started");
    // Capture the result so terminal teardown runs on both success and
    // error paths. Without this, an Err from `app.run` would short-
    // circuit via `?` and skip the kitty / mouse-capture / ratatui
    // restore below — leaving the terminal in raw mode + alternate
    // screen while main's error-print fires.
    let run_result = app.run(&mut terminal, &event_rx, &event_tx);
    log::info!("event loop ended");
    // Lets the last frame finish before the terminal is set back.
    drop(terminal);

    if kitty_pushed {
        let _ = crossterm::execute!(
            std::io::stdout(),
            crossterm::event::PopKeyboardEnhancementFlags
        );
    }
    let _ = crossterm::execute!(std::io::stdout(), crossterm::event::DisableFocusChange);
    let _ = crossterm::execute!(std::io::stdout(), crossterm::event::DisableMouseCapture);
    ratatui::restore();
    log::info!("terminal restored, exiting");
    run_result.map_err(Into::into)
}
