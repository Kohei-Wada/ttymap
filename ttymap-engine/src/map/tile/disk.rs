//! The store's disk side: which build of the tile source is in use,
//! the on-disk layout, reads, writes and the budget.
//!
//! The render side (`super::store::MapStore`) reads tiles on its disk
//! loader threads; [`Fetch`] brings the rest over HTTP on the fetch
//! lane's workers, decodes them once and writes them here. Layout,
//! where `dir` is the per-source directory (`{cache_root}/{source}`,
//! see [`super::build`]) and `build` the build the tile was fetched
//! from (see [`Builds`]):
//!
//! ```text
//!   {dir}/tilejson.json
//!   {dir}/{build}/{z}/{x}-{y}.pbf
//! ```
//!
//! Tiles of older builds stay: a tile the current build lacks on disk
//! is read from the newest older build that has it.
//!
//! Writes go to a unique temp file in the same directory and are
//! renamed into place, so a killed process or a second instance never
//! leaves a half-written `.pbf` behind. Files that fail to decode
//! anyway (left by older versions) are treated as misses and removed.
//!
//! [`DiskBudget`] caps the whole cache root: tiles a newer build has
//! replaced go first, then the least-recently-used (by mtime, bumped
//! on read), off the hot path.

use std::fs;
use std::panic::{self, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant, SystemTime};

use crossbeam_channel as cb;

use super::decode::{self, DecodedTile};
use super::fetch::http::{self, HttpFetcher};
use super::fetch::{FetchError, TileFetcher};
use super::key::TileKey;
use super::source::{REMOVED, TileSource};
use super::store::Weighed;

const RESOLVE_RETRY: Duration = Duration::from_secs(30);
/// OpenFreeMap's TileJSON is cached for an hour (`max-age=3600`).
const RESOLVE_EVERY: Duration = Duration::from_secs(3600);
pub(crate) const TILEJSON_FILE: &str = "tilejson.json";

/// The builds of the tile source: the one in use, whose URL template
/// the source's TileJSON names and whose directory tiles are written
/// to, and the other build directories, read after it newest first.
/// The TileJSON is looked up in the background at startup, on the
/// first fetch if that comes sooner, and every [`RESOLVE_EVERY`]; the
/// last document fetched is kept on disk and used when the endpoint
/// can't be reached. `generation` counts moves to another build so the
/// memory side can follow.
#[derive(Clone)]
pub struct Builds(Arc<BuildsState>);

struct BuildsState {
    http: HttpFetcher,
    areas: Option<crate::map::area::Areas>,
    dirs: RwLock<Dirs>,
    generation: AtomicU64,
    wake: Mutex<Option<cb::Sender<()>>>,
    /// Held across a lookup so concurrent workers wait for one.
    resolved: Mutex<Resolved>,
}

#[derive(Default)]
struct Resolved {
    template: Option<String>,
    last_failure: Option<Instant>,
}

#[derive(Default)]
struct Dirs {
    /// The source directory whose build directories are read too.
    root: Option<PathBuf>,
    current: Option<PathBuf>,
    /// The other build directories under `root`, newest first.
    older: Vec<PathBuf>,
}

impl Builds {
    /// The builds under the source directory `root` (`None`: no disk
    /// cache), starting on the build of the TileJSON kept there.
    pub fn open(http: HttpFetcher, root: Option<PathBuf>) -> Self {
        let current = root.as_deref().and_then(|root| {
            let body = fs::read(root.join(TILEJSON_FILE)).ok()?;
            Some(root.join(http::build_id(&http::parse_template(&body).ok()?)))
        });
        Self::with_dirs(http, root, current)
    }

    /// Read the saved areas' tiles too (see [`Self::read_order`]).
    pub fn with_areas(self, areas: Option<crate::map::area::Areas>) -> Self {
        let Ok(mut state) = Arc::try_unwrap(self.0) else {
            unreachable!("areas are added before the builds are shared")
        };
        state.areas = areas;
        Self(Arc::new(state))
    }

    /// A single directory, with no other builds to fall back to.
    #[cfg(test)]
    pub fn new(dir: Option<PathBuf>) -> Self {
        Self::with_dirs(HttpFetcher::new(TileSource::DEFAULT), None, dir)
    }

