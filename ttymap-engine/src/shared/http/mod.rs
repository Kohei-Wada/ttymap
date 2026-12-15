//! Shared HTTP client.
//!
//! All outbound HTTP in the crate goes through [`HttpClient`] so the
//! user-agent, timeout, and error-logging shape stay uniform. Each
//! domain (nominatim, wiki, tile, …) constructs its own instance with
//! a `tag` used as the log prefix, then calls `get_json` / `get_bytes`.

mod proxy;
pub mod url;

use std::fmt;
use std::time::Duration;

use log::debug;
use serde::de::DeserializeOwned;
use ureq::config::RedirectAuthHeaders;
use ureq::http::Response;
use ureq::tls::{RootCerts, TlsConfig, TlsProvider};
use ureq::{Agent, Body};

use proxy::Proxies;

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
    /// IO-level: timeout, DNS, connection refused, mid-body disconnect.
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

#[derive(Clone)]
pub struct HttpClient {
    agent: Agent,
    proxies: Proxies,
    tag: &'static str,
}

impl HttpClient {
    pub fn new(tag: &'static str) -> Self {
        Self::with_timeout(tag, DEFAULT_TIMEOUT)
    }

    /// `timeout` bounds connecting, waiting for the response head and
    /// reading the body, each on its own, and the whole request at
    /// twice that.
    pub fn with_timeout(tag: &'static str, timeout: Duration) -> Self {
        let tls = TlsConfig::builder()
            .provider(TlsProvider::NativeTls)
            .root_certs(RootCerts::PlatformVerifier)
            .build();
        let agent = Agent::config_builder()
            .user_agent(USER_AGENT)
            .http_status_as_error(false)
            .tls_config(tls)
            .proxy(None)
            .redirect_auth_headers(RedirectAuthHeaders::SameHost)
            .timeout_global(Some(timeout * 2))
            .timeout_connect(Some(timeout))
            .timeout_recv_response(Some(timeout))
            .timeout_recv_body(Some(timeout))
            // HTTP/1.1 only, so each tile fetch worker holds its own
            // connection; keep one idle per worker between bursts.
            .max_idle_connections(32)
            .max_idle_connections_per_host(8)
            .max_idle_age(Duration::from_secs(90))
            .build()
            .new_agent();
        Self {
            agent,
            proxies: Proxies::from_env(),
            tag,
        }
    }

    /// GET + deserialize as JSON. Low-level `debug!` is emitted per
    /// failure so offline debugging has URL + tag context; callers
    /// get a classified [`FetchError`] for policy decisions.
    pub fn get_json<T: DeserializeOwned>(&self, url: &str) -> Result<T, FetchError> {
        let response = self.check(url, self.get(url).call())?;
        // A broken body is `Parse` here, as it was with reqwest's `json()`.
        let body = read_body(response).map_err(|e| {
            debug!("{}: {}: parse error: {}", self.tag, url, e);
            FetchError::Parse(e.to_string())
        })?;
        serde_json::from_slice(&body).map_err(|e| {
            debug!("{}: {}: parse error: {}", self.tag, url, e);
            FetchError::Parse(e.to_string())
        })
    }

    /// GET + raw bytes. Body-streaming failures are reported as
    /// [`FetchError::Network`] (mid-stream disconnects are networky).
    pub fn get_bytes(&self, url: &str) -> Result<Vec<u8>, FetchError> {
        let response = self.check(url, self.get(url).call())?;
        self.body(url, response)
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
        let proxy = self.proxies.for_url(url);
        let result = if method.eq_ignore_ascii_case("POST") {
            let mut req = self.agent.post(url).config().proxy(proxy).build();
            for (k, v) in headers {
                req = req.header(k, v);
            }
            if form.is_empty() {
                req.send_empty()
            } else {
                req.send_form(form.iter().map(|(k, v)| (k, v)))
            }
        } else {
            let mut req = self.agent.get(url).config().proxy(proxy).build();
            for (k, v) in headers {
                req = req.header(k, v);
            }
            if form.is_empty() {
                req.call()
            } else {
                req.force_send_body()
                    .send_form(form.iter().map(|(k, v)| (k, v)))
            }
        };
        let response = self.check(url, result)?;
        self.body(url, response)
    }

    fn get(&self, url: &str) -> ureq::RequestBuilder<ureq::typestate::WithoutBody> {
        let proxy = self.proxies.for_url(url);
        self.agent.get(url).config().proxy(proxy).build()
    }

    fn check(
        &self,
        url: &str,
        result: Result<Response<Body>, ureq::Error>,
    ) -> Result<Response<Body>, FetchError> {
        let response = result.map_err(|e| {
            debug!("{}: {}: request error: {}", self.tag, url, e);
            FetchError::Network(e.to_string())
        })?;
        if !response.status().is_success() {
            let status = response.status();
            debug!("{}: {}: status {}", self.tag, url, status);
            return Err(FetchError::Http(status.as_u16()));
        }
        Ok(response)
    }

    fn body(&self, url: &str, response: Response<Body>) -> Result<Vec<u8>, FetchError> {
        read_body(response).map_err(|e| {
            debug!("{}: {}: body error: {}", self.tag, url, e);
            FetchError::Network(e.to_string())
        })
    }
}

/// The whole body, with no size cap (ureq's default is 10 MB).
fn read_body(mut response: Response<Body>) -> Result<Vec<u8>, ureq::Error> {
    response
        .body_mut()
        .with_config()
        .limit(u64::MAX)
        .read_to_vec()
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
}
