//! Engine-side configuration.
//!
//! Subset of the binary's settings that the rendering engine actually
//! consumes: tile source and cache, render style/language. The
//! binary wraps this with its own runtime (poll timeout / window
//! width / …) and plugin-disable list.
//!
//! No I/O lives here — `Default` is the seed; the binary populates
//! the live values from `init.lua` via `crate::lua::load_init_lua`.

use serde::{Deserialize, Serialize};

use crate::map::tile::TileSource;
use crate::theme::ColorOverrides;

#[derive(Default, Clone, Debug, Serialize, Deserialize)]
pub struct Config {
    pub cache: CacheConfig,
    pub render: RenderConfig,
    pub tile: TileConfig,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TileConfig {
    pub source: TileSource,
}

impl Default for TileConfig {
    fn default() -> Self {
        Self {
            source: TileSource::DEFAULT,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RenderConfig {
    /// Visual theme name ("dark" / "bright"). Unknown values fall
    /// back to a default at styler-initialisation time.
    pub style: String,
    pub language: String,
    /// The user's own colors, over those of `style`.
    pub colors: ColorOverrides,
    /// Raise the 3D view's ground to real elevation (fetches
    /// Mapterhorn's tiles). Off draws the 3D view on flat ground.
    pub terrain: bool,
    /// The time the 3D view's sky is drawn for, or none.
    pub sky: Sky,
    /// Draw the skyline with block elements; off for a terminal that
    /// takes them from a font that leaves gaps.
    pub blocks: bool,
    /// The terminal draws 24-bit colors.
    pub truecolor: bool,
    /// Stars in the 3D view's night sky and in space.
    pub stars: bool,
}

/// The time the 3D view's sky is drawn for. The sky shows over a dark
/// background only.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Sky {
    /// No sky: the background shows above the ground.
    Off,
    /// The time now.
    Clock,
    /// Minutes after midnight, mean solar time at the map's center, today.
    SolarTime(u16),
    /// Unix seconds.
    At(i64),
    /// One time of day's sky as it is, the same anywhere.
    Look(SkyTime),
}

/// The weather the 3D view's sky shows, in physical amounts; none by
/// default.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Weather {
    /// Share of the sky clouds cover, 0 to 1.
    pub cloud: f32,
    /// Metres seen through the air; `None` for clear air.
    pub visibility: Option<f32>,
    /// Rain in millimetres an hour, and snow as the water in it.
    pub rain: f32,
    pub snow: f32,
    /// Lightning from a half up; a share, so that its dark sky eases in.
    pub thunder: f32,
}

impl Weather {
    /// The weather `t` of the way from this one to `to`.
    pub fn toward(self, to: Self, t: f32) -> Self {
        if t >= 1.0 {
            return to;
        }
        let mix = |a: f32, b: f32| a + (b - a) * t.max(0.0);
        // What the air takes from the sight, not how far one sees, so that
        // clear air has a number.
        let murk = |v: Option<f32>| v.map_or(0.0, |v| 1.0 / v.max(1.0));
        let m = mix(murk(self.visibility), murk(to.visibility));
        Weather {
            cloud: mix(self.cloud, to.cloud),
            visibility: (m > 0.0).then_some(1.0 / m),
            rain: mix(self.rain, to.rain),
            snow: mix(self.snow, to.snow),
            thunder: mix(self.thunder, to.thunder),
        }
    }
}

/// The four looks of the 3D view's sky.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum SkyTime {
    Morning,
    Noon,
    Evening,
    Night,
}

impl SkyTime {
    pub const ALL: [SkyTime; 4] = [Self::Morning, Self::Noon, Self::Evening, Self::Night];

    /// `"morning"`, `"noon"`, `"evening"` or `"night"`.
    pub fn word(self) -> &'static str {
        match self {
            Self::Morning => "morning",
            Self::Noon => "noon",
            Self::Evening => "evening",
            Self::Night => "night",
        }
    }

    pub fn from_word(word: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|t| t.word() == word)
    }
}

impl Default for RenderConfig {
    fn default() -> Self {
        Self {
            style: "dark".to_string(),
            language: "en".to_string(),
            colors: ColorOverrides::default(),
            terrain: true,
            sky: Sky::Clock,
            blocks: true,
            truecolor: false,
            stars: true,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CacheConfig {
    /// Write decoded tiles to `~/.cache/ttymap/` so they survive restarts.
    pub tiles: bool,
    /// Decoded-tile LRU capacity. Each "view" (visible 9 + prefetch
    /// z±1) costs ~22 tiles; sized to keep a handful of recently-
    /// visited views resident across pan and zoom-step churn so a
    /// quick zoom-in / zoom-out doesn't re-fetch every level.
    /// Raise further if working with very large viewports or long
    /// pan trails.
    pub memory_tiles: usize,
    /// Upper bound on decoded tiles held in memory, in MiB. Decoded
    /// OpenFreeMap tiles run 3–6 MiB each in dense areas, so this
    /// usually binds before `memory_tiles`.
    pub memory_mb: usize,
    /// Size cap for the on-disk tile cache (all sources), in MiB.
    /// Least-recently-used tiles are deleted in the background.
    pub disk_mb: usize,
}

impl Default for CacheConfig {
    fn default() -> Self {
        Self {
            tiles: true,
            memory_tiles: 512,
            memory_mb: 256,
            disk_mb: 512,
        }
    }
}
