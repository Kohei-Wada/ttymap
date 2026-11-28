//! Per-schema rule tables.
//!
//! A schema (`mapscii`, `openmaptiles`, …) defines what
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

pub mod mapscii;
pub mod openmaptiles;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Schema {
    /// osm2vectortiles / Mapbox Streets v6 layer names (`road`,
    /// `admin`, `place_label`, …), served by `mapscii.me`.
    Mapscii,
    /// OpenMapTiles layer names (`transportation`, `boundary`,
    /// `place`, …), served by OpenFreeMap.
    OpenMapTiles,
}
