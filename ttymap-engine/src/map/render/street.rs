//! The street a house number is on, guessed, and the street at a
//! frame's center. OpenMapTiles' house numbers carry only the number
//! (#758), so a number's street is the nearest named road. Not in
//! Japan, where an address names its town and block, not a street.

use rstar::AABB;
use serde::{Deserialize, Serialize};

use crate::geo::LonLat;

use crate::map::tile::decode::{DecodedTile, Feature, TileLayer};
use crate::map::tile::property::{PropertyValue, extract_label};

/// How far from a point, as a share of its tile's width, a road may
/// be to name it.
const REACH: f64 = 1.0 / 32.0;
/// How far from the center a house number may be to be its number.
const NUMBER_REACH: f64 = 1.0 / 64.0;
/// How much farther than the nearest, as a share of a tile's width,
/// the street given last may be and still be given.
const HOLD: f64 = 1.0 / 256.0;
/// House numbers, nearest first, checked for one on the street.
const NUMBER_CHECKS: usize = 6;

/// The street at a frame's center, and the house number near it when
/// that number's own nearest street is this one.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Street {
    pub name: String,
    pub number: Option<String>,
}

/// A tile about the center, at the finest zoom, and the corner it
/// starts at in tiles of that zoom, next to the center's tile across
/// the antimeridian too.
pub struct Around<'a> {
    pub origin: [f64; 2],
    pub tile: &'a DecodedTile,
}

/// The name in `language` of the road in `roads` (a tile's
/// `transportation_name` layer) nearest to `at`, a point in the tile
/// as a share of its width, within `REACH`.
pub fn nearest(roads: &TileLayer, at: [f64; 2], language: &str) -> Option<String> {
    labelled(roads, at, language, false)
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, name, _)| name)
}

/// The street at `at`, a point in tiles of the zoom of `tiles`, which
/// is `ll`: the nearest road within `REACH` with a name, or with only a
/// `ref` such as "A 100"; of paths only pedestrian streets, and nothing
/// indoors, so a station's platforms are not streets. `last`, the street given before, is kept
/// while it is about as near. A named street's number is the nearest
/// house number within `NUMBER_REACH` whose own nearest street it is;
/// none in Japan.
pub fn at(
    tiles: &[Around],
    at: [f64; 2],
    ll: LonLat,
    language: &str,
    last: Option<&str>,
) -> Option<Street> {
    let found = roads(tiles, at, language);
    let best = found.iter().min_by(|a, b| a.0.total_cmp(&b.0))?;
    let (_, name, named) = last
        .and_then(|l| found.iter().find(|(d, n, _)| n == l && *d <= best.0 + HOLD))
        .unwrap_or(best);
    let number = if *named && !in_japan(ll) {
        number(tiles, at, name, language)
    } else {
        None
    };
    Some(Street {
        name: name.clone(),
        number,
    })
}

/// Each street within `REACH` of `at`, and its distance in tile widths,
/// the nearest of each label once.
fn roads(tiles: &[Around], at: [f64; 2], language: &str) -> Vec<(f64, String, bool)> {
    let mut found: Vec<(f64, String, bool)> = Vec::new();
    for t in tiles {
        let Some(layer) = t.tile.layers.get("transportation_name") else {
            continue;
        };
        let local = [at[0] - t.origin[0], at[1] - t.origin[1]];
        if local.iter().any(|v| !(-REACH..=1.0 + REACH).contains(v)) {
            continue;
        }
        for (d, name, named) in labelled(layer, local, language, true) {
            match found.iter_mut().find(|(_, n, _)| *n == name) {
                Some(f) => f.0 = f.0.min(d),
                None => found.push((d, name, named)),
            }
        }
    }
    found
}

