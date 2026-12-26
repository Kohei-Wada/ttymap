//! Application configuration — the runtime-shape struct populated
//! from `~/.config/ttymap/init.lua` (`ttymap.opt.<section>.<field>`
//! and `ttymap.keymap.set`).
//!
//! Split with the engine: [`ttymap_engine::Config`] owns the
//! render/cache/tile subset the rendering engine actually consumes;
//! this struct wraps it with the camera's settings ([`MapConfig`]) and
//! binary-only knobs (runtime, keybinding overrides). Engine-side
//! fields are reached via `config.engine.<sub>.<field>`.
//!
//! The actual loader lives in
//! [`crate::lua::build_subsystem`] (and the snap-only
//! `read_init_lua_config_only` helper in
//! [`crate::lua::init_lua`]). This module just owns the struct
//! definitions and their `Default` impls (which act as the seed
//! Lua starts from).

pub mod dirs;

use std::collections::HashMap;

pub use dirs::AppDirs;
pub use ttymap_engine::config::{CacheConfig, RenderConfig};
use ttymap_engine::map::MapStateOptions;
use ttymap_engine::map::tile::TileSource;

/// Raw keybinding overrides built up from `ttymap.keymap.set(...)` /
/// `ttymap.keymap.del(...)` calls in `init.lua`. Keys are
/// `MapAction::config_name` strings (e.g. `"pan_left"`); values
/// replace the default bindings for that action (wrapped as
/// `UserCommand::Map` internally). Folded into a live
/// `ttymap_tui::input::KeyMap` via `KeyMap::with_overrides`.
///
/// Lives in `ttymap-config` (not core or tui) because keybindings
/// are user-supplied settings — same conceptual category as
/// [`RuntimeConfig`] fields, just expressed as a name → keys map
/// rather than struct fields. `ttymap-tui::input::KeyMap` accepts
/// the raw `HashMap<String, Vec<String>>` shape directly so it
/// doesn't have to depend on this crate.
pub type KeybindingOverrides = HashMap<String, Vec<String>>;

#[derive(Clone, Default)]
pub struct Config {
    /// Engine-side settings consumed by the map / render pipeline.
    pub engine: ttymap_engine::Config,
    pub map: MapConfig,
    pub runtime: RuntimeConfig,
    /// Resolved XDG directories for the `ttymap` brand. `None` only
    /// in pathological environments where `directories::ProjectDirs`
    /// can't find a home (CI sandboxes with `$HOME` unset, mostly).
    /// The composition root (`ttymap-app/src/main.rs`,
    /// `ttymap-cli/src/snap.rs`) calls `AppDirs::resolve()` once at
    /// startup and pre-stamps this field before any subsystem boots,
    /// so consumers (engine cache, lua http / storage, runtime path
    /// resolver, log file) read the same paths.
    pub dirs: Option<AppDirs>,
}

/// The start-up flags the app and `snap` share. A flag left out keeps
/// the value init.lua set.
#[derive(Default)]
pub struct Flags {
    pub lat: Option<f64>,
    pub lon: Option<f64>,
    pub zoom: Option<f64>,
    pub style: Option<String>,
    pub source: Option<String>,
}

impl Config {
    /// Sets what `flags` gives. Returns what to tell the user about a
    /// removed `--source`.
    pub fn apply(&mut self, flags: Flags) -> Option<String> {
        if let Some(v) = flags.lat {
            self.map.lat = Some(v);
        }
        if let Some(v) = flags.lon {
            self.map.lon = Some(v);
        }
        if let Some(v) = flags.zoom {
            self.map.zoom = Some(v);
        }
        if let Some(v) = flags.style {
            // The styler turns an unknown name into "dark".
            self.engine.render.style = v;
        }
        let source = flags.source?;
        self.engine.tile.source = TileSource::from_name(&source);
        TileSource::removed_notice(&source)
    }
}

impl MapConfig {
    /// The camera this config starts.
    pub fn state_options(&self) -> MapStateOptions {
        MapStateOptions {
            initial_lon: self.lon.unwrap_or(0.0),
            initial_lat: self.lat.unwrap_or(0.0),
            initial_zoom: self.zoom,
            zoom_step: self.zoom_step,
            max_zoom: self.max_zoom,
        }
    }
}

