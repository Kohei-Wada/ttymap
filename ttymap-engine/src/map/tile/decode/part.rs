//! A coarser tile's part, cut out and scaled up to stand in for one of
//! its descendants until that tile comes.

use std::collections::HashMap;
use std::sync::Arc;

use rstar::{AABB, RTree};

use super::{DecodedTile, Feature, TileLayer, TilePoint, calculate_bounds};
use crate::map::styler::StyleMemo;
use crate::map::tile::PropertyValue;

impl DecodedTile {
    /// The part of this tile that its descendant `depth` zooms down, at
    /// `(dx, dy)` among that zoom's tiles inside it, covers: its lines
    /// and areas cut at that tile's edges, in that tile's coordinates.
    /// Without buildings and points, which come only with the real tile.
    pub fn part(&self, depth: u32, (dx, dy): (u32, u32)) -> DecodedTile {
        let mut layers = HashMap::new();
        for (name, layer) in &self.layers {
            if name == "building" {
                continue;
            }
            let e = f64::from(layer.extent);
            let n = f64::from(1u32 << depth);
            let (ox, oy) = (f64::from(dx) * e, f64::from(dy) * e);
            let area = AABB::from_corners([ox / n, oy / n], [(ox + e) / n, (oy + e) / n]);
            let to = |p: &TilePoint| (f64::from(p.x) * n - ox, f64::from(p.y) * n - oy);
            let mut feats = Vec::new();
            for f in layer.tree.locate_in_envelope_intersecting(area) {
                let rings: Vec<Vec<TilePoint>> = match kind(f) {
                    "Polygon" => f
                        .points
                        .iter()
                        .filter_map(|r| clip_ring(r.iter().map(to), e))
                        .collect(),
                    "LineString" => f
                        .points
                        .iter()
                        .flat_map(|r| clip_line(r.iter().map(to), e))
                        .collect(),
                    _ => continue,
                };
                if rings.is_empty() {
                    continue;
                }
                let (min_x, max_x, min_y, max_y) = calculate_bounds(&rings);
                feats.push(Feature {
                    layer_name: f.layer_name.clone(),
                    properties: f.properties.clone(),
                    points: Arc::new(rings),
                    min_x,
                    max_x,
                    min_y,
                    max_y,
                });
            }
            if !feats.is_empty() {
                layers.insert(
                    name.clone(),
                    TileLayer {
                        extent: layer.extent,
                        tree: RTree::bulk_load(feats),
                    },
                );
            }
        }
        DecodedTile {
            layers,
            styles: StyleMemo::default(),
        }
    }
}

fn kind(f: &Feature) -> &str {
    match f.properties.get("$type") {
        Some(PropertyValue::String(s)) => s,
        _ => "",
    }
}

fn point((x, y): (f64, f64)) -> TilePoint {
    TilePoint {
        x: x.round() as i16,
        y: y.round() as i16,
    }
}

/// `ring` cut to the square `0..e` (Sutherland–Hodgman), closed as
/// MVT rings are; `None` if nothing of it is left.
fn clip_ring(ring: impl Iterator<Item = (f64, f64)>, e: f64) -> Option<Vec<TilePoint>> {
    let mut pts: Vec<(f64, f64)> = ring.collect();
    let mut next = Vec::with_capacity(pts.len());
    // How far inside each edge a point is: left, right, top, bottom.
    let inside = |p: (f64, f64), edge: usize| match edge {
        0 => p.0,
        1 => e - p.0,
        2 => p.1,
        _ => e - p.1,
    };
    for edge in 0..4 {
        next.clear();
        for i in 0..pts.len() {
            let (a, b) = (pts[i], pts[(i + 1) % pts.len()]);
            let (da, db) = (inside(a, edge), inside(b, edge));
            if da >= 0.0 {
                next.push(a);
            }
            if (da >= 0.0) != (db >= 0.0) {
                let t = da / (da - db);
                next.push((a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t));
            }
        }
        std::mem::swap(&mut pts, &mut next);
        if pts.is_empty() {
            return None;
        }
    }
    let mut out: Vec<TilePoint> = Vec::with_capacity(pts.len() + 1);
    for p in pts.into_iter().map(point) {
        if out.last().is_none_or(|l| (l.x, l.y) != (p.x, p.y)) {
            out.push(p);
        }
    }
    if out.len() > 1 && (out[0].x, out[0].y) == (out[out.len() - 1].x, out[out.len() - 1].y) {
        out.pop();
    }
    if out.len() < 3 {
        return None;
    }
    out.push(out[0].clone());
    Some(out)
}

