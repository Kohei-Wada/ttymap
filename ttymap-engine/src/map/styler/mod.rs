pub mod filter;
mod schema;

pub use schema::Schema;

use std::collections::HashMap;
use std::sync::Arc;

use filter::Filter;

use crate::map::tile::PropertyValue;

use crate::theme::{ColorOverrides, ThemeId};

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
    pub color: u8,
    pub filter: Filter,
    pub min_zoom: Option<f64>,
    pub max_zoom: Option<f64>,
    /// Labels are placed in ascending `(label_priority, rank)` order,
    /// so a lower value wins collisions whatever the feature's own
    /// rank, which is only comparable within one layer.
    pub label_priority: u8,
}

pub struct Styler {
    theme: ThemeId,
    schema: Schema,
    pub(crate) rules_by_layer: HashMap<String, Vec<StyleRule>>,
    pub background_color: Option<u8>,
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
        let p = &colors.palette(theme);
        let rules = match schema {
            Schema::Mapscii => schema::mapscii::rules(p),
            Schema::OpenMapTiles => schema::openmaptiles::rules(p),
        };

        let mut rules_by_layer: HashMap<String, Vec<StyleRule>> = HashMap::new();
        for rule in rules {
            rules_by_layer
                .entry(rule.source_layer.clone())
                .or_default()
                .push(rule);
        }

        Styler {
            theme,
            schema,
            rules_by_layer,
            background_color: Some(p.background),
        }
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
            Schema::Mapscii => schema::mapscii::draw_order(zoom),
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
        self.rules_by_layer
            .get(layer)?
            .iter()
            .find(|rule| rule.filter.eval(properties))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_new_dark() {
        let styler = Styler::new(ThemeId::Dark, Schema::Mapscii);
        assert_eq!(styler.name(), "dark");
        assert!(styler.background_color.is_some());
    }

    #[test]
    fn test_new_bright() {
        let styler = Styler::new(ThemeId::Bright, Schema::Mapscii);
        assert_eq!(styler.name(), "bright");
        assert!(styler.background_color.is_some());
    }

    #[test]
    fn test_get_style_water() {
        let styler = Styler::new(ThemeId::Dark, Schema::Mapscii);
        let props = HashMap::new();
        let rule = styler.get_style_for("water", &props);
        assert!(rule.is_some());
        assert_eq!(rule.unwrap().style_type, StyleType::Fill);
    }

    #[test]
    fn test_filter_match_road() {
        let styler = Styler::new(ThemeId::Dark, Schema::Mapscii);
        let mut props = HashMap::new();
        props.insert(
            Arc::from("class"),
            PropertyValue::String(Arc::from("motorway")),
        );
        props.insert(
            Arc::from("$type"),
            PropertyValue::String(Arc::from("LineString")),
        );
        let rule = styler.get_style_for("road", &props);
        assert!(rule.is_some());
    }

    #[test]
    fn test_unknown_layer() {
        let styler = Styler::new(ThemeId::Dark, Schema::Mapscii);
        let props = HashMap::new();
        assert!(styler.get_style_for("nonexistent", &props).is_none());
    }

    // --- Dark preset tests ---

    #[test]
    fn dark_has_water_fill() {
        let styler = Styler::new(ThemeId::Dark, Schema::Mapscii);
        let props = HashMap::new();
        let rule = styler.get_style_for("water", &props).unwrap();
        assert_eq!(rule.style_type, StyleType::Fill);
    }

    #[test]
    fn dark_road_motorway_matches() {
        let styler = Styler::new(ThemeId::Dark, Schema::Mapscii);
        let mut props = HashMap::new();
        props.insert(
            Arc::from("class"),
            PropertyValue::String(Arc::from("motorway")),
        );
        props.insert(
            Arc::from("$type"),
            PropertyValue::String(Arc::from("LineString")),
        );
        let rule = styler.get_style_for("road", &props).unwrap();
        assert_eq!(rule.style_type, StyleType::Line);
    }

    #[test]
    fn dark_road_tunnel_motorway_matches() {
        let styler = Styler::new(ThemeId::Dark, Schema::Mapscii);
        let mut props = HashMap::new();
        props.insert("class".into(), PropertyValue::String("motorway".into()));
        props.insert("structure".into(), PropertyValue::String("tunnel".into()));
        let rule = styler.get_style_for("road", &props).unwrap();
        assert_eq!(rule.style_type, StyleType::Line);
    }

    #[test]
    fn dark_admin_level_2() {
        let styler = Styler::new(ThemeId::Dark, Schema::Mapscii);
        let mut props = HashMap::new();
        props.insert("admin_level".into(), PropertyValue::Number(2.0));
        props.insert("disputed".into(), PropertyValue::Number(0.0));
        props.insert("maritime".into(), PropertyValue::Number(0.0));
        let rule = styler.get_style_for("admin", &props).unwrap();
        assert_eq!(rule.style_type, StyleType::Line);
    }

    #[test]
    fn dark_place_label_city() {
        let styler = Styler::new(ThemeId::Dark, Schema::Mapscii);
        let mut props = HashMap::new();
        props.insert("type".into(), PropertyValue::String("city".into()));
        let rule = styler.get_style_for("place_label", &props).unwrap();
        assert_eq!(rule.style_type, StyleType::Symbol);
    }

    #[test]
    fn dark_aeroway_runway() {
        let styler = Styler::new(ThemeId::Dark, Schema::Mapscii);
        let mut props = HashMap::new();
        props.insert("$type".into(), PropertyValue::String("LineString".into()));
        props.insert("type".into(), PropertyValue::String("runway".into()));
        let rule = styler.get_style_for("aeroway", &props).unwrap();
        assert_eq!(rule.style_type, StyleType::Line);
        assert_eq!(rule.min_zoom, Some(11.0));
    }

