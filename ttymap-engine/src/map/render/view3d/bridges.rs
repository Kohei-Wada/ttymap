//! Known bridges and how high their decks stand, from
//! `data/bridges.tsv` (scripts/gen-bridges.py): the tiles carry no height.

use std::sync::OnceLock;

use super::camera::Anchor;
use super::deck::Deck;
use super::scene::{Line, Shape, Way as Class};
use crate::geo;
use crate::map::tile::key::TileKey;

/// One of a bridge's ways: the layer its tag gives, what it is drawn as
/// (`None` for a path, too small to see from afar), and each vertex's
/// longitude, latitude and metres above sea.
struct Way {
    layer: i32,
    class: Option<Class>,
    pts: Vec<[f64; 3]>,
}

/// A bridge: its ways, and the box around them in degrees.
struct Bridge {
    bbox: [f64; 4],
    ways: Vec<Way>,
}

fn table() -> &'static [Bridge] {
    static TABLE: OnceLock<Vec<Bridge>> = OnceLock::new();
    TABLE.get_or_init(|| parse(include_str!("../../../../data/bridges.tsv")))
}

fn parse(text: &str) -> Vec<Bridge> {
    let mut out: Vec<Bridge> = Vec::new();
    for l in text.lines().filter(|l| !l.starts_with('#')) {
        let mut f = l.split('\t');
        match f.next() {
            Some("=") => out.push(Bridge {
                bbox: [f64::MAX, f64::MAX, f64::MIN, f64::MIN],
                ways: Vec::new(),
            }),
            Some("w") => {
                let (Some(b), Some(layer), Some(class), Some(pts)) =
                    (out.last_mut(), f.next(), f.next(), f.next())
                else {
                    continue;
                };
                let pts: Vec<[f64; 3]> = pts
                    .split(' ')
                    .filter_map(|p| {
                        let mut v = p.split(',').map(str::parse::<f64>);
                        Some([v.next()?.ok()?, v.next()?.ok()?, v.next()?.ok()?])
                    })
                    .collect();
                // Out by NEAR, so a tile's way just beside the bridge still sees it.
                for p in &pts {
                    let r = NEAR / geo::EARTH_RADIUS_M.to_radians();
                    let rx = r / p[1].to_radians().cos();
                    b.bbox = [
                        b.bbox[0].min(p[0] - rx),
                        b.bbox[1].min(p[1] - r),
                        b.bbox[2].max(p[0] + rx),
                        b.bbox[3].max(p[1] + r),
                    ];
                }
                let class = match class {
                    "motorway" => Some(Class::Motorway),
                    "trunk" | "primary" | "secondary" => Some(Class::Main),
                    "tertiary" => Some(Class::Tertiary),
                    "minor" | "service" | "track" => Some(Class::Street),
                    "rail" => Some(Class::Rail),
                    _ => None,
                };
                b.ways.push(Way {
                    layer: layer.parse().unwrap_or(0),
                    class,
                    pts,
                });
            }
            _ => {}
        }
    }
    out
}

/// Metres off a known bridge's way a tile's way still runs on it: the
/// tiles move a line a few metres.
const NEAR: f64 = 15.0;
/// Least cosine between a tile's way and the known way it runs on.
const ALONG: f64 = 0.87;
/// Metres between the points a deck takes the known height at.
const STEP: f32 = 10.0;

/// The segments of `bridges`' ways at `layer` that reach into `bbox`
/// (degrees, west south east north).
fn segments(bridges: &[&Bridge], layer: i32, bbox: [f64; 4]) -> Vec<[[f64; 3]; 2]> {
    let ways = bridges
        .iter()
        .flat_map(|b| &b.ways)
        .filter(|w| w.layer == layer);
    ways.flat_map(|w| w.pts.windows(2))
        .filter(|s| {
            s[0][0].max(s[1][0]) >= bbox[0]
                && s[0][0].min(s[1][0]) <= bbox[2]
                && s[0][1].max(s[1][1]) >= bbox[1]
                && s[0][1].min(s[1][1]) <= bbox[3]
        })
        .map(|s| [s[0], s[1]])
        .collect()
}