    /// The build directory `current` of the source directory `root`.
    #[cfg(test)]
    pub fn versioned(root: PathBuf, current: Option<PathBuf>) -> Self {
        Self::with_dirs(HttpFetcher::new(TileSource::DEFAULT), Some(root), current)
    }

    fn with_dirs(http: HttpFetcher, root: Option<PathBuf>, current: Option<PathBuf>) -> Self {
        let older = root
            .as_deref()
            .map_or_else(Vec::new, |r| older_builds(r, current.as_deref()));
        Self(Arc::new(BuildsState {
            http,
            areas: None,
            dirs: RwLock::new(Dirs {
                root,
                current,
                older,
            }),
            generation: AtomicU64::new(0),
            wake: Mutex::new(None),
            resolved: Mutex::new(Resolved::default()),
        }))
    }

    fn dirs(&self) -> std::sync::RwLockReadGuard<'_, Dirs> {
        self.0.dirs.read().unwrap_or_else(|e| e.into_inner())
    }

    fn resolved(&self) -> std::sync::MutexGuard<'_, Resolved> {
        self.0.resolved.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn attribution(&self) -> &str {
        self.0.http.attribution()
    }

    /// The directory tiles are written to.
    pub fn get(&self) -> Option<PathBuf> {
        self.dirs().current.clone()
    }

    /// The directories to read, in order: the current build's and the
    /// saved areas' of the same build, then the older builds of the
    /// cache and the areas newest first. Only the areas' before a build
    /// is known.
    pub fn read_order(&self) -> Vec<PathBuf> {
        let dirs = self.dirs();
        let areas = self
            .0
            .areas
            .as_ref()
            .map_or_else(Vec::new, |a| a.builds(self.0.http.source()));
        let current = dirs.current.as_ref().and_then(|c| c.file_name());
        let (same, other): (Vec<_>, Vec<_>) = areas
            .into_iter()
            .partition(|p| current.is_some() && p.file_name() == current);
        let mut order: Vec<PathBuf> = dirs.current.iter().cloned().chain(same).collect();
        let mut rest: Vec<PathBuf> = other;
        if dirs.current.is_some() {
            rest.extend(dirs.older.iter().cloned());
        }
        rest.sort_by(|a, b| b.file_name().cmp(&a.file_name()));
        order.extend(rest);
        order
    }

    pub fn generation(&self) -> u64 {
        self.0.generation.load(Ordering::Acquire)
    }

    /// Ping `wake` each time [`Self::set`] moves to another build.
    pub fn wake_on_move(&self, wake: cb::Sender<()>) {
        *self.0.wake.lock().unwrap_or_else(|e| e.into_inner()) = Some(wake);
    }

    /// Point at `dir`. Returns whether it replaced a different one.
    pub fn set(&self, dir: PathBuf) -> bool {
        let mut cur = self.0.dirs.write().unwrap_or_else(|e| e.into_inner());
        let moved = cur.current.as_ref().is_some_and(|c| *c != dir);
        if let Some(root) = &cur.root {
            cur.older = older_builds(root, Some(&dir));
        }
        cur.current = Some(dir);
        drop(cur);
        if moved {
            self.0.generation.fetch_add(1, Ordering::AcqRel);
            if let Some(wake) = &*self.0.wake.lock().unwrap_or_else(|e| e.into_inner()) {
                let _ = wake.try_send(());
            }
        }
        moved
    }

    /// The URL template in use and the directory its tiles go to,
    /// looking the TileJSON up first if none is known yet.
    fn template(&self) -> Result<(String, Option<PathBuf>), FetchError> {
        let mut r = self.resolved();
        if r.template.is_none() {
            if r.last_failure
                .is_some_and(|at| at.elapsed() < RESOLVE_RETRY)
            {
                return Err(FetchError::Failed("tile URL template unresolved".into()));
            }
            match self.look_up() {
                Ok((template, body)) => self.adopt(&mut r, template, body),
                Err(e) => {
                    r.last_failure = Some(Instant::now());
                    return Err(e);
                }
            }
        }
        let template = r.template.clone().unwrap_or_default();
        Ok((template, self.get()))
    }

    /// Look the TileJSON up now, rather than on the first fetch, and
    /// again every [`RESOLVE_EVERY`] while the builds are in use: when
    /// every visible tile is on disk no fetch happens, and a newer
    /// build would never be noticed.
    pub fn resolve_in_background(&self) {
        let this = self.clone();
        std::thread::spawn(move || {
            let mut result = this.template().map(drop);
            loop {
                if let Err(e) = &result {
                    log::warn!("tile source {}: {e}", this.0.http.source().name());
                }
                std::thread::sleep(if result.is_ok() {
                    RESOLVE_EVERY
                } else {
                    RESOLVE_RETRY
                });
                if Arc::strong_count(&this.0) == 1 {
                    return;
                }
                result = this.resolve_again();
            }
        });
    }

    /// Look the TileJSON up again while fetches go on with the
    /// template in use, and move to what it names.
    fn resolve_again(&self) -> Result<(), FetchError> {
        let (template, body) = self.look_up()?;
        let mut r = self.resolved();
        self.adopt(&mut r, template, body);
        r.last_failure = None;
        Ok(())
    }

    /// The template the TileJSON names, and the document if it came
    /// from the network; the copy on disk when it can't be reached.
    fn look_up(&self) -> Result<(String, Option<Vec<u8>>), FetchError> {
        match self.0.http.tilejson() {
            Ok(body) => Ok((http::parse_template(&body)?, Some(body))),
            Err(e) => {
                let root = self.dirs().root.clone();
                let cached = root
                    .and_then(|root| fs::read(root.join(TILEJSON_FILE)).ok())
                    .ok_or(e)?;
                log::warn!("TileJSON unreachable; using cached copy");
                Ok((http::parse_template(&cached)?, None))
            }
        }
    }

    /// Use `template`, keeping the document it came in and moving to
    /// its build.
    fn adopt(&self, r: &mut Resolved, template: String, body: Option<Vec<u8>>) {
        let root = self.dirs().root.clone();
        if let Some(root) = root {
            if let Some(body) = body {
                write_file(&root.join(TILEJSON_FILE), &body);
            }
            let build = root.join(http::build_id(&template));
            if self.set(build.clone()) {
                log::info!("tile cache: switched to {}", build.display());
            }
        }
        log::info!("tile source {}: {}", self.0.http.source().name(), template);
        r.template = Some(template);
    }
}

