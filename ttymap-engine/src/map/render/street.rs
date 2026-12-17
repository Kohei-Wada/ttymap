//! The street a house number is on, guessed. OpenMapTiles' house
//! numbers carry only the number (#758), so the guess is the nearest
//! named road in the same tile. Not in Japan, where an address names
//! its town and block, not a street.

use rstar::AABB;

use crate::geo::LonLat;

use crate::map::tile::decode::{Feature, TileLayer};
use crate::map::tile::property::{PropertyValue, extract_label};

/// How far from a number, as a share of its tile's width, a road may
/// be to name it.
const REACH: f64 = 1.0 / 32.0;

/// The name in `language` of the road in `roads` (a tile's
/// `transportation_name` layer) nearest to `at`, a point in the tile
/// as a share of its width, within `REACH`.
pub fn nearest(roads: &TileLayer, at: [f64; 2], language: &str) -> Option<String> {
    let e = f64::from(roads.extent);
    let (x, y, r) = (at[0] * e, at[1] * e, REACH * e);
    roads
        .tree
        .locate_in_envelope_intersecting(AABB::from_corners([x - r, y - r], [x + r, y + r]))
        .filter(|f| !matches!(class(f), "rail" | "transit" | "ferry"))
        .map(|f| (distance(f, x, y), f))
        .filter(|(d, _)| *d <= r)
        .filter_map(|(d, f)| Some((d, extract_label(&f.properties, language)?)))
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, name)| name)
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
    match f.properties.get("class") {
        Some(PropertyValue::String(s)) => s,
        _ => "",
    }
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
    use std::collections::HashMap;
    use std::sync::Arc;

    use rstar::RTree;

    use super::*;
    use crate::map::tile::decode::TilePoint;

    fn road(name: &str, class: &str, line: &[(i32, i32)]) -> Feature {
        let points: Vec<TilePoint> = line.iter().map(|&(x, y)| TilePoint { x, y }).collect();
        let xs = || points.iter().map(|p| f64::from(p.x));
        let ys = || points.iter().map(|p| f64::from(p.y));
        let mut props = HashMap::new();
        props.insert(Arc::from("class"), PropertyValue::String(Arc::from(class)));
        if !name.is_empty() {
            props.insert(Arc::from("name"), PropertyValue::String(Arc::from(name)));
        }
        Feature {
            layer_name: Arc::from("transportation_name"),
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
