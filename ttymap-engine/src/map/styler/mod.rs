pub mod filter;
mod schema;

pub use schema::Schema;

use std::collections::HashMap;
use std::hash::{BuildHasherDefault, Hasher};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use filter::Filter;

use crate::map::tile::{Feature, PropertyValue};

use crate::theme::{Color, ColorOverrides, ColorPalette, ThemeId};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StyleType {
    Line,
    Fill,
    Symbol,
}

#[derive(Debug, Clone)]
pub struct StyleRule {
    pub source_layer: String,
    pub style_type: StyleType,
    pub color: Color,
    pub filter: Filter,
    pub min_zoom: Option<f64>,
    pub max_zoom: Option<f64>,
    /// Labels are placed in ascending `(label_priority, rank)` order,
    /// so a lower value wins collisions whatever the feature's own
    /// rank, which is only comparable within one layer.
    pub label_priority: u8,
}

/// Index of a rule in the [`Styler`] that resolved it; meaningless for
/// any other styler.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RuleId(u16);

pub struct Styler {
    /// Unique per instance, so a [`StyleMemo`] can tell when the rules
    /// it remembers came from another styler.
    id: u64,
    theme: ThemeId,
    schema: Schema,
    rules: Vec<StyleRule>,
    pub(crate) rules_by_layer: HashMap<String, Vec<RuleId>>,
    pub background_color: Option<Color>,
    palette: ColorPalette,
}

impl Styler {
    /// Build a styler for the given theme over tiles of `schema`.
    pub fn new(theme: ThemeId, schema: Schema) -> Self {
        Self::with_colors(theme, &ColorOverrides::default(), schema)
    }

    /// [`Self::new`] with the user's colors. Pair with
    /// [`ColorOverrides::palette`] to feed the same color set into the
    /// UI layer.
    pub fn with_colors(theme: ThemeId, colors: &ColorOverrides, schema: Schema) -> Self {
        let palette = colors.palette(theme);
        let rules = match schema {
            Schema::OpenMapTiles => schema::openmaptiles::rules(&palette),
        };

        let mut rules_by_layer: HashMap<String, Vec<RuleId>> = HashMap::new();
        for (i, rule) in rules.iter().enumerate() {
            let id = RuleId(u16::try_from(i).expect("fewer than 65536 style rules"));
            rules_by_layer
                .entry(rule.source_layer.clone())
                .or_default()
                .push(id);
        }

        static NEXT_ID: AtomicU64 = AtomicU64::new(0);
        Styler {
            id: NEXT_ID.fetch_add(1, Ordering::Relaxed),
            theme,
            schema,
            rules,
            rules_by_layer,
            background_color: Some(palette.background),
            palette,
        }
    }

    /// The theme's colors with the user's in place.
    pub fn palette(&self) -> &ColorPalette {
        &self.palette
    }

    pub fn theme(&self) -> ThemeId {
        self.theme
    }

    pub fn schema(&self) -> Schema {
        self.schema
    }

    /// Source layers in paint order for `zoom`.
    pub fn draw_order(&self, zoom: f64) -> &'static [&'static str] {
        match self.schema {
            Schema::OpenMapTiles => schema::openmaptiles::draw_order(zoom),
        }
    }

    pub fn name(&self) -> &'static str {
        self.theme.name()
    }

    pub fn get_style_for(
        &self,
        layer: &str,
        properties: &HashMap<Arc<str>, PropertyValue>,
    ) -> Option<&StyleRule> {
        self.resolve(layer, properties).map(|id| self.rule(id))
    }

    /// The first rule of `layer` whose filter matches `properties`.
    pub fn resolve(
        &self,
        layer: &str,
        properties: &HashMap<Arc<str>, PropertyValue>,
    ) -> Option<RuleId> {
        self.rules_by_layer
            .get(layer)?
            .iter()
            .copied()
            .find(|id| self.rule(*id).filter.eval(properties))
    }

    /// The rule behind an id this styler resolved.
    pub fn rule(&self, id: RuleId) -> &StyleRule {
        &self.rules[usize::from(id.0)]
    }
}