/// The store's fetcher, run on the fetch lane's workers: a tile over
/// HTTP from the build in use, decoded once and written to that
/// build's directory.
pub struct Fetch {
    pub builds: Builds,
    pub budget: Option<Arc<DiskBudget>>,
}

impl TileFetcher for Fetch {
    type Tile = Weighed;

    fn fetch(&self, key: &TileKey) -> Result<Weighed, FetchError> {
        let (template, dir) = self.builds.template()?;
        let bytes = self.builds.0.http.tile(&template, key)?;
        if bytes.is_empty() {
            return Ok(Weighed::default());
        }
        let decoded = panic::catch_unwind(AssertUnwindSafe(|| decode::try_decode(&bytes)))
            .unwrap_or_else(|_| {
                log::error!("tile {key}: panic decoding");
                None
            });
        let Some(tile) = decoded else {
            log::warn!("tile {key}: undecodable ({} bytes)", bytes.len());
            return Ok(Weighed::default());
        };
        if let Some(dir) = &dir {
            write_disk(dir, key, &bytes);
            if let Some(budget) = &self.budget {
                budget.note_write();
            }
        }
        if dir.is_some() && dir != self.builds.get() {
            // Fetched from the build just left: kept as its tile, and
            // asked for again from the new one.
            return Err(FetchError::Failed("the tile build changed".into()));
        }
        Ok(tile.into())
    }

    fn attribution(&self) -> &str {
        self.builds.attribution()
    }
}

/// The build directories under a source directory `root` but
/// `current`, newest first. Build ids sort by age: OpenFreeMap's start
/// with the date they were built.
fn older_builds(root: &Path, current: Option<&Path>) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(root) else {
        return Vec::new();
    };
    let mut older: Vec<PathBuf> = entries
        .flatten()
        .filter(|e| {
            e.file_type().is_ok_and(|t| t.is_dir())
                && !e.file_name().to_str().is_some_and(is_zoom_dir)
        })
        .map(|e| e.path())
        .filter(|p| Some(p.as_path()) != current)
        .collect();
    older.sort_unstable_by(|a, b| b.cmp(a));
    older
}

