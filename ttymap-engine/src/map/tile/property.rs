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

/// What a name the map writes is, in a word (OpenMapTiles): the place's `class`
/// (`city`, `suburb`, `lake`, …), `station`, `airport`, a shop's or
/// other point's `class`, `road` or `railway`.
pub fn extract_kind(layer: &str, props: &HashMap<Arc<str>, PropertyValue>) -> String {
    let text = |key: &str| match props.get(key) {
        Some(PropertyValue::String(v)) => &**v,
        _ => "",
    };
    let (class, subclass) = (text("class"), text("subclass"));
    let kind = match layer {
        "place" | "water_name" if !class.is_empty() => class,
        "water_name" => "water",
        "aerodrome_label" => "airport",
        "poi"
            if class == "railway"
                && matches!(subclass, "station" | "halt" | "subway" | "tram_stop") =>
        {
            "station"
        }
        "poi" if !class.is_empty() => class,
        "transportation_name" if matches!(class, "rail" | "transit") => "railway",
        "transportation_name" => "road",
        "housenumber" => "address",
        _ => "place",
    };
    kind.replace('_', " ")
}

/// Pick a display label from a feature's properties using the requested
/// language (falling back to `name_en`, then `name`, then the house
/// number). OpenMapTiles spells most languages `name:ja` but keeps
/// `name_en` / `name_de` from its older schema, so both are tried.
pub fn extract_label(props: &HashMap<Arc<str>, PropertyValue>, language: &str) -> Option<String> {
    let lang_key = format!("name_{}", language);
    let lang_key_colon = format!("name:{}", language);
    for key in &[
        lang_key.as_str(),
        lang_key_colon.as_str(),
        "name_en",
        "name",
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
    if let Some(v) = props.get("rank")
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
        let underscore = props(&[
            ("name", "Tokyo"),
            ("name_de", "Tokio"),
            ("name_en", "Tokyo"),
        ]);
        assert_eq!(extract_label(&underscore, "de").as_deref(), Some("Tokio"));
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
    }

    #[test]
    fn sort_reads_openmaptiles_rank() {
        let mut p = HashMap::new();
        p.insert(Arc::from("rank"), PropertyValue::Number(3.0));
        assert_eq!(extract_sort(&p), 3);
    }

    #[test]
    fn a_name_says_what_it_is() {
        let kind = |layer, pairs: &[(&str, &str)]| extract_kind(layer, &props(pairs));
        assert_eq!(kind("place", &[("class", "city")]), "city");
        assert_eq!(
            kind("place", &[("class", "neighbourhood")]),
            "neighbourhood"
        );
        assert_eq!(kind("water_name", &[("class", "lake")]), "lake");
        assert_eq!(kind("water_name", &[]), "water");
        assert_eq!(
            kind("aerodrome_label", &[("class", "international")]),
            "airport"
        );
        let station = [("class", "railway"), ("subclass", "subway")];
        assert_eq!(kind("poi", &station), "station");
        assert_eq!(kind("poi", &[("class", "fast_food")]), "fast food");
        assert_eq!(kind("transportation_name", &[("class", "primary")]), "road");
        assert_eq!(kind("transportation_name", &[("class", "rail")]), "railway");
        assert_eq!(kind("housenumber", &[]), "address");
    }
}