/// The nearest house number to `at` within `NUMBER_REACH` whose own
/// nearest named road is `street`.
fn number(tiles: &[Around], at: [f64; 2], street: &str, language: &str) -> Option<String> {
    let mut numbers: Vec<(f64, [f64; 2], String)> = Vec::new();
    for t in tiles {
        let Some(layer) = t.tile.layers.get("housenumber") else {
            continue;
        };
        let e = f64::from(layer.extent);
        let (x, y, r) = (
            (at[0] - t.origin[0]) * e,
            (at[1] - t.origin[1]) * e,
            NUMBER_REACH * e,
        );
        for f in layer
            .tree
            .locate_in_envelope_intersecting(AABB::from_corners([x - r, y - r], [x + r, y + r]))
        {
            let Some(PropertyValue::String(n)) = f.properties.get("housenumber") else {
                continue;
            };
            for p in f.points.iter().filter_map(|l| l.first()) {
                let (px, py) = (f64::from(p.x), f64::from(p.y));
                let d = (px - x).hypot(py - y) / e;
                let q = [t.origin[0] + px / e, t.origin[1] + py / e];
                // Tiles repeat the numbers past their edges.
                if d <= NUMBER_REACH && !numbers.iter().any(|(_, _, m)| **m == **n) {
                    numbers.push((d, q, n.to_string()));
                }
            }
        }
    }
    numbers.sort_by(|a, b| a.0.total_cmp(&b.0));
    numbers
        .into_iter()
        .take(NUMBER_CHECKS)
        .find(|(_, q, _)| {
            roads(tiles, *q, language)
                .into_iter()
                .min_by(|a, b| a.0.total_cmp(&b.0))
                .is_some_and(|(_, own, _)| own == street)
        })
        .map(|(_, _, n)| n)
}

/// The roads in `roads` within `REACH` of `at`, as a share of the
/// tile's width, each with its distance in tile widths, its label and
/// whether that is a name rather than a `ref`; railways, ferries and
/// roads without a label left out. Only `streets` are taken by their
/// `ref`, and they leave out paths but pedestrian streets, and roads
/// indoors.
fn labelled<'a>(
    roads: &'a TileLayer,
    at: [f64; 2],
    language: &'a str,
    streets: bool,
) -> impl Iterator<Item = (f64, String, bool)> + 'a {
    let e = f64::from(roads.extent);
    let (x, y, r) = (at[0] * e, at[1] * e, REACH * e);
    roads
        .tree
        .locate_in_envelope_intersecting(AABB::from_corners([x - r, y - r], [x + r, y + r]))
        .filter(|f| !matches!(class(f), "rail" | "transit" | "ferry"))
        .filter(move |f| !streets || is_street(f))
        .map(move |f| (distance(f, x, y), f))
        .filter(move |(d, _)| *d <= r)
        .filter_map(move |(d, f)| {
            let (label, named) = match extract_label(&f.properties, language) {
                Some(name) => (name, true),
                None if streets => match f.properties.get("ref") {
                    Some(PropertyValue::String(r)) if !r.is_empty() => (r.to_string(), false),
                    _ => return None,
                },
                None => return None,
            };
            Some((d / e, label, named))
        })
}

/// Whether `ll` is in Japan, roughly: its box less Korea, China,
/// Russia and the Kurils.
pub fn in_japan(ll: LonLat) -> bool {
    let LonLat { lon, lat } = ll;
    (122.9..=154.0).contains(&lon)
        && (20.0..=45.6).contains(&lat)
        && !(lon < 127.5 && lat > 30.0)
        && !(lon < 129.15 && lat > 33.9)
        && !(lon < 131.0 && lat > 34.75)
        && !(lon < 139.3 && lat > 39.0)
        && !(lon > 145.4 && lat > 43.55)
}

fn class(f: &Feature) -> &str {
    tag(f, "class")
}

fn tag<'a>(f: &'a Feature, key: &str) -> &'a str {
    match f.properties.get(key) {
        Some(PropertyValue::String(s)) => s,
        _ => "",
    }
}