/// The pieces of `line` inside the square `0..e` (Liang–Barsky).
fn clip_line(line: impl Iterator<Item = (f64, f64)>, e: f64) -> Vec<Vec<TilePoint>> {
    let mut pieces = Vec::new();
    let mut piece: Vec<TilePoint> = Vec::new();
    let mut end = |piece: &mut Vec<TilePoint>| {
        if piece.len() > 1 {
            pieces.push(std::mem::take(piece));
        }
        piece.clear();
    };
    let mut prev: Option<(f64, f64)> = None;
    for b in line {
        let Some(a) = prev.replace(b) else {
            continue;
        };
        let (dx, dy) = (b.0 - a.0, b.1 - a.1);
        let (mut t0, mut t1) = (0.0f64, 1.0f64);
        for (p, q) in [(-dx, a.0), (dx, e - a.0), (-dy, a.1), (dy, e - a.1)] {
            if p == 0.0 {
                if q < 0.0 {
                    t1 = -1.0;
                }
            } else if p < 0.0 {
                t0 = t0.max(q / p);
            } else {
                t1 = t1.min(q / p);
            }
        }
        if t0 > t1 {
            end(&mut piece);
            continue;
        }
        if t0 > 0.0 {
            end(&mut piece);
        }
        for t in [t0, t1] {
            let p = point((a.0 + dx * t, a.1 + dy * t));
            if piece.last().is_none_or(|l| (l.x, l.y) != (p.x, p.y)) {
                piece.push(p);
            }
        }
        if t1 < 1.0 {
            end(&mut piece);
        }
    }
    end(&mut piece);
    pieces
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::map::tile::property::Props;

    fn feature(layer: &str, kind: &str, rings: Vec<Vec<(i16, i16)>>) -> Feature {
        let mut props = Props::new();
        props.insert("$type".into(), PropertyValue::String(kind.into()));
        let points: Vec<Vec<TilePoint>> = rings
            .into_iter()
            .map(|r| r.into_iter().map(|(x, y)| TilePoint { x, y }).collect())
            .collect();
        let (min_x, max_x, min_y, max_y) = calculate_bounds(&points);
        Feature {
            layer_name: layer.into(),
            properties: Arc::new(props),
            points: Arc::new(points),
            min_x,
            max_x,
            min_y,
            max_y,
        }
    }

    fn tile(feats: Vec<Feature>) -> DecodedTile {
        let mut layers: HashMap<String, Vec<Feature>> = HashMap::new();
        for f in feats {
            layers.entry(f.layer_name.to_string()).or_default().push(f);
        }
        DecodedTile {
            layers: layers
                .into_iter()
                .map(|(n, f)| {
                    (
                        n,
                        TileLayer {
                            extent: 4096,
                            tree: RTree::bulk_load(f),
                        },
                    )
                })
                .collect(),
            styles: StyleMemo::default(),
        }
    }

    fn rings(t: &DecodedTile, layer: &str) -> Vec<Vec<(i16, i16)>> {
        t.layers
            .get(layer)
            .map(|l| {
                l.tree
                    .iter()
                    .flat_map(|f| f.points.iter())
                    .map(|r| r.iter().map(|p| (p.x, p.y)).collect())
                    .collect()
            })
            .unwrap_or_default()
    }

    #[test]
    fn a_line_is_cut_at_the_child_edges_and_scaled() {
        // From the middle of the left edge to the middle of the right.
        let t = tile(vec![feature(
            "transportation",
            "LineString",
            vec![vec![(0, 2048), (4096, 2048)]],
        )]);
        assert_eq!(
            rings(&t.part(1, (1, 0)), "transportation"),
            vec![vec![(0, 4096), (4096, 4096)]]
        );
        assert_eq!(
            rings(&t.part(2, (1, 2)), "transportation"),
            vec![vec![(0, 0), (4096, 0)]]
        );
        assert!(rings(&t.part(2, (1, 0)), "transportation").is_empty());
    }

    #[test]
    fn a_line_leaving_and_coming_back_falls_in_two_pieces() {
        let t = tile(vec![feature(
            "waterway",
            "LineString",
            vec![vec![(1024, 1024), (3072, 1024), (3072, 1500), (1024, 1500)]],
        )]);
        assert_eq!(
            rings(&t.part(1, (0, 0)), "waterway"),
            vec![
                vec![(2048, 2048), (4096, 2048)],
                vec![(4096, 3000), (2048, 3000)],
            ]
        );
    }

    #[test]
    fn an_area_is_cut_to_the_child_and_stays_closed() {
        // A square over the whole parent, clockwise in y-down.
        let t = tile(vec![feature(
            "water",
            "Polygon",
            vec![vec![
                (-64, -64),
                (4160, -64),
                (4160, 4160),
                (-64, 4160),
                (-64, -64),
            ]],
        )]);
        let got = rings(&t.part(1, (1, 1)), "water");
        assert_eq!(got.len(), 1);
        let ring = &got[0];
        assert_eq!(ring.first(), ring.last());
        let mut corners: Vec<_> = ring[..ring.len() - 1].to_vec();
        corners.sort();
        assert_eq!(corners, vec![(0, 0), (0, 4096), (4096, 0), (4096, 4096)]);
    }

    #[test]
    fn buildings_and_points_are_left_for_the_real_tile() {
        let t = tile(vec![
            feature(
                "building",
                "Polygon",
                vec![vec![(0, 0), (10, 0), (10, 10), (0, 0)]],
            ),
            feature("place", "Point", vec![vec![(5, 5)]]),
        ]);
        assert!(t.part(1, (0, 0)).layers.is_empty());
    }
}
