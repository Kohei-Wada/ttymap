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

const META: &str = "area.json";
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
