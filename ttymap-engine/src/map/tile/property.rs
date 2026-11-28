//! MVT feature property value type and helpers for reading it.
//!
//! The value enum is the Rust-side image of the Mapbox Vector Tile
//! `tile.Value` message. It lives here (not under `styler/`) because
//! it's produced by decode and consumed by every downstream layer —
//! styler for filter matching, renderer for label / sort extraction.
//! Keeping it in `tile/` keeps module dependencies a DAG (styler →
//! tile, never the reverse).

use std::collections::HashMap;
use std::sync::Arc;

#[derive(Debug, Clone, PartialEq)]
pub enum PropertyValue {
    /// String values use `Arc<str>` so tiles can intern a layer's key
    /// and value pool once and hand out cheap refcount clones to each
    /// feature instead of paying a per-tag heap allocation.
    String(Arc<str>),
    Number(f64),
    Bool(bool),
}

impl PropertyValue {
    pub fn as_f64(&self) -> Option<f64> {
        match self {
            PropertyValue::Number(n) => Some(*n),
            _ => None,
        }
    }
}

/// Pick a display label from a feature's properties using the requested
/// language (falling back to `name_en`, then `name`, then the house
/// number). Both schemas' key spellings are tried: mapscii uses
/// `name_ja` / `house_num`, OpenMapTiles `name:ja` / `housenumber`.
pub fn extract_label(props: &HashMap<Arc<str>, PropertyValue>, language: &str) -> Option<String> {
    let lang_key = format!("name_{}", language);
    let lang_key_colon = format!("name:{}", language);
    for key in &[
        lang_key.as_str(),
        lang_key_colon.as_str(),
        "name_en",
        "name",
        "house_num",
        "housenumber",
    ] {
        if let Some(PropertyValue::String(s)) = props.get(*key)
            && !s.is_empty()
        {
            return Some(s.to_string());
        }
    }
    None
}

/// Sort key used to order labels (smaller = drawn first, so higher
/// priority). OpenMapTiles names it `rank`.
pub fn extract_sort(props: &HashMap<Arc<str>, PropertyValue>) -> i64 {
    if let Some(v) = props
        .get("localrank")
        .or_else(|| props.get("scalerank"))
        .or_else(|| props.get("rank"))
        && let Some(n) = v.as_f64()
    {
        return n as i64;
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn props(pairs: &[(&str, &str)]) -> HashMap<Arc<str>, PropertyValue> {
        pairs
            .iter()
            .map(|(k, v)| (Arc::from(*k), PropertyValue::String(Arc::from(*v))))
            .collect()
    }

    #[test]
    fn label_prefers_requested_language_in_either_spelling() {
        let mapscii = props(&[
            ("name", "東京"),
            ("name_ja", "東京駅"),
            ("name_en", "Tokyo"),
        ]);
        assert_eq!(extract_label(&mapscii, "ja").as_deref(), Some("東京駅"));
        let omt = props(&[
            ("name", "東京"),
            ("name:ja", "東京駅"),
            ("name_en", "Tokyo"),
        ]);
        assert_eq!(extract_label(&omt, "ja").as_deref(), Some("東京駅"));
        assert_eq!(extract_label(&omt, "de").as_deref(), Some("Tokyo"));
    }

    #[test]
    fn label_falls_back_to_house_number() {
        assert_eq!(
            extract_label(&props(&[("housenumber", "12")]), "en").as_deref(),
            Some("12")
        );
        assert_eq!(
            extract_label(&props(&[("house_num", "7")]), "en").as_deref(),
            Some("7")
        );
    }

    #[test]
    fn sort_reads_openmaptiles_rank() {
        let mut p = HashMap::new();
        p.insert(Arc::from("rank"), PropertyValue::Number(3.0));
        assert_eq!(extract_sort(&p), 3);
    }
}
