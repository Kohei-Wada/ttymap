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
//!
//! [`DiskBudget`] caps the whole cache root: least-recently-used tiles
//! (by mtime, bumped on read) are deleted off the hot path.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, RwLock};
use std::time::{Duration, SystemTime};

use super::decode::{self, DecodedTile};
use super::key::TileKey;
use super::source::{REMOVED, TileSource};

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
        Some(decoded) => {
            touch(&path);
            Some((bytes, decoded))
        }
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

/// A read bumps the mtime only when it is older than this, so eviction
/// sees recency without a metadata write on every hit.
const TOUCH_AFTER: Duration = Duration::from_secs(3600);
/// Temp files older than this are leftovers of a killed writer.
const STALE_TMP: Duration = Duration::from_secs(600);
/// Writes between two background budget checks.
const CHECK_EVERY: u64 = 256;

fn touch(path: &Path) {
    let old = fs::metadata(path)
        .and_then(|m| m.modified())
        .is_ok_and(|t| t.elapsed().is_ok_and(|age| age > TOUCH_AFTER));
    if old {
        let _ = fs::OpenOptions::new()
            .write(true)
            .open(path)
            .and_then(|f| f.set_modified(SystemTime::now()));
    }
}

/// Size cap for everything under the cache root, enforced on a
/// background thread at startup and every [`CHECK_EVERY`] writes.
pub struct DiskBudget {
    root: PathBuf,
    max_bytes: u64,
    writes: AtomicU64,
    running: AtomicBool,
}

impl DiskBudget {
    pub fn new(root: PathBuf, max_bytes: u64) -> Arc<Self> {
        Arc::new(Self {
            root,
            max_bytes,
            writes: AtomicU64::new(0),
            running: AtomicBool::new(false),
        })
    }

    /// Startup pass: drop the pre-#443 layout and removed sources'
    /// tiles, then enforce the cap.
    pub fn start(self: &Arc<Self>) {
        self.spawn(true);
    }

    pub fn note_write(self: &Arc<Self>) {
        if self.writes.fetch_add(1, Ordering::Relaxed) % CHECK_EVERY == CHECK_EVERY - 1 {
            self.spawn(false);
        }
    }

    fn spawn(self: &Arc<Self>, startup: bool) {
        if self.running.swap(true, Ordering::AcqRel) {
            return;
        }
        let this = self.clone();
        std::thread::spawn(move || {
            // Reset even if the pass panics, or no pass would run again.
            struct Done<'a>(&'a AtomicBool);
            impl Drop for Done<'_> {
                fn drop(&mut self) {
                    self.0.store(false, Ordering::Release);
                }
            }
            let _done = Done(&this.running);
            if startup {
                remove_legacy_layout(&this.root);
            }
            evict(&this.root, this.max_bytes);
        });
    }
}

/// Before #443 tiles lived in `{root}/{z}/` with no source directory.
/// Those can't be attributed to a source; delete them. A removed
/// source's directory is outside [`evict`]'s budget, so it goes too.
pub fn remove_legacy_layout(root: &Path) {
    let Ok(entries) = fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let legacy = entry.file_name().to_str().is_some_and(|n| {
            (!n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())) || REMOVED.contains(&n)
        });
        if legacy && entry.file_type().is_ok_and(|t| t.is_dir()) {
            let path = entry.path();
            let (files, bytes) = tree_size(&path);
            match fs::remove_dir_all(&path) {
                Ok(()) => log::info!(
                    "tile cache: removed legacy {} ({files} files, {} KiB)",
                    path.display(),
                    bytes / 1024
                ),
                Err(e) => log::warn!("tile cache: removing legacy {} failed: {e}", path.display()),
            }
        }
    }
}

fn tree_size(dir: &Path) -> (usize, u64) {
    let mut files = Vec::new();
    walk(dir, &mut files);
    (files.len(), files.iter().map(|f| f.1).sum())
}

