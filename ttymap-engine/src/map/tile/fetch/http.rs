//! HTTP `TileFetcher` — fetches MVT (`.pbf`) tiles for a
//! [`TileSource`] by filling `{z}` / `{x}` / `{y}` in the source's URL
//! template.
//!
//! A TileJSON endpoint is resolved in the background at startup (see
//! [`HttpFetcher::resolve_in_background`]) and otherwise on the first
//! fetch, so a disk-cached start never waits on it. The fetched document is kept
//! next to the disk cache and used when the endpoint can't be reached;
//! failed lookups are retried at most every [`RESOLVE_RETRY`].
//!
//! A TileJSON source versions its tile URLs per build, so its disk
//! cache is keyed by build too: `{source dir}/{build id}/{z}/…`. When
//! a different build resolves, the [`TileDir`] moves to it and the
//! other build directories are deleted.
//!
//! Disk cache is **not** this module's concern — wrap with
//! `super::DiskCachedFetcher` to add a read-through / write-through
//! disk layer. Concurrency / queueing / dedup live in `super::lane`.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::Deserialize;

use super::{FetchError, TileFetcher};
use crate::map::tile::disk::TileDir;
use crate::map::tile::key::TileKey;
use crate::map::tile::source::{Endpoint, TileSource};
use crate::shared::http::{FetchError as HttpError, HttpClient};

const RESOLVE_RETRY: Duration = Duration::from_secs(30);
const TILEJSON_FILE: &str = "tilejson.json";

#[derive(Deserialize)]
struct TileJson {
    tiles: Vec<String>,
}

struct Resolved {
    template: Option<String>,
    last_failure: Option<Instant>,
}

#[derive(Clone)]
pub struct HttpFetcher {
    http: HttpClient,
    source: TileSource,
    /// The source's disk-cache directory and the tile directory inside
    /// it that follows the resolved build.
    cache: Option<(PathBuf, TileDir)>,
    resolved: Arc<Mutex<Resolved>>,
}

impl HttpFetcher {
    /// `cache` is the source's disk-cache directory (the TileJSON copy
    /// lives there) and the [`TileDir`] the disk layers read; see
    /// [`initial_tile_dir`].
    pub fn new(
        source: TileSource,
        cache: Option<(PathBuf, TileDir)>,
    ) -> Result<Self, crate::EngineError> {
        let template = match source.endpoint() {
            Endpoint::Template(t) => Some(t.to_string()),
            Endpoint::TileJson(_) => None,
        };
        Ok(Self {
            http: HttpClient::with_timeout("tile", Duration::from_secs(10))?,
            source,
            cache,
            resolved: Arc::new(Mutex::new(Resolved {
                template,
                last_failure: None,
            })),
        })
    }

    /// Resolve a TileJSON endpoint on a background thread now, rather
    /// than on the first fetch: when every visible tile is on disk no
    /// fetch happens, and a newer build would never be noticed.
    pub fn resolve_in_background(&self) {
        if let Endpoint::TileJson(_) = self.source.endpoint() {
            let this = self.clone();
            std::thread::spawn(move || {
                if let Err(e) = this.template() {
                    log::warn!("tile source {}: {e}", this.source.name());
                }
            });
        }
    }

    fn template(&self) -> Result<String, FetchError> {
        // Held across the lookup so concurrent workers wait for one
        // resolution instead of each fetching the TileJSON.
        let mut r = self.resolved.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(t) = &r.template {
            return Ok(t.clone());
        }
        let Endpoint::TileJson(url) = self.source.endpoint() else {
            unreachable!("fixed templates are set at construction")
        };
        if r.last_failure
            .is_some_and(|at| at.elapsed() < RESOLVE_RETRY)
        {
            return Err(FetchError::Failed("tile URL template unresolved".into()));
        }
        match self.resolve(url) {
            Ok(t) => {
                r.template = Some(t.clone());
                Ok(t)
            }
            Err(e) => {
                r.last_failure = Some(Instant::now());
                Err(e)
            }
        }
    }

