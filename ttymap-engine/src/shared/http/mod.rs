//! Shared HTTP client.
//!
//! All outbound HTTP in the crate goes through [`HttpClient`] so the
//! user-agent, timeout, and error-logging shape stay uniform. Each
//! domain (nominatim, wiki, tile, …) constructs its own instance with
//! a `tag` used as the log prefix, then calls `get_json` / `get_bytes`.

pub mod url;

use std::fmt;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use log::{debug, info, warn};
use serde::de::DeserializeOwned;

const USER_AGENT: &str = concat!(
    "ttymap/",
    env!("CARGO_PKG_VERSION"),
    " (https://github.com/Kohei-Wada/ttymap)"
);

pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(5);

/// Classified failure from an HTTP fetch. Callers match on the variant
/// to decide retry / negative-cache / surface-to-UI policy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FetchError {
    /// reqwest IO-level: timeout, DNS, connection refused, mid-body disconnect.
    /// Usually transient — worth retrying with backoff.
    Network(String),
    /// Non-2xx HTTP status. May be permanent (404) or transient (503).
    Http(u16),
    /// Deserialisation failure (JSON / UTF-8). Usually indicates an
    /// upstream schema change — retry will not help.
    Parse(String),
}

impl fmt::Display for FetchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Network(msg) => write!(f, "network: {msg}"),
            Self::Http(code) => write!(f, "http {code}"),
            Self::Parse(msg) => write!(f, "parse: {msg}"),
        }
    }
}

impl std::error::Error for FetchError {}

/// Where a cached-text fetch got its body. Reported alongside the
/// body so callers that care about freshness (logging, tests) can
/// tell a disk hit from a real fetch without re-reading state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CacheOutcome {
    /// Fresh-enough on-disk copy; no network request was made.
    Fresh,
    /// Network fetch succeeded (written through when a cache path exists).
    Fetched,
    /// Network failed but a stale on-disk copy was available.
    Stale,
}

#[derive(Clone)]
pub struct HttpClient {
    inner: reqwest::blocking::Client,
    tag: &'static str,
}

impl HttpClient {
    pub fn new(tag: &'static str) -> Result<Self, crate::EngineError> {
        Self::with_timeout(tag, DEFAULT_TIMEOUT)
    }

    pub fn with_timeout(tag: &'static str, timeout: Duration) -> Result<Self, crate::EngineError> {
        let inner = builder()
            .timeout(timeout)
            .build()
            .map_err(crate::EngineError::HttpInit)?;
        Ok(Self { inner, tag })
    }

    /// GET + deserialize as JSON. Low-level `debug!` is emitted per
    /// failure so offline debugging has URL + tag context; callers
    /// get a classified [`FetchError`] for policy decisions.
    pub fn get_json<T: DeserializeOwned>(&self, url: &str) -> Result<T, FetchError> {
        let response = self.inner.get(url).send().map_err(|e| {
            debug!("{}: {}: request error: {}", self.tag, url, e);
            FetchError::Network(e.to_string())
        })?;
        if !response.status().is_success() {
            let status = response.status();
            debug!("{}: {}: status {}", self.tag, url, status);
            return Err(FetchError::Http(status.as_u16()));
        }
        response.json().map_err(|e| {
            debug!("{}: {}: parse error: {}", self.tag, url, e);
            FetchError::Parse(e.to_string())
        })
    }

    /// GET + raw bytes. Body-streaming failures are reported as
    /// [`FetchError::Network`] (mid-stream disconnects are networky).
    pub fn get_bytes(&self, url: &str) -> Result<Vec<u8>, FetchError> {
        let response = self.inner.get(url).send().map_err(|e| {
            debug!("{}: {}: request error: {}", self.tag, url, e);
            FetchError::Network(e.to_string())
        })?;
        if !response.status().is_success() {
            let status = response.status();
            debug!("{}: {}: status {}", self.tag, url, status);
            return Err(FetchError::Http(status.as_u16()));
        }
        response.bytes().map(|b| b.to_vec()).map_err(|e| {
            debug!("{}: {}: body error: {}", self.tag, url, e);
            FetchError::Network(e.to_string())
        })
    }

    /// General request → raw bytes. `method` is `"POST"` for a POST
    /// (any other value is a GET); `headers` are extra request headers
    /// (e.g. `Authorization`); a non-empty `form` is sent as an
    /// `application/x-www-form-urlencoded` body. Backs the Lua
    /// `ttymap.http:fetch(url, opts)` surface so plugins can do auth'd /
    /// token-exchange requests (OAuth2 client-credentials, …) without
    /// any endpoint-specific Rust.
    pub fn request_bytes(
        &self,
        method: &str,
        url: &str,
        headers: &[(String, String)],
        form: &[(String, String)],
    ) -> Result<Vec<u8>, FetchError> {
        let mut req = if method.eq_ignore_ascii_case("POST") {
            self.inner.post(url)
        } else {
            self.inner.get(url)
        };
        for (k, v) in headers {
            req = req.header(k, v);
        }
        if !form.is_empty() {
            req = req.form(form);
        }
        let response = req.send().map_err(|e| {
            debug!("{}: {}: request error: {}", self.tag, url, e);
            FetchError::Network(e.to_string())
        })?;
        if !response.status().is_success() {
            let status = response.status();
            debug!("{}: {}: status {}", self.tag, url, status);
            return Err(FetchError::Http(status.as_u16()));
        }
        response.bytes().map(|b| b.to_vec()).map_err(|e| {
            debug!("{}: {}: body error: {}", self.tag, url, e);
            FetchError::Network(e.to_string())
        })
    }