/// The camera's settings. The parent owns the camera (`MapState`), so
/// none of this goes to the engine.
#[derive(Clone, Debug)]
pub struct MapConfig {
    /// Start latitude and longitude: `--lat/--lon`, `--here` or
    /// `ttymap.opt.map.{lat,lon}`, else Berlin.
    pub lat: Option<f64>,
    pub lon: Option<f64>,
    pub zoom: Option<f64>,
    pub max_zoom: f64,
    pub zoom_step: f64,
    /// How many times taller than wide a terminal cell is:
    /// `ttymap.opt.render.cell_aspect`. `None` asks the terminal.
    pub cell_aspect: Option<f64>,
}

impl Default for MapConfig {
    fn default() -> Self {
        Self {
            lat: Some(52.51298),
            lon: Some(13.42012),
            zoom: None,
            max_zoom: 18.0,
            zoom_step: 0.2,
            cell_aspect: None,
        }
    }
}

#[derive(Clone)]
pub struct RuntimeConfig {
    /// Main event-loop wake interval in milliseconds. Lower = more
    /// responsive input and smoother animation but higher idle CPU.
    /// 50 ms (20 Hz) balances input-latency imperceptibility against
    /// per-tick `ui::compose` cost.
    pub poll_timeout_ms: u64,
    /// Minimum interval between overlay-driven redraws in
    /// milliseconds. Plugins can push polylines every tick at the
    /// poll rate; the App rate-limits the resulting full-tile re-
    /// renders to this interval. Lower = smoother animation but
    /// higher render-thread CPU. 100 ms (10 Hz) is enough for typical
    /// growing-line animations.
    pub overlay_redraw_ms: u64,
    /// Width (terminal cells) of the windows at the left and right.
    /// Configurable from Lua: `ttymap.opt.runtime.window_width = 60`.
    pub window_width: u16,
    /// Show the always-on chrome: info readouts, scale bar, compass
    /// and attribution. Disable with `--no-ui` or
    /// `ttymap.opt.runtime.show_ui = false` for a bare map.
    pub show_ui: bool,
    /// The program that starts the engine, as words, run without a
    /// shell: `ttymap.opt.runtime.engine_command`. `None` starts this
    /// binary's own `engine-worker`.
    pub engine_command: Option<Vec<String>>,
}

impl Default for RuntimeConfig {
    fn default() -> Self {
        Self {
            poll_timeout_ms: 50,
            overlay_redraw_ms: 100,
            window_width: 40,
            show_ui: true,
            engine_command: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_config_matches_expected_seeds() {
        let cfg = Config::default();
        assert_eq!(cfg.map.max_zoom, 18.0);
        assert_eq!(cfg.engine.render.style, "dark");
        assert_eq!(cfg.engine.cache.memory_tiles, 512);
        assert_eq!(cfg.runtime.poll_timeout_ms, 50);
        assert_eq!(cfg.runtime.overlay_redraw_ms, 100);
        assert_eq!(cfg.runtime.window_width, 40);
        assert!(cfg.runtime.show_ui);
    }

    #[test]
    fn flags_override_only_what_they_give() {
        let mut cfg = Config::default();
        let notice = cfg.apply(Flags {
            zoom: Some(12.0),
            style: Some("bright".into()),
            ..Default::default()
        });
        assert_eq!(notice, None);
        assert_eq!(cfg.map.lat, Some(52.51298));
        assert_eq!(cfg.map.zoom, Some(12.0));
        assert_eq!(cfg.engine.render.style, "bright");
    }

    #[test]
    fn a_removed_source_falls_back_with_a_notice() {
        let mut cfg = Config::default();
        let notice = cfg.apply(Flags {
            source: Some("mapscii".into()),
            ..Default::default()
        });
        assert_eq!(cfg.engine.tile.source, TileSource::DEFAULT);
        assert_eq!(
            notice.as_deref(),
            Some(r#""mapscii" removed; using openfreemap"#)
        );
    }

    #[test]
    fn default_seeds_berlin_viewport() {
        let cfg = Config::default();
        assert_eq!(cfg.map.lat, Some(52.51298));
        assert_eq!(cfg.map.lon, Some(13.42012));
    }
}
