//! MVT feature property value type and helpers for reading it.
//!
//! The value enum is the Rust-side image of the Mapbox Vector Tile
//! `tile.Value` message. It lives here (not under `styler/`) because
//! it's produced by decode and consumed by every downstream layer —
//! styler for filter matching, renderer for label / sort extraction.
//! Keeping it in `tile/` keeps module dependencies a DAG (styler →
//! tile, never the reverse).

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

/// A feature's properties, sorted by key length, then key. A feature has few, so a
/// binary search is as quick as a hash map and takes about half the bytes.
#[derive(Debug, Clone, Default)]
pub struct Props(Vec<(Arc<str>, PropertyValue)>);

impl Props {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_capacity(n: usize) -> Self {
        Self(Vec::with_capacity(n))
    }

    /// Ordered by length first: most keys differ in length, so most
    /// steps of the search compare one number.
    fn find(&self, key: &str) -> Result<usize, usize> {
        self.0
            .binary_search_by(|(k, _)| (k.len(), k.as_bytes()).cmp(&(key.len(), key.as_bytes())))
    }

    pub fn get(&self, key: &str) -> Option<&PropertyValue> {
        self.find(key).ok().map(|i| &self.0[i].1)
    }

    pub fn contains_key(&self, key: &str) -> bool {
        self.find(key).is_ok()
    }

