//! HTTP `TileFetcher` — fetches MVT (`.pbf`) tiles for a
//! [`TileSource`] by filling `{z}` / `{x}` / `{y}` in the source's URL
//! template.
//!
//! A TileJSON endpoint is resolved in the background at startup (see
//! [`HttpFetcher::resolve_in_background`]) and otherwise on the first
//! fetch, so a disk-cached start never waits on it; then again every
//! [`RESOLVE_EVERY`], so an open session notices a new build. The
//! fetched document is kept next to the disk cache and used when the
//! endpoint can't be reached; failed lookups are retried at most every
//! [`RESOLVE_RETRY`].
//!
//! A TileJSON source versions its tile URLs per build, so its disk
//! cache is keyed by build too: `{source dir}/{build id}/{z}/…`. When
//! a different build resolves, the [`TileDir`] moves to it; the older
//! builds' tiles stay for the disk budget to evict.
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
use crate::map::tile::source::TileSource;
use crate::shared::http::{FetchError as HttpError, HttpClient};

const RESOLVE_RETRY: Duration = Duration::from_secs(30);
/// OpenFreeMap's TileJSON is cached for an hour (`max-age=3600`).
const RESOLVE_EVERY: Duration = Duration::from_secs(3600);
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
    pub fn new(source: TileSource, cache: Option<(PathBuf, TileDir)>) -> Self {
        Self {
            http: HttpClient::with_timeout("tile", Duration::from_secs(10)),
            source,
            cache,
            resolved: Arc::new(Mutex::new(Resolved {
                template: None,
                last_failure: None,
            })),
        }
    }

    /// Resolve the TileJSON on a background thread now, rather than
    /// on the first fetch, and again every [`RESOLVE_EVERY`] while the
    /// fetcher lives: when every visible tile is on disk no fetch
    /// happens, and a newer build would never be noticed.
    pub fn resolve_in_background(&self) {
        let this = self.clone();
        std::thread::spawn(move || {
            let mut result = this.template().map(drop);
            loop {
                if let Err(e) = &result {
                    log::warn!("tile source {}: {e}", this.source.name());
                }
                std::thread::sleep(if result.is_ok() {
                    RESOLVE_EVERY
                } else {
                    RESOLVE_RETRY
                });
                if Arc::strong_count(&this.resolved) == 1 {
                    return;
                }
                result = this.resolve_again(this.source.tilejson_url());
            }
        });
    }

    /// Look the TileJSON at `url` up again while fetches go on with
    /// the template in use, and move to what it names.
    fn resolve_again(&self, url: &str) -> Result<(), FetchError> {
        let template = self.resolve(url)?;
        let mut r = self.resolved.lock().unwrap_or_else(|e| e.into_inner());
        r.template = Some(template);
        r.last_failure = None;
        Ok(())
    }

    fn template(&self) -> Result<String, FetchError> {
        // Held across the lookup so concurrent workers wait for one
        // resolution instead of each fetching the TileJSON.
        let mut r = self.resolved.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(t) = &r.template {
            return Ok(t.clone());
        }
        let url = self.source.tilejson_url();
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
        }
        log::info!("tile source {}: {}", self.source.name(), template);
        Ok(template)
    }
}

/// The tile directory to start with under the source's cache
/// directory `root`: the cached TileJSON's build (`None` without one,
/// until the first resolution).
pub fn initial_tile_dir(root: &Path) -> Option<PathBuf> {
    fs::read(root.join(TILEJSON_FILE))
        .ok()
        .and_then(|body| parse_template(&body).ok())
        .map(|t| build_dir(root, &t))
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
        // OpenFreeMap transfers.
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
    fn tilejson_falls_back_to_cached_copy() {
        let dir = std::env::temp_dir().join(format!("ttymap-tilejson-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join(TILEJSON_FILE),
            br#"{"tiles":["https://cached/{z}/{x}/{y}.pbf"]}"#,
        )
        .unwrap();
        let cache = (dir.clone(), TileDir::default());
        let fetcher = HttpFetcher::new(TileSource::OpenFreeMap, Some(cache));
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
        assert_eq!(initial_tile_dir(&root), None);
        fs::write(root.join(TILEJSON_FILE), tilejson("b1")).unwrap();
        assert_eq!(initial_tile_dir(&root), Some(root.join("b1")));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn offline_start_keeps_the_cached_build() {
        let root = temp_root("offline-build");
        fs::write(root.join(TILEJSON_FILE), tilejson("b1")).unwrap();
        fs::create_dir_all(root.join("b1/12")).unwrap();
        let dir = TileDir::new(initial_tile_dir(&root));
        let fetcher = HttpFetcher::new(TileSource::OpenFreeMap, Some((root.clone(), dir.clone())));

        fetcher.resolve("http://127.0.0.1:9/planet").unwrap();

        assert_eq!(dir.get(), Some(root.join("b1")));
        assert_eq!(dir.generation(), 0);
        assert!(root.join("b1/12").exists());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn new_build_moves_tile_dir_and_keeps_old_builds() {
        let root = temp_root("new-build");
        for d in ["b1/12", "b0/3"] {
            fs::create_dir_all(root.join(d)).unwrap();
        }
        let dir = TileDir::versioned(root.clone(), Some(root.join("b1")));
        // The resolved document says b2; it arrives through the cached
        // copy here only because the test has no TileJSON server.
        fs::write(root.join(TILEJSON_FILE), tilejson("b2")).unwrap();
        let fetcher = HttpFetcher::new(TileSource::OpenFreeMap, Some((root.clone(), dir.clone())));

        fetcher.resolve("http://127.0.0.1:9/planet").unwrap();

        assert_eq!(dir.get(), Some(root.join("b2")));
        assert_eq!(dir.generation(), 1);
        assert_eq!(
            dir.read_order(),
            [root.join("b2"), root.join("b1"), root.join("b0")]
        );
        assert!(root.join("b1/12").exists() && root.join("b0/3").exists());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn resolving_again_moves_to_the_build_now_named() {
        let root = temp_root("again");
        fs::write(root.join(TILEJSON_FILE), tilejson("b1")).unwrap();
        let dir = TileDir::versioned(root.clone(), initial_tile_dir(&root));
        let mut fetcher =
            HttpFetcher::new(TileSource::OpenFreeMap, Some((root.clone(), dir.clone())));
        // Offline: the cached copy stands in for the endpoint.
        fetcher.http = HttpClient::with_timeout("tile", Duration::from_millis(200));
        let unreachable = "http://127.0.0.1:9/planet";
        fetcher.resolve_again(unreachable).unwrap();
        assert!(fetcher.template().unwrap().contains("/b1/"));
        fs::write(root.join(TILEJSON_FILE), tilejson("b2")).unwrap();

        fetcher.resolve_again(unreachable).unwrap();

        assert_eq!(dir.get(), Some(root.join("b2")));
        assert_eq!(dir.generation(), 1);
        assert!(fetcher.template().unwrap().contains("/b2/"));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn tilejson_without_network_or_cache_errors() {
        let fetcher = HttpFetcher::new(TileSource::OpenFreeMap, None);
        assert!(fetcher.resolve("http://127.0.0.1:9/planet").is_err());
    }
}
