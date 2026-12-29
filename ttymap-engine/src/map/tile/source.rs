//! Named tile sources: where tiles come from, which schema they use,
//! and the attribution their terms require.

use crate::map::styler::Schema;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum TileSource {
    /// OpenFreeMap planet build (OpenMapTiles schema, refreshed weekly).
    OpenFreeMap,
}

impl TileSource {
    pub const DEFAULT: Self = Self::OpenFreeMap;
    pub const ALL: [Self; 1] = [Self::OpenFreeMap];

    pub fn name(self) -> &'static str {
        match self {
            Self::OpenFreeMap => "openfreemap",
        }
    }

    pub fn schema(self) -> Schema {
        match self {
            Self::OpenFreeMap => Schema::OpenMapTiles,
        }
    }

    /// TileJSON document whose `tiles[0]` is the `{z}/{x}/{y}` URL
    /// template. OpenFreeMap versions its tile URLs per build, so the
    /// template must be looked up rather than hardcoded.
    pub fn tilejson_url(self) -> &'static str {
        match self {
            Self::OpenFreeMap => "https://tiles.openfreemap.org/planet",
        }
    }

    pub fn attribution(self) -> &'static str {
        match self {
            Self::OpenFreeMap => "OpenFreeMap © OpenMapTiles Data from OpenStreetMap",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_source_pairs_with_its_schema() {
        assert_eq!(TileSource::OpenFreeMap.schema(), Schema::OpenMapTiles);
    }
}
