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
use ureq::http::Response;
use ureq::http::header::LOCATION;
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
            // Redirects are followed in `fetch`, which normalizes the
            // `Location` the way reqwest did.
            .max_redirects(0)
            .max_redirects_will_error(false)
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
        let response = self.fetch(false, url, &[], &[])?;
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
        let response = self.fetch(false, url, &[], &[])?;
        self.body(url, response)
    }

    /// General request → raw bytes. `method` is `"POST"` for a POST
    /// (any other value is a GET); `headers` are extra request headers
    /// (e.g. `Authorization`); a non-empty `form` is sent as an
    /// `application/x-www-form-urlencoded` body. Backs the Lua
    /// `ttymap.http.fetch(url, opts)` surface so plugins can do auth'd /
    /// token-exchange requests (OAuth2 client-credentials, …) without
    /// any endpoint-specific Rust.
    pub fn request_bytes(
        &self,
        method: &str,
        url: &str,
        headers: &[(String, String)],
        form: &[(String, String)],
    ) -> Result<Vec<u8>, FetchError> {
        let post = method.eq_ignore_ascii_case("POST");
        let response = self.fetch(post, url, headers, form)?;
        self.body(url, response)
    }

    /// Send the request and follow redirects the way reqwest did, then
    /// classify the final status.
    fn fetch(
        &self,
        mut post: bool,
        url: &str,
        headers: &[(String, String)],
        mut form: &[(String, String)],
    ) -> Result<Response<Body>, FetchError> {
        let network = |e: ureq::Error| {
            debug!("{}: {}: request error: {}", self.tag, url, e);
            FetchError::Network(e.to_string())
        };
        let mut target = url::normalize(url);
        let mut headers: Vec<(&str, &str)> = headers
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_str()))
            .collect();
        let mut referer = None;
        let mut hops = 0;
        let response = loop {
            let response = self
                .send(post, &target, &headers, referer.as_deref(), form)
                .map_err(network)?;
            let status = response.status().as_u16();
            let location = response.headers().get(LOCATION);
            let Some(location) = location.filter(|_| matches!(status, 301 | 302 | 303 | 307 | 308))
            else {
                break response;
            };
            if hops == MAX_REDIRECTS {
                debug!("{}: {}: too many redirects", self.tag, url);
                return Err(FetchError::Network("too many redirects".into()));
            }
            hops += 1;
            let next = url::resolve(&target, &String::from_utf8_lossy(location.as_bytes()));
            if status == 303 || (post && matches!(status, 301 | 302)) {
                post = false;
                form = &[];
                headers.retain(|(k, _)| !is_one_of(k, PAYLOAD_HEADERS));
            }
            if host_port(&next) != host_port(&target) {
                headers.retain(|(k, _)| !is_one_of(k, SENSITIVE_HEADERS));
            }
            let downgrade = target.starts_with("https:") && next.starts_with("http:");
            referer = (!downgrade).then(|| without_userinfo(&target));
            target = next;
        };
        if !response.status().is_success() {
            let status = response.status();
            debug!("{}: {}: status {}", self.tag, url, status);
            return Err(FetchError::Http(status.as_u16()));
        }
        Ok(response)
    }

    fn send(
        &self,
        post: bool,
        url: &str,
        headers: &[(&str, &str)],
        referer: Option<&str>,
        form: &[(String, String)],
    ) -> Result<Response<Body>, ureq::Error> {
        let proxy = self.proxies.for_url(url);
        let form = form.iter().map(|(k, v)| (k, v));
        if post {
            let req = with_headers(self.agent.post(url), headers, referer);
            let req = req.config().proxy(proxy).build();
            if form.len() == 0 {
                req.send_empty()
            } else {
                req.send_form(form)
            }
        } else {
            let req = with_headers(self.agent.get(url), headers, referer);
            let req = req.config().proxy(proxy).build();
            if form.len() == 0 {
                req.call()
            } else {
                req.force_send_body().send_form(form)
            }
        }
    }

    fn body(&self, url: &str, response: Response<Body>) -> Result<Vec<u8>, FetchError> {
        read_body(response).map_err(|e| {
            debug!("{}: {}: body error: {}", self.tag, url, e);
            FetchError::Network(e.to_string())
        })
    }
}

const MAX_REDIRECTS: usize = 10;
/// Dropped when a redirect turns the request into a bodiless GET.
const PAYLOAD_HEADERS: &[&str] = &[
    "content-type",
    "content-length",
    "content-encoding",
    "transfer-encoding",
];
/// Dropped when a redirect leaves the host or port.
const SENSITIVE_HEADERS: &[&str] = &[
    "authorization",
    "cookie",
    "cookie2",
    "proxy-authorization",
    "www-authenticate",
];

fn is_one_of(name: &str, names: &[&str]) -> bool {
    names.iter().any(|n| n.eq_ignore_ascii_case(name))
}

fn with_headers<B>(
    mut req: ureq::RequestBuilder<B>,
    headers: &[(&str, &str)],
    referer: Option<&str>,
) -> ureq::RequestBuilder<B> {
    for (k, v) in headers {
        req = req.header(*k, *v);
    }
    if let Some(referer) = referer {
        req = req.header("Referer", referer);
    }
    req
}

fn host_port(url: &str) -> Option<(String, u16)> {
    let uri: ureq::http::Uri = url.parse().ok()?;
    let default = if uri.scheme_str() == Some("https") {
        443
    } else {
        80
    };
    Some((
        uri.host()?.to_ascii_lowercase(),
        uri.port_u16().unwrap_or(default),
    ))
}

fn without_userinfo(url: &str) -> String {
    let Some((scheme, rest)) = url.split_once("://") else {
        return url.to_string();
    };
    let end = rest.find(['/', '?']).unwrap_or(rest.len());
    match rest[..end].rsplit_once('@') {
        Some((_, host)) => format!("{scheme}://{host}{}", &rest[end..]),
        None => url.to_string(),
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
