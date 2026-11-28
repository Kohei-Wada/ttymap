//! Named tile sources: where tiles come from, which schema they use,
//! and the attribution their terms require. Picked by
//! `ttymap.opt.tile.source` / `--source`.

use crate::map::styler::Schema;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum TileSource {
    /// OpenFreeMap planet build (OpenMapTiles schema, refreshed weekly).
    OpenFreeMap,
    /// `mapscii.me` (osm2vectortiles schema; data frozen years ago).
    Mapscii,
}

/// Where the fetcher gets its `{z}/{x}/{y}` URL template from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Endpoint {
    /// Fixed template.
    Template(&'static str),
    /// TileJSON document whose `tiles[0]` is the template. OpenFreeMap
    /// versions its tile URLs per build, so the template must be
    /// looked up rather than hardcoded.
    TileJson(&'static str),
}

impl TileSource {
    pub const DEFAULT: Self = Self::OpenFreeMap;
    pub const ALL: [Self; 2] = [Self::OpenFreeMap, Self::Mapscii];

    /// Resolve a config name. Unknown names fall back to
    /// [`Self::DEFAULT`] with a warning, like unknown style names do.
    pub fn from_name(name: &str) -> Self {
        Self::ALL
            .into_iter()
            .find(|s| s.name() == name)
            .unwrap_or_else(|| {
                log::warn!(
                    "unknown tile source {:?}; using {:?}",
                    name,
                    Self::DEFAULT.name()
                );
                Self::DEFAULT
            })
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::OpenFreeMap => "openfreemap",
            Self::Mapscii => "mapscii",
        }
    }

    pub fn schema(self) -> Schema {
        match self {
            Self::OpenFreeMap => Schema::OpenMapTiles,
            Self::Mapscii => Schema::Mapscii,
        }
    }

    pub fn endpoint(self) -> Endpoint {
        match self {
            Self::OpenFreeMap => Endpoint::TileJson("https://tiles.openfreemap.org/planet"),
            // HTTPS directly: `http://mapscii.me/...` 301-redirects,
            // costing an extra round-trip per fetch on cold connections.
            Self::Mapscii => Endpoint::Template("https://mapscii.me/{z}/{x}/{y}.pbf"),
        }
    }

    pub fn attribution(self) -> &'static str {
        match self {
            Self::OpenFreeMap => "OpenFreeMap © OpenMapTiles Data from OpenStreetMap",
            Self::Mapscii => "© OpenStreetMap contributors",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_round_trip() {
        for s in TileSource::ALL {
            assert_eq!(TileSource::from_name(s.name()), s);
        }
    }

    #[test]
    fn unknown_name_falls_back_to_default() {
        assert_eq!(TileSource::from_name("nope"), TileSource::DEFAULT);
    }

    #[test]
    fn each_source_pairs_with_its_schema() {
        assert_eq!(TileSource::OpenFreeMap.schema(), Schema::OpenMapTiles);
        assert_eq!(TileSource::Mapscii.schema(), Schema::Mapscii);
    }
}