    /// Sets `key`, replacing the value it had.
    pub fn insert(&mut self, key: Arc<str>, value: PropertyValue) {
        match self.find(&key) {
            Ok(i) => self.0[i].1 = value,
            Err(i) => self.0.insert(i, (key, value)),
        }
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Rough heap footprint, for the memory cache's byte count.
    pub fn heap_bytes(&self) -> usize {
        self.0.capacity() * std::mem::size_of::<(Arc<str>, PropertyValue)>()
    }
}

impl FromIterator<(Arc<str>, PropertyValue)> for Props {
    fn from_iter<I: IntoIterator<Item = (Arc<str>, PropertyValue)>>(iter: I) -> Self {
        let mut props = Self::new();
        for (k, v) in iter {
            props.insert(k, v);
        }
        props
    }
}

/// What a name the map writes is, in a word (OpenMapTiles): the place's `class`
/// (`city`, `suburb`, `lake`, …), `station`, `airport`, a shop's or
/// other point's `class`, `road` or `railway`.
pub fn extract_kind(layer: &str, props: &Props) -> String {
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
/// language. OpenMapTiles spells most languages `name:ja` but keeps
/// `name_en` / `name_de` from its older schema, so both are tried. It
/// fills those two with `name` where it has nothing better, so for a
/// language written in Latin letters they count only when they are, and
/// `name:latin` and `name_int` come before `name`. Last, the house number.
pub fn extract_label(props: &Props, language: &str) -> Option<String> {
    let get = |key: &str| match props.get(key) {
        Some(PropertyValue::String(s)) if !s.is_empty() => Some(s),
        _ => None,
    };
    let lang_key = format!("name_{language}");
    let lang_key_colon = format!("name:{language}");
    let found = if latin_language(language) {
        get(&lang_key_colon)
            .or_else(|| get(&lang_key).filter(|s| is_latin(s)))
            .or_else(|| get("name_en").filter(|s| is_latin(s)))
            .or_else(|| get("name:latin"))
            .or_else(|| get("name_int"))
    } else {
        get(&lang_key)
            .or_else(|| get(&lang_key_colon))
            .or_else(|| get("name_en"))
    };
    found
        .or_else(|| get("name"))
        .or_else(|| get("housenumber"))
        .map(|s| s.to_string())
}

/// Whether `language`, a code like `en`, `zh-Hant` or `ja-Latn`, is
/// written in Latin letters: all but those written otherwise.
fn latin_language(language: &str) -> bool {
    let mut parts = language.split(['-', '_']);
    let base = parts.next().unwrap_or_default();
    if parts.any(|p| p.eq_ignore_ascii_case("latn")) {
        return true;
    }
    !matches!(
        base,
        "am" | "ar"
            | "be"
            | "bg"
            | "bn"
            | "bo"
            | "dv"
            | "el"
            | "fa"
            | "gu"
            | "he"
            | "hi"
            | "hy"
            | "ja"
            | "ka"
            | "kk"
            | "km"
            | "kn"
            | "ko"
            | "ky"
            | "lo"
            | "mk"
            | "ml"
            | "mn"
            | "mr"
            | "my"
            | "ne"
            | "pa"
            | "ps"
            | "ru"
            | "si"
            | "sr"
            | "ta"
            | "te"
            | "tg"
            | "th"
            | "ug"
            | "uk"
            | "ur"
            | "yi"
            | "zh"
    )
}

/// Whether every letter in `s` is a Latin one.
fn is_latin(s: &str) -> bool {
    s.chars().filter(|c| c.is_alphabetic()).all(|c| {
        matches!(c as u32, 0x41..=0x5A | 0x61..=0x7A | 0xAA | 0xBA | 0xC0..=0x24F | 0x1E00..=0x1EFF | 0x2C60..=0x2C7F | 0xA720..=0xA7FF | 0xAB30..=0xAB6F | 0xFF21..=0xFF3A | 0xFF41..=0xFF5A)
    })
}

/// Sort key used to order labels (smaller = drawn first, so higher
/// priority). OpenMapTiles names it `rank`.
pub fn extract_sort(props: &Props) -> i64 {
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

    fn props(pairs: &[(&str, &str)]) -> Props {
        pairs
            .iter()
            .map(|(k, v)| (Arc::from(*k), PropertyValue::String(Arc::from(*v))))
            .collect()
    }

    #[test]
    fn props_find_every_key_and_keep_the_last_value() {
        let p = props(&[("name", "a"), ("class", "b"), ("$type", "c"), ("name", "d")]);
        assert_eq!(p.len(), 3);
        for (k, v) in [("name", "d"), ("class", "b"), ("$type", "c")] {
            assert!(matches!(p.get(k), Some(PropertyValue::String(s)) if &**s == v));
        }
        assert!(!p.contains_key("rank"));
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
    fn a_latin_language_skips_a_name_en_that_is_not_latin() {
        let ido = props(&[
            ("name", "清正井"),
            ("name_en", "清正井"),
            ("name:latin", "Kiyomasa no Ido"),
            ("name_int", "Kiyomasa no Ido"),
        ]);
        assert_eq!(
            extract_label(&ido, "en").as_deref(),
            Some("Kiyomasa no Ido")
        );
        assert_eq!(
            extract_label(&ido, "fr").as_deref(),
            Some("Kiyomasa no Ido")
        );
        assert_eq!(extract_label(&ido, "ja").as_deref(), Some("清正井"));
        let int_only = props(&[
            ("name", "清正井"),
            ("name_en", "清正井"),
            ("name_int", "Kiyomasa"),
        ]);
        assert_eq!(extract_label(&int_only, "en").as_deref(), Some("Kiyomasa"));
        let none = props(&[("name", "清正井"), ("name_en", "清正井")]);
        assert_eq!(extract_label(&none, "en").as_deref(), Some("清正井"));
        let accented = props(&[
            ("name", "Zürich"),
            ("name_en", "Zürich"),
            ("name:latin", "Zurich"),
        ]);
        assert_eq!(extract_label(&accented, "en").as_deref(), Some("Zürich"));
        assert_eq!(
            extract_label(&ido, "ja-Latn").as_deref(),
            Some("Kiyomasa no Ido")
        );
        let colon_first = props(&[("name:de", "Tokio"), ("name_de", "Tokyo")]);
        assert_eq!(extract_label(&colon_first, "de").as_deref(), Some("Tokio"));
    }

    #[test]
    fn a_tiles_japanese_names_go_by_their_latin_form_in_english() {
        let bytes = std::fs::read(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/shinjuku-14-14549-6451.pbf"
        ))
        .expect("fixture");
        let tile = crate::map::tile::decode::decode(&bytes);
        let named = |name: &str| {
            tile.layers["water_name"]
                .tree
                .iter()
                .find(|f| matches!(f.properties.get("name"), Some(PropertyValue::String(s)) if &**s == name))
                .map(|f| f.properties.clone())
                .expect(name)
        };
        let pond = named("東池");
        assert_eq!(extract_label(&pond, "en").as_deref(), Some("Higashi-ike"));
        assert_eq!(extract_label(&pond, "ja").as_deref(), Some("東池"));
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
        let mut p = Props::new();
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