/// The height in metres above sea of the known bridge way of `segs`
/// that the way at `p` (degrees), heading `dir` (east, north), runs on,
/// if any.
fn height(segs: &[[[f64; 3]; 2]], p: [f64; 2], dir: [f64; 2]) -> Option<f64> {
    let k = p[1].to_radians().cos();
    let m = geo::EARTH_RADIUS_M.to_radians();
    let local = |q: &[f64; 3]| [(q[0] - p[0]) * k * m, (q[1] - p[1]) * m];
    let mut best: Option<(f64, f64)> = None;
    for s in segs {
        let (a, b) = (local(&s[0]), local(&s[1]));
        let e = [b[0] - a[0], b[1] - a[1]];
        let len = e[0].hypot(e[1]);
        if len < 1e-6 || (e[0] * dir[0] + e[1] * dir[1]).abs() < ALONG * len {
            continue;
        }
        let t = (-(a[0] * e[0] + a[1] * e[1]) / (len * len)).clamp(0.0, 1.0);
        let off = (a[0] + e[0] * t).hypot(a[1] + e[1] * t);
        if off <= NEAR && best.is_none_or(|(o, _)| off < o) {
            best = Some((off, s[0][2] + (s[1][2] - s[0][2]) * t));
        }
    }
    best.map(|(_, z)| z)
}

/// A known bridge's way as a frame draws it past its near tiles: what it
/// is drawn as, each point's metres east and north of the map center and
/// above sea, and the box east and north around them.
pub(super) struct Known {
    pub(super) class: Class,
    pub(super) pts: Vec<[f32; 3]>,
    pub(super) bbox: [f32; 4],
}

/// The known bridges' ways within `reach` metres of the center of `at`,
/// left out where they lie on the tiles `held` (at its zoom), whose decks
/// draw them.
pub(super) fn known(at: &Anchor, reach: f32, held: &[TileKey]) -> Vec<Known> {
    let grid = geo::tile_grid_size(at.z);
    let tile = |p: &[f64; 3]| {
        let t = geo::ll2tile(p[0], p[1], at.z);
        (t.x, t.y)
    };
    let on_held = |(x, y): (f64, f64)| {
        let key = TileKey::new(at.z, (x.floor() as i32).rem_euclid(grid), y.floor() as i32);
        held.contains(&key)
    };
    let mut out = Vec::new();
    for b in table() {
        let corner = |lon: f64, lat: f64| {
            let (x, y) = tile(&[lon, lat, 0.0]);
            at.ground(x, y)
        };
        let [w, s, e, n] = b.bbox;
        let (sw, ne) = (corner(w, s), corner(e, n));
        // How far off the center the box lies, either way.
        let off = |lo: f64, hi: f64| lo.max(-hi).max(0.0);
        if off(sw[0], ne[0]).hypot(off(sw[1], ne[1])) > f64::from(reach) {
            continue;
        }
        for way in &b.ways {
            let Some(class) = way.class else { continue };
            let mut run: Vec<[f32; 3]> = Vec::new();
            let push = |run: &mut Vec<[f32; 3]>, t: (f64, f64), z: f64| {
                let [x, y] = at.ground(t.0, t.1);
                run.push([x as f32, y as f32, z as f32]);
            };
            for (i, p) in way.pts.iter().enumerate() {
                let (t, held) = (tile(p), on_held(tile(p)));
                let Some(q) = i.checked_sub(1).map(|j| &way.pts[j]) else {
                    if !held {
                        push(&mut run, t, p[2]);
                    }
                    continue;
                };
                // Where it crosses onto or off the held tiles: at tile edges.
                let a = tile(q);
                let at = |s: f64| (a.0 + (t.0 - a.0) * s, a.1 + (t.1 - a.1) * s);
                let mut cuts: Vec<f64> = Vec::new();
                for (u, v) in [(a.0, t.0), (a.1, t.1)] {
                    let (lo, hi) = (u.min(v).ceil() as i64, u.max(v).floor() as i64);
                    cuts.extend((lo..=hi).map(|e| (e as f64 - u) / (v - u)));
                }
                cuts.retain(|s| *s > 0.0 && *s < 1.0);
                cuts.sort_by(f64::total_cmp);
                let mut was = on_held(a);
                for (k, &c) in cuts.iter().enumerate() {
                    let next = cuts.get(k + 1).copied().unwrap_or(1.0);
                    let now = on_held(at((c + next) / 2.0));
                    if now != was {
                        push(&mut run, at(c), q[2] + (p[2] - q[2]) * c);
                        if now {
                            out.push((class, std::mem::take(&mut run)));
                        }
                        was = now;
                    }
                }
                if !held {
                    push(&mut run, t, p[2]);
                }
            }
            out.push((class, run));
        }
    }
    out.into_iter()
        .filter(|(_, r)| r.len() >= 2)
        .map(|(class, pts)| {
            let bbox = pts
                .iter()
                .fold([f32::MAX, f32::MAX, f32::MIN, f32::MIN], |b, p| {
                    [
                        b[0].min(p[0]),
                        b[1].min(p[1]),
                        b[2].max(p[0]),
                        b[3].max(p[1]),
                    ]
                });
            Known { class, pts, bbox }
        })
        .collect()
}

