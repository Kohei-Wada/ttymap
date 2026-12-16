//! Per-schema rule tables.
//!
//! A schema (`openmaptiles`, …) defines what
//! `source_layer` names and `class` values exist in the tiles a given
//! tile backend produces. Each schema lives in its own module and
//! exposes `rules(palette) -> Vec<StyleRule>` plus its layer
//! `draw_order(zoom)`. The palette swap is the **theme** axis
//! (dark / bright / …); the rule shape is owned by the schema.
//!
//! The schema is never picked on its own: a
//! [`crate::map::tile::TileSource`] names the schema its tiles use, so
//! source and schema can't be combined into a pairing that renders
//! nothing (#46).

pub mod openmaptiles;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Schema {
    /// OpenMapTiles layer names (`transportation`, `boundary`,
    /// `place`, …), served by OpenFreeMap.
    OpenMapTiles,
}

impl Schema {
    /// Every source layer the schema draws.
    pub fn layers(self) -> &'static [&'static str] {
        match self {
            Self::OpenMapTiles => openmaptiles::draw_order(f64::INFINITY),
        }
    }
}
