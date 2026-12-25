//! Host-side runtime state surfaced to every Lua plugin.
//!
//! Not a Lua namespace — these are Rust structs that the
//! [`crate::api`] namespace userdatas read from / write to.
//! Lives outside `api/` so that directory stays pure 1:1 with Lua
//! namespaces.
//!
//! - [`LuaHostShared`] — read-mostly snapshot (attribution, built-in
//!   key rows, focused window, latest frame). Built once per Lua
//!   subsystem and Arc-cloned into each namespace userdata.
//! - [`LuaHostHandles`] — the camera mirror returned by
//!   [`crate::api::install`]; the host refreshes it on every redraw
//!   request.

use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

use ttymap_engine::map::render::frame::MapFrame;
use ttymap_engine::map::render::view3d::World;
use ttymap_engine::map::{Driver, Viewport};

/// Shared, mostly-immutable runtime data that every Lua plugin can
/// query via the `ttymap` global. Built once per Lua subsystem
/// and Arc-cloned into each namespace userdata that reads from it.
///
/// Why not upvalue prepend? With ~10 builtin plugins each needing
/// different runtime data, prepending bespoke `local _X = [[...]]`
/// per plugin meant per-plugin Rust glue. A shared accessor surface
/// keeps the bridge uniform: bundled and user plugins both see the
/// same `ttymap.*` API, and adding a new builtin requires zero Rust.
pub struct LuaHostShared {
    /// Tile provider's attribution string. `None` when the active
    /// `TileClient` has no attribution to display (custom backends
    /// without OSM data, mostly). Held behind a `Mutex` because the
    /// host builds the tile cache *after* `build_subsystem` (the
    /// engine needs the parsed `Config`, which the Lua bootstrap
    /// produces); the binary calls [`Self::set_attribution`] once
    /// the cache is up.
    pub attribution: Mutex<Option<String>>,
    /// `(name, keys, label)` of the built-in actions, for
    /// `ttymap.keymap.list()`. Filled once the live `KeyMap` is built,
    /// after `init.lua`; plugins read it lazily, so the brief empty
    /// stretch during registration is invisible.
    pub builtin_keys: Mutex<Vec<(String, Vec<String>, String)>>,
    /// Latest [`MapFrame`] drained from the render thread, mirrored
    /// here for Lua's read side (`ttymap.frame.to_ansi()`).
    /// `None` until the first frame arrives. App refreshes this on
    /// every `AppEvent::FrameReady` via [`crate::LuaHandle::set_current_frame`];
    /// it never crosses threads (single main-thread accessor) but
    /// uses `Mutex` for shape-uniformity with the other shared
    /// fields and to keep `LuaHostShared` Sync.
    pub current_frame: Mutex<Option<Arc<MapFrame>>>,
    /// What the latest frame loaded of the world, for `ttymap.world`.
    pub world: Mutex<Arc<World>>,
    /// Name and keys of the focused window, for `ttymap.window.focused()`.
    pub focused_window: Mutex<FocusedWindow>,
    /// Whether the open windows are hidden, for a card's `handle:show()`.
    pub windows_hidden: AtomicBool,
    /// Whether the run was started by a script, for `ttymap.scripted()`.
    pub scripted: AtomicBool,
}

pub type FocusedWindow = (&'static str, Vec<(String, String)>);

impl Default for LuaHostShared {
    fn default() -> Self {
        Self::new()
    }
}

impl LuaHostShared {
    pub fn new() -> Self {
        Self {
            attribution: Mutex::new(None),
            builtin_keys: Mutex::new(Vec::new()),
            current_frame: Mutex::new(None),
            world: Mutex::default(),
            focused_window: Mutex::default(),
            windows_hidden: AtomicBool::default(),
            scripted: AtomicBool::default(),
        }
    }

    /// Set the tile provider's attribution string. Called once by
    /// the binary after the tile cache spins up; reads from
    /// `ttymap.tile.attribution()` see the new value next call.
    pub fn set_attribution(&self, attribution: Option<String>) {
        if let Ok(mut slot) = self.attribution.lock() {
            *slot = attribution;
        }
    }

    /// Replace the built-in key rows. Called once during bootstrap,
    /// after init.lua has run (its `ttymap.keymap.set/del` mutations
    /// land in `KeybindingOverrides`, which the binary folds into the
    /// live `KeyMap` these rows come from).
    pub fn set_builtin_keys(&self, rows: Vec<(String, Vec<String>, String)>) {
        if let Ok(mut slot) = self.builtin_keys.lock() {
            *slot = rows;
        }
    }

    /// All-empty default for tests and registration-time loads that
    /// don't need real runtime data. The `ttymap.*` host surface
    /// still installs in a Lua state used only to capture the
    /// script's `register_*` call.
    pub fn empty() -> Arc<Self> {
        Arc::new(Self::new())
    }
}

/// What `ttymap.map.camera()` reads.
#[derive(Debug, Clone, Copy)]
pub struct ViewMirror {
    /// Centre, zoom and the 3D view being drawn.
    pub viewport: Viewport,
    /// 3D is on and not easing out: mode "3d" for Lua.
    pub mode_3d: bool,
    /// Who moves the camera.
    pub driver: Driver,
}

/// Shared state owned by the **shared Lua VM** (the single Lua state
/// that runs `init.lua`, every plugin's top-level `register_*` calls,
/// and every plugin callback for the program lifetime).
/// [`crate::api::install`] returns this **once** for the whole
/// subsystem.
///
/// Lua intents (`ttymap.map.set_camera`, window and palette
/// pushes, …) are not here: they ride the shared
/// [`OpsBuffer`](ttymap_tui::compositor::op::OpsBuffer) as
/// [`Op`](ttymap_tui::compositor::op::Op)s, and the App drains them.
pub struct LuaHostHandles {
    /// The latest camera mirrored from the host for
    /// `ttymap.map.camera()`. Same Arc held by the `ttymap.map`
    /// userdata (`HostMap`).
    pub view: Arc<Mutex<ViewMirror>>,
    /// Handlers Lua registered with `ttymap.ctl.handle`.
    pub ctl: std::rc::Rc<crate::api::ctl::CtlHandlers>,
    /// Flights and followers `ttymap.map.fly` / `:follow` started.
    pub drivers: std::rc::Rc<crate::api::map::Drivers>,
    /// What `ttymap.map.add_model` placed. Same Rc held by `HostMap`.
    pub objects: std::rc::Rc<std::cell::RefCell<crate::objects::Objects>>,
    /// What `ttymap.process.open` started. Same Rc held by `ttymap.process`.
    pub(crate) connections: std::rc::Rc<crate::api::connection::Connections>,
}
