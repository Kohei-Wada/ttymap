//! The tile source over HTTP: its TileJSON document, and MVT
//! (`.pbf`) tiles by filling `{z}` / `{x}` / `{y}` in the template the
//! document names. Which template is in use, and where tiles are kept,
//! is the store's (`crate::map::tile::disk::Builds`).

use std::time::Duration;

use serde::Deserialize;

use super::FetchError;
use crate::map::tile::key::TileKey;
use crate::map::tile::source::TileSource;
use crate::shared::http::{FetchError as HttpError, HttpClient};

#[derive(Deserialize)]
struct TileJson {
    tiles: Vec<String>,
}

#[derive(Clone)]
pub struct HttpFetcher {
    http: HttpClient,
    source: TileSource,
    tilejson_url: String,
}

impl HttpFetcher {
    pub fn new(source: TileSource) -> Self {
        Self {
            http: HttpClient::with_timeout("tile", Duration::from_secs(10)),
            source,
            tilejson_url: source.tilejson_url().into(),
        }
    }

    /// Ask `url` for the TileJSON document in place of the source's.
    #[cfg(test)]
    pub fn at(mut self, url: &str) -> Self {
        self.tilejson_url = url.into();
        self.http = HttpClient::with_timeout("tile", Duration::from_millis(200));
        self
    }

    pub fn source(&self) -> TileSource {
        self.source
    }

    /// The source's TileJSON document.
    pub fn tilejson(&self) -> Result<Vec<u8>, FetchError> {
        self.http
            .get_bytes(&self.tilejson_url)
            .map_err(|e| FetchError::Failed(format!("TileJSON {}: {e}", self.tilejson_url)))
    }

    /// The bytes of `key` under `template`.
    pub fn tile(&self, template: &str, key: &TileKey) -> Result<Vec<u8>, FetchError> {
        let url = fill(template, key);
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

    pub fn attribution(&self) -> &str {
        self.source.attribution()
    }
}

/// The build a template is of: the URL path segment right before
/// `{z}` (OpenFreeMap: `…/planet/20261122_124456_pt/{z}/…`).
pub fn build_id(template: &str) -> &str {
    template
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
        .unwrap_or("unversioned")
}

pub fn parse_template(body: &[u8]) -> Result<String, FetchError> {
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
    fn build_id_is_the_segment_before_z() {
        assert_eq!(
            build_id("https://t/planet/20261122_124456_pt/{z}/{x}/{y}.pbf"),
            "20261122_124456_pt"
        );
        assert_eq!(build_id("https://t/{z}/{x}/{y}.pbf"), "t");
        assert_eq!(build_id("https://t/../{z}/{x}/{y}.pbf"), "unversioned");
        assert_eq!(build_id("{z}/{x}/{y}"), "unversioned");
    }
}