fn is_street(f: &Feature) -> bool {
    let indoor = match f.properties.get("indoor") {
        Some(PropertyValue::Number(n)) => *n != 0.0,
        Some(PropertyValue::Bool(b)) => *b,
        _ => false,
    };
    !indoor && (class(f) != "path" || tag(f, "subclass") == "pedestrian")
}

/// Tile units from `(x, y)` to the nearest point of `f`'s lines.
fn distance(f: &Feature, x: f64, y: f64) -> f64 {
    let mut best = f64::INFINITY;
    for line in f.points.iter() {
        let p = |i: usize| (f64::from(line[i].x), f64::from(line[i].y));
        for i in 0..line.len() {
            let (ax, ay) = p(i);
            let (bx, by) = if i + 1 < line.len() {
                p(i + 1)
            } else {
                (ax, ay)
            };
            let (dx, dy) = (bx - ax, by - ay);
            let len = dx * dx + dy * dy;
            let t = if len > 0.0 {
                (((x - ax) * dx + (y - ay) * dy) / len).clamp(0.0, 1.0)
            } else {
                0.0
            };
            best = best.min((x - ax - t * dx).hypot(y - ay - t * dy));
        }
    }
    best
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use rstar::RTree;

    use super::*;
    use crate::map::tile::Props;
    use crate::map::tile::decode::TilePoint;

    fn road(name: &str, class: &str, line: &[(i16, i16)]) -> Feature {
        feature(
            "transportation_name",
            &[("class", class), ("name", name)],
            line,
        )
    }

    fn feature(layer: &str, tags: &[(&str, &str)], line: &[(i16, i16)]) -> Feature {
        let points: Vec<TilePoint> = line.iter().map(|&(x, y)| TilePoint { x, y }).collect();
        let xs = || points.iter().map(|p| f64::from(p.x));
        let ys = || points.iter().map(|p| f64::from(p.y));
        let mut props = Props::new();
        for &(k, v) in tags.iter().filter(|(_, v)| !v.is_empty()) {
            props.insert(Arc::from(k), PropertyValue::String(Arc::from(v)));
        }
        Feature {
            layer_name: Arc::from(layer),
            properties: Arc::new(props),
            min_x: xs().fold(f64::INFINITY, f64::min),
            max_x: xs().fold(f64::NEG_INFINITY, f64::max),
            min_y: ys().fold(f64::INFINITY, f64::min),
            max_y: ys().fold(f64::NEG_INFINITY, f64::max),
            points: Arc::new(vec![points]),
        }
    }

    fn layer(roads: Vec<Feature>) -> TileLayer {
        TileLayer {
            extent: 4096,
            tree: RTree::bulk_load(roads),
        }
    }

    #[test]
    fn a_number_takes_the_nearest_named_road_but_not_a_railway_or_a_nameless_one() {
        let roads = layer(vec![
            road("Pennsylvania Avenue", "primary", &[(0, 1000), (4096, 1000)]),
            road("H Street", "secondary", &[(0, 1100), (4096, 1100)]),
            road("Red Line", "transit", &[(0, 1030), (4096, 1030)]),
            road("", "primary", &[(0, 1020), (4096, 1020)]),
            road("17th Street", "minor", &[(1500, 0), (1500, 4096)]),
        ]);
        let at = |x: i32, y: i32| [f64::from(x) / 4096.0, f64::from(y) / 4096.0];
        assert_eq!(
            nearest(&roads, at(2000, 1040), "en").as_deref(),
            Some("Pennsylvania Avenue")
        );
        assert_eq!(
            nearest(&roads, at(2000, 1060), "en").as_deref(),
            Some("H Street")
        );
        assert_eq!(
            nearest(&roads, at(1520, 1050), "en").as_deref(),
            Some("17th Street")
        );
        // Farther than REACH (128 units) from every road: no guess.
        assert_eq!(nearest(&roads, at(3000, 3000), "en"), None);
    }

    fn tile(roads: Vec<Feature>, numbers: Vec<Feature>) -> DecodedTile {
        let mut t = DecodedTile::empty();
        t.layers.insert("transportation_name".into(), layer(roads));
        t.layers.insert("housenumber".into(), layer(numbers));
        t
    }

    fn number(n: &str, x: i16, y: i16) -> Feature {
        feature("housenumber", &[("housenumber", n)], &[(x, y)])
    }

    /// The street at `(x, y)` in units of 4096 a tile of `tiles`, laid
    /// out from the left, at Berlin.
    fn street_at(tiles: &[&DecodedTile], x: f64, y: f64, last: Option<&str>) -> Option<Street> {
        street_in(tiles, x, y, BERLIN, last)
    }

    fn street_in(
        tiles: &[&DecodedTile],
        x: f64,
        y: f64,
        ll: LonLat,
        last: Option<&str>,
    ) -> Option<Street> {
        let around: Vec<Around> = tiles
            .iter()
            .enumerate()
            .map(|(i, tile)| Around {
                origin: [i as f64, 0.0],
                tile,
            })
            .collect();
        at(&around, [x / 4096.0, y / 4096.0], ll, "en", last)
    }

    const BERLIN: LonLat = LonLat {
        lon: 13.39,
        lat: 52.517,
    };

    fn named(name: &str, number: Option<&str>) -> Option<Street> {
        Some(Street {
            name: name.into(),
            number: number.map(Into::into),
        })
    }

    #[test]
    fn the_street_is_the_nearest_road_with_the_nearest_number_on_it() {
        let t = tile(
            vec![
                road("Unter den Linden", "primary", &[(0, 2000), (4096, 2000)]),
                road("Friedrichstraße", "secondary", &[(2400, 0), (2400, 4096)]),
            ],
            vec![number("77", 2010, 1960), number("12", 2100, 2060)],
        );
        assert_eq!(
            street_at(&[&t], 2000.0, 2010.0, None),
            named("Unter den Linden", Some("77"))
        );
        assert_eq!(
            street_at(&[&t], 2100.0, 2040.0, None),
            named("Unter den Linden", Some("12"))
        );
        assert_eq!(
            street_at(&[&t], 2390.0, 1900.0, None),
            named("Friedrichstraße", None)
        );
    }

    #[test]
    fn a_number_nearer_another_street_is_left_out() {
        let t = tile(
            vec![
                road("Unter den Linden", "primary", &[(0, 2000), (4096, 2000)]),
                road("Friedrichstraße", "secondary", &[(2100, 0), (2100, 4096)]),
            ],
            // 77 is on Friedrichstraße, 4 units off it; 5 is farther, on the Linden.
            vec![number("77", 2096, 2010), number("5", 2040, 2040)],
        );
        assert_eq!(
            street_at(&[&t], 2060.0, 2004.0, None),
            named("Unter den Linden", Some("5"))
        );
    }

    #[test]
    fn a_street_just_past_the_tile_edge_is_found_in_the_next_tile() {
        let west = tile(vec![], vec![]);
        let east = tile(
            vec![road("Wilhelmstraße", "minor", &[(20, 0), (20, 4096)])],
            vec![number("49", 30, 2000)],
        );
        assert_eq!(
            street_at(&[&west, &east], 4090.0, 2000.0, None),
            named("Wilhelmstraße", Some("49"))
        );
    }

    #[test]
    fn the_last_street_holds_until_another_is_clearly_nearer() {
        let t = tile(
            vec![
                road("Unter den Linden", "primary", &[(0, 2000), (4096, 2000)]),
                road("Friedrichstraße", "secondary", &[(2100, 0), (2100, 4096)]),
            ],
            vec![],
        );
        let at = |x, last| street_at(&[&t], x, 2040.0, last).map(|s| s.name);
        assert_eq!(at(2070.0, None).as_deref(), Some("Friedrichstraße"));
        assert_eq!(
            at(2070.0, Some("Unter den Linden")).as_deref(),
            Some("Unter den Linden")
        );
        assert_eq!(
            at(2090.0, Some("Unter den Linden")).as_deref(),
            Some("Friedrichstraße")
        );
    }

    #[test]
    fn in_japan_the_street_has_no_number() {
        let t = tile(
            vec![road("Yasukuni-dori", "primary", &[(0, 2000), (4096, 2000)])],
            vec![number("3", 2000, 2010)],
        );
        let shinjuku = LonLat {
            lon: 139.70,
            lat: 35.69,
        };
        assert_eq!(
            street_in(&[&t], 2000.0, 2000.0, shinjuku, None),
            named("Yasukuni-dori", None)
        );
    }

    #[test]
    fn a_road_with_only_a_ref_goes_by_it_without_a_number() {
        let t = tile(
            vec![feature(
                "transportation_name",
                &[("class", "motorway"), ("ref", "A 100")],
                &[(0, 2000), (4096, 2000)],
            )],
            vec![number("1", 2000, 2010)],
        );
        assert_eq!(street_at(&[&t], 2000.0, 2000.0, None), named("A 100", None));
    }

    #[test]
    fn a_platform_or_a_footway_is_no_street_but_a_pedestrian_street_is() {
        let path = |name: &str, subclass: &str, indoor: bool, y: i16| {
            let mut f = feature(
                "transportation_name",
                &[("class", "path"), ("subclass", subclass), ("name", name)],
                &[(0, y), (4096, y)],
            );
            if indoor {
                let mut props = (*f.properties).clone();
                props.insert(Arc::from("indoor"), PropertyValue::Number(1.0));
                f.properties = Arc::new(props);
            }
            f
        };
        let t = tile(
            vec![
                road("Yaesu-dori", "secondary", &[(0, 2100), (4096, 2100)]),
                path("JR東京駅;5番線", "footway", false, 2000),
                path("Sobu Line Platform 1", "footway", true, 2010),
                path("The Shambles", "pedestrian", false, 3000),
            ],
            vec![],
        );
        assert_eq!(
            street_at(&[&t], 2000.0, 2005.0, None),
            named("Yaesu-dori", None)
        );
        assert_eq!(
            street_at(&[&t], 2000.0, 3000.0, None),
            named("The Shambles", None)
        );
    }

    #[test]
    fn nothing_near_gives_no_street() {
        let t = tile(
            vec![
                road("Unter den Linden", "primary", &[(0, 2000), (4096, 2000)]),
                road("", "minor", &[(0, 3000), (4096, 3000)]),
                road("U6", "transit", &[(0, 3500), (4096, 3500)]),
            ],
            vec![number("8", 2000, 3000)],
        );
        assert_eq!(street_at(&[&t], 2000.0, 3000.0, None), None);
        assert_eq!(street_at(&[&t], 2000.0, 3500.0, None), None);
        assert_eq!(street_at(&[], 2000.0, 2000.0, None), None);
    }

    #[test]
    fn japan_is_told_from_its_neighbours() {
        let at = |lon, lat| in_japan(LonLat { lon, lat });
        for (lon, lat) in [
            (139.767, 35.681), // Tokyo
            (129.3, 34.4),     // Tsushima
            (128.8, 32.7),     // Goto
            (123.0, 24.45),    // Yonaguni
            (141.68, 45.41),   // Wakkanai
            (145.58, 43.33),   // Nemuro
            (138.4, 38.0),     // Sado
        ] {
            assert!(at(lon, lat), "{lon}, {lat}");
        }
        for (lon, lat) in [
            (126.98, 37.57), // Seoul
            (129.04, 35.1),  // Busan
            (126.53, 33.5),  // Jeju
            (128.6, 34.85),  // Geoje
            (130.9, 37.5),   // Ulleungdo
            (131.9, 43.12),  // Vladivostok
            (147.0, 44.9),   // Iturup
            (121.5, 25.03),  // Taipei
            (142.7, 46.95),  // Yuzhno-Sakhalinsk
        ] {
            assert!(!at(lon, lat), "{lon}, {lat}");
        }
    }
}
