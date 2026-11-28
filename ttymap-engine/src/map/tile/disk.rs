//! On-disk tile cache layout + read/write primitives.
//!
//! Two consumers share these helpers:
//!
//! - [`fetch::DiskCachedFetcher`] writes through on every successful
//!   inner-fetch and short-circuits on hit when called from the
//!   worker pool.
//! - [`cache::TileCache`] uses the read side as a synchronous
//!   render-thread fast path, sending hit-bytes straight to the
//!   decoder lane and bypassing the worker queue. Skipping the
//!   worker queue matters under fast zoom where overflow drop would
//!   otherwise discard legitimate disk-resident tiles.
//!
//! Layout, where `dir` is the per-source directory
//! (`{cache_root}/{source}`, see [`super::build`]):
//!
//! ```text
//!   {dir}/{z}/{x}-{y}.pbf
//! ```
//!
//! Writes go to a unique temp file in the same directory and are
//! renamed into place, so a killed process or a second instance never
//! leaves a half-written `.pbf` behind. Files that fail to decode
//! anyway (left by older versions) are treated as misses and removed.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock};

use super::decode::{self, DecodedTile};
use super::key::TileKey;

/// The directory the disk cache currently reads and writes. Fixed for
/// a fixed-template source; for a TileJSON source it names the build
/// in use (`None` until one is known) and moves when a different build
/// resolves. `generation` counts such moves so the memory cache can
/// drop tiles of the old build.
#[derive(Clone, Default)]
pub struct TileDir(Arc<TileDirState>);

#[derive(Default)]
struct TileDirState {
    dir: RwLock<Option<PathBuf>>,
    generation: AtomicU64,
}

impl TileDir {
    pub fn new(dir: Option<PathBuf>) -> Self {
        Self(Arc::new(TileDirState {
            dir: RwLock::new(dir),
            generation: AtomicU64::new(0),
        }))
    }