    fn resolve(&self, url: &str) -> Result<String, FetchError> {
        let (body, from_network) = match self.http.get_bytes(url) {
            Ok(body) => (body, true),
            Err(e) => {
                let cached = self
                    .cache
                    .as_ref()
                    .and_then(|(root, _)| fs::read(root.join(TILEJSON_FILE)).ok())
                    .ok_or_else(|| FetchError::Failed(format!("TileJSON {url}: {e}")))?;
                log::warn!("TileJSON {url}: {e}; using cached copy");
                (cached, false)
            }
        };
        let template = parse_template(&body)?;
        if let Some((root, tile_dir)) = &self.cache {
            if from_network {
                let _ = fs::write(root.join(TILEJSON_FILE), &body);
            }
            let build = build_dir(root, &template);
            if tile_dir.set(build.clone()) {
                log::info!("tile cache: switched to {}", build.display());
            }
            let (root, build) = (root.clone(), build);
            std::thread::spawn(move || remove_other_builds(&root, &build));
        }
        log::info!("tile source {}: {}", self.source.name(), template);
        Ok(template)
    }
}

/// The tile directory to start with for `source` under its cache
/// directory `root`: `root` itself for a fixed template, the cached
/// TileJSON's build for a TileJSON source (`None` without one, until
/// the first resolution).
pub fn initial_tile_dir(source: TileSource, root: &Path) -> Option<PathBuf> {
    match source.endpoint() {
        Endpoint::Template(_) => Some(root.to_path_buf()),
        Endpoint::TileJson(_) => fs::read(root.join(TILEJSON_FILE))
            .ok()
            .and_then(|body| parse_template(&body).ok())
            .map(|t| build_dir(root, &t)),
    }
}

/// `root/{build id}`, the build id being the URL path segment right
/// before `{z}` (OpenFreeMap: `…/planet/20261122_124456_pt/{z}/…`).
fn build_dir(root: &Path, template: &str) -> PathBuf {
    let id = template
        .split("/{z}")
        .next()
        .and_then(|prefix| prefix.rsplit('/').next())
        .filter(|id| {
            !id.is_empty()
                && !id.starts_with('.')
                && id
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
        })
        .unwrap_or("unversioned");
    root.join(id)
}

/// Delete every directory under `root` except `keep`: tiles of older
/// builds, and the unversioned `{z}` dirs of earlier ttymap versions.
fn remove_other_builds(root: &Path, keep: &Path) {
    let Ok(entries) = fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path == keep || !entry.file_type().is_ok_and(|t| t.is_dir()) {
            continue;
        }
        match fs::remove_dir_all(&path) {
            Ok(()) => log::info!("tile cache: removed stale {}", path.display()),
            Err(e) => log::warn!("tile cache: removing {} failed: {e}", path.display()),
        }
    }
}

fn parse_template(body: &[u8]) -> Result<String, FetchError> {
    let doc: TileJson =
        serde_json::from_slice(body).map_err(|e| FetchError::Failed(format!("TileJSON: {e}")))?;
    doc.tiles
        .into_iter()
        .next()
        .ok_or_else(|| FetchError::Failed("TileJSON has no tiles URL".into()))
}

fn fill(template: &str, key: &TileKey) -> String {
    template
        .replace("{z}", &key.z.to_string())
        .replace("{x}", &key.x.to_string())
        .replace("{y}", &key.y.to_string())
}

impl TileFetcher for HttpFetcher {
    fn fetch(&self, key: &TileKey) -> Result<Vec<u8>, FetchError> {
        let url = fill(&self.template()?, key);
        // The decoder unwraps gzip itself; asking for it roughly halves
        // OpenFreeMap transfers (mapscii.me sends gzip regardless).
        let headers = [("Accept-Encoding".to_string(), "gzip".to_string())];
        self.http
            .request_bytes("GET", &url, &headers, &[])
            .map_err(|e| match e {
                HttpError::Http(404) => FetchError::Missing,
                e => FetchError::Failed(e.to_string()),
            })
    }

