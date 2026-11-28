//! OpenMapTiles schema rules (OpenFreeMap), theme-agnostic.
//!
//! Mirrors the look of [`super::mapscii`] on OpenMapTiles layer and
//! class names: each rule below reuses the palette slot of the mapscii
//! rule it replaces, so both sources read the same in either theme.
//! Layers mapscii never drew (`landcover` grass / farmland,
//! `mountain_peak`, …) stay unstyled.
//!
//! Within a layer the first matching rule wins, so tunnels come before
//! the generic road classes.

use crate::theme::ColorPalette;

use super::super::filter::Filter;
use super::super::{StyleRule, StyleType};
use crate::map::tile::PropertyValue as PV;

fn s(v: &str) -> PV {
    PV::String(std::sync::Arc::from(v))
}

fn n(v: f64) -> PV {
    PV::Number(v)
}

fn strs(vs: &[&str]) -> Vec<PV> {
    vs.iter().map(|v| s(v)).collect()
}

fn rule(
    layer: &str,
    style_type: StyleType,
    color: u8,
    filter: Filter,
    min_zoom: Option<f64>,
) -> StyleRule {
    StyleRule {
        source_layer: layer.into(),
        style_type,
        color,
        filter,
        min_zoom,
        max_zoom: None,
    }
}

fn line() -> Filter {
    Filter::Eq("$type".into(), s("LineString"))
}

fn point() -> Filter {
    Filter::Eq("$type".into(), s("Point"))
}

fn class_in(vs: &[&str]) -> Filter {
    Filter::In("class".into(), strs(vs))
}

const MARINE: &[&str] = &["ocean", "sea", "bay", "strait"];