pub fn tile_path(dir: &Path, key: &TileKey) -> PathBuf {
    dir.join(key.z.to_string())
        .join(format!("{}-{}.pbf", key.x, key.y))
}

/// Read a tile's raw bytes from disk. `None` if the file is absent or
/// can't be opened — disk failures are non-fatal and fall through to
/// the next layer.
pub fn read_disk(dir: &Path, key: &TileKey) -> Option<Vec<u8>> {
    fs::read(tile_path(dir, key)).ok()
}

/// Read the file at `path` and make it into what `check` makes of
/// it. A file that is empty or `check` refuses is deleted and reported
/// as a miss, so the caller fetches it again instead of keeping a
/// broken copy; a good one counts as a use for eviction.
pub fn read_checked<T>(path: &Path, check: impl FnOnce(&[u8]) -> Option<T>) -> Option<T> {
    let bytes = fs::read(path).ok()?;
    match (!bytes.is_empty()).then(|| check(&bytes)).flatten() {
        Some(made) => {
            touch(path);
            Some(made)
        }
        None => {
            log::warn!(
                "tile cache: dropping unusable {} ({} bytes)",
                path.display(),
                bytes.len()
            );
            let _ = fs::remove_file(path);
            None
        }
    }
}

/// Read the file at `path` of a saved area without changing anything
/// there: `Some(None)` for a tile saved empty (the source has none),
/// `None` for one the area lacks or can't use, which the network is
/// asked for instead.
pub fn read_saved<T>(path: &Path, check: impl FnOnce(&[u8]) -> Option<T>) -> Option<Option<T>> {
    let bytes = fs::read(path).ok()?;
    if bytes.is_empty() {
        return Some(None);
    }
    let made = check(&bytes);
    if made.is_none() {
        log::warn!("saved area: skipping unusable {}", path.display());
    }
    made.map(Some)
}

/// `{root}/{id}/{source}/{build}` of a saved area, beside its `area.json`.
fn is_saved(dir: &Path) -> bool {
    dir.parent()
        .and_then(Path::parent)
        .is_some_and(|area| area.join(crate::map::area::META).is_file())
}

/// Read and decode a cached tile, as [`read_checked`] does.
pub fn read_tile(dir: &Path, key: &TileKey) -> Option<DecodedTile> {
    read_checked(&tile_path(dir, key), decode::try_decode)
}

/// Read and decode a cached tile from the first of `dirs` that has
/// it, as [`read_tile`] does. The flag says it came from a build other
/// than the first directory's: an older build's tile, to be fetched
/// again. A saved area's tiles are read as [`read_saved`] does.
pub fn read_newest(dirs: &[PathBuf], key: &TileKey) -> Option<(DecodedTile, bool)> {
    let first = dirs.first().and_then(|d| d.file_name());
    dirs.iter().find_map(|dir| {
        let tile = if is_saved(dir) {
            read_saved(&tile_path(dir, key), decode::try_decode)?.unwrap_or_else(DecodedTile::empty)
        } else {
            read_tile(dir, key)?
        };
        Some((tile, dir.file_name() != first))
    })
}

/// Write a tile's bytes to disk atomically. Best-effort: any failure
/// is logged and dropped (the in-memory cache still has the tile; the
/// next process refetches it). Empty bodies are not written, so an
/// empty file on disk is always a broken one.
pub fn write_disk(dir: &Path, key: &TileKey, bytes: &[u8]) {
    if !bytes.is_empty() {
        write_file(&tile_path(dir, key), bytes);
    }
}

