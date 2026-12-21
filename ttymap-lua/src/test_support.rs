//! What the crate's tests share: a VM with the `ttymap` global, a blank
//! map to draw on, and the paths and directories they run against.

use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use mlua::Lua;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ttymap_config::AppDirs;
use ttymap_engine::map::render::frame::MapFrame;
use ttymap_shared::event::EventBus;
use ttymap_tui::compositor::op::{OpsBuffer, new_ops_buffer};
use ttymap_tui::grid::Grid;
use ttymap_tui::theme::{DARK, UiTheme};

use crate::host::{LuaHostHandles, LuaHostShared};
use crate::registrar::LuaRegistryHandle;
use crate::tick::TickRegistry;
use crate::{LuaHandle, new_lua, new_lua_registry};

/// A Lua VM with the `ttymap` global installed, and the host state it
/// was installed against.
pub(crate) struct Vm {
    pub lua: Lua,
    pub shared: Arc<LuaHostShared>,
    pub ops: OpsBuffer,
    pub bus: Rc<EventBus>,
    pub ticks: Rc<TickRegistry>,
    pub registry: LuaRegistryHandle,
    pub handles: LuaHostHandles,
}

impl Vm {
    /// [`new_lua`] over the in-repo runtime, without per-user directories.
    pub fn new() -> Self {
        Self::with_dirs(None)
    }

    pub fn with_dirs(dirs: Option<&AppDirs>) -> Self {
        crate::runtimepath::ensure_runtime_path_for_tests();
        Self::install(new_lua(), dirs)
    }

    /// Install the `ttymap` global into `lua`.
    pub fn install(lua: Lua, dirs: Option<&AppDirs>) -> Self {
        let shared = LuaHostShared::empty();
        let ops = new_ops_buffer();
        let bus = Rc::new(EventBus::default());
        let ticks = Rc::new(TickRegistry::default());
        let registry = new_lua_registry();
        let handles = crate::api::install(
            &lua,
            shared.clone(),
            ops.clone(),
            bus.clone(),
            ticks.clone(),
            registry.clone(),
            dirs,
        )
        .expect("install ttymap");
        Self {
            lua,
            shared,
            ops,
            bus,
            ticks,
            registry,
            handles,
        }
    }

    #[track_caller]
    pub fn exec(&self, code: &str) {
        exec(&self.lua, code);
    }

    /// The handle the App would tick and drain this VM through.
    pub fn handle(&self) -> LuaHandle {
        LuaHandle::new(
            self.ticks.clone(),
            None,
            self.ops.clone(),
            self.shared.clone(),
        )
    }
}

/// Run `code`, failing the test with Lua's message.
#[track_caller]
pub(crate) fn exec(lua: &Lua, code: &str) {
    if let Err(e) = lua.load(code).exec() {
        panic!("{e}");
    }
}

/// Run `prelude`, then `body`, in a fresh [`Vm`].
#[track_caller]
pub(crate) fn run(prelude: &str, body: &str) -> Vm {
    let vm = Vm::new();
    vm.exec(prelude);
    vm.exec(body);
    vm
}

/// The map's cells and the grid a frame draws over them.
pub(crate) struct Canvas {
    pub map: Buffer,
    pub grid: Grid,
}

impl Canvas {
    pub fn new(area: Rect) -> Self {
        Self {
            map: Buffer::empty(area),
            grid: Grid::new(area),
        }
    }

    /// Lay what was drawn over the map, and start a new grid.
    pub fn show(&mut self) {
        self.grid.draw(&mut self.map);
        self.grid = Grid::new(self.map.area);
    }
}

impl std::ops::Deref for Canvas {
    type Target = Buffer;
    fn deref(&self) -> &Buffer {
        &self.map
    }
}

impl std::ops::DerefMut for Canvas {
    fn deref_mut(&mut self) -> &mut Buffer {
        &mut self.map
    }
}

/// A blank `w`×`h` map at zoom 1.
pub(crate) fn fixture(w: u16, h: u16) -> (Canvas, Rect, MapFrame, UiTheme) {
    let area = Rect::new(0, 0, w, h);
    let frame = MapFrame {
        zoom: 1.0,
        ..MapFrame::new(Vec::new(), w, h)
    };
    (Canvas::new(area), area, frame, UiTheme::from_palette(&DARK))
}

/// Per-user directories under `root`.
pub(crate) fn app_dirs(root: &Path) -> AppDirs {
    AppDirs {
        config: root.join("config"),
        data: root.join("data"),
        cache: root.join("cache"),
        state: root.join("state"),
    }
}

/// An empty directory under the system's temp dir; `unique` keeps
/// parallel tests apart.
pub(crate) fn temp_dir(unique: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("ttymap-lua-test-{unique}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("mkdir temp dir");
    dir
}

/// The `lua/` of the plugins that are fetched rather than shipped.
pub(crate) fn fetched_plugins() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../plugins/lua")
}

/// The `lua/` of `repo` in the checkouts CI's org-plugins job fetches.
pub(crate) fn org_plugin(repo: &str) -> PathBuf {
    let root = std::env::var("TTYMAP_ORG_PLUGINS").expect("TTYMAP_ORG_PLUGINS");
    Path::new(&root).join(repo).join("lua")
}
