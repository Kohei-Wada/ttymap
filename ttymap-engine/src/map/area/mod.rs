//! Saved areas: the tiles of a place kept for use without the network,
//! outside the cache and its budget.
//!
//! [`save`] fills an area within the tile server's rules for offline
//! downloads; [`Areas`] is what the store reads them through, after the
//! cache's build in use. Layout, where `root` is the parent-resolved
//! areas directory (`~/.local/share/ttymap/areas/`):
//!
//! ```text
//!   {root}/{id}/area.json
//!   {root}/{id}/{source}/{build}/{z}/{x}-{y}.pbf   as the cache keeps them
//!   {root}/{id}/{source}/maritime.bin
//!   {root}/{id}/mapterhorn/{z}/{x}-{y}.pbf
//!   {root}/{id}/terrarium/{z}/{x}-{y}.pbf          saved by older ttymaps
//!   {root}/{id}/.lock                              while a download runs
//! ```

pub mod plan;
pub mod save;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

pub use plan::{Bounds, Plan, plan};
pub use save::{Count, Download, Progress, count, start};

use crate::map::terrain::source::{DIR as DEM_DIR, OLD_DIR as OLD_DEM_DIR};
use crate::map::tile::TileSource;

pub(crate) const META: &str = "area.json";
const LOCK: &str = ".lock";
/// A lock not touched for this long was left by a process that died.
const LOCK_STALE: Duration = Duration::from_secs(60);
/// How long [`Areas`] trusts what it listed.
const RELIST: Duration = Duration::from_secs(2);

/// What `area.json` holds.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Meta {
    pub name: String,
    pub bounds: Bounds,
    /// Unix seconds.
    pub created: u64,
    pub updated: u64,
    /// Every tile of its plan is there; one the source has none of is an
    /// empty file.
    pub complete: bool,
}

/// One saved area, as [`list`] finds it.
#[derive(Debug, Clone)]
pub struct Area {
    pub id: String,
    pub meta: Meta,
    pub bytes: u64,
    pub files: usize,
    /// A download is filling it now.
    pub busy: bool,
}

pub(crate) fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

fn read_meta(dir: &Path) -> Option<Meta> {
    serde_json::from_slice(&fs::read(dir.join(META)).ok()?).ok()
}

pub(crate) fn write_meta(dir: &Path, meta: &Meta) -> std::io::Result<()> {
    let body = serde_json::to_vec_pretty(meta).map_err(std::io::Error::other)?;
    let tmp = dir.join(format!(".{META}.{}.tmp", std::process::id()));
    fs::write(&tmp, body)?;
    fs::rename(&tmp, dir.join(META))
}

/// A download holds the lock it touches; it holds it no more when the
/// process named in it is gone (seen where `/proc` is) or it went
/// untouched for [`LOCK_STALE`].
fn locked(dir: &Path) -> bool {
    let lock = dir.join(LOCK);
    let fresh = fs::metadata(&lock)
        .and_then(|m| m.modified())
        .is_ok_and(|t| t.elapsed().map_or(true, |age| age < LOCK_STALE));
    let gone = || {
        let pid = fs::read_to_string(&lock).unwrap_or_default();
        let proc = Path::new("/proc");
        proc.join("self").exists() && !pid.is_empty() && !proc.join(pid.trim()).exists()
    };
    fresh && !gone()
}

/// The saved areas under `root`, by name.
pub fn list(root: &Path) -> Vec<Area> {
    let Ok(entries) = fs::read_dir(root) else {
        return Vec::new();
    };
    let mut areas: Vec<Area> = entries
        .flatten()
        .filter(|e| !e.file_name().to_string_lossy().starts_with('.'))
        .filter_map(|e| {
            let dir = e.path();
            let meta = read_meta(&dir)?;
            let (files, bytes) = size(&dir);
            Some(Area {
                id: e.file_name().to_string_lossy().into_owned(),
                busy: locked(&dir),
                meta,
                bytes,
                files,
            })
        })
        .collect();
    areas.sort_by(|a, b| a.meta.name.cmp(&b.meta.name));
    areas
}

fn size(dir: &Path) -> (usize, u64) {
    let Ok(entries) = fs::read_dir(dir) else {
        return (0, 0);
    };
    entries
        .flatten()
        .fold((0, 0), |(n, b), e| match e.file_type() {
            Ok(t) if t.is_dir() => {
                let (dn, db) = size(&e.path());
                (n + dn, b + db)
            }
            Ok(t) if t.is_file() => (n + 1, b + e.metadata().map_or(0, |m| m.len())),
            _ => (n, b),
        })
}

/// A directory name for a new area called `name`, not yet in use.
pub fn new_id(root: &Path, name: &str) -> String {
    let base: String = name
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { '-' })
        .collect::<String>()
        .split('-')
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("-")
        .to_lowercase();
    let base = if base.is_empty() { "area".into() } else { base };
    let mut id = base.clone();
    let mut n = 2;
    while root.join(&id).exists() {
        id = format!("{base}-{n}");
        n += 1;
    }
    id
}

pub fn rename(root: &Path, id: &str, name: &str) -> Result<(), String> {
    let dir = root.join(id);
    let mut meta = read_meta(&dir).ok_or_else(|| format!("no area {id}"))?;
    meta.name = name.to_string();
    write_meta(&dir, &meta).map_err(|e| e.to_string())
}

/// Remove an area, unless a download is filling it.
pub fn delete(root: &Path, id: &str) -> Result<(), String> {
    let dir = root.join(id);
    if read_meta(&dir).is_none() {
        return Err(format!("no area {id}"));
    }
    if locked(&dir) {
        return Err("it is being downloaded".into());
    }
    // Out of the readers' sight in one step, then removed.
    let gone = root.join(format!(".delete-{id}-{}", std::process::id()));
    fs::rename(&dir, &gone).map_err(|e| e.to_string())?;
    fs::remove_dir_all(&gone).map_err(|e| e.to_string())
}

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

    /// Each area's AWS Terrain Tiles, saved by older ttymaps.
    pub fn old_dem_dirs(&self) -> Vec<PathBuf> {
        self.dirs().iter().map(|d| d.join(OLD_DEM_DIR)).collect()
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

    #[test]
    fn ids_are_plain_and_unique() {
        let root = std::env::temp_dir().join(format!("ttymap-area-ids-{}", std::process::id()));
        fs::create_dir_all(root.join("kamakura")).unwrap();
        assert_eq!(new_id(&root, "Kamakura"), "kamakura-2");
        assert_eq!(new_id(&root, "東京 23区"), "東京-23区");
        assert_eq!(new_id(&root, "  "), "area");
        fs::remove_dir_all(&root).unwrap();
    }
}