/// Rules resolved for one tile's features, so a feature is matched
/// against the styler once rather than on every frame. Keyed by the
/// feature's property map, which the tile owns and keeps at a fixed
/// address for as long as the memo lives beside it. Cleared when asked
/// for another styler's rules.
#[derive(Default)]
pub struct StyleMemo(Mutex<MemoState>);

#[derive(Default)]
struct MemoState {
    styler: Option<u64>,
    rules: HashMap<usize, Option<RuleId>, BuildHasherDefault<AddrHasher>>,
}

impl StyleMemo {
    /// Resolve each of `features` against `styler`. The features must
    /// belong to the tile this memo sits in.
    pub fn resolve(&self, styler: &Styler, features: &[&Feature]) -> Vec<Option<RuleId>> {
        let mut state = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if state.styler != Some(styler.id) {
            state.rules.clear();
            state.styler = Some(styler.id);
        }
        features
            .iter()
            .map(|f| {
                *state
                    .rules
                    .entry(Arc::as_ptr(&f.properties) as usize)
                    .or_insert_with(|| styler.resolve(&f.layer_name, &f.properties))
            })
            .collect()
    }
}

/// Hashes a heap address: one multiply instead of SipHash.
#[derive(Default)]
struct AddrHasher(u64);

impl Hasher for AddrHasher {
    fn finish(&self) -> u64 {
        self.0
    }

    fn write(&mut self, bytes: &[u8]) {
        for b in bytes {
            self.0 = (self.0.rotate_left(8) ^ u64::from(*b)).wrapping_mul(0x9e37_79b9_7f4a_7c15);
        }
    }

