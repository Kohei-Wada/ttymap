//! Filling an area: tiles the cache has are copied, the rest fetched,
//! within OpenFreeMap's rules for offline downloads
//! (<https://openfreemap.org/tos/>): each download started by the user,
//! at most 3,000 tiles and 50 MB, at most 4 requests at a time, with
//! ttymap's User-Agent. A larger area takes several downloads, each
//! one [`start`]; the next goes on where the last stopped. Bytes are
//! counted as kept (unzipped), never less than what crossed the wire.

use std::collections::VecDeque;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use super::plan::{Bounds, Plan};
use super::{LOCK, Meta, now, read_meta, write_meta};
use crate::map::terrain::dem::decode as decode_dem;
use crate::map::terrain::source::{self as dem, DIR as DEM_DIR};
use crate::map::tile::TileKey;
use crate::map::tile::TileSource;
use crate::map::tile::decode;
use crate::map::tile::disk::{TILEJSON_FILE, tile_path};
use crate::map::tile::fetch::{FetchError, HttpFetcher, http};
use crate::shared::http::{FetchError as HttpError, HttpClient};

pub const MAX_TILES: usize = 3_000;
pub const MAX_BYTES: u64 = 50 << 20;
/// The most tiles an area may have, ten downloads' worth: past it,
/// count it with [`plan::size`](super::plan::size) and refuse. Planning
/// and counting 31,000 tiles took 40 ms on thor; Japan, 2.1 million, 3.6 s.
pub const MAX_AREA_TILES: usize = 10 * MAX_TILES;
const WORKERS: usize = 4;
/// Room left under [`MAX_BYTES`] for the tiles still on their way when
/// it is reached: a dense z14 tile is under 2 MB unzipped.
const IN_FLIGHT: u64 = WORKERS as u64 * (2 << 20);
const TRIES: u32 = 3;
/// The wait before the second try, doubled before the third.
const BACKOFF: Duration = Duration::from_millis(if cfg!(test) { 1 } else { 1000 });
/// Failures in a row that end a download: the network is gone.
const GIVE_UP: usize = 8;
/// Unzipped KB of a tile by zoom, the geometric mean over a town, a
/// stretch of sea and farmland: only the shape across zooms is used
/// where the area's own tiles of some zoom are at hand.
const TYPICAL_KB: [[f64; 15]; 2] = [
    [
        82.0, 201.0, 1345.0, 396.0, 193.0, 161.0, 91.0, 100.0, 94.0, 104.0, 59.0, 33.0, 25.0, 21.0,
        27.0,
    ],
    [
        104.0, 95.0, 99.0, 101.0, 93.0, 89.0, 80.0, 74.0, 111.0, 95.0, 81.0, 36.0, 28.0, 23.0, 23.0,
    ],
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Map,
    Elevation,
}

/// Where each tile of a plan can be found.
struct Places {
    area: PathBuf,
    cache: Option<PathBuf>,
    source: TileSource,
    /// The build being saved; `None` keeps whatever build a tile is of.
    build: Option<String>,
}

impl Places {
    fn area_builds(&self) -> Vec<PathBuf> {
        dirs(&self.area.join(self.source.name()))
    }

    fn cache_builds(&self) -> Vec<PathBuf> {
        let mut builds = self
            .cache
            .as_ref()
            .map_or_else(Vec::new, |c| dirs(&c.join(self.source.name())));
        builds.sort_by(|a, b| b.file_name().cmp(&a.file_name()));
        if let Some(build) = &self.build {
            builds.sort_by_key(|d| d.file_name().is_none_or(|n| n != build.as_str()));
        }
        builds
    }

    /// The area's copy of `key`: of the build being saved, if one is.
    fn found(&self, kind: Kind, key: &TileKey, area_builds: &[PathBuf]) -> Option<PathBuf> {
        match kind {
            Kind::Elevation => Some(tile_path(&self.area.join(DEM_DIR), key)),
            Kind::Map => area_builds
                .iter()
                .filter(|d| {
                    self.build
                        .as_ref()
                        .is_none_or(|b| d.file_name().is_some_and(|n| n == b.as_str()))
                })
                .map(|d| tile_path(d, key))
                .find(|p| p.is_file()),
        }
        .filter(|p| p.is_file())
    }

    fn has(&self, kind: Kind, key: &TileKey, area_builds: &[PathBuf]) -> bool {
        self.found(kind, key, area_builds).is_some()
    }

    /// The cache's copy of `key`, and the build directory name it goes
    /// under in the area.
    fn in_cache(&self, kind: Kind, key: &TileKey, cache_builds: &[PathBuf]) -> Option<PathBuf> {
        match kind {
            Kind::Elevation => {
                let p = tile_path(&self.cache.as_ref()?.join(DEM_DIR), key);
                p.is_file().then_some(p)
            }
            Kind::Map => cache_builds
                .iter()
                .filter(|d| {
                    self.build
                        .as_ref()
                        .is_none_or(|b| d.file_name().is_some_and(|n| n == b.as_str()))
                })
                .map(|d| tile_path(d, key))
                .find(|p| p.is_file()),
        }
    }
}

fn dirs(dir: &Path) -> Vec<PathBuf> {
    fs::read_dir(dir)
        .map(|entries| {
            entries
                .flatten()
                .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
                .map(|e| e.path())
                .collect()
        })
        .unwrap_or_default()
}

/// What saving a plan takes, before it starts.
#[derive(Debug, Clone, Default)]
pub struct Count {
    pub tiles: usize,
    /// Already in the area.
    pub have: usize,
    /// To be copied from the cache.
    pub copy: usize,
    /// Tiles to fetch, map and elevation, which the limits count.
    pub fetch: usize,
    /// About how many bytes the whole area is, and those to fetch.
    pub bytes: u64,
    pub fetch_bytes: u64,
    /// Downloads it takes within the limits.
    pub parts: usize,
    /// Of `parts`, more than one for the byte limit, not the tile limit.
    pub by_bytes: bool,
}

