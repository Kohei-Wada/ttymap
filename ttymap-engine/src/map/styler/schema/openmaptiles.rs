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
        label_priority: 0,
    }
}

fn label(
    layer: &str,
    color: u8,
    filter: Filter,
    min_zoom: Option<f64>,
    label_priority: u8,
) -> StyleRule {
    StyleRule {
        label_priority,
        ..rule(layer, StyleType::Symbol, color, filter, min_zoom)
    }
}

// Label placement order. OpenMapTiles `rank` restarts per layer (and
// per grid cell in `poi`), so it only orders labels within one class.
const COUNTRY: u8 = 0;
const CITY: u8 = 1;
const TOWN: u8 = 2;
const STATION: u8 = 3;
const LOCALITY: u8 = 4;
const AIRPORT: u8 = 5;
const WATER: u8 = 6;
const STATION_EXIT: u8 = 7;
const POI: u8 = 8;
const ROAD: u8 = 9;
const HOUSENUMBER: u8 = 10;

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
    use StyleType::{Fill, Line};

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
        label("water_name", p.marine_label, class_in(MARINE), None, WATER),
        label("water_name", p.water_label, point(), None, WATER),
        // place
        label("place", p.accent, class_in(&["country"]), None, COUNTRY),
        label("place", p.place_city, class_in(&["city"]), None, CITY),
        label("place", p.place_town, class_in(&["town"]), None, TOWN),
        label("place", p.place_village, class_in(&["village"]), None, TOWN),
        label(
            "place",
            p.place_other,
            class_in(&["hamlet", "suburb", "island", "islet"]),
            None,
            LOCALITY,
        ),
        label(
            "place",
            p.place_other,
            class_in(&["quarter", "neighbourhood"]),
            Some(14.0),
            LOCALITY,
        ),
        // airports
        label(
            "aerodrome_label",
            p.airport_label,
            point(),
            Some(11.0),
            AIRPORT,
        ),
        // poi: stations and their exits (mapscii's rail_station_label),
        // then the rest gated by in-tile rank (1 = most important in
        // its grid cell)
        label(
            "poi",
            p.rail_station_label,
            Filter::All(vec![
                class_in(&["railway"]),
                Filter::In(
                    "subclass".into(),
                    strs(&["station", "halt", "subway", "tram_stop"]),
                ),
            ]),
            None,
            STATION,
        ),
        label(
            "poi",
            p.rail_station_label,
            Filter::All(vec![
                class_in(&["entrance"]),
                Filter::In(
                    "subclass".into(),
                    strs(&["subway_entrance", "train_station_entrance"]),
                ),
            ]),
            None,
            STATION_EXIT,
        ),
        label(
            "poi",
            p.poi_label_1,
            Filter::Eq("rank".into(), n(1.0)),
            Some(14.0),
            POI,
        ),
        label(
            "poi",
            p.poi_label_2,
            Filter::Lte("rank".into(), 3.0),
            Some(15.0),
            POI,
        ),
        label(
            "poi",
            p.poi_label_3,
            Filter::Lte("rank".into(), 10.0),
            Some(16.0),
            POI,
        ),
        label("poi", p.poi_label_4, Filter::Always, Some(17.0), POI),
        // road names
        label(
            "transportation_name",
            p.road_label,
            Filter::NotIn("class".into(), strs(&["ferry", "path"])),
            Some(15.5),
            ROAD,
        ),
        label(
            "housenumber",
            p.housenum_label,
            Filter::Always,
            Some(16.5),
            HOUSENUMBER,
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
