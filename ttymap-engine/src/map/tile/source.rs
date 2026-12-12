//! Named tile sources: where tiles come from, which schema they use,
//! and the attribution their terms require. Picked by
//! `ttymap.opt.tile.source` / `--source`.

use crate::map::styler::Schema;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum TileSource {
    /// OpenFreeMap planet build (OpenMapTiles schema, refreshed weekly).
    OpenFreeMap,
}

/// Sources ttymap no longer has. A config naming one still starts, on
/// [`TileSource::DEFAULT`], and tells the user.
pub(crate) const REMOVED: &[&str] = &["mapscii"];

impl TileSource {
    pub const DEFAULT: Self = Self::OpenFreeMap;
    pub const ALL: [Self; 1] = [Self::OpenFreeMap];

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

    /// What to tell the user when `name` is a source that was
    /// removed, so they learn why the map changed. Short enough that
    /// the notify toast (60 columns) shows it whole after a
    /// `ttymap.opt.tile.source: ` prefix.
    pub fn removed_notice(name: &str) -> Option<String> {
        REMOVED
            .contains(&name)
            .then(|| format!("{name:?} removed; using {}", Self::DEFAULT.name()))
    }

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
    fn names_round_trip() {
        for s in TileSource::ALL {
            assert_eq!(TileSource::from_name(s.name()), s);
            assert_eq!(TileSource::removed_notice(s.name()), None);
        }
    }

    #[test]
    fn unknown_name_falls_back_to_default() {
        assert_eq!(TileSource::from_name("nope"), TileSource::DEFAULT);
        assert_eq!(TileSource::removed_notice("nope"), None);
    }

    #[test]
    fn removed_source_falls_back_with_a_notice() {
        assert_eq!(TileSource::from_name("mapscii"), TileSource::DEFAULT);
        let notice = TileSource::removed_notice("mapscii").unwrap();
        assert_eq!(notice, r#""mapscii" removed; using openfreemap"#);
    }

    #[test]
    fn each_source_pairs_with_its_schema() {
        assert_eq!(TileSource::OpenFreeMap.schema(), Schema::OpenMapTiles);
    }
}
