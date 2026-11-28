//! HTTP `TileFetcher` — fetches MVT (`.pbf`) tiles for a
//! [`TileSource`] by filling `{z}` / `{x}` / `{y}` in the source's URL
//! template.
//!
//! A TileJSON endpoint is resolved lazily on the first fetch, so a
//! disk-cached start never waits on it. The fetched document is kept
//! next to the disk cache and used when the endpoint can't be reached;
//! failed lookups are retried at most every [`RESOLVE_RETRY`].
//!
//! Disk cache is **not** this module's concern — wrap with
//! `super::DiskCachedFetcher` to add a read-through / write-through
//! disk layer. Concurrency / queueing / dedup live in `super::lane`.

use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde::Deserialize;

use super::{FetchError, TileFetcher};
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

pub struct HttpFetcher {
    http: HttpClient,
    source: TileSource,
    /// Where the last good TileJSON is kept for offline starts.
    tilejson_cache: Option<PathBuf>,
    resolved: Mutex<Resolved>,
}

impl HttpFetcher {
    /// `cache_dir` is the source's disk-cache directory, if any; the
    /// TileJSON copy lives there.
    pub fn new(source: TileSource, cache_dir: Option<PathBuf>) -> Result<Self, crate::EngineError> {
        let template = match source.endpoint() {
            Endpoint::Template(t) => Some(t.to_string()),
            Endpoint::TileJson(_) => None,
        };
        Ok(Self {
            http: HttpClient::with_timeout("tile", Duration::from_secs(10))?,
            source,
            tilejson_cache: cache_dir.map(|d| d.join(TILEJSON_FILE)),
            resolved: Mutex::new(Resolved {
                template,
                last_failure: None,
            }),
        })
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
                    .tilejson_cache
                    .as_ref()
                    .and_then(|p| std::fs::read(p).ok())
                    .ok_or_else(|| FetchError::Failed(format!("TileJSON {url}: {e}")))?;
                log::warn!("TileJSON {url}: {e}; using cached copy");
                (cached, false)
            }
        };
        let template = parse_template(&body)?;
        if from_network && let Some(path) = &self.tilejson_cache {
            let _ = std::fs::write(path, &body);
        }
        log::info!("tile source {}: {}", self.source.name(), template);
        Ok(template)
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
        let fetcher = HttpFetcher::new(TileSource::OpenFreeMap, Some(dir.clone())).unwrap();
        // A closed local port stands in for being offline.
        let t = fetcher.resolve("http://127.0.0.1:9/planet");
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(t.unwrap(), "https://cached/{z}/{x}/{y}.pbf");
    }

    #[test]
    fn tilejson_without_network_or_cache_errors() {
        let fetcher = HttpFetcher::new(TileSource::OpenFreeMap, None).unwrap();
        assert!(fetcher.resolve("http://127.0.0.1:9/planet").is_err());
    }
}