    fn write_usize(&mut self, n: usize) {
        self.0 = (n as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::Indexed;

    #[test]
    fn test_new_dark() {
        let styler = Styler::new(ThemeId::Dark, Schema::OpenMapTiles);
        assert_eq!(styler.name(), "dark");
        assert!(styler.background_color.is_some());
    }

    #[test]
    fn test_new_bright() {
        let styler = Styler::new(ThemeId::Bright, Schema::OpenMapTiles);
        assert_eq!(styler.name(), "bright");
        assert!(styler.background_color.is_some());
    }

    #[test]
    fn test_get_style_water() {
        let styler = Styler::new(ThemeId::Dark, Schema::OpenMapTiles);
        let props = HashMap::new();
        let rule = styler.get_style_for("water", &props);
        assert!(rule.is_some());
        assert_eq!(rule.unwrap().style_type, StyleType::Fill);
    }

    #[test]
    fn test_filter_match_road() {
        let styler = Styler::new(ThemeId::Dark, Schema::OpenMapTiles);
        let mut props = HashMap::new();
        props.insert(
            Arc::from("class"),
            PropertyValue::String(Arc::from("motorway")),
        );
        props.insert(
            Arc::from("$type"),
            PropertyValue::String(Arc::from("LineString")),
        );
        let rule = styler.get_style_for("transportation", &props);
        assert!(rule.is_some());
    }

    #[test]
    fn test_unknown_layer() {
        let styler = Styler::new(ThemeId::Dark, Schema::OpenMapTiles);
        let props = HashMap::new();
        assert!(styler.get_style_for("nonexistent", &props).is_none());
    }

    // --- Dark preset tests ---

    #[test]
    fn dark_has_water_fill() {
        let styler = Styler::new(ThemeId::Dark, Schema::OpenMapTiles);
        let props = HashMap::new();
        let rule = styler.get_style_for("water", &props).unwrap();
        assert_eq!(rule.style_type, StyleType::Fill);
    }

    #[test]
    fn dark_road_motorway_matches() {
        let styler = Styler::new(ThemeId::Dark, Schema::OpenMapTiles);
        let mut props = HashMap::new();
        props.insert(
            Arc::from("class"),
            PropertyValue::String(Arc::from("motorway")),
        );
        props.insert(
            Arc::from("$type"),
            PropertyValue::String(Arc::from("LineString")),
        );
        let rule = styler.get_style_for("transportation", &props).unwrap();
        assert_eq!(rule.style_type, StyleType::Line);
    }

    #[test]
    fn dark_road_tunnel_motorway_matches() {
        let styler = Styler::new(ThemeId::Dark, Schema::OpenMapTiles);
        let mut props = HashMap::new();
        props.insert("class".into(), PropertyValue::String("motorway".into()));
        props.insert("brunnel".into(), PropertyValue::String("tunnel".into()));
        props.insert("$type".into(), PropertyValue::String("LineString".into()));
        let rule = styler.get_style_for("transportation", &props).unwrap();
        assert_eq!(rule.style_type, StyleType::Line);
    }

    #[test]
    fn dark_admin_level_2() {
        let styler = Styler::new(ThemeId::Dark, Schema::OpenMapTiles);
        let mut props = HashMap::new();
        props.insert("admin_level".into(), PropertyValue::Number(2.0));
        props.insert("disputed".into(), PropertyValue::Number(0.0));
        props.insert("maritime".into(), PropertyValue::Number(0.0));
        let rule = styler.get_style_for("boundary", &props).unwrap();
        assert_eq!(rule.style_type, StyleType::Line);
    }

    #[test]
    fn dark_place_label_city() {
        let styler = Styler::new(ThemeId::Dark, Schema::OpenMapTiles);
        let mut props = HashMap::new();
        props.insert("class".into(), PropertyValue::String("city".into()));
        let rule = styler.get_style_for("place", &props).unwrap();
        assert_eq!(rule.style_type, StyleType::Symbol);
    }

    #[test]
    fn dark_aeroway_runway() {
        let styler = Styler::new(ThemeId::Dark, Schema::OpenMapTiles);
        let mut props = HashMap::new();
        props.insert("$type".into(), PropertyValue::String("LineString".into()));
        props.insert("class".into(), PropertyValue::String("runway".into()));
        let rule = styler.get_style_for("aeroway", &props).unwrap();
        assert_eq!(rule.style_type, StyleType::Line);
        assert_eq!(rule.min_zoom, Some(11.0));
    }

    #[test]
    fn dark_building() {
        let styler = Styler::new(ThemeId::Dark, Schema::OpenMapTiles);
        let props = HashMap::new();
        let rule = styler.get_style_for("building", &props).unwrap();
        assert_eq!(rule.style_type, StyleType::Line);
    }

    #[test]
    fn dark_poi_rank_filter() {
        let styler = Styler::new(ThemeId::Dark, Schema::OpenMapTiles);
        let mut props = HashMap::new();
        props.insert("$type".into(), PropertyValue::String("Point".into()));
        props.insert("rank".into(), PropertyValue::Number(1.0));
        let rule = styler.get_style_for("poi", &props).unwrap();
        assert_eq!(rule.style_type, StyleType::Symbol);
    }

    // --- Bright preset tests ---

    #[test]
    fn bright_has_water_fill() {
        let styler = Styler::new(ThemeId::Bright, Schema::OpenMapTiles);
        let props = HashMap::new();
        let rule = styler.get_style_for("water", &props).unwrap();
        assert_eq!(rule.style_type, StyleType::Fill);
    }

    #[test]
    fn bright_road_motorway_matches() {
        let styler = Styler::new(ThemeId::Bright, Schema::OpenMapTiles);
        let mut props = HashMap::new();
        props.insert(
            Arc::from("class"),
            PropertyValue::String(Arc::from("motorway")),
        );
        props.insert(
            Arc::from("$type"),
            PropertyValue::String(Arc::from("LineString")),
        );
        let rule = styler.get_style_for("transportation", &props).unwrap();
        assert_eq!(rule.style_type, StyleType::Line);
    }

    #[test]
    fn bright_building_has_minzoom() {
        let styler = Styler::new(ThemeId::Bright, Schema::OpenMapTiles);
        let props = HashMap::new();
        let rule = styler.get_style_for("building", &props).unwrap();
        assert_eq!(rule.min_zoom, Some(14.5));
    }

    #[test]
    fn bright_housenum_label() {
        let styler = Styler::new(ThemeId::Bright, Schema::OpenMapTiles);
        let props = HashMap::new();
        let rule = styler.get_style_for("housenumber", &props).unwrap();
        assert_eq!(rule.style_type, StyleType::Symbol);
    }

    // --- Cross-preset tests ---

    #[test]
    fn both_presets_have_background_color() {
        let dark = Styler::new(ThemeId::Dark, Schema::OpenMapTiles);
        let bright = Styler::new(ThemeId::Bright, Schema::OpenMapTiles);
        assert!(dark.background_color.is_some());
        assert!(bright.background_color.is_some());
    }

    #[test]
    fn unknown_layer_returns_none_both_presets() {
        let dark = Styler::new(ThemeId::Dark, Schema::OpenMapTiles);
        let bright = Styler::new(ThemeId::Bright, Schema::OpenMapTiles);
        let props = HashMap::new();
        assert!(dark.get_style_for("nonexistent", &props).is_none());
        assert!(bright.get_style_for("nonexistent", &props).is_none());
    }

    #[test]
    fn both_themes_have_identical_layer_set_and_rule_count() {
        // Structural guard: schema/theme orthogonality means every rule
        // exists in both themes. If this assertion fires, someone added a
        // theme-conditional rule path — see `docs/design.md`.
        let dark = Styler::new(ThemeId::Dark, Schema::OpenMapTiles);
        let bright = Styler::new(ThemeId::Bright, Schema::OpenMapTiles);

        let dark_layers: std::collections::BTreeSet<_> = dark.rules_by_layer.keys().collect();
        let bright_layers: std::collections::BTreeSet<_> = bright.rules_by_layer.keys().collect();
        assert_eq!(dark_layers, bright_layers, "layer sets diverged");

        for layer in dark_layers {
            assert_eq!(
                dark.rules_by_layer[layer.as_str()].len(),
                bright.rules_by_layer[layer.as_str()].len(),
                "rule count differs for layer '{}'",
                layer
            );
        }
    }

    // --- OpenMapTiles schema ---

    fn props(pairs: &[(&str, PropertyValue)]) -> HashMap<Arc<str>, PropertyValue> {
        pairs
            .iter()
            .map(|(k, v)| (Arc::from(*k), v.clone()))
            .collect()
    }

    fn st(v: &str) -> PropertyValue {
        PropertyValue::String(Arc::from(v))
    }

    #[test]
    fn openmaptiles_draw_order_layers_have_rules() {
        for theme in [ThemeId::Dark, ThemeId::Bright] {
            let styler = Styler::new(theme, Schema::OpenMapTiles);
            for zoom in [1.0, 14.0] {
                for layer in styler.draw_order(zoom) {
                    assert!(
                        styler.rules_by_layer.contains_key(*layer),
                        "openmaptiles missing rules for layer '{layer}'"
                    );
                }
            }
        }
    }

    #[test]
    fn user_colors_replace_the_themes() {
        let mut colors = ColorOverrides::default();
        colors.set("background", Indexed(100));
        colors.set("water", Indexed(101));
        for theme in [ThemeId::Dark, ThemeId::Bright] {
            let styler = Styler::with_colors(theme, &colors, Schema::OpenMapTiles);
            assert_eq!(styler.background_color, Some(Indexed(100)));
            assert_eq!(
                styler.rule(styler.rules_by_layer["water"][0]).color,
                Indexed(101)
            );
            assert_eq!(*styler.palette(), colors.palette(theme));
            assert_eq!(
                styler.rule(styler.rules_by_layer["building"][0]).color,
                theme.palette().building
            );
        }
    }

    #[test]
    fn openmaptiles_motorway_uses_motorway_colour() {
        let styler = Styler::new(ThemeId::Dark, Schema::OpenMapTiles);
        let p = props(&[("class", st("motorway")), ("$type", st("LineString"))]);
        let rule = styler.get_style_for("transportation", &p).unwrap();
        assert_eq!(rule.color, ThemeId::Dark.palette().road_motorway);
        assert_eq!(rule.min_zoom, Some(5.0));
    }

    #[test]
    fn openmaptiles_tunnel_beats_generic_class() {
        let styler = Styler::new(ThemeId::Dark, Schema::OpenMapTiles);
        let p = props(&[
            ("class", st("motorway")),
            ("brunnel", st("tunnel")),
            ("$type", st("LineString")),
        ]);
        let rule = styler.get_style_for("transportation", &p).unwrap();
        assert_eq!(rule.color, ThemeId::Dark.palette().tunnel_motorway);
    }

    #[test]
    fn openmaptiles_station_poi_is_station_label() {
        let styler = Styler::new(ThemeId::Dark, Schema::OpenMapTiles);
        let p = props(&[
            ("class", st("railway")),
            ("subclass", st("station")),
            ("rank", PropertyValue::Number(40.0)),
        ]);
        let rule = styler.get_style_for("poi", &p).unwrap();
        assert_eq!(rule.color, ThemeId::Dark.palette().rail_station_label);
        assert_eq!(rule.min_zoom, None);
    }

    #[test]
    fn openmaptiles_subway_exit_is_station_label() {
        let styler = Styler::new(ThemeId::Dark, Schema::OpenMapTiles);
        let p = props(&[
            ("class", st("entrance")),
            ("subclass", st("subway_entrance")),
            ("rank", PropertyValue::Number(130.0)),
        ]);
        let rule = styler.get_style_for("poi", &p).unwrap();
        assert_eq!(rule.color, ThemeId::Dark.palette().rail_station_label);
        assert_eq!(rule.min_zoom, None);
    }

    #[test]
    fn openmaptiles_label_priority_orders_across_layers() {
        let styler = Styler::new(ThemeId::Dark, Schema::OpenMapTiles);
        let priority = |layer: &str, class: &str, subclass: &str| {
            let p = props(&[
                ("class", st(class)),
                ("subclass", st(subclass)),
                ("rank", PropertyValue::Number(1.0)),
                ("$type", st("Point")),
            ]);
            styler.get_style_for(layer, &p).unwrap().label_priority
        };
        let city = priority("place", "city", "");
        let station = priority("poi", "railway", "subway");
        let exit = priority("poi", "entrance", "subway_entrance");
        let bus_stop = priority("poi", "bus", "bus_stop");
        assert!(city < station);
        assert!(station < exit);
        assert!(exit < bus_stop);
    }

    #[test]
    fn openmaptiles_state_lines_hidden_at_world_zoom() {
        let styler = Styler::new(ThemeId::Dark, Schema::OpenMapTiles);
        let p = props(&[
            ("admin_level", PropertyValue::Number(4.0)),
            ("maritime", PropertyValue::Number(0.0)),
        ]);
        let rule = styler.get_style_for("boundary", &p).unwrap();
        assert_eq!(rule.min_zoom, Some(4.0));
    }

    fn sample_tile() -> crate::map::tile::decode::DecodedTile {
        crate::map::tile::decode::decode(include_bytes!("../../../benches/fixtures/z14.pbf"))
    }

    #[test]
    fn memo_matches_resolving_each_time() {
        let tile = sample_tile();
        let styler = Styler::new(ThemeId::Dark, Schema::OpenMapTiles);
        for layer in tile.layers.values() {
            let features: Vec<&Feature> = layer.tree.iter().collect();
            let want: Vec<_> = features
                .iter()
                .map(|f| styler.resolve(&f.layer_name, &f.properties))
                .collect();
            assert_eq!(tile.styles.resolve(&styler, &features), want);
            assert_eq!(
                tile.styles.resolve(&styler, &features),
                want,
                "from the memo"
            );
        }
        let remembered = tile.styles.0.lock().unwrap().rules.len();
        let total: usize = tile.layers.values().map(|l| l.tree.size()).sum();
        assert_eq!(remembered, total);
    }

    #[test]
    fn memo_forgets_rules_of_a_replaced_styler() {
        let tile = sample_tile();
        let features: Vec<&Feature> = tile.layers["water"].tree.iter().collect();
        let dark = Styler::new(ThemeId::Dark, Schema::OpenMapTiles);
        tile.styles.resolve(&dark, &features);

        let mut colors = ColorOverrides::default();
        colors.set("water", Indexed(101));
        let recolored = Styler::with_colors(ThemeId::Dark, &colors, Schema::OpenMapTiles);
        let rules = tile.styles.resolve(&recolored, &features[..1]);
        let state = tile.styles.0.lock().unwrap();
        assert_eq!(state.styler, Some(recolored.id));
        assert_eq!(state.rules.len(), 1);
        assert_eq!(recolored.rule(rules[0].unwrap()).color, Indexed(101));
    }
}