    /// Read-through / write-through UTF-8 text cache with a TTL and a
    /// stale-on-error fallback. This is the single place that owns the
    /// "TTL check -> disk hit -> fetch -> write-through -> stale fallback"
    /// sequence used by the Lua `fetch_cached` host, so `LuaJob::spawn`
    /// only has to wire a thread and a channel.
    ///
    /// `cache_ttl: None` disables caching entirely (a plain text fetch);
    /// `cache_root: None` likewise means no disk cache. On a network
    /// failure with a cached copy present the stale body is returned with
    /// [`CacheOutcome::Stale`]; a UTF-8 decode failure is a hard parse
    /// error and never falls back to stale content (matching the previous
    /// behaviour).
    pub fn get_cached_text(
        &self,
        method: &str,
        url: &str,
        headers: &[(String, String)],
        form: &[(String, String)],
        cache_ttl: Option<u64>,
        cache_root: Option<&Path>,
    ) -> Result<(String, CacheOutcome), FetchError> {
        let path = cache_ttl.and_then(|_| http_cache_path(cache_root, url));

        // Fresh hit -> return immediately, skip the network.
        if let (Some(ttl), Some(p)) = (cache_ttl, path.as_ref())
            && let Ok(meta) = std::fs::metadata(p)
            && let Ok(modified) = meta.modified()
            && let Ok(age) = SystemTime::now().duration_since(modified)
            && age.as_secs() < ttl
            && let Ok(body) = std::fs::read_to_string(p)
        {
            return Ok((body, CacheOutcome::Fresh));
        }

        match self.request_bytes(method, url, headers, form) {
            Ok(bytes) => {
                let body = String::from_utf8(bytes)
                    .map_err(|e| FetchError::Parse(format!("not utf-8: {e}")))?;
                if let Some(p) = path.as_ref() {
                    if let Some(parent) = p.parent() {
                        let _ = std::fs::create_dir_all(parent);
                    }
                    let _ = std::fs::write(p, &body);
                }
                Ok((body, CacheOutcome::Fetched))
            }
            Err(e) => {
                warn!("{}: {}: {}", self.tag, url, e);
                match path.as_ref().and_then(|p| std::fs::read_to_string(p).ok()) {
                    Some(body) => {
                        info!("{}: {}: using stale cache", self.tag, url);
                        Ok((body, CacheOutcome::Stale))
                    }
                    None => Err(e),
                }
            }
        }
    }
}