    #[test]
    fn dark_building() {
        let styler = Styler::new(ThemeId::Dark, Schema::Mapscii);
        let props = HashMap::new();
        let rule = styler.get_style_for("building", &props).unwrap();
        assert_eq!(rule.style_type, StyleType::Line);
    }

    #[test]
    fn dark_poi_label_scalerank_filter() {
        let styler = Styler::new(ThemeId::Dark, Schema::Mapscii);
        let mut props = HashMap::new();
        props.insert("$type".into(), PropertyValue::String("Point".into()));
        props.insert("scalerank".into(), PropertyValue::Number(1.0));
        let rule = styler.get_style_for("poi_label", &props).unwrap();
        assert_eq!(rule.style_type, StyleType::Symbol);
    }

    // --- Bright preset tests ---

    #[test]
    fn bright_has_water_fill() {
        let styler = Styler::new(ThemeId::Bright, Schema::Mapscii);
        let props = HashMap::new();
        let rule = styler.get_style_for("water", &props).unwrap();
        assert_eq!(rule.style_type, StyleType::Fill);
    }

    #[test]
    fn bright_road_motorway_matches() {
        let styler = Styler::new(ThemeId::Bright, Schema::Mapscii);
        let mut props = HashMap::new();
        props.insert(
            Arc::from("class"),
            PropertyValue::String(Arc::from("motorway")),
        );
        props.insert(
            Arc::from("$type"),
            PropertyValue::String(Arc::from("LineString")),
        );
        let rule = styler.get_style_for("road", &props).unwrap();
        assert_eq!(rule.style_type, StyleType::Line);
    }

    #[test]
    fn bright_building_has_minzoom() {
        let styler = Styler::new(ThemeId::Bright, Schema::Mapscii);
        let props = HashMap::new();
        let rule = styler.get_style_for("building", &props).unwrap();
        assert_eq!(rule.min_zoom, Some(14.5));
    }

    #[test]
    fn bright_housenum_label() {
        let styler = Styler::new(ThemeId::Bright, Schema::Mapscii);
        let props = HashMap::new();
        let rule = styler.get_style_for("housenum_label", &props).unwrap();
        assert_eq!(rule.style_type, StyleType::Symbol);
    }

    // --- Cross-preset tests ---

    #[test]
    fn both_presets_have_background_color() {
        let dark = Styler::new(ThemeId::Dark, Schema::Mapscii);
        let bright = Styler::new(ThemeId::Bright, Schema::Mapscii);
        assert!(dark.background_color.is_some());
        assert!(bright.background_color.is_some());
    }

    #[test]
    fn unknown_layer_returns_none_both_presets() {
        let dark = Styler::new(ThemeId::Dark, Schema::Mapscii);
        let bright = Styler::new(ThemeId::Bright, Schema::Mapscii);
        let props = HashMap::new();
        assert!(dark.get_style_for("nonexistent", &props).is_none());
        assert!(bright.get_style_for("nonexistent", &props).is_none());
    }

    #[test]
    fn all_draw_order_layers_have_rules() {
        // Both themes share the same rule shape (single source of truth
        // in `schema/mapscii.rs`); the only difference is `ColorPalette`.
        let layers = vec![
            "landuse",
            "landuse_overlay",
            "water",
            "waterway",
            "marine_label",
            "aeroway",
            "building",
            "road",
            "admin",
            "country_label",
            "water_label",
            "place_label",
            "rail_station_label",
            "airport_label",
            "poi_label",
            "road_label",
            "housenum_label",
        ];

        for theme in [ThemeId::Dark, ThemeId::Bright] {
            let styler = Styler::new(theme, Schema::Mapscii);
            let name = theme.name();
            for layer in &layers {
                assert!(
                    styler.rules_by_layer.contains_key(*layer),
                    "Preset {:?} missing rules for layer '{}'",
                    name,
                    layer
                );
            }
        }
    }

    #[test]
    fn both_themes_have_identical_layer_set_and_rule_count() {
        // Structural guard: schema/theme orthogonality means every rule
        // exists in both themes. If this assertion fires, someone added a
        // theme-conditional rule path — see `docs/design.md`.
        let dark = Styler::new(ThemeId::Dark, Schema::Mapscii);
        let bright = Styler::new(ThemeId::Bright, Schema::Mapscii);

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
        colors.set("background", 100);
        colors.set("water", 101);
        for theme in [ThemeId::Dark, ThemeId::Bright] {
            for schema in [Schema::Mapscii, Schema::OpenMapTiles] {
                let styler = Styler::with_colors(theme, &colors, schema);
                assert_eq!(styler.background_color, Some(100));
                assert_eq!(styler.rules_by_layer["water"][0].color, 101);
                assert_eq!(
                    styler.rules_by_layer["building"][0].color,
                    theme.palette().building
                );
            }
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
    fn mapscii_labels_keep_rank_only_order() {
        let styler = Styler::new(ThemeId::Dark, Schema::Mapscii);
        assert!(
            styler
                .rules_by_layer
                .values()
                .flatten()
                .all(|r| r.label_priority == 0)
        );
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

    #[test]
    fn mapscii_layers_unstyled_under_openmaptiles() {
        let styler = Styler::new(ThemeId::Dark, Schema::OpenMapTiles);
        assert!(styler.get_style_for("road", &HashMap::new()).is_none());
    }
}