/// Write `path` through a unique temp file beside it and a rename.
pub fn write_file(path: &Path, bytes: &[u8]) {
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
        return;
    };
    let tmp = parent.join(format!(
        ".{}.{}.{}.tmp",
        name.to_string_lossy(),
        std::process::id(),
        SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    let result = fs::create_dir_all(parent)
        .and_then(|()| fs::write(&tmp, bytes))
        .and_then(|()| fs::rename(&tmp, path));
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

/// Before #443 tiles lived in `{root}/{z}/` with no source directory,
/// and before #463 in `{root}/{source}/{z}/` with no build directory.
/// Neither can be attributed to a build; delete them. A removed
/// source's directory is outside [`evict`]'s budget, so it goes too.
pub fn remove_legacy_layout(root: &Path) {
    let sources = TileSource::ALL.map(|s| root.join(s.name()));
    for dir in std::iter::once(root).chain(sources.iter().map(PathBuf::as_path)) {
        let Ok(entries) = fs::read_dir(dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let legacy = entry
                .file_name()
                .to_str()
                .is_some_and(|n| is_zoom_dir(n) || (dir == root && REMOVED.contains(&n)));
            if legacy && entry.file_type().is_ok_and(|t| t.is_dir()) {
                let path = entry.path();
                let (files, bytes) = tree_size(&path);
                match fs::remove_dir_all(&path) {
                    Ok(()) => log::info!(
                        "tile cache: removed legacy {} ({files} files, {} KiB)",
                        path.display(),
                        bytes / 1024
                    ),
                    Err(e) => {
                        log::warn!("tile cache: removing legacy {} failed: {e}", path.display())
                    }
                }
            }
        }
    }
}

fn is_zoom_dir(name: &str) -> bool {
    !name.is_empty() && name.bytes().all(|b| b.is_ascii_digit())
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

/// Delete stale temp files, then files until the tiles of all sources,
/// the files kept beside them (the low-zoom maritime boundaries) and
/// the terrain tiles under the cache `root` total at most 90% of
/// `max_bytes` (headroom so the next check isn't due right away):
/// first tiles a newer build of their source also has, then the least
/// recently used. The TileJSON and other directories under `root` are
/// not touched. Returns the number of files and bytes deleted.
pub fn evict(root: &Path, max_bytes: u64) -> (usize, u64) {
    let mut files = Vec::new();
    for source in TileSource::ALL {
        let Ok(builds) = fs::read_dir(root.join(source.name())) else {
            continue;
        };
        for build in builds.flatten() {
            if build.file_name() == TILEJSON_FILE {
                continue;
            }
            if build.file_type().is_ok_and(|t| t.is_file())
                && let Ok(m) = build.metadata()
            {
                let mtime = m.modified().unwrap_or(SystemTime::UNIX_EPOCH);
                files.push((build.path(), m.len(), mtime, None));
                continue;
            }
            let mut found = Vec::new();
            walk(&build.path(), &mut found);
            let id = build.file_name();
            files.extend(found.into_iter().map(|(path, len, mtime)| {
                let at = path
                    .strip_prefix(build.path())
                    .ok()
                    .map(|rel| (source.name(), rel.to_path_buf(), id.clone()));
                (path, len, mtime, at)
            }));
        }
    }
    let mut terrain = Vec::new();
    walk(&root.join(crate::map::terrain::source::DIR), &mut terrain);
    files.extend(terrain.into_iter().map(|(p, l, m)| (p, l, m, None)));

    let now = SystemTime::now();
    let mut tiles = Vec::new();
    for (path, len, mtime, at) in files {
        match path.extension().and_then(|e| e.to_str()) {
            Some("tmp") if now.duration_since(mtime).is_ok_and(|age| age > STALE_TMP) => {
                let _ = fs::remove_file(&path);
            }
            Some("tmp") => {}
            _ => tiles.push((path, len, mtime, at)),
        }
    }
    let mut total: u64 = tiles.iter().map(|t| t.1).sum();
    if total <= max_bytes {
        return (0, 0);
    }
    let mut newest = std::collections::HashMap::new();
    for (_, _, _, at) in &tiles {
        if let Some((source, rel, id)) = at {
            newest
                .entry((*source, rel.as_path()))
                .and_modify(|n: &mut &std::ffi::OsString| *n = (*n).max(id))
                .or_insert(id);
        }
    }
    let replaced: Vec<bool> = tiles
        .iter()
        .map(|(_, _, _, at)| {
            at.as_ref()
                .is_some_and(|(source, rel, id)| newest[&(*source, rel.as_path())] != id)
        })
        .collect();
    let mut order: Vec<usize> = (0..tiles.len()).collect();
    order.sort_by_key(|&i| (!replaced[i], tiles[i].2));
    let target = max_bytes / 10 * 9;
    let (mut n, mut freed) = (0, 0);
    for i in order {
        if total <= target {
            break;
        }
        let (path, len, ..) = &tiles[i];
        if fs::remove_file(path).is_ok() {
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
        let decoded = read_tile(&dir.0, &key).expect("valid tile");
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

    #[test]
    fn a_move_to_another_build_wakes_and_the_same_build_does_not() {
        let dir = Builds::new(Some(PathBuf::from("b1")));
        let (tx, rx) = cb::bounded(1);
        dir.wake_on_move(tx);
        assert!(!dir.set(PathBuf::from("b1")));
        assert!(rx.try_recv().is_err(), "same build");
        assert!(dir.set(PathBuf::from("b2")));
        assert!(rx.try_recv().is_ok(), "new build");
    }

    #[test]
    fn builds_are_read_current_first_then_newest_first() {
        let root = TempDir::new("disk-builds");
        for d in [
            "20261214_190122_pt",
            "20261122_124456_pt",
            "20261220_080001_pt",
            "14",
        ] {
            fs::create_dir_all(root.0.join(d)).unwrap();
        }
        fs::write(root.0.join("tilejson.json"), b"{}").unwrap();
        let dir = Builds::versioned(root.0.clone(), Some(root.0.join("20261214_190122_pt")));
        assert_eq!(
            dir.read_order(),
            [
                "20261214_190122_pt",
                "20261220_080001_pt",
                "20261122_124456_pt"
            ]
            .map(|d| root.0.join(d)),
            "zoom dirs of the pre-build layout are not builds"
        );
        assert!(dir.set(root.0.join("20261227_080001_pt")));
        assert_eq!(dir.read_order()[0], root.0.join("20261227_080001_pt"));
        assert_eq!(dir.read_order().len(), 4);
        assert!(
            Builds::versioned(root.0.clone(), None)
                .read_order()
                .is_empty()
        );
    }

    #[test]
    fn saved_areas_are_read_after_the_build_in_use_with_their_copy_of_it() {
        let root = TempDir::new("disk-areas");
        let (cache, areas) = (root.0.join("cache"), root.0.join("areas"));
        for d in [
            "cache/b2",
            "cache/b1",
            "areas/a/openfreemap/b2",
            "areas/a/openfreemap/b0",
            "areas/unsaved/openfreemap/b3",
        ] {
            fs::create_dir_all(root.0.join(d)).unwrap();
        }
        fs::write(areas.join("a/area.json"), b"{}").unwrap();
        let dir = Builds::versioned(cache.clone(), Some(cache.join("b2")))
            .with_areas(Some(crate::map::area::Areas::open(areas.clone())));
        assert_eq!(
            dir.read_order(),
            [
                cache.join("b2"),
                areas.join("a/openfreemap/b2"),
                cache.join("b1"),
                areas.join("a/openfreemap/b0"),
            ]
        );
    }

    #[test]
    fn read_newest_takes_the_first_build_that_has_the_tile() {
        let root = TempDir::new("disk-newest");
        let dirs = ["b3", "b2", "b1"].map(|b| root.0.join(b)).to_vec();
        let key = TileKey::new(14, 1, 2);
        assert!(read_newest(&dirs, &key).is_none());
        write_disk(&dirs[2], &key, SAMPLE);
        assert!(read_newest(&dirs, &key).is_some_and(|(_, stale)| stale));
        write_disk(&dirs[0], &key, SAMPLE);
        assert!(read_newest(&dirs, &key).is_some_and(|(_, stale)| !stale));
        // A saved area's copy of the build in use is as new as the cache's.
        let other = TileKey::new(14, 3, 4);
        write_disk(&root.0.join("area/b3"), &other, SAMPLE);
        let dirs = ["b3", "area/b3", "b2"].map(|b| root.0.join(b)).to_vec();
        assert!(read_newest(&dirs, &other).is_some_and(|(_, stale)| !stale));
    }

    #[test]
    fn evict_takes_tiles_a_newer_build_replaced_before_older_unreplaced_ones() {
        let root = TempDir::new("disk-evict-replaced");
        let hour = Duration::from_secs(3600);
        // Only in b1, used longest ago: kept while replaced tiles remain.
        plant(&root.0.join("openfreemap/b1/14/0-0.pbf"), 1000, hour * 30);
        // In b1 and b2: b1's copy is replaced, though used recently.
        plant(
            &root.0.join("openfreemap/b1/14/1-0.pbf"),
            1000,
            Duration::ZERO,
        );
        plant(&root.0.join("openfreemap/b2/14/1-0.pbf"), 1000, hour);
        plant(
            &root.0.join("openfreemap/b0/14/1-0.pbf"),
            1000,
            Duration::ZERO,
        );
        plant(&root.0.join("terrarium/10/0-0.pbf"), 1000, hour * 2);

        // 5000 B over a 4000 B cap: down to 3600, two tiles.
        assert_eq!(evict(&root.0, 4000), (2, 2000));
        assert!(!root.0.join("openfreemap/b1/14/1-0.pbf").exists());
        assert!(!root.0.join("openfreemap/b0/14/1-0.pbf").exists());
        assert!(root.0.join("openfreemap/b2/14/1-0.pbf").exists());
        assert!(root.0.join("openfreemap/b1/14/0-0.pbf").exists());

        // Then the least recently used, whatever its build.
        assert_eq!(evict(&root.0, 2500), (1, 1000));
        assert!(!root.0.join("openfreemap/b1/14/0-0.pbf").exists());
    }

    #[test]
    fn zoom_dirs_of_the_pre_build_layout_go() {
        let root = TempDir::new("disk-legacy-builds");
        plant(&root.0.join("openfreemap/14/1-1.pbf"), 10, Duration::ZERO);
        plant(
            &root.0.join("openfreemap/b1/14/1-1.pbf"),
            10,
            Duration::ZERO,
        );
        plant(
            &root.0.join("openfreemap/b0/14/1-1.pbf"),
            10,
            Duration::ZERO,
        );
        remove_legacy_layout(&root.0);
        assert!(!root.0.join("openfreemap/14").exists());
        assert!(root.0.join("openfreemap/b1/14/1-1.pbf").exists());
        assert!(root.0.join("openfreemap/b0/14/1-1.pbf").exists());
    }

    fn tilejson(build: &str) -> String {
        format!(r#"{{"tiles":["https://t.test/planet/{build}/{{z}}/{{x}}/{{y}}.pbf"]}}"#)
    }

    /// Builds under `root`, whose TileJSON endpoint is unreachable.
    fn offline(root: &Path) -> Builds {
        Builds::open(
            HttpFetcher::new(TileSource::DEFAULT).at("http://127.0.0.1:9/planet"),
            Some(root.to_path_buf()),
        )
    }

    #[test]
    fn offline_the_kept_tilejson_names_the_build() {
        let root = TempDir::new("builds-offline");
        assert_eq!(offline(&root.0).get(), None);
        assert!(offline(&root.0).template().is_err(), "nothing kept");
        fs::write(root.0.join(TILEJSON_FILE), tilejson("b1")).unwrap();
        fs::create_dir_all(root.0.join("b1/12")).unwrap();
        let builds = offline(&root.0);
        assert_eq!(builds.get(), Some(root.0.join("b1")));

        let (template, dir) = builds.template().unwrap();

        assert_eq!(template, "https://t.test/planet/b1/{z}/{x}/{y}.pbf");
        assert_eq!(dir, Some(root.0.join("b1")));
        assert_eq!(builds.generation(), 0);
        assert!(root.0.join("b1/12").exists());
    }

    #[test]
    fn a_new_build_moves_the_builds_and_keeps_the_old_ones() {
        let root = TempDir::new("builds-new");
        for d in ["b1/12", "b0/3"] {
            fs::create_dir_all(root.0.join(d)).unwrap();
        }
        fs::write(root.0.join(TILEJSON_FILE), tilejson("b1")).unwrap();
        let builds = offline(&root.0);
        assert!(builds.template().unwrap().0.contains("/b1/"));
        // The document says b2; it arrives through the kept copy here
        // only because the test has no TileJSON server.
        fs::write(root.0.join(TILEJSON_FILE), tilejson("b2")).unwrap();

        builds.resolve_again().unwrap();

        assert_eq!(builds.generation(), 1);
        assert!(builds.template().unwrap().0.contains("/b2/"));
        assert_eq!(
            builds.read_order(),
            [root.0.join("b2"), root.0.join("b1"), root.0.join("b0")]
        );
        assert!(root.0.join("b1/12").exists() && root.0.join("b0/3").exists());
    }

    /// Answers every request on a local port with `body`, after
    /// calling `on_request`.
    fn serve(body: &'static [u8], on_request: impl Fn() + Send + 'static) -> String {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            for mut stream in listener.incoming().flatten() {
                // Read the whole request: closing on unread bytes resets the connection.
                let mut request = Vec::new();
                let mut buf = [0; 1024];
                while !request.windows(4).any(|w| w == b"\r\n\r\n") {
                    match stream.read(&mut buf) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => request.extend_from_slice(&buf[..n]),
                    }
                }
                on_request();
                let head = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(head.as_bytes());
                let _ = stream.write_all(body);
            }
        });
        url
    }

    /// A fetcher on the builds under `root`, whose build b1 is served
    /// at `url`.
    fn fetch_from(root: &Path, url: &str) -> Fetch {
        let doc = format!(r#"{{"tiles":["{url}/b1/{{z}}/{{x}}/{{y}}"]}}"#);
        fs::write(root.join(TILEJSON_FILE), doc).unwrap();
        Fetch {
            builds: offline(root),
            budget: None,
        }
    }

    #[test]
    fn a_fetched_tile_is_decoded_and_written_to_its_build() {
        let root = TempDir::new("fetch-write");
        let key = TileKey::new(14, 1, 2);

        let tile = fetch_from(&root.0, &serve(SAMPLE, || {}))
            .fetch(&key)
            .unwrap();

        assert!(!tile.tile.layers.is_empty());
        assert_eq!(read_disk(&root.0.join("b1"), &key), Some(SAMPLE.to_vec()));
    }

    #[test]
    fn an_undecodable_tile_is_drawn_empty_and_not_written() {
        let root = TempDir::new("fetch-broken");
        let key = TileKey::new(14, 1, 2);
        let url = serve(&SAMPLE[..SAMPLE.len() / 2], || {});

        let tile = fetch_from(&root.0, &url).fetch(&key).unwrap();

        assert!(tile.tile.layers.is_empty());
        assert_eq!(read_disk(&root.0.join("b1"), &key), None);
    }

    #[test]
    fn a_fetch_across_a_build_change_is_kept_in_the_old_build_and_asked_again() {
        let root = TempDir::new("fetch-straddle");
        let slot = Arc::new(Mutex::new(None::<Builds>));
        let mover = slot.clone();
        let b2 = root.0.join("b2");
        let url = serve(SAMPLE, move || {
            if let Some(builds) = &*mover.lock().unwrap() {
                builds.set(b2.clone());
            }
        });
        let fetch = fetch_from(&root.0, &url);
        *slot.lock().unwrap() = Some(fetch.builds.clone());
        let key = TileKey::new(3, 1, 2);

        assert!(matches!(fetch.fetch(&key), Err(FetchError::Failed(_))));
        assert_eq!(read_disk(&root.0.join("b1"), &key), Some(SAMPLE.to_vec()));
        assert_eq!(read_disk(&root.0.join("b2"), &key), None);
    }

    #[test]
    fn evict_counts_the_files_beside_the_builds_but_not_the_tilejson() {
        let root = TempDir::new("disk-evict-beside");
        let hour = Duration::from_secs(3600);
        plant(&root.0.join("openfreemap/maritime.bin"), 1000, hour * 3);
        plant(&root.0.join("openfreemap/tilejson.json"), 1000, hour * 4);
        plant(&root.0.join("openfreemap/b1/14/0-0.pbf"), 1000, hour);

        assert_eq!(evict(&root.0, 1500), (1, 1000));
        assert!(!root.0.join("openfreemap/maritime.bin").exists());
        assert!(root.0.join("openfreemap/tilejson.json").exists());
        assert!(root.0.join("openfreemap/b1/14/0-0.pbf").exists());
    }
}
