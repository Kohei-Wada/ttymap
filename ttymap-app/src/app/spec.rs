//! `ttymap test`: runs a plugin's spec files, each test in a fresh App
//! with no engine. Frames are blank maps of the camera's view, the
//! clock moves only as a test steps it, and HTTP is answered from what
//! the test saved.

use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use clap::Args;
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ttymap_config::{AppDirs, Config};
use ttymap_engine::map::render::frame::{MapCell, MapFrame};
use ttymap_engine::map::state::MapState;
use ttymap_engine::theme::Indexed;
use ttymap_lua::spec::{Ask, Turn};
use ttymap_shared::input::{Input, KeyKind};
use ttymap_shared::key::{KeyEvent, KeyModifiers};
use ttymap_tui::app_event::AppEvent;
use ttymap_tui::input::release;
use ttymap_tui::theme::ThemeId;

use super::{App, screen};
use crate::engine_handle::EngineHandle;

#[derive(Args)]
pub struct TestArgs {
    /// The plugin's repository; its tests are `test/*_spec.lua`.
    #[arg(default_value = ".")]
    pub dir: PathBuf,

    /// The plugin to load where it is not named like the repository,
    /// as `main` in `ttymap.pack`.
    #[arg(long)]
    pub main: Option<String>,
}

const COLS: u16 = 80;
const ROWS: u16 = 24;
/// Where `ttymap.clock()` starts in every test: 2026-01-01 12:00 UTC.
const START: f64 = 1_767_268_800.0;