/// The size of each tile of a plan not at hand, from those of the area
/// that are, as a ratio to [`TYPICAL_KB`] by zoom. Down to [`REGION`] a
/// tile is mostly the region around the area; finer ones are the area
/// itself, so the ratio runs on log-linearly from there, past the finest
/// zoom at hand.
struct Sizes {
    known: [[(u64, u64); 15]; 2],
}

/// The coarsest zoom whose tiles hold the area's own density, not the
/// region's; typical when nothing coarser is at hand.
const REGION: usize = 8;
/// The steepest the ratio's log grows a zoom past the finest at hand:
/// about what a dense city and open sea show between z8 and z14.
const MOST_SLOPE: f64 = 0.3;

impl Sizes {
    fn add(&mut self, kind: Kind, z: u32, bytes: u64) {
        let k = &mut self.known[kind as usize][z as usize];
        *k = (k.0 + bytes, k.1 + 1);
    }

    fn guess(&self, kind: Kind, z: u32) -> u64 {
        let typical = &TYPICAL_KB[kind as usize];
        let mut at: Vec<(f64, f64)> = self.known[kind as usize]
            .iter()
            .enumerate()
            .filter(|(_, k)| k.1 > 0)
            .map(|(k, &(b, n))| (k as f64, (b as f64 / n as f64 / 1024.0 / typical[k]).ln()))
            .collect();
        if at.first().is_none_or(|&(k, _)| k as usize > REGION) {
            at.insert(0, (REGION as f64, 0.0));
        }
        let z = z as usize;
        let zf = z as f64;
        let ln = match at.iter().position(|&(k, _)| k >= zf) {
            Some(0) => at[0].1,
            Some(i) => {
                let ((k0, r0), (k1, r1)) = (at[i - 1], at[i]);
                r0 + (r1 - r0) * (zf - k0) / (k1 - k0)
            }
            None => {
                let (k, r) = at[at.len() - 1];
                let base = at
                    .iter()
                    .rev()
                    .find(|p| p.0 as usize <= REGION)
                    .map_or(0.0, |p| p.1);
                let slope = if k as usize > REGION {
                    (r - base) / (k - REGION as f64)
                } else {
                    0.0
                };
                r + slope.clamp(-MOST_SLOPE, MOST_SLOPE) * (zf - k)
            }
        };
        (typical[z] * ln.exp() * 1024.0) as u64
    }
}

/// Count what saving `plan` into the area directory `area` takes. `cache`
/// is the tile cache root; `refresh` counts the tiles of an older build
/// of the map as not there.
pub fn count(
    plan: &Plan,
    area: &Path,
    cache: Option<&Path>,
    source: TileSource,
    refresh: bool,
) -> Count {
    let places = Places {
        area: area.to_path_buf(),
        cache: cache.map(Path::to_path_buf),
        source,
        build: refresh.then(|| cached_build(cache, source)).flatten(),
    };
    let (area_builds, cache_builds) = (places.area_builds(), places.cache_builds());
    let mut c = Count::default();
    let mut sizes = Sizes {
        known: [[(0, 0); 15]; 2],
    };
    let mut fetch = Vec::new();
    for (kind, keys) in [(Kind::Map, &plan.vector), (Kind::Elevation, &plan.dem)] {
        for key in keys {
            c.tiles += 1;
            let at = places.found(kind, key, &area_builds).map(|p| (p, true));
            match at.or_else(|| {
                places
                    .in_cache(kind, key, &cache_builds)
                    .map(|p| (p, false))
            }) {
                Some((p, here)) => {
                    if here {
                        c.have += 1;
                    } else {
                        c.copy += 1;
                    }
                    let bytes = fs::metadata(p).map_or(0, |m| m.len());
                    sizes.add(kind, key.z, bytes);
                    c.bytes += bytes;
                }
                None => fetch.push((kind, key.z)),
            }
        }
    }
    c.fetch = fetch.len();
    c.fetch_bytes = fetch.iter().map(|&(kind, z)| sizes.guess(kind, z)).sum();
    c.bytes += c.fetch_bytes;
    let by_tiles = c.fetch.div_ceil(MAX_TILES);
    let by_bytes = c.fetch_bytes.div_ceil(MAX_BYTES - IN_FLIGHT) as usize;
    c.parts = by_tiles
        .max(by_bytes)
        .max(usize::from(c.fetch + c.copy > 0));
    c.by_bytes = by_bytes > by_tiles;
    c
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Running,
    /// Every tile of the plan is there.
    Done,
    /// This download reached a limit; another one goes on.
    PartDone,
    Cancelled,
    Failed,
}

/// A download's progress, read while it runs.
#[derive(Debug, Clone)]
pub struct Progress {
    pub state: State,
    pub total: usize,
    pub done: usize,
    pub copied: usize,
    pub fetched: usize,
    pub fetched_bytes: u64,
    pub failed: usize,
    pub message: String,
}

#[derive(Default)]
struct Shared {
    total: AtomicUsize,
    done: AtomicUsize,
    copied: AtomicUsize,
    /// Map tiles asked of the server, which the limit counts.
    asked: AtomicUsize,
    fetched: AtomicUsize,
    fetched_bytes: AtomicU64,
    failed: AtomicUsize,
    failed_in_a_row: AtomicUsize,
    cancel: AtomicBool,
    /// No more map tiles in this download.
    limit: AtomicBool,
    /// Why the workers stopped early.
    stopped: Mutex<Option<(State, String)>>,
    /// Set once the download has let go of the area.
    finished: Mutex<Option<(State, String)>>,
}

/// A running download; it goes on when dropped.
pub struct Download(Arc<Shared>);

impl Download {
    pub fn progress(&self) -> Progress {
        let s = &self.0;
        let (state, message) = s
            .finished
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
            .unwrap_or((State::Running, String::new()));
        Progress {
            state,
            total: s.total.load(Ordering::Relaxed),
            done: s.done.load(Ordering::Relaxed),
            copied: s.copied.load(Ordering::Relaxed),
            fetched: s.fetched.load(Ordering::Relaxed),
            fetched_bytes: s.fetched_bytes.load(Ordering::Relaxed),
            failed: s.failed.load(Ordering::Relaxed),
            message,
        }
    }