/// Every regular file under `dir` as `(path, len, mtime)`. Symlinks
/// are not followed.
fn walk(dir: &Path, out: &mut Vec<(PathBuf, u64, SystemTime)>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let Ok(t) = entry.file_type() else { continue };
        if t.is_dir() {
            walk(&entry.path(), out);
        } else if t.is_file()
            && let Ok(m) = entry.metadata()
        {
            out.push((
                entry.path(),
                m.len(),
                m.modified().unwrap_or(SystemTime::UNIX_EPOCH),
            ));
        }
    }
}

/// Delete stale temp files, then the least-recently-used tiles until
/// the `.pbf` files of all sources and the terrain tiles under the
/// cache `root` total at
/// most 90% of `max_bytes` (headroom so the next check isn't due right
/// away). Other directories under `root` are not touched. Returns the
/// number of tiles and bytes deleted.
pub fn evict(root: &Path, max_bytes: u64) -> (usize, u64) {
    let mut files = Vec::new();
    for source in TileSource::ALL {
        walk(&root.join(source.name()), &mut files);
    }
    walk(&root.join(crate::map::terrain::source::DIR), &mut files);
    let now = SystemTime::now();
    let mut tiles = Vec::new();
    for (path, len, mtime) in files {
        match path.extension().and_then(|e| e.to_str()) {
            Some("pbf") => tiles.push((path, len, mtime)),
            Some("tmp") if now.duration_since(mtime).is_ok_and(|age| age > STALE_TMP) => {
                let _ = fs::remove_file(&path);
            }
            _ => {}
        }
    }
    let mut total: u64 = tiles.iter().map(|t| t.1).sum();
    if total <= max_bytes {
        return (0, 0);
    }
    let target = max_bytes / 10 * 9;
    tiles.sort_by_key(|t| t.2);
    let (mut n, mut freed) = (0, 0);
    for (path, len, _) in tiles {
        if total <= target {
            break;
        }
        if fs::remove_file(&path).is_ok() {
            total -= len;
            freed += len;
            n += 1;
        }
    }
    log::info!(
        "tile cache: evicted {n} tiles ({} MiB) to stay under {} MiB",
        freed >> 20,
        max_bytes >> 20
    );
    (n, freed)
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

    fn plant(path: &Path, len: usize, age: Duration) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, vec![1u8; len]).unwrap();
        fs::File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(SystemTime::now() - age)
            .unwrap();
    }

    #[test]
    fn evict_deletes_oldest_tiles_down_to_90_percent() {
        let root = TempDir::new("disk-evict");
        let hour = Duration::from_secs(3600);
        for i in 0..10u32 {
            let p = root.0.join("openfreemap/b1/14").join(format!("{i}-0.pbf"));
            plant(&p, 1000, hour * (10 - i));
        }
        plant(&root.0.join("openfreemap/b0/3/0-0.pbf"), 1000, hour * 20);
        plant(&root.0.join("lua-http/x.pbf"), 50_000, hour * 30);

        let (n, freed) = evict(&root.0, 8000);

        // 11 tiles = 11000 B over an 8000 B cap: delete down to 7200.
        assert_eq!((n, freed), (4, 4000));
        assert!(
            !root.0.join("openfreemap/b0/3/0-0.pbf").exists(),
            "oldest goes first"
        );
        for i in 0..3 {
            assert!(!root.0.join(format!("openfreemap/b1/14/{i}-0.pbf")).exists());
        }
        assert!(root.0.join("openfreemap/b1/14/3-0.pbf").exists());
        assert!(
            root.0.join("lua-http/x.pbf").exists(),
            "non-tile dirs are left alone"
        );
    }

    #[test]
    fn evict_counts_terrain_tiles_toward_the_budget() {
        let root = TempDir::new("disk-evict-terrain");
        let hour = Duration::from_secs(3600);
        plant(&root.0.join("terrarium/10/0-0.pbf"), 1000, hour * 3);
        plant(&root.0.join("openfreemap/b1/14/0-0.pbf"), 1000, hour);

        assert_eq!(evict(&root.0, 1500), (1, 1000));
        assert!(!root.0.join("terrarium/10/0-0.pbf").exists());
        assert!(root.0.join("openfreemap/b1/14/0-0.pbf").exists());
    }

    #[test]
    fn evict_under_budget_deletes_nothing_but_stale_temp_files() {
        let root = TempDir::new("disk-evict-tmp");
        let dir = root.0.join("openfreemap/b1/14");
        plant(&dir.join("1-1.pbf"), 10, Duration::ZERO);
        plant(&dir.join(".1-2.pbf.1.0.tmp"), 10, STALE_TMP * 2);
        plant(&dir.join(".1-3.pbf.1.1.tmp"), 10, Duration::ZERO);

        assert_eq!(evict(&root.0, 1 << 20), (0, 0));
        assert!(dir.join("1-1.pbf").exists());
        assert!(!dir.join(".1-2.pbf.1.0.tmp").exists());
        assert!(
            dir.join(".1-3.pbf.1.1.tmp").exists(),
            "a live write is not touched"
        );
    }

    #[test]
    fn every_256th_write_enforces_the_budget() {
        let root = TempDir::new("disk-budget");
        for i in 0..4 {
            plant(
                &root.0.join(format!("openfreemap/b1/3/{i}-0.pbf")),
                1000,
                Duration::from_secs(i),
            );
        }
        let budget = DiskBudget::new(root.0.clone(), 2000);
        for _ in 0..CHECK_EVERY - 1 {
            budget.note_write();
        }
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(tree_size(&root.0).0, 4, "no pass before the 256th write");

        budget.note_write();
        let deadline = SystemTime::now() + Duration::from_secs(5);
        while tree_size(&root.0).1 > 1800 {
            assert!(SystemTime::now() < deadline, "budget pass must run");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn legacy_layout_and_removed_sources_go_and_sources_are_kept() {
        let root = TempDir::new("disk-legacy");
        plant(&root.0.join("12/1-1.pbf"), 10, Duration::ZERO);
        plant(&root.0.join("3/0-0.pbf"), 10, Duration::ZERO);
        plant(
            &root.0.join("openfreemap/b1/12/1-1.pbf"),
            10,
            Duration::ZERO,
        );
        plant(&root.0.join("mapscii/12/1-1.pbf"), 10, Duration::ZERO);
        plant(&root.0.join("lua-http/x"), 10, Duration::ZERO);

        remove_legacy_layout(&root.0);

        assert!(!root.0.join("12").exists());
        assert!(!root.0.join("3").exists());
        assert!(root.0.join("openfreemap/b1/12/1-1.pbf").exists());
        assert!(!root.0.join("mapscii").exists());
        assert!(root.0.join("lua-http").exists());
    }

    #[test]
    fn read_tile_refreshes_an_old_mtime() {
        let dir = TempDir::new("disk-touch");
        let key = TileKey::new(14, 1, 2);
        write_disk(&dir.0, &key, SAMPLE);
        let path = tile_path(&dir.0, &key);
        fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(SystemTime::now() - TOUCH_AFTER * 2)
            .unwrap();

        read_tile(&dir.0, &key).unwrap();

        let age = fs::metadata(&path)
            .unwrap()
            .modified()
            .unwrap()
            .elapsed()
            .unwrap();
        assert!(age < TOUCH_AFTER, "a read must count as a use for eviction");
    }

    #[test]
    fn read_returns_none_for_unrelated_zoom_directory() {
        // Planted at z=4 but reading at z=5 must miss.
        let dir = TempDir::new("disk-zoom-iso");
        write_disk(&dir.0, &TileKey::new(4, 1, 1), b"x");
        assert!(read_disk(&dir.0, &TileKey::new(5, 1, 1)).is_none());
    }
}