/// Run the tests and print each; `Ok(false)` when one failed.
/// `dirs` are the user's, read only to leave out their config layer.
pub fn run(args: TestArgs, dirs: Option<&AppDirs>) -> Result<bool, String> {
    let dir = args
        .dir
        .canonicalize()
        .map_err(|e| format!("{}: {e}", args.dir.display()))?;
    let specs = spec_files(&dir)?;
    let runtime = ttymap_lua::resolve_runtime_path(dirs)
        .map_err(|e| e.to_string())?
        .into_iter()
        .find(|layer| dirs.is_none_or(|d| *layer != d.config))
        .ok_or("no ttymap runtime but the user's config")?
        .canonicalize()
        .map_err(|e| e.to_string())?;
    ttymap_lua::set_runtime_path(vec![runtime.clone()]);
    let saved = ttymap_lua::api::http::answer_from_saved();
    ttymap_lua::tick::fix_wall_clock(START);
    let root = std::env::temp_dir().join(format!("ttymap-test-{}", std::process::id()));
    // Lua finds the user's init.lua through these, not through `AppDirs`.
    for (var, dir) in [
        ("XDG_CONFIG_HOME", "config"),
        ("XDG_DATA_HOME", "data"),
        ("XDG_CACHE_HOME", "cache"),
        ("XDG_STATE_HOME", "state"),
    ] {
        // SAFETY: no other thread runs yet.
        unsafe { std::env::set_var(var, root.join(dir)) };
    }
    let init = init_lua(&runtime, &dir, args.main.as_deref());
    std::env::set_current_dir(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;

    let result = (|| {
        let (mut passed, mut failed) = (0, 0);
        for (file, name) in &specs {
            let names = TestApp::new(&root, &init)?.app.lua.spec_names(file, name)?;
            for (i, test) in names.iter().enumerate() {
                saved.clear();
                let outcome = TestApp::new(&root, &init).and_then(|mut t| t.run(file, name, i));
                match outcome {
                    Ok(()) => {
                        passed += 1;
                        println!("ok   {name}: {test}");
                    }
                    Err(why) => {
                        failed += 1;
                        println!("FAIL {name}: {test}");
                        for line in why.lines() {
                            println!("     {line}");
                        }
                    }
                }
            }
        }
        println!("{passed} passed, {failed} failed");
        Ok(failed == 0)
    })();
    let _ = std::fs::remove_dir_all(&root);
    result
}

/// `test/*_spec.lua` under `dir`, sorted, each with the name it is
/// shown by.
fn spec_files(dir: &Path) -> Result<Vec<(PathBuf, String)>, String> {
    let tests = dir.join("test");
    let mut files: Vec<_> = std::fs::read_dir(&tests)
        .map_err(|e| format!("{}: {e}", tests.display()))?
        .filter_map(|entry| {
            entry
                .ok()
                .map(|e| e.file_name().to_string_lossy().into_owned())
        })
        .filter(|name| name.ends_with("_spec.lua"))
        .collect();
    files.sort();
    if files.is_empty() {
        return Err(format!("no *_spec.lua in {}", tests.display()));
    }
    Ok(files
        .into_iter()
        .map(|f| (tests.join(&f), format!("test/{f}")))
        .collect())
}

/// The init.lua of a test: the plugin in `dir`, declared as a user
/// declares it, and none of the default repositories. Its `lua/` and
/// `test/` come right after `runtime`'s. Its `setup` is left to the test.
fn init_lua(runtime: &Path, dir: &Path, main: Option<&str>) -> String {
    let repo: String = dir
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '.' || c == '_' {
                c
            } else {
                '-'
            }
        })
        .collect();
    let main = main.map_or("nil".to_string(), |m| format!("{m:?}"));
    format!(
        r#"local runtime, own = [==[{runtime}/lua/?/init.lua;]==], [==[{dir}/lua/?.lua;{dir}/lua/?/init.lua;{dir}/test/?.lua;]==]
local _, at = package.path:find(runtime, 1, true)
package.path = package.path:sub(1, at) .. own .. package.path:sub(at + 1)
local list = {{}}
for _, d in ipairs(require "ttymap.pack.defaults") do list[#list + 1] = {{ d.source, enabled = false }} end
list[#list + 1] = {{ "test/{repo}", dir = [==[{dir}]==], main = {main}, config = function() end }}
require("ttymap.pack").setup(list)
"#,
        runtime = runtime.display(),
        dir = dir.display()
    )
}

struct TestApp {
    app: App,
    terminal: Terminal<TestBackend>,
    started: Instant,
    clock: Duration,
    events: std::sync::mpsc::Sender<AppEvent>,
}

impl TestApp {
    /// An App over fresh directories under `root`, with `init` as the
    /// user's init.lua. Fails when the plugin did not load.
    fn new(root: &Path, init: &str) -> Result<Self, String> {
        let _ = std::fs::remove_dir_all(root);
        let dirs = AppDirs {
            config: root.join("config/ttymap"),
            data: root.join("data/ttymap"),
            cache: root.join("cache/ttymap"),
            state: root.join("state/ttymap"),
        };
        std::fs::create_dir_all(&dirs.config).map_err(|e| e.to_string())?;
        std::fs::write(dirs.config.join("init.lua"), init).map_err(|e| e.to_string())?;
        let defaults = Config {
            dirs: Some(dirs),
            ..Default::default()
        };
        let (lua, config, keymap) =
            ttymap_lua::build_subsystem(defaults, None).map_err(|e| e.to_string())?;
        lua.handle.set_scripted(true);
        let mut builtin = Vec::new();
        let index: Rc<dyn ttymap_tui::compositor::PaletteIndex> =
            Rc::new(ttymap_lua::LuaActivationIndex::new(lua.registry.clone()));
        ttymap_tui::palette::install(&keymap, &mut builtin, index);
        let theme_id = ThemeId::from_name(&config.engine.render.style);
        let (width, height) = ttymap_engine::map::render::canvas_size(COLS, ROWS);
        let map_state = MapState::new(config.map.state_options(), width, height);
        let (tx, _) = std::sync::mpsc::channel();
        let app = App::new(
            config,
            keymap,
            theme_id,
            map_state,
            EngineHandle::detached(tx.clone()),
            builtin,
            lua,
        );
        let loaded = app.lua.ctl_eval(
            r#"local p = require("ttymap.pack").list().packages[1]
            local plugin = p and p.plugins[1]
            if plugin and plugin.state == "loaded" then return nil end
            return p and (p.message or (plugin and plugin.name .. " " .. plugin.state)) or "not declared""#,
        )?;
        if let Some(why) = loaded.as_str() {
            return Err(format!("the plugin did not load: {why}"));
        }
        let Ok(terminal) = Terminal::new(TestBackend::new(COLS, ROWS));
        Ok(Self {
            started: app.lua.epoch(),
            app,
            terminal,
            clock: Duration::ZERO,
            events: tx,
        })
    }

    fn run(&mut self, file: &Path, name: &str, index: usize) -> Result<(), String> {
        let mut spec = self.app.lua.start_spec(file, name, index)?;
        self.frame(0.0);
        let mut screen = None;
        loop {
            match spec.resume(screen.take()) {
                Turn::Done(outcome) => return outcome,
                Turn::Ask(Ask::Keys(keys)) => {
                    for key in keys {
                        self.app.handle_key_event(key);
                        self.frame(1.0 / 60.0);
                    }
                }
                Turn::Ask(Ask::Release(keys)) => {
                    for key in keys {
                        let key = KeyEvent::new(release::key_id(key.code), KeyModifiers::NONE);
                        self.app.handle_input(Input::ReportsReleases, &self.events);
                        self.app
                            .handle_input(Input::Key(key, KeyKind::Release), &self.events);
                        self.frame(1.0 / 60.0);
                    }
                }
                Turn::Ask(Ask::Step { frames, dt }) => {
                    for _ in 0..frames {
                        self.frame(dt);
                    }
                }
                Turn::Ask(Ask::Screen) => {
                    screen = Some(screen::text(self.terminal.backend().buffer()));
                }
            }
        }
    }

    /// One frame `dt` seconds after the last: the camera eases, the
    /// engine's stand-in draws a blank map of the view, and it paints.
    fn frame(&mut self, dt: f64) {
        self.clock += Duration::from_secs_f64(dt);
        if self.app.map_state.easing() {
            self.app.advance_camera(dt);
        }
        let view = self.app.map_state.viewport();
        let (cols, rows) = (COLS, ROWS);
        let cell = MapCell {
            ch: ' ',
            fg: Indexed(7),
            bg: Indexed(0),
        };
        let frame = MapFrame {
            center: view.center,
            zoom: view.zoom,
            heading: view.heading,
            view3d: view.view3d,
            aspect: view.aspect,
            ..MapFrame::new(
                vec![cell; usize::from(cols) * usize::from(rows)],
                cols,
                rows,
            )
        };
        self.app.accept_frame(frame, self.app.frame_draw + 1);
        let Ok(()) = self
            .app
            .paint_at(self.started + self.clock, &mut self.terminal);
    }
}