    /// Stop after the tiles on their way; what is there stays.
    pub fn cancel(&self) {
        self.0.cancel.store(true, Ordering::Relaxed);
    }
}

/// What to save.
pub struct Job {
    /// The area's directory; made if it isn't there.
    pub area: PathBuf,
    pub name: String,
    pub bounds: Bounds,
    pub plan: Plan,
    pub cache: Option<PathBuf>,
    pub source: TileSource,
    /// Fetch again what an older build of the map left in the area.
    pub refresh: bool,
}

/// When the view on screen began waiting for tiles, in ms since the
/// epoch; 0 while it has them all.
static VIEW_LOADING: AtomicU64 = AtomicU64::new(0);
/// How long downloads hold back for the view: past it the view's tiles
/// are not coming (offline), and holding back would stop the download.
const GIVE_WAY: Duration = Duration::from_secs(3);

/// Whether the frame just drawn lacks tiles: the downloads hold back
/// while it does, so that the tiles in view come first.
pub fn view_loading(loading: bool) {
    if !loading {
        VIEW_LOADING.store(0, Ordering::Relaxed);
    } else if VIEW_LOADING.load(Ordering::Relaxed) == 0 {
        VIEW_LOADING.store(epoch_ms(), Ordering::Relaxed);
    }
}

fn epoch_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(1, |d| d.as_millis() as u64)
}

/// Where a download's tiles come from.
struct Servers {
    tiles: HttpFetcher,
    dem: Box<dyn Fn(&TileKey) -> String + Send + Sync>,
    /// The sea borders, where the cache has none to copy.
    maritime: fn() -> Result<Vec<u8>, String>,
}

impl Servers {
    fn of(source: TileSource) -> Self {
        Self {
            tiles: HttpFetcher::new(source),
            dem: Box::new(dem::url),
            maritime: crate::map::tile::maritime::download,
        }
    }
}

/// Start one download of `job` on threads of its own. Refused while
/// another download fills the same area, in this ttymap or another.
pub fn start(job: Job) -> Result<Download, String> {
    let servers = Servers::of(job.source);
    start_with(job, servers)
}

fn start_with(job: Job, servers: Servers) -> Result<Download, String> {
    fs::create_dir_all(&job.area).map_err(|e| e.to_string())?;
    take_lock(&job.area)?;
    let meta = match read_meta(&job.area) {
        Some(mut meta) => {
            meta.name = job.name.clone();
            meta
        }
        None => Meta {
            name: job.name.clone(),
            bounds: job.bounds,
            created: now(),
            updated: now(),
            complete: false,
        },
    };
    if let Err(e) = write_meta(&job.area, &meta) {
        let _ = fs::remove_file(job.area.join(LOCK));
        return Err(e.to_string());
    }
    let shared = Arc::new(Shared::default());
    let s = shared.clone();
    thread::Builder::new()
        .name("ttymap-area".into())
        .spawn(move || {
            let (state, message) = run(&job, &servers, meta, &s);
            let _ = fs::remove_file(job.area.join(LOCK));
            *s.finished.lock().unwrap_or_else(|e| e.into_inner()) = Some((state, message));
        })
        .map_err(|e| e.to_string())?;
    Ok(Download(shared))
}

fn take_lock(area: &Path) -> Result<(), String> {
    let lock = area.join(LOCK);
    if super::locked(area) {
        return Err("another download is filling this area".into());
    }
    let _ = fs::remove_file(&lock);
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&lock)
        .and_then(|mut f| {
            std::io::Write::write_all(&mut f, std::process::id().to_string().as_bytes())
        })
        .map_err(|_| "another download is filling this area".into())
}

/// The map's build the cache last heard of.
fn cached_build(cache: Option<&Path>, source: TileSource) -> Option<String> {
    let body = fs::read(cache?.join(source.name()).join(TILEJSON_FILE)).ok()?;
    let template = http::parse_template(&body).ok()?;
    Some(http::build_id(&template).to_string())
}

fn run(job: &Job, servers: &Servers, mut meta: Meta, s: &Shared) -> (State, String) {
    let http = &servers.tiles;
    let tilejson = http.tilejson().ok().or_else(|| {
        let cached = job
            .cache
            .as_ref()?
            .join(job.source.name())
            .join(TILEJSON_FILE);
        fs::read(cached).ok()
    });
    let template = tilejson.and_then(|body| http::parse_template(&body).ok());
    let build = template.as_deref().map(|t| http::build_id(t).to_string());
    let places = Places {
        area: job.area.clone(),
        cache: job.cache.clone(),
        source: job.source,
        build: build.clone().filter(|_| job.refresh),
    };
    save_maritime(job, servers.maritime);

    let (area_builds, cache_builds) = (places.area_builds(), places.cache_builds());
    let (mut had, mut queue, mut copies) = (VecDeque::new(), VecDeque::new(), VecDeque::new());
    for (kind, keys) in [
        (Kind::Map, &job.plan.vector),
        (Kind::Elevation, &job.plan.dem),
    ] {
        for key in keys {
            s.total.fetch_add(1, Ordering::Relaxed);
            if places.has(kind, key, &area_builds) {
                had.push_back((kind, key.clone()));
            } else if places.in_cache(kind, key, &cache_builds).is_some() {
                copies.push_back((kind, key.clone()));
            } else {
                queue.push_back((kind, key.clone()));
            }
        }
    }
    // What the area and the cache have first: it needs no network.
    had.extend(copies);
    had.extend(queue);
    let queue = Mutex::new(had);
    let ctx = Worker {
        places: &places,
        area_builds: &area_builds,
        cache_builds: &cache_builds,
        template: template.as_deref(),
        build: build.as_deref(),
        http,
        dem: HttpClient::with_timeout("dem", Duration::from_secs(10)),
        dem_url: &*servers.dem,
        queue: &queue,
        s,
    };
    let lock = job.area.join(LOCK);
    thread::scope(|scope| {
        let workers: Vec<_> = (0..WORKERS).map(|_| scope.spawn(|| ctx.work())).collect();
        // Keep the lock fresh while the workers run.
        while !workers.iter().all(|w| w.is_finished()) {
            let _ = fs::OpenOptions::new()
                .write(true)
                .open(&lock)
                .and_then(|f| f.set_modified(std::time::SystemTime::now()));
            thread::sleep(Duration::from_millis(500));
        }
    });

    let left = queue.into_inner().unwrap_or_else(|e| e.into_inner()).len();
    let done = s.done.load(Ordering::Relaxed);
    let total = s.total.load(Ordering::Relaxed);
    meta.updated = now();
    meta.complete = done == total;
    let saved = write_meta(&job.area, &meta);
    if meta.complete
        && job.refresh
        && let Some(build) = &build
    {
        for dir in places.area_builds() {
            if dir.file_name().is_some_and(|n| n != build.as_str()) {
                let _ = fs::remove_dir_all(dir);
            }
        }
    }
    let failed = s.failed.load(Ordering::Relaxed);
    if let Some(msg) = s.stopped.lock().unwrap_or_else(|e| e.into_inner()).take() {
        return msg;
    }
    if let Err(e) = saved {
        return (State::Failed, format!("area.json: {e}"));
    }
    if meta.complete {
        return (State::Done, String::new());
    }
    if s.cancel.load(Ordering::Relaxed) {
        return (State::Cancelled, format!("{} tiles left", total - done));
    }
    if s.limit.load(Ordering::Relaxed) {
        return (
            State::PartDone,
            format!("{} tiles left for the next download", total - done),
        );
    }
    (
        State::Failed,
        format!("{failed} tiles failed, {left} not tried; try again"),
    )
}