/// Gives each of `decks` that runs on a known bridge the height it
/// stands at there, taken every `STEP` metres along it: `ways` the
/// tile's, `key` the tile, `m` metres a tile unit.
pub(super) fn lift(decks: &mut [Deck], ways: &[Shape<Line>], key: &TileKey, m: f32) {
    let n = f64::from(geo::tile_grid_size(key.z));
    let lonlat = |p: [f32; 2]| {
        let lon = (f64::from(key.x) + f64::from(p[0])) / n * 360.0 - 180.0;
        let lat = geo::tile_lat(f64::from(key.y) + f64::from(p[1]), n).to_degrees();
        [lon, lat]
    };
    let [w, nn] = lonlat([0.0, 0.0]);
    let [e, s] = lonlat([1.0, 1.0]);
    let near: Vec<&Bridge> = table()
        .iter()
        .filter(|b| b.bbox[0] <= e && b.bbox[2] >= w && b.bbox[1] <= nn && b.bbox[3] >= s)
        .collect();
    if near.is_empty() {
        return;
    }
    for d in decks {
        let way = &ways[d.way];
        let line = &way.rings[d.ring];
        let layer = (way.what.deck / 6.0).round() as i32;
        let r = NEAR / geo::EARTH_RADIUS_M.to_radians();
        let mut bbox = [f64::MAX, f64::MAX, f64::MIN, f64::MIN];
        for p in line.iter().map(|&p| lonlat(p)) {
            let rx = r / p[1].to_radians().cos();
            bbox = [
                bbox[0].min(p[0] - rx),
                bbox[1].min(p[1] - r),
                bbox[2].max(p[0] + rx),
                bbox[3].max(p[1] + r),
            ];
        }
        let segs = segments(&near, layer, bbox);
        if segs.is_empty() {
            continue;
        }
        let len = d.along[d.along.len() - 1];
        let count = (len * m / STEP).ceil().max(1.0) as usize;
        let mut lift = Vec::with_capacity(count + 1);
        for i in 0..=count {
            let at = len * i as f32 / count as f32;
            let k = d
                .along
                .partition_point(|&a| a <= at)
                .clamp(1, line.len() - 1);
            let (a, b) = (line[k - 1], line[k]);
            // Tile y runs south.
            let dir = [f64::from(b[0] - a[0]), f64::from(a[1] - b[1])];
            let l = dir[0].hypot(dir[1]).max(1e-12);
            let z = height(&segs, lonlat(d.on(line, at)), [dir[0] / l, dir[1] / l]);
            lift.push([at, z.map_or(f32::NEG_INFINITY, |z| z as f32)]);
        }
        if lift.iter().any(|p| p[1].is_finite()) {
            d.lift = lift;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::deck::deck_z;
    use super::*;

    /// A bridge running east from 0,0 for about 1.1 km at layer 2,
    /// 60 m up in its middle and on the ground at its ends.
    const WORLD: [f64; 4] = [-180.0, -90.0, 180.0, 90.0];

    const ONE: &str = "=\tOne\tQ1\t60\tx\nw\t2\tmotorway\t0,0,0 0.005,0,60 0.01,0,0\n";

    #[test]
    fn a_known_bridge_is_drawn_at_its_height_off_the_tiles_its_decks_draw() {
        // Akashi Kaikyo, seen from its middle.
        let t = geo::ll2tile(135.02054, 34.61626, 14);
        let at = Anchor::new(t.x, t.y, 14);
        let akashi = |held: &[TileKey]| known(&at, 5_000.0, held);
        let whole = akashi(&[]);
        let top = whole
            .iter()
            .flat_map(|k| &k.pts)
            .fold([0.0; 3], |a, &p| if p[2] > a[2] { p } else { a });
        assert!(top[2] > 60.0, "{} m at most", top[2]);
        let (x, y) = at.tile(top[0], top[1]);
        let here = TileKey::new(14, x.floor() as i32, y.floor() as i32);
        assert!(whole.iter().any(|k| k.class == Class::Motorway));
        // Cut where it runs onto the tile held, none of it on it.
        let on = |p: &[f32; 3]| {
            let (x, y) = at.tile(p[0], p[1]);
            let inside = |v: f64, k: i32| v > f64::from(k) + 1e-6 && v < f64::from(k + 1) - 1e-6;
            inside(x, here.x) && inside(y, here.y)
        };
        assert!(whole.iter().flat_map(|k| &k.pts).any(on));
        let off = akashi(std::slice::from_ref(&here));
        assert!(!off.is_empty());
        assert!(!off.iter().flat_map(|k| &k.pts).any(on));
        // Nothing past its reach: from 20 km north of it.
        let t = geo::ll2tile(135.02054, 34.796, 14);
        let north = Anchor::new(t.x, t.y, 14);
        assert!(known(&north, 15_000.0, &[]).is_empty());
        assert!(!known(&north, 25_000.0, &[]).is_empty());
    }

    #[test]
    fn a_known_bridge_off_its_tiles_is_kept_whole_where_it_cuts_a_corner() {
        let t = geo::ll2tile(135.02054, 34.61626, 14);
        let at = Anchor::new(t.x, t.y, 14);
        let tile = |p: &[f64; 3]| {
            let t = geo::ll2tile(p[0], p[1], 14);
            (t.x, t.y)
        };
        let key = |(x, y): (f64, f64)| TileKey::new(14, x.floor() as i32, y.floor() as i32);
        let b = table()
            .iter()
            .find(|b| {
                b.bbox[0] < 135.02 && 135.02 < b.bbox[2] && b.bbox[1] < 34.62 && 34.62 < b.bbox[3]
            })
            .unwrap();
        let ways: Vec<_> = b.ways.iter().filter(|w| w.class.is_some()).collect();
        // Every tile a vertex lies on held: what is left runs between them.
        let held: Vec<TileKey> = ways
            .iter()
            .flat_map(|w| &w.pts)
            .map(|p| key(tile(p)))
            .collect();
        let runs = known(&at, 5_000.0, &held);
        let mut left = 0;
        for w in &ways {
            for s in w.pts.windows(2) {
                let (a, c) = (tile(&s[0]), tile(&s[1]));
                for k in 1..100 {
                    let f = f64::from(k) / 100.0;
                    let m = (a.0 + (c.0 - a.0) * f, a.1 + (c.1 - a.1) * f);
                    if held.contains(&key(m)) {
                        continue;
                    }
                    left += 1;
                    let [x, y] = at.ground(m.0, m.1).map(|v| v as f32);
                    let near = runs.iter().flat_map(|r| r.pts.windows(2)).any(|q| {
                        let (e, d) = (
                            [q[1][0] - q[0][0], q[1][1] - q[0][1]],
                            [x - q[0][0], y - q[0][1]],
                        );
                        let u = ((d[0] * e[0] + d[1] * e[1])
                            / (e[0] * e[0] + e[1] * e[1]).max(1e-6))
                        .clamp(0.0, 1.0);
                        (d[0] - e[0] * u).hypot(d[1] - e[1] * u) < 1.0
                    });
                    assert!(near, "{m:?} off the tiles held, not drawn");
                }
            }
        }
        assert!(left > 0, "no way crosses a tile not held");
    }

    #[test]
    fn the_table_reads() {
        let t = table();
        assert!(t.len() >= 5);
        assert!(t.iter().all(|b| !b.ways.is_empty()));
    }

    #[test]
    fn a_way_just_beside_a_bridge_still_finds_it() {
        let b = &parse(ONE)[0];
        let inside = |p: [f64; 2]| {
            b.bbox[0] <= p[0] && p[0] <= b.bbox[2] && b.bbox[1] <= p[1] && p[1] <= b.bbox[3]
        };
        assert!(inside([0.005, -0.0001]) && inside([-0.0001, 0.0]));
    }

    #[test]
    fn a_car_meets_no_step_along_a_known_bridge() {
        let m = geo::EARTH_RADIUS_M.to_radians();
        for b in table() {
            for w in &b.ways {
                let segs = segments(&[b], w.layer, WORLD);
                let mut last: Option<f64> = None;
                for s in w.pts.windows(2) {
                    let k = s[0][1].to_radians().cos();
                    let e = [(s[1][0] - s[0][0]) * k * m, (s[1][1] - s[0][1]) * m];
                    let len = e[0].hypot(e[1]);
                    if len < 1e-6 {
                        continue;
                    }
                    let n = (len / 5.0).ceil().max(1.0) as usize;
                    for i in 0..n {
                        let t = i as f64 / n as f64;
                        let p = [
                            s[0][0] + (s[1][0] - s[0][0]) * t,
                            s[0][1] + (s[1][1] - s[0][1]) * t,
                        ];
                        let z = height(&segs, p, [e[0] / len, e[1] / len]).expect("on its own way");
                        if let Some(l) = last {
                            assert!((z - l).abs() <= 0.4, "{l} to {z} at {p:?}");
                        }
                        last = Some(z);
                    }
                }
            }
        }
    }

    #[test]
    fn only_a_way_along_the_bridge_and_at_its_layer_stands_on_it() {
        let t = parse(ONE);
        let near: Vec<&Bridge> = t.iter().collect();
        let east = [1.0, 0.0];
        let two = segments(&near, 2, WORLD);
        let z = height(&two, [0.0025, 0.0], east).expect("on it");
        assert!((z - 30.0).abs() < 0.1, "{z}");
        // A few metres off it, as the tiles move a line.
        assert!(height(&two, [0.005, 0.00005], [-1.0, 0.0]).is_some());
        // A way crossing under it, one at another layer, one beside it.
        assert_eq!(height(&two, [0.005, 0.0], [0.0, 1.0]), None);
        assert!(segments(&near, 1, WORLD).is_empty());
        assert_eq!(height(&two, [0.005, 0.0003], east), None);
    }

    #[test]
    fn a_deck_stands_as_high_as_its_known_bridge_where_that_is_higher() {
        let mut d = Deck {
            way: 0,
            ring: 0,
            ends: [0.0, 0.0],
            inset: [0.0; 2],
            along: vec![0.0, 1.0],
            within: [0.0, 1.0],
            lift: vec![
                [0.0, f32::NEG_INFINITY],
                [0.25, 5.0],
                [0.5, 50.0],
                [1.0, 5.0],
            ],
        };
        let at =
            |d: &Deck, s: f32| deck_z(d, 12.0, 1000.0, s, 2.0, [2.0, 2.0], [s, s]).max(d.lifted(s));
        assert_eq!(at(&d, 0.5), 50.0);
        assert!((at(&d, 0.75) - 27.5).abs() < 1e-3);
        // Lower than its own height, or off the bridge, it keeps that.
        let own = at(&d, 0.25);
        assert!(own > 5.0);
        let off = at(&d, 0.1);
        d.lift.clear();
        assert_eq!(off, at(&d, 0.1));
    }
}