pub fn rules(p: &ColorPalette) -> Vec<StyleRule> {
    use StyleType::{Fill, Line, Symbol};

    let non_maritime = || Filter::NotEq("maritime".into(), n(1.0));
    let maritime = || Filter::Eq("maritime".into(), n(1.0));
    let tunnel = || Filter::Eq("brunnel".into(), s("tunnel"));
    let road = |filter: Filter| Filter::All(vec![line(), filter]);

    vec![
        // park (national parks, nature reserves)
        rule("park", Fill, p.landuse_overlay, Filter::Always, None),
        // landcover / landuse
        rule(
            "landcover",
            Fill,
            p.landuse_park,
            Filter::Eq("subclass".into(), s("park")),
            None,
        ),
        rule(
            "landcover",
            Line,
            p.landuse_wood,
            Filter::Eq("class".into(), s("wood")),
            None,
        ),
        rule(
            "landuse",
            Line,
            p.landuse_cemetery,
            class_in(&["cemetery"]),
            None,
        ),
        rule(
            "landuse",
            Line,
            p.landuse_hospital,
            class_in(&["hospital"]),
            None,
        ),
        rule(
            "landuse",
            Line,
            p.landuse_school,
            class_in(&["school"]),
            None,
        ),
        // water
        rule(
            "waterway",
            Line,
            p.waterway,
            class_in(&["stream", "canal"]),
            None,
        ),
        rule("waterway", Line, p.waterway_deep, Filter::Always, None),
        rule("water", Fill, p.water, Filter::Always, None),
        // aeroway
        rule(
            "aeroway",
            Fill,
            p.aeroway,
            Filter::Eq("$type".into(), s("Polygon")),
            Some(11.0),
        ),
        rule(
            "aeroway",
            Line,
            p.aeroway,
            Filter::All(vec![line(), class_in(&["runway", "taxiway"])]),
            Some(11.0),
        ),
        // building
        rule("building", Line, p.building, Filter::Always, Some(14.5)),
        // transportation: tunnels
        rule(
            "transportation",
            Line,
            p.tunnel_motorway,
            road(Filter::All(vec![tunnel(), class_in(&["motorway"])])),
            None,
        ),
        rule(
            "transportation",
            Line,
            p.tunnel_link,
            road(Filter::All(vec![
                tunnel(),
                class_in(&["trunk", "primary", "secondary", "tertiary"]),
            ])),
            None,
        ),
        // transportation: everything else (bridges share the
        // at-grade colours, as in the mapscii rules)
        rule(
            "transportation",
            Line,
            p.road_motorway,
            road(Filter::All(vec![
                class_in(&["motorway"]),
                Filter::Eq("ramp".into(), n(1.0)),
            ])),
            Some(12.0),
        ),
        rule(
            "transportation",
            Line,
            p.road_motorway,
            road(class_in(&["motorway"])),
            Some(5.0),
        ),
        rule(
            "transportation",
            Line,
            p.road_trunk_primary,
            road(class_in(&["trunk", "primary", "secondary", "tertiary"])),
            None,
        ),
        rule(
            "transportation",
            Line,
            p.road_street,
            road(class_in(&["minor", "service", "track"])),
            None,
        ),
        rule(
            "transportation",
            Line,
            p.road_path_pedestrian,
            road(class_in(&["path"])),
            // OSM now maps most sidewalks as separate footways; drawn
            // any earlier they bury the street grid of dense cities.
            Some(16.0),
        ),
        rule(
            "transportation",
            Line,
            p.road_rail,
            road(class_in(&["rail", "transit"])),
            None,
        ),
        // boundary
        rule(
            "boundary",
            Line,
            p.admin_level_4,
            Filter::All(vec![
                Filter::Eq("admin_level".into(), n(4.0)),
                non_maritime(),
            ]),
            // OpenMapTiles ships state lines from z2; mapscii's world
            // view didn't show them.
            Some(4.0),
        ),
        rule(
            "boundary",
            Line,
            p.admin_level_3,
            Filter::All(vec![
                Filter::Eq("admin_level".into(), n(3.0)),
                non_maritime(),
            ]),
            Some(4.0),
        ),
        rule(
            "boundary",
            Line,
            p.admin_disputed,
            Filter::All(vec![
                Filter::Eq("admin_level".into(), n(2.0)),
                Filter::Eq("disputed".into(), n(1.0)),
                non_maritime(),
            ]),
            None,
        ),
        rule(
            "boundary",
            Line,
            p.admin_level_2,
            Filter::All(vec![
                Filter::Eq("admin_level".into(), n(2.0)),
                non_maritime(),
            ]),
            None,
        ),
        rule(
            "boundary",
            Line,
            p.admin_maritime_2,
            Filter::All(vec![Filter::Eq("admin_level".into(), n(2.0)), maritime()]),
            None,
        ),
        rule(
            "boundary",
            Line,
            p.admin_maritime_3,
            Filter::All(vec![
                Filter::In("admin_level".into(), vec![n(3.0), n(4.0)]),
                maritime(),
            ]),
            None,
        ),
        // water names
        rule("water_name", Symbol, p.marine_label, class_in(MARINE), None),
        rule("water_name", Symbol, p.water_label, point(), None),
        // place
        rule("place", Symbol, p.accent, class_in(&["country"]), None),
        rule("place", Symbol, p.place_city, class_in(&["city"]), None),
        rule("place", Symbol, p.place_town, class_in(&["town"]), None),
        rule(
            "place",
            Symbol,
            p.place_village,
            class_in(&["village"]),
            None,
        ),
        rule(
            "place",
            Symbol,
            p.place_other,
            class_in(&["hamlet", "suburb", "island", "islet"]),
            None,
        ),
        rule(
            "place",
            Symbol,
            p.place_other,
            class_in(&["quarter", "neighbourhood"]),
            Some(14.0),
        ),
        // airports
        rule(
            "aerodrome_label",
            Symbol,
            p.airport_label,
            point(),
            Some(11.0),
        ),
        // poi: stations first, then the rest gated by in-tile rank
        // (1 = most important in its grid cell)
        rule(
            "poi",
            Symbol,
            p.rail_station_label,
            Filter::All(vec![
                class_in(&["railway"]),
                Filter::In("subclass".into(), strs(&["station", "halt", "subway"])),
            ]),
            None,
        ),
        rule(
            "poi",
            Symbol,
            p.poi_label_1,
            Filter::Eq("rank".into(), n(1.0)),
            Some(14.0),
        ),
        rule(
            "poi",
            Symbol,
            p.poi_label_2,
            Filter::Lte("rank".into(), 3.0),
            Some(15.0),
        ),
        rule(
            "poi",
            Symbol,
            p.poi_label_3,
            Filter::Lte("rank".into(), 10.0),
            Some(16.0),
        ),
        rule("poi", Symbol, p.poi_label_4, Filter::Always, Some(17.0)),
        // road names
        rule(
            "transportation_name",
            Symbol,
            p.road_label,
            Filter::NotIn("class".into(), strs(&["ferry", "path"])),
            Some(15.5),
        ),
        rule(
            "housenumber",
            Symbol,
            p.housenum_label,
            Filter::Always,
            Some(16.5),
        ),
    ]
}

/// Layer paint order: fills and lines first, labels last. Below z2
/// only the world-scale layers are drawn.
pub fn draw_order(zoom: f64) -> &'static [&'static str] {
    if zoom < 2.0 {
        &["boundary", "water", "place", "water_name"]
    } else {
        &[
            "landcover",
            "landuse",
            "park",
            "water",
            "waterway",
            "aeroway",
            "building",
            "transportation",
            "boundary",
            "water_name",
            "place",
            "aerodrome_label",
            "poi",
            "transportation_name",
            "housenumber",
        ]
    }
}