/// The low-zoom sea borders: copied from the cache, else fetched.
fn save_maritime(job: &Job, download: fn() -> Result<Vec<u8>, String>) {
    use crate::map::tile::maritime;
    let to = job.area.join(job.source.name()).join(maritime::FILE);
    if job.source != TileSource::OpenFreeMap || to.is_file() {
        return;
    }
    let from = job
        .cache
        .as_ref()
        .map(|c| c.join(job.source.name()).join(maritime::FILE));
    let bytes = from
        .and_then(|p| fs::read(p).ok())
        .filter(|b| maritime::verified(b))
        .or_else(|| download().ok());
    if let Some(bytes) = bytes {
        let _ = write(&to, &bytes);
    }
}

struct Worker<'a> {
    places: &'a Places,
    area_builds: &'a [PathBuf],
    cache_builds: &'a [PathBuf],
    template: Option<&'a str>,
    build: Option<&'a str>,
    http: &'a HttpFetcher,
    dem: HttpClient,
    dem_url: &'a (dyn Fn(&TileKey) -> String + Send + Sync),
    queue: &'a Mutex<VecDeque<(Kind, TileKey)>>,
    s: &'a Shared,
}

impl Worker<'_> {
    fn stop(&self, state: State, message: String) {
        self.s.cancel.store(true, Ordering::Relaxed);
        let mut f = self.s.stopped.lock().unwrap_or_else(|e| e.into_inner());
        f.get_or_insert((state, message));
    }

    fn next(&self) -> Option<(Kind, TileKey)> {
        let mut q = self.queue.lock().unwrap_or_else(|e| e.into_inner());
        if self.s.cancel.load(Ordering::Relaxed) {
            return None;
        }
        // Past the limit only copies go on.
        let limit = self.s.limit.load(Ordering::Relaxed);
        let at = q.iter().position(|(kind, key)| {
            !limit
                || self.places.found(*kind, key, self.area_builds).is_some()
                || self
                    .places
                    .in_cache(*kind, key, self.cache_builds)
                    .is_some()
        })?;
        q.remove(at)
    }

    fn work(&self) {
        while let Some((kind, key)) = self.next() {
            match self.one(kind, &key) {
                Ok(false) => {}
                Ok(true) => {
                    self.s.done.fetch_add(1, Ordering::Relaxed);
                    self.s.failed_in_a_row.store(0, Ordering::Relaxed);
                }
                Err(e) => {
                    self.s.failed.fetch_add(1, Ordering::Relaxed);
                    log::warn!("area: {key}: {e}");
                    if self.s.failed_in_a_row.fetch_add(1, Ordering::Relaxed) + 1 >= GIVE_UP {
                        self.stop(
                            State::Failed,
                            format!("{GIVE_UP} tiles failed in a row: {e}"),
                        );
                    }
                }
            }
        }
    }

    fn target(&self, kind: Kind, key: &TileKey, build: &str) -> PathBuf {
        match kind {
            Kind::Elevation => tile_path(&self.places.area.join(DEM_DIR), key),
            Kind::Map => tile_path(
                &self.places.area.join(self.places.source.name()).join(build),
                key,
            ),
        }
    }

    /// Keep, copy or fetch one tile; `false` when it was put back, over
    /// the limit. A tile the area or the cache has but can't be used is
    /// fetched again.
    fn one(&self, kind: Kind, key: &TileKey) -> Result<bool, String> {
        if let Some(have) = self.places.found(kind, key, self.area_builds)
            && fs::read(&have).is_ok_and(|b| usable(kind, &b))
        {
            return Ok(true);
        }
        if let Some(from) = self.places.in_cache(kind, key, self.cache_builds)
            && let Ok(bytes) = fs::read(&from)
            && usable(kind, &bytes)
        {
            let build = from
                .parent()
                .and_then(Path::parent)
                .and_then(Path::file_name)
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            self.write(&self.target(kind, key, &build), &bytes)?;
            self.s.copied.fetch_add(1, Ordering::Relaxed);
            return Ok(true);
        }
        if kind == Kind::Map && self.template.is_none() {
            self.stop(State::Failed, "the map server can't be reached".into());
            return Err("no tile URL".into());
        }
        self.give_way();
        if !self.reserve() {
            self.queue
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push_front((kind, key.clone()));
            return Ok(false);
        }
        let bytes = match kind {
            Kind::Elevation => self.fetch_dem(key)?,
            Kind::Map => self.fetch_map(self.template.unwrap_or_default(), key)?,
        };
        self.s.fetched.fetch_add(1, Ordering::Relaxed);
        let total = self
            .s
            .fetched_bytes
            .fetch_add(bytes.len() as u64, Ordering::Relaxed)
            + bytes.len() as u64;
        if total + IN_FLIGHT >= MAX_BYTES {
            self.s.limit.store(true, Ordering::Relaxed);
        }
        if !usable(kind, &bytes) {
            return Err(format!(
                "an unusable tile from the server ({} bytes)",
                bytes.len()
            ));
        }
        // An empty file: the source has no tile here.
        self.write(
            &self.target(kind, key, self.build.unwrap_or_default()),
            &bytes,
        )?;
        Ok(true)
    }

    fn give_way(&self) {
        loop {
            let since = VIEW_LOADING.load(Ordering::Relaxed);
            if since == 0
                || epoch_ms().saturating_sub(since) > GIVE_WAY.as_millis() as u64
                || self.s.cancel.load(Ordering::Relaxed)
            {
                return;
            }
            thread::sleep(Duration::from_millis(20));
        }
    }

    /// Count one more tile against this download's limits.
    fn reserve(&self) -> bool {
        if self.s.limit.load(Ordering::Relaxed) {
            return false;
        }
        let n = self.s.asked.fetch_add(1, Ordering::Relaxed) + 1;
        if n > MAX_TILES {
            self.s.asked.fetch_sub(1, Ordering::Relaxed);
            self.s.limit.store(true, Ordering::Relaxed);
            return false;
        }
        if n == MAX_TILES {
            self.s.limit.store(true, Ordering::Relaxed);
        }
        true
    }

    fn fetch_map(&self, template: &str, key: &TileKey) -> Result<Vec<u8>, String> {
        retry(|| match self.http.tile(template, key) {
            Err(FetchError::Missing) => Ok(Some(Vec::new())),
            Ok(bytes) => Ok(Some(bytes)),
            Err(FetchError::Failed(e)) => Err(e),
        })
    }

    fn fetch_dem(&self, key: &TileKey) -> Result<Vec<u8>, String> {
        retry(|| match self.dem.get_bytes(&(self.dem_url)(key)) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(HttpError::Http(404)) => Ok(Some(Vec::new())),
            Err(e) => Err(e.to_string()),
        })
    }

    fn write(&self, path: &Path, bytes: &[u8]) -> Result<(), String> {
        write(path, bytes).map_err(|e| {
            log::warn!("area: writing {}: {e}", path.display());
            let msg = format!("writing tiles: {e}");
            self.stop(State::Failed, msg.clone());
            msg
        })
    }
}

