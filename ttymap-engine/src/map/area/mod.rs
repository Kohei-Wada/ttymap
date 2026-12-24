//! Saved areas: the tiles of a place kept for use without the network,
//! outside the cache and its budget.
//!
//! [`Areas`] is what the store reads them through, after the cache's
//! build in use. Layout, where `root` is the parent-resolved areas
//! directory (`~/.local/share/ttymap/areas/`):
//!
//! ```text
//!   {root}/{id}/area.json
//!   {root}/{id}/{source}/{build}/{z}/{x}-{y}.pbf   as the cache keeps them
//!   {root}/{id}/{source}/maritime.bin
//!   {root}/{id}/terrarium/{z}/{x}-{y}.pbf
//! ```

use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::map::terrain::source::DIR as DEM_DIR;
use crate::map::tile::TileSource;

pub(crate) const META: &str = "area.json";
/// How long [`Areas`] trusts what it listed.
const RELIST: Duration = Duration::from_secs(2);

/// The saved areas as the store reads them: listed again at most every
/// [`RELIST`], so an area saved or deleted by another ttymap shows up.
#[derive(Clone)]
pub struct Areas(Arc<AreasState>);

struct AreasState {
    root: PathBuf,
    listed: Mutex<Option<(Instant, Vec<PathBuf>)>>,
}

impl Areas {
    pub fn open(root: PathBuf) -> Self {
        Self(Arc::new(AreasState {
            root,
            listed: Mutex::new(None),
        }))
    }

    fn dirs(&self) -> Vec<PathBuf> {
        let mut listed = self.0.listed.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((at, dirs)) = &*listed
            && at.elapsed() < RELIST
        {
            return dirs.clone();
        }
        let dirs: Vec<PathBuf> = fs::read_dir(&self.0.root)
            .map(|entries| {
                entries
                    .flatten()
                    .filter(|e| !e.file_name().to_string_lossy().starts_with('.'))
                    .map(|e| e.path())
                    .filter(|p| p.join(META).is_file())
                    .collect()
            })
            .unwrap_or_default();
        *listed = Some((Instant::now(), dirs.clone()));
        dirs
    }

    /// Every build directory the areas hold for `source`.
    pub fn builds(&self, source: TileSource) -> Vec<PathBuf> {
        self.dirs()
            .iter()
            .filter_map(|d| fs::read_dir(d.join(source.name())).ok())
            .flat_map(|entries| entries.flatten())
            .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
            .map(|e| e.path())
            .collect()
    }

    /// Each area's elevation tile directory.
    pub fn dem_dirs(&self) -> Vec<PathBuf> {
        self.dirs().iter().map(|d| d.join(DEM_DIR)).collect()
    }

    /// Each area's copy of a file the cache keeps beside `source`'s builds.
    pub fn source_files(&self, source: TileSource, name: &str) -> Vec<PathBuf> {
        self.dirs()
            .iter()
            .map(|d| d.join(source.name()).join(name))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use std::time::SystemTime;

    use super::*;
    use crate::map::terrain::source::DemFetcher;
    use crate::map::tile::TileKey;
    use crate::map::tile::disk::{read_newest, tile_path};
    use crate::map::tile::fetch::TileFetcher;

    const TILE: &[u8] = include_bytes!("../../../benches/fixtures/z14.pbf");

    fn files(dir: &std::path::Path, out: &mut Vec<(PathBuf, u64, SystemTime)>) {
        for e in fs::read_dir(dir).unwrap().flatten() {
            let m = e.metadata().unwrap();
            if m.is_dir() {
                files(&e.path(), out);
            } else {
                out.push((e.path(), m.len(), m.modified().unwrap()));
            }
        }
        out.sort();
    }

    #[test]
    fn reading_every_tile_of_an_area_changes_nothing_in_it() {
        let root = std::env::temp_dir().join(format!("ttymap-area-read-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let area = root.join("a");
        let build = area.join("openfreemap/b1");
        let (good, empty, broken) = (
            TileKey::new(14, 1, 1),
            TileKey::new(14, 1, 2),
            TileKey::new(14, 1, 3),
        );
        let no_elevation = TileKey::new(11, 1, 1);
        for (path, body) in [
            (area.join(META), &b"{}"[..]),
            (tile_path(&build, &good), TILE),
            (tile_path(&build, &empty), b""),
            (tile_path(&build, &broken), b"not a tile"),
            (tile_path(&area.join(DEM_DIR), &no_elevation), b""),
        ] {
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, body).unwrap();
            let old = SystemTime::now() - Duration::from_secs(7200);
            let f = fs::OpenOptions::new().write(true).open(&path).unwrap();
            f.set_modified(old).unwrap();
        }
        let mut before = Vec::new();
        files(&root, &mut before);

        let dirs = [build];
        let read = |key| read_newest(&dirs, key);
        assert!(read(&good).is_some_and(|(t, older)| !t.layers.is_empty() && !older));
        assert!(
            read(&empty).is_some_and(|(t, older)| t.layers.is_empty() && !older),
            "a tile saved empty is there, not missing"
        );
        assert!(
            read(&broken).is_none(),
            "a broken one is asked of the network"
        );
        let dem = DemFetcher::reading(Areas::open(root.clone()));
        assert!(
            matches!(dem.fetch(&no_elevation), Ok(None)),
            "no elevation is an answer, not a miss"
        );

        let mut after = Vec::new();
        files(&root, &mut after);
        assert_eq!(after, before);
        fs::remove_dir_all(&root).unwrap();
    }
}