/// Where a text response is stashed for `get_cached_text`. FNV-1a 64-bit
/// keeps the key deterministic across runs (Rust's default hasher is not)
/// and small enough for every filesystem. Lives in the engine so all
/// consumers share one on-disk layout; `None` root means "no cache".
pub fn http_cache_path(cache_root: Option<&Path>, url: &str) -> Option<PathBuf> {
    let mut hash: u64 = 0xcbf29ce484222325;
    for &b in url.as_bytes() {
        hash ^= b as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    let key = format!("{:016x}", hash);
    let dir = cache_root?.join("lua-http");
    Some(dir.join(format!("{}.txt", key)))
}

fn builder() -> reqwest::blocking::ClientBuilder {
    reqwest::blocking::Client::builder().user_agent(USER_AGENT)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fetch_error_display_network() {
        assert_eq!(
            FetchError::Network("timeout".into()).to_string(),
            "network: timeout"
        );
    }

    #[test]
    fn fetch_error_display_http() {
        assert_eq!(FetchError::Http(404).to_string(), "http 404");
    }

    #[test]
    fn fetch_error_display_parse() {
        assert_eq!(
            FetchError::Parse("missing field".into()).to_string(),
            "parse: missing field"
        );
    }

    use std::thread;

    /// One-shot local HTTP server replying with `response`, returns its port.
    fn one_shot_server(response: &'static [u8]) -> u16 {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
        let port = listener.local_addr().expect("addr").port();
        thread::spawn(move || {
            use std::io::{Read, Write};
            if let Ok((mut s, _)) = listener.accept() {
                let mut buf = [0u8; 1024];
                let _ = s.read(&mut buf);
                let _ = s.write_all(response);
            }
        });
        port
    }

    fn fresh_cache_file(root: &std::path::Path, url: &str, body: &str) {
        let p = http_cache_path(Some(root), url).expect("path");
        std::fs::create_dir_all(p.parent().expect("parent")).unwrap();
        std::fs::write(p, body).unwrap();
    }

    #[test]
    fn cached_text_fresh_hit_skips_network() {
        // Server would 429 if touched; a fresh disk copy must win.
        let port = one_shot_server(b"HTTP/1.1 429 Too Many Requests\r\nContent-Length: 0\r\n\r\n");
        let url = format!("http://127.0.0.1:{port}/fresh");
        let root = std::env::temp_dir().join(format!("ttymap-cached-fresh-{port}"));
        let _ = std::fs::remove_dir_all(&root);
        fresh_cache_file(&root, &url, "cached body");

        let http = HttpClient::new("test").expect("client");
        let (body, outcome) = http
            .get_cached_text("GET", &url, &[], &[], Some(60), Some(&root))
            .expect("fresh hit");
        assert_eq!(body, "cached body");
        assert_eq!(outcome, CacheOutcome::Fresh);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn cached_text_miss_writes_through_and_second_call_is_fresh() {
        let port = one_shot_server(
            b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\nConnection: close\r\n\r\nhello",
        );
        let url = format!("http://127.0.0.1:{port}/miss");
        let root = std::env::temp_dir().join(format!("ttymap-cached-miss-{port}"));
        let _ = std::fs::remove_dir_all(&root);
        let http = HttpClient::new("test").expect("client");

        let (body, outcome) = http
            .get_cached_text("GET", &url, &[], &[], Some(60), Some(&root))
            .expect("first fetch");
        assert_eq!(body, "hello");
        assert_eq!(outcome, CacheOutcome::Fetched);
        let p = http_cache_path(Some(&root), &url).expect("path");
        assert_eq!(
            std::fs::read_to_string(&p).unwrap(),
            "hello",
            "write-through"
        );

        // One-shot server is gone: a second call can only succeed from disk.
        let (body, outcome) = http
            .get_cached_text("GET", &url, &[], &[], Some(60), Some(&root))
            .expect("second call from cache");
        assert_eq!(body, "hello");
        assert_eq!(outcome, CacheOutcome::Fresh);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn cached_text_http_error_falls_back_to_stale() {
        let port = one_shot_server(b"HTTP/1.1 429 Too Many Requests\r\nContent-Length: 0\r\n\r\n");
        let url = format!("http://127.0.0.1:{port}/stale");
        let root = std::env::temp_dir().join(format!("ttymap-cached-stale-{port}"));
        let _ = std::fs::remove_dir_all(&root);
        // ttl=0 makes every on-disk copy stale, so the network is attempted.
        fresh_cache_file(&root, &url, "old body");

        let http = HttpClient::new("test").expect("client");
        let (body, outcome) = http
            .get_cached_text("GET", &url, &[], &[], Some(0), Some(&root))
            .expect("stale fallback");
        assert_eq!(body, "old body");
        assert_eq!(outcome, CacheOutcome::Stale);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn cached_text_parse_error_never_uses_stale() {
        // 200 with a non-UTF-8 byte: a hard parse error, no stale fallback.
        let port = one_shot_server(
            b"HTTP/1.1 200 OK\r\nContent-Length: 1\r\nConnection: close\r\n\r\n\xff",
        );
        let url = format!("http://127.0.0.1:{port}/badutf8");
        let root = std::env::temp_dir().join(format!("ttymap-cached-badutf8-{port}"));
        let _ = std::fs::remove_dir_all(&root);
        fresh_cache_file(&root, &url, "stale must not be used");

        let http = HttpClient::new("test").expect("client");
        let err = http
            .get_cached_text("GET", &url, &[], &[], Some(0), Some(&root))
            .expect_err("parse error");
        assert!(matches!(err, FetchError::Parse(_)), "{err:?}");
        assert!(err.to_string().starts_with("parse: not utf-8:"), "{err}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn cached_text_no_root_is_plain_fetch() {
        let port = one_shot_server(
            b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\nConnection: close\r\n\r\nhello",
        );
        let url = format!("http://127.0.0.1:{port}/nocache");
        let http = HttpClient::new("test").expect("client");
        let (body, outcome) = http
            .get_cached_text("GET", &url, &[], &[], Some(60), None)
            .expect("plain fetch");
        assert_eq!(body, "hello");
        assert_eq!(outcome, CacheOutcome::Fetched);
        // Server gone -> no cache means an error, not a stale body.
        assert!(
            http.get_cached_text("GET", &url, &[], &[], Some(60), None)
                .is_err()
        );
    }

    #[test]
    fn cache_path_is_deterministic_and_scoped() {
        let root = std::path::Path::new("/cache/root");
        let a = http_cache_path(Some(root), "http://x/1").expect("a");
        let b = http_cache_path(Some(root), "http://x/1").expect("b");
        let c = http_cache_path(Some(root), "http://x/2").expect("c");
        assert_eq!(a, b, "same url+root must map to the same file");
        assert_ne!(a, c, "different urls must map to different files");
        assert!(a.starts_with(root.join("lua-http")), "layout unchanged");
        assert!(http_cache_path(None, "http://x/1").is_none());
    }
}