/// What the engine can read: a tile it decodes, or an empty one.
fn usable(kind: Kind, bytes: &[u8]) -> bool {
    bytes.is_empty()
        || match kind {
            Kind::Map => {
                std::panic::catch_unwind(|| decode::try_decode(bytes).is_some()).unwrap_or(false)
            }
            Kind::Elevation => decode_dem(bytes).is_ok(),
        }
}

fn retry(mut once: impl FnMut() -> Result<Option<Vec<u8>>, String>) -> Result<Vec<u8>, String> {
    let mut last = String::new();
    for i in 0..TRIES {
        if i > 0 {
            thread::sleep(BACKOFF * (1 << i));
        }
        match once() {
            Ok(Some(bytes)) => return Ok(bytes),
            Ok(None) => {}
            Err(e) => last = e,
        }
    }
    Err(last)
}

/// Write through a temp file and a rename; unlike the cache's writes, a
/// failure (a full disk) stops the download.
fn write(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| std::io::Error::other("no parent"))?;
    fs::create_dir_all(parent)?;
    let tmp = parent.join(format!(
        ".{}.{}.{:?}.tmp",
        path.file_name().unwrap_or_default().to_string_lossy(),
        std::process::id(),
        thread::current().id()
    ));
    let result = fs::write(&tmp, bytes).and_then(|()| fs::rename(&tmp, path));
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::time::{Instant, SystemTime};

    /// A tile server on localhost that keeps count of what it was asked.
    #[derive(Default)]
    struct Served {
        build: Mutex<String>,
        /// Bytes of each tile.
        size: AtomicUsize,
        delay_ms: AtomicU64,
        down: AtomicBool,
        /// After this many tile requests the TileJSON names build b2.
        new_build_after: AtomicUsize,
        requests: AtomicUsize,
        in_flight: AtomicUsize,
        most_in_flight: AtomicUsize,
        paths: Mutex<Vec<String>>,
        agents: Mutex<HashSet<String>>,
        /// Paths answered 404, and paths answered with bytes no tile is.
        missing: Mutex<HashSet<String>>,
        broken: Mutex<HashSet<String>>,
    }

    /// The tiles asked for so far; a retry asks for the same one again.
    fn tiles_asked(s: &Served) -> usize {
        s.paths.lock().unwrap().iter().collect::<HashSet<_>>().len()
    }

    /// A map tile of about `size` bytes: one layer, padded with a field
    /// decoders skip.
    fn map_tile(size: usize) -> Vec<u8> {
        let mut tile = vec![0x1a, 5, 0x0a, 1, b'x', 0x78, 2, 0x9a, 0x06];
        let pad = size.saturating_sub(12);
        let mut n = pad;
        while n >= 0x80 {
            tile.push((n as u8 & 0x7f) | 0x80);
            n >>= 7;
        }
        tile.push(n as u8);
        tile.resize(tile.len() + pad, 0);
        tile
    }

    fn elevation_tile() -> Vec<u8> {
        use crate::map::terrain::dem::{TILE, tests::png};
        png(TILE as u32, png::ColorType::Rgb, &[128, 0, 0])
    }

    fn serve(served: &Arc<Served>) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        *served.build.lock().unwrap() = "b1".into();
        let (s, base) = (served.clone(), url.clone());
        thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let (s, base) = (s.clone(), base.clone());
                thread::spawn(move || answer(stream, &s, &base));
            }
        });
        url
    }

    fn answer(mut stream: std::net::TcpStream, s: &Served, base: &str) {
        let mut request = Vec::new();
        let mut buf = [0; 1024];
        while !request.windows(4).any(|w| w == b"\r\n\r\n") {
            match stream.read(&mut buf) {
                Ok(0) | Err(_) => return,
                Ok(n) => request.extend_from_slice(&buf[..n]),
            }
        }
        if s.down.load(Ordering::Relaxed) {
            return;
        }
        let text = String::from_utf8_lossy(&request).into_owned();
        let path = text.split(' ').nth(1).unwrap_or("").to_string();
        // Only this server's paths: something else on the machine may knock.
        if path != "/tilejson"
            && !["/b1/", "/b2/", "/dem/"]
                .iter()
                .any(|p| path.starts_with(p))
        {
            return;
        }
        if let Some(agent) = text.lines().find_map(|l| {
            l.strip_prefix("user-agent: ")
                .or(l.strip_prefix("User-Agent: "))
        }) {
            s.agents.lock().unwrap().insert(agent.to_string());
        }
        let body = if path == "/tilejson" {
            let build = s.build.lock().unwrap().clone();
            format!(r#"{{"tiles":["{base}/{build}/{{z}}/{{x}}/{{y}}"]}}"#).into_bytes()
        } else {
            let now = s.in_flight.fetch_add(1, Ordering::SeqCst) + 1;
            s.most_in_flight.fetch_max(now, Ordering::SeqCst);
            thread::sleep(Duration::from_millis(s.delay_ms.load(Ordering::Relaxed)));
            let n = s.requests.fetch_add(1, Ordering::SeqCst) + 1;
            let after = s.new_build_after.load(Ordering::Relaxed);
            if after > 0 && n >= after {
                *s.build.lock().unwrap() = "b2".into();
            }
            s.paths.lock().unwrap().push(path.clone());
            s.in_flight.fetch_sub(1, Ordering::SeqCst);
            if s.broken.lock().unwrap().contains(&path) {
                b"no tile".to_vec()
            } else if path.starts_with("/dem/") {
                elevation_tile()
            } else {
                map_tile(s.size.load(Ordering::Relaxed))
            }
        };
        let status = if s.missing.lock().unwrap().contains(&path) {
            "404 Not Found"
        } else {
            "200 OK"
        };
        let head = format!(
            "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        let _ = stream.write_all(head.as_bytes());
        let _ = stream.write_all(&body);
    }

    fn servers(url: &str) -> Servers {
        let dem = format!("{url}/dem");
        Servers {
            tiles: HttpFetcher::new(TileSource::OpenFreeMap).at(&format!("{url}/tilejson")),
            dem: Box::new(move |k| format!("{dem}/{}/{}/{}.png", k.z, k.x, k.y)),
            maritime: || Err("not in tests".into()),
        }
    }

    fn tmp(name: &str) -> tempfile::TempDir {
        tempfile::Builder::new()
            .prefix(&format!("ttymap-area-{name}-"))
            .tempdir()
            .unwrap()
    }

    /// `map` z14 map tiles and `dem` z13 elevation tiles.
    fn tiles(map: i32, dem: i32) -> Plan {
        Plan {
            vector: (0..map)
                .map(|i| TileKey::new(14, i % 100, i / 100))
                .collect(),
            dem: (0..dem)
                .map(|i| TileKey::new(13, i % 100, i / 100))
                .collect(),
        }
    }

    fn job(area: &Path, plan: &Plan, refresh: bool) -> Job {
        Job {
            area: area.to_path_buf(),
            name: "test".into(),
            bounds: Bounds {
                west: 0.0,
                south: 0.0,
                east: 1.0,
                north: 1.0,
            },
            plan: plan.clone(),
            cache: None,
            source: TileSource::OpenFreeMap,
            refresh,
        }
    }

    /// Wait for the end; fails once no tile has come for a minute, as a
    /// slow machine may need longer than that for all of them.
    fn finish(d: &Download) -> Progress {
        let (mut done, mut moved) = (0, Instant::now());
        loop {
            let p = d.progress();
            if p.state != State::Running {
                return p;
            }
            if p.done != done {
                (done, moved) = (p.done, Instant::now());
            }
            assert!(moved.elapsed() < Duration::from_secs(60), "{p:?}");
            thread::sleep(Duration::from_millis(5));
        }
    }

    fn files(dir: &Path) -> usize {
        fs::read_dir(dir).map_or(0, |entries| {
            entries
                .flatten()
                .map(|e| {
                    let p = e.path();
                    if p.is_dir() {
                        files(&p)
                    } else {
                        usize::from(p.extension().is_some_and(|x| x == "pbf"))
                    }
                })
                .sum()
        })
    }

    #[test]
    fn a_large_area_takes_several_downloads() {
        let dir = tmp("count");
        let plan = super::super::plan(&Bounds {
            west: 139.56,
            south: 35.52,
            east: 139.92,
            north: 35.82,
        });
        let c = count(&plan, dir.path(), None, TileSource::OpenFreeMap, false);
        assert_eq!(c.tiles, plan.vector.len() + plan.dem.len());
        assert_eq!(c.fetch, c.tiles);
        assert!(c.parts >= 2 && c.by_bytes, "{c:?}");
        let small = count(
            &tiles(10, 0),
            dir.path(),
            None,
            TileSource::OpenFreeMap,
            false,
        );
        assert_eq!(small.parts, 1);
    }

    #[test]
    fn each_download_keeps_to_the_limits_and_the_next_goes_on() {
        let served = Arc::new(Served::default());
        let url = serve(&served);
        served.size.store(1 << 20, Ordering::Relaxed);
        let dir = tmp("bytes");
        let (area, plan) = (dir.path(), tiles(100, 40));
        let mut downloads = 0;
        let mut earlier = HashSet::new();
        loop {
            let from = served.paths.lock().unwrap().len();
            let p = finish(&start_with(job(area, &plan, false), servers(&url)).unwrap());
            downloads += 1;
            let asked: HashSet<String> = served.paths.lock().unwrap()[from..]
                .iter()
                .cloned()
                .collect();
            assert!(asked.is_disjoint(&earlier), "a tile fetched twice");
            earlier.extend(asked);
            assert!(
                p.fetched_bytes <= MAX_BYTES,
                "{} MB in one download",
                p.fetched_bytes >> 20
            );
            match p.state {
                State::PartDone => assert!(p.message.contains("tiles left"), "{p:?}"),
                State::Done => break,
                _ => panic!("{p:?}"),
            }
        }
        assert_eq!(downloads, 3);
        assert_eq!(tiles_asked(&served), 140);
        assert_eq!(files(area), 140);
        assert!(served.most_in_flight.load(Ordering::SeqCst) <= WORKERS);
        let agents = served.agents.lock().unwrap();
        assert!(
            agents.iter().all(|a| a.starts_with("ttymap/")),
            "{agents:?}"
        );
        assert!(read_meta(area).unwrap().complete);
    }

    #[test]
    fn a_download_asks_for_at_most_3000_tiles() {
        let served = Arc::new(Served::default());
        let url = serve(&served);
        served.size.store(10, Ordering::Relaxed);
        let dir = tmp("tiles");
        let (area, plan) = (dir.path(), tiles(3_100, 0));
        let p = finish(&start_with(job(area, &plan, false), servers(&url)).unwrap());
        assert_eq!(p.state, State::PartDone);
        assert_eq!(tiles_asked(&served), MAX_TILES);
        let p = finish(&start_with(job(area, &plan, false), servers(&url)).unwrap());
        assert_eq!(p.state, State::Done);
        assert_eq!(tiles_asked(&served), 3_100);
    }

    #[test]
    fn a_stopped_download_goes_on_later() {
        let served = Arc::new(Served::default());
        let url = serve(&served);
        served.size.store(100, Ordering::Relaxed);
        served.delay_ms.store(20, Ordering::Relaxed);
        let dir = tmp("stop");
        let (area, plan) = (dir.path(), tiles(80, 0));
        let d = start_with(job(area, &plan, false), servers(&url)).unwrap();
        while d.progress().done < 10 {
            thread::sleep(Duration::from_millis(5));
        }
        d.cancel();
        let p = finish(&d);
        assert_eq!(p.state, State::Cancelled);
        assert!(p.done < 80 && !area.join(LOCK).exists());
        assert!(!read_meta(area).unwrap().complete);
        served.delay_ms.store(0, Ordering::Relaxed);
        let p = finish(&start_with(job(area, &plan, false), servers(&url)).unwrap());
        assert_eq!(p.state, State::Done);
        assert_eq!(tiles_asked(&served), 80);
    }

    #[test]
    fn after_a_crash_the_next_download_takes_over() {
        let served = Arc::new(Served::default());
        let url = serve(&served);
        served.size.store(100, Ordering::Relaxed);
        let dir = tmp("crash");
        let (area, plan) = (dir.path(), tiles(30, 0));
        // What a ttymap killed halfway leaves: ten tiles and its lock,
        // with no process named in it.
        for key in &plan.vector[..10] {
            write(
                &tile_path(&area.join("openfreemap/b1"), key),
                &map_tile(100),
            )
            .unwrap();
        }
        fs::write(area.join(LOCK), "").unwrap();
        let err = start_with(job(area, &plan, false), servers(&url)).err();
        assert!(err.is_some_and(|e| e.contains("another download")));
        let old = SystemTime::now() - Duration::from_secs(120);
        fs::File::options()
            .write(true)
            .open(area.join(LOCK))
            .unwrap()
            .set_modified(old)
            .unwrap();
        let p = finish(&start_with(job(area, &plan, false), servers(&url)).unwrap());
        assert_eq!(p.state, State::Done);
        assert_eq!(tiles_asked(&served), 20);
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn the_lock_of_a_process_gone_is_taken_at_once() {
        let dir = tmp("gone");
        let area = dir.path();
        fs::create_dir_all(area).unwrap();
        let mut child = std::process::Command::new("true").spawn().unwrap();
        let pid = child.id();
        child.wait().unwrap();
        fs::write(area.join(LOCK), pid.to_string()).unwrap();
        assert!(!super::super::locked(area));
        fs::write(area.join(LOCK), std::process::id().to_string()).unwrap();
        assert!(super::super::locked(area));
    }

    #[test]
    fn without_the_network_it_fails_and_goes_on_once_back() {
        let served = Arc::new(Served::default());
        let url = serve(&served);
        served.size.store(100, Ordering::Relaxed);
        served.new_build_after.store(0, Ordering::Relaxed);
        let dir = tmp("offline");
        let (area, plan) = (dir.path(), tiles(40, 20));
        served.down.store(true, Ordering::Relaxed);
        let p = finish(&start_with(job(area, &plan, false), servers(&url)).unwrap());
        assert_eq!(p.state, State::Failed);
        assert!(p.message.contains("can't be reached"), "{p:?}");
        assert!(!area.join(LOCK).exists());
        // Elevation needs no TileJSON: it fails tile by tile, said once.
        let p = finish(
            &start_with(
                job(tmp("offline-dem").path(), &tiles(0, 20), false),
                servers(&url),
            )
            .unwrap(),
        );
        assert_eq!(p.state, State::Failed);
        assert!(p.message.starts_with("8 tiles failed in a row: "), "{p:?}");
        assert_eq!(p.message.matches("network").count(), 1, "{p:?}");
        served.down.store(false, Ordering::Relaxed);
        let p = finish(&start_with(job(area, &plan, false), servers(&url)).unwrap());
        assert_eq!(p.state, State::Done, "{p:?}");
        assert_eq!(files(area), 60);
    }

    #[test]
    fn what_the_source_lacks_is_saved_empty_and_reading_changes_nothing() {
        use crate::map::area::Areas;
        use crate::map::terrain::source::DemFetcher;
        use crate::map::tile::disk::read_newest;
        use crate::map::tile::fetch::TileFetcher;

        let served = Arc::new(Served::default());
        let url = serve(&served);
        served.size.store(100, Ordering::Relaxed);
        let dir = tmp("answers");
        let root = dir.path();
        let area = root.join("a");
        let plan = tiles(4, 2);
        let (empty, broken, spoilt) = (&plan.vector[1], &plan.vector[2], &plan.vector[3]);
        let (elevation, no_elevation) = (&plan.dem[0], &plan.dem[1]);
        let path = |k: &TileKey| format!("/b1/{}/{}/{}", k.z, k.x, k.y);
        served.missing.lock().unwrap().extend([
            path(empty),
            format!(
                "/dem/{}/{}/{}.png",
                no_elevation.z, no_elevation.x, no_elevation.y
            ),
        ]);
        served.broken.lock().unwrap().insert(path(broken));

        let p = finish(&start_with(job(&area, &plan, false), servers(&url)).unwrap());
        assert_eq!((p.done, p.failed), (5, 1), "{p:?}");
        assert!(!read_meta(&area).unwrap().complete);
        let build = area.join("openfreemap/b1");
        let dem_dir = area.join(DEM_DIR);
        let len = |p: PathBuf| fs::metadata(p).map(|m| m.len()).ok();
        assert_eq!(len(tile_path(&build, empty)), Some(0));
        assert_eq!(len(tile_path(&dem_dir, no_elevation)), Some(0));
        assert_eq!(
            len(tile_path(&build, broken)),
            None,
            "an unusable tile is not kept"
        );

        fn walk(dir: &Path, out: &mut Vec<(PathBuf, u64, SystemTime)>) {
            for e in fs::read_dir(dir).unwrap().flatten() {
                let m = e.metadata().unwrap();
                if m.is_dir() {
                    walk(&e.path(), out);
                } else {
                    out.push((e.path(), m.len(), m.modified().unwrap()));
                }
            }
            out.sort();
        }
        let old = SystemTime::now() - Duration::from_secs(7200);
        let mut before = Vec::new();
        walk(&area, &mut before);
        for (p, ..) in &before {
            fs::File::options()
                .write(true)
                .open(p)
                .unwrap()
                .set_modified(old)
                .unwrap();
        }
        before.clear();
        walk(&area, &mut before);
        let dirs = [build.clone()];
        for key in &plan.vector {
            let tile = read_newest(&dirs, key);
            assert_eq!(tile.is_some(), key != broken, "{key}");
        }
        let dem = DemFetcher::reading(Areas::open(root.to_path_buf()));
        assert!(matches!(dem.fetch(elevation), Ok(Some(_))));
        assert!(matches!(dem.fetch(no_elevation), Ok(None)));
        let mut after = Vec::new();
        walk(&area, &mut after);
        assert_eq!(after, before, "reading changed the area");

        // An update fetches what failed and replaces a file gone bad.
        served.broken.lock().unwrap().clear();
        fs::write(tile_path(&build, spoilt), b"no tile").unwrap();
        let from = served.paths.lock().unwrap().len();
        let p = finish(&start_with(job(&area, &plan, false), servers(&url)).unwrap());
        assert_eq!(p.state, State::Done);
        assert!(read_meta(&area).unwrap().complete);
        let asked: HashSet<String> = served.paths.lock().unwrap()[from..]
            .iter()
            .cloned()
            .collect();
        assert_eq!(asked, HashSet::from([path(broken), path(spoilt)]));
        assert!(read_newest(&dirs, broken).is_some() && read_newest(&dirs, spoilt).is_some());
    }

    #[test]
    fn a_full_disk_stops_the_download() {
        let served = Arc::new(Served::default());
        let url = serve(&served);
        served.size.store(100, Ordering::Relaxed);
        let dir = tmp("disk");
        let (area, plan) = (dir.path(), tiles(20, 0));
        fs::create_dir_all(area.join("openfreemap")).unwrap();
        // Where the tiles go, a file: every write fails, as on a full disk.
        fs::write(area.join("openfreemap/b1"), "").unwrap();
        let p = finish(&start_with(job(area, &plan, false), servers(&url)).unwrap());
        assert_eq!(p.state, State::Failed);
        assert!(p.message.starts_with("writing "), "{p:?}");
        assert!(served.requests.load(Ordering::SeqCst) <= WORKERS * 2);
        assert!(!area.join(LOCK).exists());
    }

    #[test]
    fn two_downloads_never_fill_one_area() {
        let served = Arc::new(Served::default());
        let url = serve(&served);
        served.size.store(100, Ordering::Relaxed);
        served.delay_ms.store(10, Ordering::Relaxed);
        let dir = tmp("two");
        let (area, plan) = (dir.path(), tiles(40, 0));
        let d = start_with(job(area, &plan, false), servers(&url)).unwrap();
        let err = start_with(job(area, &plan, false), servers(&url)).err();
        assert!(err.is_some_and(|e| e.contains("another download")));
        let id = area.file_name().unwrap().to_str().unwrap();
        assert!(
            super::super::delete(area.parent().unwrap(), id).is_err(),
            "deleted while filled"
        );
        assert_eq!(finish(&d).state, State::Done);
        assert_eq!(tiles_asked(&served), 40);
    }

    #[test]
    fn a_new_build_in_the_middle_waits_for_a_refresh() {
        let served = Arc::new(Served::default());
        let url = serve(&served);
        served.size.store(100, Ordering::Relaxed);
        served.new_build_after.store(10, Ordering::Relaxed);
        let dir = tmp("build");
        let (area, plan) = (dir.path(), tiles(40, 0));
        let p = finish(&start_with(job(area, &plan, false), servers(&url)).unwrap());
        assert_eq!(p.state, State::Done);
        assert_eq!(
            files(&area.join("openfreemap/b1")),
            40,
            "one build in one area"
        );
        let p = finish(&start_with(job(area, &plan, true), servers(&url)).unwrap());
        assert_eq!(p.state, State::Done);
        assert_eq!(files(&area.join("openfreemap/b2")), 40);
        assert!(!area.join("openfreemap/b1").exists());
    }
}