    pub fn get(&self) -> Option<PathBuf> {
        self.0.dir.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    pub fn generation(&self) -> u64 {
        self.0.generation.load(Ordering::Acquire)
    }

    /// Point at `dir`. Returns whether it replaced a different one.
    pub fn set(&self, dir: PathBuf) -> bool {
        let mut cur = self.0.dir.write().unwrap_or_else(|e| e.into_inner());
        let moved = cur.as_ref().is_some_and(|c| *c != dir);
        *cur = Some(dir);
        if moved {
            self.0.generation.fetch_add(1, Ordering::AcqRel);
        }
        moved
    }
}

fn tile_path(dir: &Path, key: &TileKey) -> PathBuf {
    dir.join(key.z.to_string())
        .join(format!("{}-{}.pbf", key.x, key.y))
}

/// Read a tile's raw bytes from disk. `None` if the file is absent or
/// can't be opened — disk failures are non-fatal and fall through to
/// the next layer.
pub fn read_disk(dir: &Path, key: &TileKey) -> Option<Vec<u8>> {
    fs::read(tile_path(dir, key)).ok()
}

/// Read and decode a cached tile. A file that is empty or doesn't
/// decode is deleted and reported as a miss, so the caller refetches
/// it instead of caching a broken tile.
pub fn read_tile(dir: &Path, key: &TileKey) -> Option<(Vec<u8>, DecodedTile)> {
    let path = tile_path(dir, key);
    let bytes = fs::read(&path).ok()?;
    match (!bytes.is_empty())
        .then(|| decode::try_decode(&bytes))
        .flatten()
    {
        Some(decoded) => Some((bytes, decoded)),
        None => {
            log::warn!(
                "tile cache: dropping undecodable {} ({} bytes)",
                path.display(),
                bytes.len()
            );
            let _ = fs::remove_file(&path);
            None
        }
    }
}

/// Write a tile's bytes to disk atomically (temp file + rename).
/// Best-effort: any failure is logged and dropped (the in-memory
/// cache still has the tile; the next process refetches it). Empty
/// bodies are not written, so an empty file on disk is always a
/// broken one.
pub fn write_disk(dir: &Path, key: &TileKey, bytes: &[u8]) {
    static SEQ: AtomicU64 = AtomicU64::new(0);
    if bytes.is_empty() {
        return;
    }
    let path = tile_path(dir, key);
    let Some(tile_dir) = path.parent() else {
        return;
    };
    let tmp = tile_dir.join(format!(
        ".{}-{}.pbf.{}.{}.tmp",
        key.x,
        key.y,
        std::process::id(),
        SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    let result = fs::create_dir_all(tile_dir)
        .and_then(|()| fs::write(&tmp, bytes))
        .and_then(|()| fs::rename(&tmp, &path));
    if let Err(e) = result {
        log::debug!("tile cache: write {} failed: {e}", path.display());
        let _ = fs::remove_file(&tmp);
    }
}

#[cfg(test)]
mod tests {
    use std::time::{SystemTime, UNIX_EPOCH};

    use super::*;

    /// Stdlib-only TempDir-style holder using a unique nanos suffix.
    /// Cleans up on drop.
    struct TempDir(std::path::PathBuf);

    impl TempDir {
        fn new(label: &str) -> Self {
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let path = std::env::temp_dir().join(format!("ttymap-{}-{}", label, nanos));
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn read_returns_none_when_file_absent() {
        let dir = TempDir::new("disk-absent");
        let key = TileKey::new(3, 1, 2);
        assert!(read_disk(&dir.0, &key).is_none());
    }

    #[test]
    fn write_then_read_round_trips_bytes() {
        let dir = TempDir::new("disk-roundtrip");
        let key = TileKey::new(5, 17, 10);
        let payload = b"\x1f\x8b\x08fake gzip-ish payload";

        write_disk(&dir.0, &key, payload);
        let got = read_disk(&dir.0, &key).expect("disk hit");
        assert_eq!(got, payload);
    }

    #[test]
    fn layout_uses_z_subdir_and_x_y_pbf_filename() {
        let dir = TempDir::new("disk-layout");
        let key = TileKey::new(8, 42, 99);
        write_disk(&dir.0, &key, b"x");
        assert!(dir.0.join("8").join("42-99.pbf").exists());
    }

    const SAMPLE: &[u8] = include_bytes!("../../../benches/fixtures/z14.pbf");

    #[test]
    fn write_leaves_no_temp_files() {
        let dir = TempDir::new("disk-no-tmp");
        let key = TileKey::new(6, 1, 2);
        write_disk(&dir.0, &key, SAMPLE);
        write_disk(&dir.0, &key, SAMPLE);
        let names: Vec<_> = fs::read_dir(dir.0.join("6"))
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names, vec!["1-2.pbf"]);
    }

    #[test]
    fn empty_body_is_not_written() {
        let dir = TempDir::new("disk-empty");
        let key = TileKey::new(6, 1, 2);
        write_disk(&dir.0, &key, b"");
        assert!(read_disk(&dir.0, &key).is_none());
    }

    #[test]
    fn read_tile_decodes_a_valid_file() {
        let dir = TempDir::new("disk-valid");
        let key = TileKey::new(14, 1, 2);
        write_disk(&dir.0, &key, SAMPLE);
        let (bytes, decoded) = read_tile(&dir.0, &key).expect("valid tile");
        assert_eq!(bytes, SAMPLE);
        assert!(!decoded.layers.is_empty());
    }

    #[test]
    fn read_tile_drops_truncated_and_empty_files() {
        let dir = TempDir::new("disk-broken");
        let truncated = TileKey::new(14, 1, 1);
        let empty = TileKey::new(14, 1, 2);
        fs::create_dir_all(dir.0.join("14")).unwrap();
        fs::write(tile_path(&dir.0, &truncated), &SAMPLE[..SAMPLE.len() / 2]).unwrap();
        fs::write(tile_path(&dir.0, &empty), b"").unwrap();

        for key in [&truncated, &empty] {
            assert!(read_tile(&dir.0, key).is_none());
            assert!(
                !tile_path(&dir.0, key).exists(),
                "broken file must be removed so it is refetched"
            );
        }
    }

    #[test]
    fn read_returns_none_for_unrelated_zoom_directory() {
        // Planted at z=4 but reading at z=5 must miss.
        let dir = TempDir::new("disk-zoom-iso");
        write_disk(&dir.0, &TileKey::new(4, 1, 1), b"x");
        assert!(read_disk(&dir.0, &TileKey::new(5, 1, 1)).is_none());
    }
}
