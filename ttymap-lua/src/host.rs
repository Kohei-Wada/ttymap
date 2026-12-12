//! Host-side runtime state surfaced to every Lua plugin.
//!
//! Not a Lua namespace — these are Rust structs that the
//! [`crate::api`] namespace userdatas read from / write to.
//! Lives at `lua/` (not `lua/api/`) so the `api/` directory stays
//! pure 1:1 with Lua namespaces.
//!
//! - [`LuaHostShared`] — read-mostly snapshot (attribution, built-in
//!   key rows, focused window, frame hint). Built once in [`crate::app::App::new`]
//!   and Arc-cloned into each namespace userdata.
//! - [`LuaHostHandles`] — per-plugin handle pair returned by
//!   [`crate::api::install`]; the host refreshes `center` /
//!   `zoom` from any dispatch path that carries a `Window`.

use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

use ttymap_engine::geo::LonLat;
use ttymap_engine::map::render::frame::MapFrame;

/// Shared, mostly-immutable runtime data that every Lua plugin can
/// query via the `ttymap` global. Built once in [`crate::app::App::new`]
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
    /// here for Lua's read side (`ttymap.api.frame.to_ansi()`).
    /// `None` until the first frame arrives. App refreshes this on
    /// every `AppEvent::FrameReady` via [`crate::LuaHandle::set_current_frame`];
    /// it never crosses threads (single main-thread accessor) but
    /// uses `Mutex` for shape-uniformity with the other shared
    /// fields and to keep `LuaHostShared` Sync.
    pub current_frame: Mutex<Option<MapFrame>>,
    /// Name and keys of the focused window, for `ttymap.api.window.focused()`.
    pub focused_window: Mutex<FocusedWindow>,
    /// Text a plugin set with `ttymap.api.frame.set_hint`, drawn on
    /// the map's frame.
    pub frame_hint: Mutex<Option<String>>,
    /// Whether the open windows are hidden, for a card's `handle:show()`.
    pub windows_hidden: AtomicBool,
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
            focused_window: Mutex::default(),
            frame_hint: Mutex::default(),
            windows_hidden: AtomicBool::default(),
        }
    }

    /// Set the tile provider's attribution string. Called once by
    /// the binary after the tile cache spins up; reads from
    /// `ttymap.tile:attribution()` see the new value next call.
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

/// Channels + shared state owned by the **shared Lua VM** (the
/// single Lua state that runs `init.lua`, every plugin's top-level
/// `register_*` calls, and every plugin callback for the program
/// lifetime). [`crate::api::install`] returns this **once** for
/// the whole subsystem; every plugin reads the same `center` /
/// `zoom` cells.
///
/// - **UserCommand sender** (not part of these handles) — every
///   fire-and-forget Lua intent (`ttymap.map:jump` / `:zoom(level)` /
///   `:fly_to` / `ttymap.api.frame.export`) is pre-built into an
///   [`ttymap_shared::UserCommand`] on the Lua side and pushed through a
///   `Sender<UserCommand>` that every plugin clones from the **single**
///   App-level channel. The receiver lives directly on `App`; a single
///   drain per frame covers every plugin's intents.
/// - `center` / `zoom` — shared with `ttymap.map`'s userdata so
///   `ttymap.map:center()` and `:zoom()` return the live values.
///   Components refresh them on each dispatch path that carries a
///   `Window`.
///
/// Component pushes from `ttymap.api.window.open` /
/// `ttymap.api.palette.open` no longer live here — they ride the
/// shared [`OpsBuffer`](ttymap_tui::compositor::op::OpsBuffer) as
/// [`Op::Push`](ttymap_tui::compositor::op::Op::Push) and the App drains them
/// alongside [`Op::Close`](ttymap_tui::compositor::op::Op::Close).
pub struct LuaHostHandles {
    pub center: Arc<Mutex<LonLat>>,
    /// Latest zoom level mirrored from the host so
    /// `ttymap.map:zoom()` (no-arg getter form) returns the current
    /// zoom from any callback context. Same Arc held by the
    /// `ttymap.map` userdata (`HostMap`); refreshed on the dispatch
    /// paths that also refresh `center`.
    pub zoom: Arc<Mutex<f64>>,
    /// Whether the map is in 3D, for `ttymap.map:is_3d()`; refreshed with `center`.
    pub is_3d: Arc<Mutex<bool>>,
}