    fn attribution(&self) -> &str {
        self.source.attribution()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fill_substitutes_zxy() {
        let key = TileKey::new(14, 14552, 6451);
        assert_eq!(
            fill("https://t.test/b1/{z}/{x}/{y}.pbf", &key),
            "https://t.test/b1/14/14552/6451.pbf"
        );
    }

    #[test]
    fn parse_template_takes_first_tiles_entry() {
        let body = br#"{"tilejson":"3.0.0","tiles":["https://a/{z}/{x}/{y}.pbf","https://b"]}"#;
        assert_eq!(parse_template(body).unwrap(), "https://a/{z}/{x}/{y}.pbf");
    }

    #[test]
    fn parse_template_rejects_empty_or_invalid() {
        assert!(parse_template(br#"{"tiles":[]}"#).is_err());
        assert!(parse_template(b"not json").is_err());
    }

    #[test]
    fn mapscii_template_is_fixed() {
        let fetcher = HttpFetcher::new(TileSource::Mapscii, None).unwrap();
        assert_eq!(
            fetcher.template().unwrap(),
            "https://mapscii.me/{z}/{x}/{y}.pbf"
        );
        assert_eq!(fetcher.attribution(), "© OpenStreetMap contributors");
    }

    #[test]
    fn tilejson_falls_back_to_cached_copy() {
        let dir = std::env::temp_dir().join(format!("ttymap-tilejson-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join(TILEJSON_FILE),
            br#"{"tiles":["https://cached/{z}/{x}/{y}.pbf"]}"#,
        )
        .unwrap();
        let cache = (dir.clone(), TileDir::default());
        let fetcher = HttpFetcher::new(TileSource::OpenFreeMap, Some(cache)).unwrap();
        // A closed local port stands in for being offline.
        let t = fetcher.resolve("http://127.0.0.1:9/planet");
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(t.unwrap(), "https://cached/{z}/{x}/{y}.pbf");
    }

    fn tilejson(build: &str) -> String {
        format!(r#"{{"tiles":["https://t.test/planet/{build}/{{z}}/{{x}}/{{y}}.pbf"]}}"#)
    }

    fn temp_root(label: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("ttymap-{label}-{nanos}"));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn build_dir_is_the_segment_before_z() {
        let root = Path::new("/c/openfreemap");
        assert_eq!(
            build_dir(root, "https://t/planet/20261122_124456_pt/{z}/{x}/{y}.pbf"),
            root.join("20261122_124456_pt")
        );
        assert_eq!(build_dir(root, "https://t/{z}/{x}/{y}.pbf"), root.join("t"));
        assert_eq!(
            build_dir(root, "https://t/../{z}/{x}/{y}.pbf"),
            root.join("unversioned")
        );
        assert_eq!(build_dir(root, "{z}/{x}/{y}"), root.join("unversioned"));
    }

    #[test]
    fn initial_tile_dir_follows_cached_tilejson() {
        let root = temp_root("initial-dir");
        assert_eq!(initial_tile_dir(TileSource::OpenFreeMap, &root), None);
        assert_eq!(
            initial_tile_dir(TileSource::Mapscii, &root),
            Some(root.clone())
        );
        fs::write(root.join(TILEJSON_FILE), tilejson("b1")).unwrap();
        assert_eq!(
            initial_tile_dir(TileSource::OpenFreeMap, &root),
            Some(root.join("b1"))
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn offline_start_keeps_the_cached_build() {
        let root = temp_root("offline-build");
        fs::write(root.join(TILEJSON_FILE), tilejson("b1")).unwrap();
        fs::create_dir_all(root.join("b1/12")).unwrap();
        let dir = TileDir::new(initial_tile_dir(TileSource::OpenFreeMap, &root));
        let fetcher =
            HttpFetcher::new(TileSource::OpenFreeMap, Some((root.clone(), dir.clone()))).unwrap();

        fetcher.resolve("http://127.0.0.1:9/planet").unwrap();

        assert_eq!(dir.get(), Some(root.join("b1")));
        assert_eq!(dir.generation(), 0);
        assert!(root.join("b1/12").exists());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn new_build_moves_tile_dir_and_removes_old_builds() {
        let root = temp_root("new-build");
        for d in ["b1/12", "b0/3", "14"] {
            fs::create_dir_all(root.join(d)).unwrap();
        }
        let dir = TileDir::new(Some(root.join("b1")));
        // The resolved document says b2; it arrives through the cached
        // copy here only because the test has no TileJSON server.
        fs::write(root.join(TILEJSON_FILE), tilejson("b2")).unwrap();
        let fetcher =
            HttpFetcher::new(TileSource::OpenFreeMap, Some((root.clone(), dir.clone()))).unwrap();

        fetcher.resolve("http://127.0.0.1:9/planet").unwrap();

        assert_eq!(dir.get(), Some(root.join("b2")));
        assert_eq!(dir.generation(), 1);
        let deadline = Instant::now() + Duration::from_secs(5);
        while ["b1", "b0", "14"].iter().any(|d| root.join(d).exists()) {
            assert!(Instant::now() < deadline, "old build dirs must be removed");
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(root.join(TILEJSON_FILE).exists());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn tilejson_without_network_or_cache_errors() {
        let fetcher = HttpFetcher::new(TileSource::OpenFreeMap, None).unwrap();
        assert!(fetcher.resolve("http://127.0.0.1:9/planet").is_err());
    }
}
