//! One tile's geometry, extracted once for the 3D view. Coordinates are in
//! tile units, 0..1 across the tile, y down.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use super::blocks::{Blocks, Slab};
use super::bridges;
use super::camera::Bounds;
use super::deck::{Deck, RAMP, lerp, rise};
use super::stream::Stream;
use super::tunnel::Bore;
use crate::geo;
use crate::map::render::renderer::Renderer;
use crate::map::styler::StyleType;
use crate::map::tile::PropertyValue;
use crate::map::tile::decode::{DecodedTile, Feature, TilePoint};
use crate::map::tile::key::TileKey;
use crate::map::tile::property::{extract_kind, extract_label, extract_sort};
use crate::theme::Color;
use crate::theme::palette::mix;

pub(super) struct Shape<T> {
    pub(super) what: T,
    pub(super) bounds: Bounds,
    pub(super) rings: Vec<Vec<[f32; 2]>>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Ground {
    Green,
    Wood,
    /// Lakes, ponds and the sea: on terrain, level too.
    Water,
    /// Rivers: on terrain, only lying on the ground.
    River,
}

impl Ground {
    pub(super) fn wet(self) -> bool {
        matches!(self, Ground::Water | Ground::River)
    }
}

/// In paint order.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Way {
    Stream,
    River,
    Path,
    Street,
    Tertiary,
    Rail,
    /// Trunk, primary and secondary roads.
    Main,
    Motorway,
}

pub(super) const WAYS: [Way; 8] = [
    Way::Stream,
    Way::River,
    Way::Path,
    Way::Street,
    Way::Tertiary,
    Way::Rail,
    Way::Main,
    Way::Motorway,
];

impl Way {
    pub(super) fn min_zoom(self) -> f64 {
        match self {
            Way::Stream | Way::River => 0.0,
            Way::Motorway => 7.0,
            Way::Main | Way::Rail => 11.0,
            Way::Tertiary => 12.0,
            Way::Street => 13.0,
            // As on the flat map: sidewalks bury the street grid any earlier.
            Way::Path => 16.0,
        }
    }
}

/// A way, and whether it is a major road that the far ground carries on
/// past the near tiles.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Line {
    pub(super) way: Way,
    pub(super) major: bool,
    /// Metres from kerb to kerb, by class: the tiles carry no width.
    pub(super) width: f32,
    /// Metres a bridge or viaduct stands over the ground, from its `layer`.
    pub(super) deck: f32,
    /// It runs under the ground.
    pub(super) tunnel: bool,
}

/// Where a tunnel comes out onto a way on the ground: the mouth, the way
/// out (a unit step in tile units), and the way's kind and width.
#[derive(Clone, Copy, Debug)]
pub(super) struct Portal {
    pub(super) p: [f32; 2],
    pub(super) out: [f32; 2],
    pub(super) way: Way,
    pub(super) width: f32,
}

/// Metres from a tunnel within which a way on the ground along it runs
/// over it: a city's tunnel under its street has no dashes there.
const OVER_M: f32 = 25.0;
/// How near to along a tunnel a way over it runs: the cosine of 20°.
const ALONG: f32 = 0.94;

/// The segments of the ways drawn on the ground, sorted into square
/// cells `OVER_M` across, to find those that run over a tunnel.
struct Over {
    cell: f32,
    cells: HashMap<(i32, i32), Vec<[[f32; 2]; 2]>>,
}

impl Over {
    fn new(ways: &[Shape<Line>], cell: f32) -> Self {
        let at = |q: [f32; 2]| ((q[0] / cell).floor() as i32, (q[1] / cell).floor() as i32);
        // Each segment's cells, in steps shorter than a cell.
        let walk = |a: [f32; 2], b: [f32; 2], f: &mut dyn FnMut((i32, i32))| {
            let n = ((b[0] - a[0]).hypot(b[1] - a[1]) / cell).ceil().max(1.0) as usize;
            let mut last = None;
            for k in 0..=n {
                let c = at(lerp(a, b, k as f32 / n as f32));
                if last != Some(c) {
                    f(c);
                    last = Some(c);
                }
            }
        };
        // Only the cells by a tunnel are looked in.
        let tunnels: Vec<_> = ways.iter().filter(|w| w.what.tunnel).collect();
        let mut near = HashSet::new();
        for line in tunnels.iter().flat_map(|w| &w.rings) {
            for p in line.windows(2) {
                walk(p[0], p[1], &mut |(x, y)| {
                    near.extend((x - 1..=x + 1).flat_map(|x| (y - 1..=y + 1).map(move |y| (x, y))));
                });
            }
        }
        let by = |w: &&Shape<Line>| {
            tunnels.iter().any(|t| {
                let r = w.bounds.r + t.bounds.r + 2.0 * cell;
                (w.bounds.x - t.bounds.x).hypot(w.bounds.y - t.bounds.y) <= r
            })
        };
        let mut cells: HashMap<_, Vec<_>> = HashMap::new();
        let on_ground = ways.iter().filter(|w| {
            !w.what.tunnel && !matches!(w.what.way, Way::Path | Way::Stream | Way::River)
        });
        for line in on_ground.filter(by).flat_map(|w| &w.rings) {
            for p in line.windows(2) {
                walk(p[0], p[1], &mut |c| {
                    if near.contains(&c) {
                        cells.entry(c).or_default().push([p[0], p[1]]);
                    }
                });
            }
        }
        Over { cell, cells }
    }

    /// Whether a way on the ground runs within a cell of `p`, along the
    /// unit step `dir`.
    fn over(&self, p: [f32; 2], dir: [f32; 2]) -> bool {
        let (cx, cy) = (
            (p[0] / self.cell).floor() as i32,
            (p[1] / self.cell).floor() as i32,
        );
        let near = (cx - 1..=cx + 1).flat_map(|x| (cy - 1..=cy + 1).map(move |y| (x, y)));
        near.filter_map(|c| self.cells.get(&c))
            .flatten()
            .any(|&[a, b]| {
                let len = (b[0] - a[0]).hypot(b[1] - a[1]);
                if len <= 0.0 {
                    return false;
                }
                let u = [(b[0] - a[0]) / len, (b[1] - a[1]) / len];
                let t = ((p[0] - a[0]) * u[0] + (p[1] - a[1]) * u[1]).clamp(0.0, len);
                let q = [a[0] + u[0] * t, a[1] + u[1] * t];
                (u[0] * dir[0] + u[1] * dir[1]).abs() >= ALONG
                    && (p[0] - q[0]).hypot(p[1] - q[1]) < self.cell
            })
    }

    /// The stretches of a tunnel's `line` no way on the ground runs over,
    /// or `None` when there is none such.
    fn bare(&self, line: &[[f32; 2]]) -> Option<Vec<Vec<[f32; 2]>>> {
        let mut out: Vec<Vec<[f32; 2]>> = Vec::new();
        let (mut open, mut covered) = (false, false);
        for p in line.windows(2) {
            let (a, b) = (p[0], p[1]);
            let len = (b[0] - a[0]).hypot(b[1] - a[1]);
            if len <= 0.0 {
                continue;
            }
            let dir = [(b[0] - a[0]) / len, (b[1] - a[1]) / len];
            let n = (len / self.cell).ceil() as usize;
            for k in 0..n {
                let (q0, q1) = (
                    lerp(a, b, k as f32 / n as f32),
                    lerp(a, b, (k + 1) as f32 / n as f32),
                );
                if self.over(lerp(q0, q1, 0.5), dir) {
                    (open, covered) = (false, true);
                    continue;
                }
                match out.last_mut() {
                    Some(ring) if open => ring.push(q1),
                    _ => out.push(vec![q0, q1]),
                }
                open = true;
            }
        }
        covered.then_some(out)
    }
}

/// Metres one `layer` stands above the one below.
const LAYER_M: f32 = 6.0;

/// How high a way of the `transportation` layer stands, by its `layer`
/// (a bridge without one at the first), 0 on the ground.
fn deck(f: &Feature) -> f32 {
    let layer = number(f, "layer").unwrap_or(0.0) as f32;
    match text(f, "brunnel") {
        "tunnel" => 0.0,
        "bridge" => layer.max(1.0) * LAYER_M,
        _ => layer.max(0.0) * LAYER_M,
    }
}

/// How far off a raised way's line, in a 4096 tile's units, a lone end
/// still joins it: the tiles' simplification moves a line about that far.
const JOIN: f32 = 8.0;

/// Where on a raised way's ring an end joins it, how far along it in tile
/// units and how high that way stands.
struct Join {
    way: usize,
    ring: usize,
    s: f32,
    h: f32,
}

/// The raised way, but `own`, that the end `p` of a way coming from
/// `from` joins: one going on through `p` as high as `through`, or, `p`
/// alone, the nearest of its kind, road, path or rail, whose line `p`
/// lies on and runs along within 30 degrees. A tile drops the vertex
/// where a ramp joins a road but keeps the ramp's end, and a way that
/// passes under one crosses it wider.
fn joins(
    ways: &[Shape<Line>],
    raised: &[(usize, Arc<Vec<Vec<TilePoint>>>)],
    own: usize,
    (p, from): (&TilePoint, &TilePoint),
    through: Option<f32>,
    extent: i32,
) -> Option<Join> {
    let v = |q: &TilePoint| [f32::from(q.x), f32::from(q.y)];
    let (p, from) = (v(p), v(from));
    let d = [p[0] - from[0], p[1] - from[1]];
    let tol = JOIN * extent as f32 / 4096.0;
    let kind = |w: usize| match ways[w].what.way {
        Way::Path => 0,
        Way::Rail => 1,
        _ => 2,
    };
    let mut best: Option<(f32, Join)> = None;
    for &(w, ref rings) in raised.iter().filter(|(w, _)| *w != own) {
        let h = ways[w].what.deck;
        if through.is_some_and(|t| t != h) || through.is_none() && kind(w) != kind(own) {
            continue;
        }
        for (ring, line) in rings.iter().enumerate() {
            let mut along = 0.0;
            for (k, seg) in line.windows(2).enumerate() {
                let (a, b) = (v(&seg[0]), v(&seg[1]));
                let e = [b[0] - a[0], b[1] - a[1]];
                let len = e[0].hypot(e[1]);
                if len == 0.0 {
                    continue;
                }
                let t =
                    (((p[0] - a[0]) * e[0] + (p[1] - a[1]) * e[1]) / (len * len)).clamp(0.0, 1.0);
                let off = (a[0] + e[0] * t - p[0]).hypot(a[1] + e[1] * t - p[1]);
                let fits = match through {
                    Some(_) => off == 0.0 && (k > 0 || t > 0.0) && (k + 2 < line.len() || t < 1.0),
                    None => {
                        let sin = (d[0] * e[1] - d[1] * e[0]).abs() / (d[0].hypot(d[1]) * len);
                        off <= tol && sin <= 0.5
                    }
                };
                if fits && best.as_ref().is_none_or(|(o, _)| off < *o) {
                    let s = (along + t * len) / extent as f32;
                    best = Some((off, Join { way: w, ring, s, h }));
                }
                along += len;
            }
        }
    }
    best.map(|(_, j)| j)
}

/// How far in from its end `e` the line `own` keeps within `band` of the
/// line `other`, in tile units.
fn alongside(own: &[[f32; 2]], e: usize, other: &[[f32; 2]], band: f32) -> f32 {
    let off = |q: [f32; 2]| {
        other
            .windows(2)
            .map(|w| point_segment(q, w[0], w[1]))
            .fold(f32::MAX, f32::min)
    };
    let pts: Vec<[f32; 2]> = if e == 0 {
        own.to_vec()
    } else {
        own.iter().rev().copied().collect()
    };
    let mut along = 0.0;
    for w in pts.windows(2) {
        let len = (w[1][0] - w[0][0]).hypot(w[1][1] - w[0][1]);
        let at = |t: f32| {
            [
                w[0][0] + (w[1][0] - w[0][0]) * t,
                w[0][1] + (w[1][1] - w[0][1]) * t,
            ]
        };
        if off(w[1]) <= band {
            along += len;
            continue;
        }
        let (mut lo, mut hi) = (0.0f32, 1.0f32);
        for _ in 0..20 {
            let mid = (lo + hi) / 2.0;
            if off(at(mid)) <= band {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        return along + lo * len;
    }
    along
}

/// How far `p` lies from the segment `a`-`b`.
fn point_segment(p: [f32; 2], a: [f32; 2], b: [f32; 2]) -> f32 {
    let e = [b[0] - a[0], b[1] - a[1]];
    let l2 = e[0] * e[0] + e[1] * e[1];
    let t = if l2 > 0.0 {
        (((p[0] - a[0]) * e[0] + (p[1] - a[1]) * e[1]) / l2).clamp(0.0, 1.0)
    } else {
        0.0
    };
    (a[0] + e[0] * t - p[0]).hypot(a[1] + e[1] * t - p[1])
}

/// Metres a tile unit of the tile `key`, at its middle.
pub(super) fn meters(key: &TileKey) -> f32 {
    let n = f64::from(geo::tile_grid_size(key.z));
    geo::tile_meters(geo::tile_lat(f64::from(key.y) + 0.5, n).to_degrees(), key.z) as f32
}

/// The part `t0..t1` of the segment `a`-`b` within the tile, if any.
fn within_tile(a: [f32; 2], b: [f32; 2]) -> Option<(f32, f32)> {
    let (mut t0, mut t1) = (0.0f32, 1.0f32);
    for k in 0..2 {
        let d = b[k] - a[k];
        for (q, r) in [(-d, a[k]), (d, 1.0 - a[k])] {
            if q == 0.0 {
                if r < 0.0 {
                    return None;
                }
            } else if q < 0.0 {
                t0 = t0.max(r / q);
            } else {
                t1 = t1.min(r / q);
            }
        }
    }
    (t0 <= t1).then_some((t0, t1))
}

/// Metres a river mapped as a line alone is drawn wide.
const RIVER_M: f32 = 20.0;

/// What a line of the `transportation` or `waterway` layer is drawn as,
/// or `None` when it is not drawn. Of the tunnels only roads' and
/// railways', which come out somewhere; not subways or passages.
pub(super) fn line(layer: &str, f: &Feature) -> Option<Line> {
    let class = text(f, "class");
    let tunnel = text(f, "brunnel") == "tunnel";
    let surfaces = matches!(
        class,
        "motorway" | "trunk" | "primary" | "secondary" | "tertiary" | "minor" | "rail"
    );
    if tunnel && !(layer == "transportation" && surfaces) {
        return None;
    }
    let way = match (layer, class) {
        ("waterway", "stream" | "canal" | "ditch" | "drain") => Way::Stream,
        ("waterway", _) => Way::River,
        ("transportation", "motorway") => Way::Motorway,
        ("transportation", "trunk" | "primary" | "secondary") => Way::Main,
        ("transportation", "tertiary") => Way::Tertiary,
        ("transportation", "minor" | "service" | "track") => Way::Street,
        ("transportation", "path") => Way::Path,
        ("transportation", "rail" | "transit") => Way::Rail,
        _ => return None,
    };
    let major = layer == "transportation"
        && !tunnel
        && matches!(class, "motorway" | "trunk" | "primary")
        && number(f, "ramp") != Some(1.0);
    let width = match class {
        // Guessed: the tiles give a waterway no width, and a river's area
        // only where it was mapped.
        "canal" if layer == "waterway" => 12.0,
        "stream" if layer == "waterway" => 4.0,
        "ditch" | "drain" if layer == "waterway" => 2.0,
        _ if layer == "waterway" => RIVER_M,
        _ if layer != "transportation" => 0.0,
        _ if number(f, "ramp") == Some(1.0) => 7.0,
        "motorway" => 22.0,
        "trunk" => 20.0,
        "primary" => 16.0,
        "secondary" => 12.0,
        "tertiary" => 9.0,
        "minor" => 6.0,
        "service" | "track" => 4.0,
        "path" => 2.0,
        _ => 0.0,
    };
    // A road mapped as one line a direction is half as wide; a ramp is
    // one carriageway already.
    let ramp = number(f, "ramp") == Some(1.0);
    let width = if !ramp && number(f, "oneway").is_some_and(|o| o != 0.0) {
        width / 2.0
    } else {
        width
    };
    let deck = if layer == "transportation" {
        deck(f)
    } else {
        0.0
    };
    Some(Line {
        way,
        major,
        width,
        deck,
        tunnel,
    })
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Vertex {
    pub(super) p: [f32; 2],
    /// Sunlight on the wall to the next vertex, -1..1.
    pub(super) light: f32,
    /// The wall to the next vertex is the tile's cut, not the building's.
    pub(super) cut: bool,
    /// Sharp enough to draw the wall's vertical edge.
    pub(super) corner: bool,
}

pub(super) struct Building {
    /// The outer ring first, then its holes.
    pub(super) rings: Vec<Vec<Vertex>>,
    pub(super) bounds: Bounds,
    /// Meters above the ground.
    pub(super) base: f32,
    pub(super) top: f32,
}

pub(super) struct Label {
    pub(super) text: String,
    pub(super) p: [f32; 2],
    pub(super) color: Color,
    pub(super) kind: String,
    pub(super) sort: (u8, i64),
    pub(super) min_zoom: f64,
}

pub(super) struct Scene {
    pub(super) ground: Vec<Shape<Ground>>,
    pub(super) ways: Vec<Shape<Line>>,
    pub(super) decks: Vec<Deck>,
    pub(super) portals: Vec<Portal>,
    pub(super) buildings: Vec<Building>,
    pub(super) labels: Vec<Label>,
    /// The buildings as solid blocks, for a plugin's questions.
    pub(super) blocks: Arc<Blocks>,
    /// The buildings sorted into cells, to leave out a cell at a time.
    pub(super) cells: Cells,
    /// In a light scene, each building's place among all its tile's.
    pub(super) ids: Vec<u32>,
}

/// Cells across and down a tile that its buildings are sorted into.
const CELLS: usize = 8;

/// Buildings of the mid band: only those taller than this, in metres,
/// the ones that show edges past the near ones.
pub(super) const MID_TOP: f32 = 35.0;

/// Whether the mid band draws the way `l`: the roads it fades out.
fn mid_way(l: &Line) -> bool {
    !l.major && !l.tunnel && matches!(l.way, Way::Tertiary | Way::Main)
}

/// A tile's buildings sorted into `CELLS` × `CELLS` cells by their
/// middles: each building's cell, and what each cell holds.
#[derive(Default)]
pub(super) struct Cells {
    pub(super) of: Vec<u8>,
    pub(super) cells: Vec<Cell>,
}

/// What one cell holds: a circle around its middle holding every
/// building in it whole (`r` below 0 when it is empty), the farthest a
/// building's middle lies from the cell's, and the tallest top.
#[derive(Clone, Copy, Debug)]
pub(super) struct Cell {
    pub(super) bounds: Bounds,
    pub(super) reach: f32,
    pub(super) top: f32,
}

impl Cells {
    pub(super) fn new(buildings: &[Building]) -> Self {
        let n = CELLS as f32;
        let mut c = Cells {
            of: Vec::with_capacity(buildings.len()),
            cells: (0..CELLS * CELLS)
                .map(|k| Cell {
                    bounds: Bounds {
                        x: ((k % CELLS) as f32 + 0.5) / n,
                        y: ((k / CELLS) as f32 + 0.5) / n,
                        r: -1.0,
                    },
                    reach: 0.0,
                    top: f32::MIN,
                })
                .collect(),
        };
        let at = |v: f32| ((v * n).floor().max(0.0) as usize).min(CELLS - 1);
        for b in buildings {
            let k = at(b.bounds.y) * CELLS + at(b.bounds.x);
            c.of.push(k as u8);
            let cell = &mut c.cells[k];
            let d = (b.bounds.x - cell.bounds.x).hypot(b.bounds.y - cell.bounds.y);
            cell.bounds.r = cell.bounds.r.max(d + b.bounds.r);
            cell.reach = cell.reach.max(d);
            cell.top = cell.top.max(b.top);
        }
        c
    }

    fn bytes(&self) -> usize {
        self.of.capacity() + self.cells.capacity() * size_of::<Cell>()
    }
}

fn text<'a>(f: &'a Feature, key: &str) -> &'a str {
    match f.properties.get(key) {
        Some(PropertyValue::String(s)) => s,
        _ => "",
    }
}

fn number(f: &Feature, key: &str) -> Option<f64> {
    f.properties.get(key).and_then(PropertyValue::as_f64)
}

fn bounds(f: &Feature, scale: f32) -> Bounds {
    let (w, h) = ((f.max_x - f.min_x) as f32, (f.max_y - f.min_y) as f32);
    Bounds {
        x: (f.min_x + f.max_x) as f32 / 2.0 * scale,
        y: (f.min_y + f.max_y) as f32 / 2.0 * scale,
        r: w.hypot(h) / 2.0 * scale,
    }
}

fn scaled(f: &Feature, scale: f32) -> Vec<Vec<[f32; 2]>> {
    f.points
        .iter()
        .map(|r| {
            r.iter()
                .map(|p| [p.x as f32 * scale, p.y as f32 * scale])
                .collect()
        })
        .collect()
}

/// The major roads of a low-zoom tile, for the far ground.
pub(super) fn major_roads(tile: &DecodedTile, renderer: &Renderer) -> Vec<Shape<Way>> {
    let Some(layer) = tile
        .layers
        .get("transportation")
        .filter(|_| !renderer.is_layer_hidden("transportation"))
    else {
        return Vec::new();
    };
    let scale = 1.0 / layer.extent as f32;
    layer
        .tree
        .iter()
        .filter(|f| text(f, "$type") != "Polygon")
        .filter_map(|f| {
            let what = line("transportation", f).filter(|l| l.major)?.way;
            Some(Shape {
                what,
                bounds: bounds(f, scale),
                rings: scaled(f, scale),
            })
        })
        .collect()
}

/// Twice the signed area; positive for an outer ring (clockwise, y down).
fn area2(ring: &[TilePoint]) -> i64 {
    let mut a = 0;
    for (i, p) in ring.iter().enumerate() {
        let q = &ring[(i + 1) % ring.len()];
        a += p.x as i64 * q.y as i64 - q.x as i64 * p.y as i64;
    }
    a
}

fn shape_bytes<T>(shapes: &Vec<Shape<T>>) -> usize {
    let rings = shapes.iter().flat_map(|s| &s.rings);
    shapes.capacity() * size_of::<Shape<T>>()
        + shapes.iter().map(|s| s.rings.capacity()).sum::<usize>() * size_of::<Vec<[f32; 2]>>()
        + rings.map(Vec::capacity).sum::<usize>() * size_of::<[f32; 2]>()
}

impl Scene {
    /// Bytes the scene holds.
    pub(super) fn bytes(&self) -> usize {
        let rings = self.buildings.iter().flat_map(|b| &b.rings);
        let ring_lists = self.buildings.iter().map(|b| b.rings.capacity());
        let labels = self
            .labels
            .iter()
            .map(|l| l.text.capacity() + l.kind.capacity());
        size_of::<Self>()
            + shape_bytes(&self.ground)
            + shape_bytes(&self.ways)
            + self.decks.capacity() * size_of::<Deck>()
            + self.portals.capacity() * size_of::<Portal>()
            + self
                .decks
                .iter()
                .map(|d| d.along.capacity() * 4)
                .sum::<usize>()
            + self.buildings.capacity() * size_of::<Building>()
            + ring_lists.sum::<usize>() * size_of::<Vec<Vertex>>()
            + rings.map(Vec::capacity).sum::<usize>() * size_of::<Vertex>()
            + self.labels.capacity() * size_of::<Label>()
            + labels.sum::<usize>()
            + self.blocks.bytes()
            + self.cells.bytes()
            + self.ids.capacity() * size_of::<u32>()
    }

    /// The scene of `tile` at `key`, its known bridges at their height.
    pub(super) fn at(tile: &DecodedTile, renderer: &Renderer, key: &TileKey) -> Self {
        Self::build(tile, renderer, meters(key), Some(key), false)
    }

    /// The scene of `tile` at `key` as the mid band draws it: the buildings
    /// over `MID_TOP`, and the roads it fades out with their decks.
    pub(super) fn light(tile: &DecodedTile, renderer: &Renderer, key: &TileKey) -> Self {
        Self::build(tile, renderer, meters(key), Some(key), true)
    }

    /// The scene of `tile`, `m` metres a tile unit.
    #[cfg(test)]
    pub(super) fn new(tile: &DecodedTile, renderer: &Renderer, m: f32) -> Self {
        Self::build(tile, renderer, m, None, false)
    }

    /// The scene, or with `light` only what [`Scene::light`] keeps of it.
    fn build(
        tile: &DecodedTile,
        renderer: &Renderer,
        m: f32,
        key: Option<&TileKey>,
        light: bool,
    ) -> Self {
        let mut s = Scene {
            ground: Vec::new(),
            ways: Vec::new(),
            decks: Vec::new(),
            portals: Vec::new(),
            buildings: Vec::new(),
            labels: Vec::new(),
            blocks: Arc::default(),
            cells: Cells::default(),
            ids: Vec::new(),
        };
        let mut building_extent = 4096;
        // At each vertex the lowest way, how many meet there and the lowest
        // that goes on through it, and the raised ways' lines.
        let mut lowest: HashMap<(i16, i16), (f32, u32, f32)> = HashMap::new();
        let mut raised = Vec::new();
        // The tunnels' lines, and the ends of them that ways on the ground
        // reach.
        let mut tunnels = Vec::new();
        let mut surface = Vec::new();
        let mut edge = (0, 0);
        let mut way_extent = 4096;
        // The waterways' lines, not cut out of the water areas, so the
        // answers about them meet the areas' with no gap.
        let mut streams = Vec::new();
        // Sorted, so the same tile always yields the same scene.
        let mut layers: Vec<_> = tile.layers.iter().collect();
        layers.sort_by_key(|(name, _)| name.as_str());
        for (name, layer) in layers {
            if renderer.is_layer_hidden(name) {
                continue;
            }
            let scale = 1.0 / layer.extent as f32;
            let extent = layer.extent as i32;
            for f in layer.tree.iter() {
                let polygon = text(f, "$type") == "Polygon";
                let ground = match name.as_str() {
                    "water" if polygon && text(f, "class") == "river" => Some(Ground::River),
                    "water" if polygon => Some(Ground::Water),
                    "landcover" if polygon => match text(f, "class") {
                        "grass" => Some(Ground::Green),
                        "wood" => Some(Ground::Wood),
                        _ => None,
                    },
                    _ => None,
                };
                if let Some(what) = ground.filter(|_| !light) {
                    s.ground.push(Shape {
                        what,
                        bounds: bounds(f, scale),
                        rings: scaled(f, scale),
                    });
                }
                if name == "transportation" && !polygon {
                    way_extent = extent;
                    let h = deck(f);
                    for ring in f.points.iter() {
                        let (first, last) = (&ring[0], &ring[ring.len().max(1) - 1]);
                        let closed = ring.len() > 2 && (first.x, first.y) == (last.x, last.y);
                        for (k, p) in ring.iter().enumerate() {
                            let entry = lowest.entry((p.x, p.y));
                            let (low, ways, through) = entry.or_insert((h, 0, f32::MAX));
                            (*low, *ways) = (low.min(h), *ways + 1);
                            if closed || (k > 0 && k + 1 < ring.len()) {
                                *through = through.min(h);
                            }
                            let far = edge.1.max(p.x).max(p.y).max(extent as i16);
                            edge = (edge.0.min(p.x).min(p.y), far);
                        }
                    }
                }
                match name.as_str() {
                    "transportation" | "waterway" if !polygon => {
                        let Some(what) = line(name, f) else { continue };
                        // Too narrow for anything to float on.
                        if name == "waterway" && !matches!(text(f, "class"), "ditch" | "drain") {
                            let rings = scaled(f, scale).into_iter();
                            streams.extend(rings.map(|line| Stream {
                                line,
                                width: what.width,
                            }));
                        }
                        if what.deck > 0.0 {
                            raised.push((s.ways.len(), f.points.clone()));
                        }
                        if what.tunnel {
                            tunnels.push((s.ways.len(), f.points.clone()));
                        } else if name == "transportation" {
                            surface.push(f.points.clone());
                        }
                        s.ways.push(Shape {
                            what,
                            bounds: bounds(f, scale),
                            rings: scaled(f, scale),
                        });
                    }
                    "building" => {
                        building_extent = extent;
                        s.add_building(f, extent)
                    }
                    "place" | "water_name" | "aerodrome_label" | "poi" if !light => {
                        s.add_label(f, renderer, scale)
                    }
                    _ => {}
                }
            }
        }
        // A waterway in a water area would draw that water a second time.
        let Scene { ground, ways, .. } = &mut s;
        let water: Vec<_> = ground.iter().filter(|g| g.what.wet()).collect();
        for w in ways.iter_mut() {
            if !matches!(w.what.way, Way::River | Way::Stream) {
                continue;
            }
            let near: Vec<_> = water
                .iter()
                .filter(|g| {
                    let (a, b) = (g.bounds, w.bounds);
                    (a.x - b.x).hypot(a.y - b.y) <= a.r + b.r
                })
                .map(|g| g.rings.as_slice())
                .collect();
            if !near.is_empty() {
                w.rings = w.rings.iter().flat_map(|r| dry(r, &near)).collect();
            }
        }
        let mut open: HashSet<(i16, i16)> = tunnels
            .iter()
            .flat_map(|(_, rings)| rings.iter())
            .filter(|l| !l.is_empty())
            .flat_map(|l| [(l[0].x, l[0].y), (l[l.len() - 1].x, l[l.len() - 1].y)])
            .collect();
        if !open.is_empty() {
            let reached: HashSet<_> = surface
                .iter()
                .flat_map(|rings| rings.iter().flatten())
                .map(|p| (p.x, p.y))
                .filter(|p| open.contains(p))
                .collect();
            open = reached;
        }
        for &(way, ref rings) in &tunnels {
            let w = s.ways[way].what;
            for (ring, line) in rings.iter().enumerate() {
                let n = line.len();
                if n < 2 {
                    continue;
                }
                let pts = &s.ways[way].rings[ring];
                for (end, from) in [(0, 1), (n - 1, n - 2)] {
                    let p = &line[end];
                    // One in the buffer around the tile is the neighbour's.
                    let inside = (0..way_extent).contains(&i32::from(p.x))
                        && (0..way_extent).contains(&i32::from(p.y));
                    if !inside || !open.contains(&(p.x, p.y)) {
                        continue;
                    }
                    let (a, b) = (pts[from], pts[end]);
                    let len = (b[0] - a[0]).hypot(b[1] - a[1]).max(1e-9);
                    s.portals.push(Portal {
                        p: b,
                        out: [(b[0] - a[0]) / len, (b[1] - a[1]) / len],
                        way: w.way,
                        width: w.width,
                    });
                }
            }
        }
        // Road tunnels to drive through, whole, before a way over them cuts their dashes.
        let bores: Vec<Bore> = tunnels
            .iter()
            .filter(|&&(way, _)| !matches!(s.ways[way].what.way, Way::Rail))
            .flat_map(|&(way, ref rings)| {
                let w = &s.ways[way];
                rings
                    .iter()
                    .zip(&w.rings)
                    .filter(|(l, _)| l.len() > 1)
                    .map(|(l, pts)| Bore {
                        line: pts.clone(),
                        width: w.what.width,
                        mouth: [&l[0], &l[l.len() - 1]].map(|p| open.contains(&(p.x, p.y))),
                        way: w.what.way as u8,
                    })
            })
            .collect();
        if !tunnels.is_empty() {
            let over = Over::new(&s.ways, OVER_M / m);
            for &(way, _) in &tunnels {
                let rings = &s.ways[way].rings;
                let bare: Vec<_> = rings.iter().map(|r| over.bare(r)).collect();
                if bare.iter().any(Option::is_some) {
                    let kept = bare
                        .into_iter()
                        .zip(rings)
                        .flat_map(|(b, r)| b.unwrap_or_else(|| vec![r.clone()]));
                    s.ways[way].rings = kept.collect();
                }
            }
        }
        // Each end that joins another raised way: its deck, which end, and
        // where on what it joins; and the ends that meet only other ends,
        // by vertex.
        let mut joined = Vec::new();
        let mut tips: HashMap<(i16, i16), Vec<(usize, usize)>> = HashMap::new();
        for &(way, ref rings) in &raised {
            let h = s.ways[way].what.deck;
            for (ring, line) in rings.iter().enumerate() {
                let (Some(a), Some(b)) = (line.first(), line.last()) else {
                    continue;
                };
                if line.len() < 2 {
                    continue;
                }
                // Cut at the tile's buffer, it goes on in the neighbour at
                // its full height. Where ways meet it stands at the one that
                // goes on through, or the lowest of those ending there. Alone,
                // it joins a raised way it runs into along its line, else it
                // comes down to the ground.
                let end = |p: &TilePoint, from: &TilePoint| {
                    let cut = [p.x, p.y].iter().any(|&v| v == edge.0 || v == edge.1);
                    if cut {
                        return (h, None);
                    }
                    let through = match lowest.get(&(p.x, p.y)) {
                        Some(&(_, _, through)) if through < f32::MAX => Some(through),
                        Some(&(low, ways, _)) if ways > 1 => return (low, None),
                        _ => None,
                    };
                    match joins(&s.ways, &raised, way, (p, from), through, way_extent) {
                        Some(j) => (j.h, Some(j)),
                        None => (through.unwrap_or(0.0), None),
                    }
                };
                let ends = [end(a, &line[1]), end(b, &line[line.len() - 2])];
                let line = &s.ways[way].rings[ring];
                let mut along = vec![0.0];
                let mut within = [f32::MAX, f32::MIN];
                for w in line.windows(2) {
                    let s0 = along[along.len() - 1];
                    let len = (w[1][0] - w[0][0]).hypot(w[1][1] - w[0][1]);
                    if let Some((t0, t1)) = within_tile(w[0], w[1]) {
                        within = [within[0].min(s0 + t0 * len), within[1].max(s0 + t1 * len)];
                    }
                    along.push(s0 + len);
                }
                joined.extend(ends.iter().enumerate().filter_map(|(e, (_, j))| {
                    j.as_ref().map(|j| (s.decks.len(), e, j.way, j.ring, j.s))
                }));
                for (e, p) in [a, b].into_iter().enumerate() {
                    let ending = lowest
                        .get(&(p.x, p.y))
                        .is_some_and(|v| v.1 > 1 && v.2 == f32::MAX);
                    if ending {
                        tips.entry((p.x, p.y)).or_default().push((s.decks.len(), e));
                    }
                }
                s.decks.push(Deck {
                    way,
                    ring,
                    ends: ends.map(|(h, _)| h),
                    inset: [0.0; 2],
                    along,
                    within,
                    lift: Vec::new(),
                });
            }
        }
        // An end that joins a way stands as that way does there, and so
        // already from where it first runs on that way's deck, back onto
        // the way it goes on from where it does so all its length.
        let mut stands = Vec::new();
        let mut onto = vec![Vec::new(); s.decks.len()];
        for &(i, e, way, ring, at) in &joined {
            let Some(j) = s.decks.iter().position(|d| (d.way, d.ring) == (way, ring)) else {
                continue;
            };
            let o = &s.decks[j];
            let len = o.along[o.along.len() - 1];
            let h = rise(o.ends, o.inset, s.ways[way].what.deck, m, at, len);
            let other = &s.ways[way];
            let mut next = vec![(i, e)];
            let mut seen = Vec::new();
            while let Some((k, e)) = next.pop() {
                if seen.contains(&k) {
                    continue;
                }
                seen.push(k);
                onto[j].push(k as u32);
                let d = &s.decks[k];
                let line = &s.ways[d.way].rings[d.ring];
                let inset = alongside(line, e, &other.rings[ring], other.what.width / 2.0 / m);
                let len = d.along[d.along.len() - 1];
                let p = if e == 0 {
                    line[line.len() - 1]
                } else {
                    line[0]
                };
                let unit = way_extent as f32;
                let tip = ((p[0] * unit).round() as i16, (p[1] * unit).round() as i16);
                let raised = lowest.get(&tip).is_some_and(|v| v.0 > 0.0);
                if inset < len || !raised || !tips.contains_key(&tip) {
                    // All along it but its other end on the ground: room to
                    // come down there at the usual slope.
                    let room = (h - d.ends[1 - e]).abs() / (RAMP * m);
                    let inset = if inset < len {
                        inset
                    } else {
                        (len - room).max(0.0)
                    };
                    stands.push((k, e, h, inset));
                    continue;
                }
                stands.push((k, e, h, len));
                stands.push((k, 1 - e, h, 0.0));
                next.extend(tips[&tip].iter().filter(|&&(j, _)| j != k));
            }
        }
        for (i, e, h, inset) in stands {
            (s.decks[i].ends[e], s.decks[i].inset[e]) = (h, inset);
        }
        if let Some(key) = key {
            bridges::lift(&mut s.decks, &s.ways, key, m);
        }
        if light {
            return s.lighten();
        }
        s.ground.sort_by_key(|g| g.what.wet());
        s.buildings.shrink_to_fit();
        let slabs = s
            .decks
            .iter()
            .zip(onto)
            .map(|(d, joined)| {
                let w = &s.ways[d.way];
                Slab {
                    line: w.rings[d.ring].clone(),
                    width: w.what.width,
                    high: w.what.deck,
                    deck: d.clone(),
                    joined,
                }
            })
            .collect();
        s.blocks = Arc::new(
            Blocks::new(&s.buildings, slabs, bores, building_extent).with_streams(streams),
        );
        s.cells = Cells::new(&s.buildings);
        s
    }

    /// Only what the mid band draws: its roads with their decks, and the
    /// buildings over `MID_TOP` with their places among all.
    fn lighten(mut self) -> Self {
        // Each way's place among those kept.
        let mut kept = 0..;
        let at: Vec<_> = (self.ways.iter())
            .map(|w| mid_way(&w.what).then(|| kept.next()).flatten())
            .collect();
        self.decks.retain_mut(|d| match at[d.way] {
            Some(k) => {
                d.way = k;
                true
            }
            None => false,
        });
        let mut ways = at.iter();
        self.ways
            .retain(|_| ways.next().is_some_and(Option::is_some));
        self.portals = Vec::new();
        self.ids = (0..)
            .zip(&self.buildings)
            .filter(|(_, b)| b.top > MID_TOP)
            .map(|(i, _)| i)
            .collect();
        self.buildings.retain(|b| b.top > MID_TOP);
        self.ways.shrink_to_fit();
        self.decks.shrink_to_fit();
        self.buildings.shrink_to_fit();
        self
    }

    fn add_label(&mut self, f: &Feature, renderer: &Renderer, scale: f32) {
        if f.layer_name.as_ref() == "poi"
            && !(text(f, "class") == "railway"
                && matches!(text(f, "subclass"), "station" | "halt" | "tram_stop"))
        {
            return;
        }
        let Some(rule) = renderer
            .styler()
            .get_style_for(&f.layer_name, &f.properties)
        else {
            return;
        };
        let Some(p) = f.points.first().and_then(|r| r.first()) else {
            return;
        };
        if rule.style_type != StyleType::Symbol {
            return;
        }
        if let Some(text) = extract_label(&f.properties, renderer.language()) {
            self.labels.push(Label {
                text,
                p: [p.x as f32 * scale, p.y as f32 * scale],
                // Lifted toward the text color to stand out of the dots.
                color: mix(rule.color, renderer.styler().palette().fg, 0.5),
                kind: extract_kind(&f.layer_name, &f.properties),
                sort: (rule.label_priority, extract_sort(&f.properties)),
                min_zoom: rule.min_zoom.unwrap_or(0.0),
            });
        }
    }

    fn add_building(&mut self, f: &Feature, extent: i32) {
        if matches!(f.properties.get("hide_3d"), Some(PropertyValue::Bool(true))) {
            return;
        }
        let top = number(f, "render_height").unwrap_or(5.0) as f32;
        let base = number(f, "render_min_height").unwrap_or(0.0) as f32;
        let mut current: Option<Building> = None;
        for ring in f.points.iter() {
            let mut ring = ring.as_slice();
            while let [first, .., last] = ring
                && (first.x, first.y) == (last.x, last.y)
            {
                ring = &ring[..ring.len() - 1];
            }
            if ring.len() < 3 {
                continue;
            }
            let outer = area2(ring) > 0;
            if outer {
                self.buildings.extend(current.take());
            } else if current.is_none() {
                continue;
            }
            let verts = vertices(ring, extent);
            if outer {
                let (mut lo, mut hi) = ([f32::MAX; 2], [f32::MIN; 2]);
                for v in &verts {
                    for k in 0..2 {
                        lo[k] = lo[k].min(v.p[k]);
                        hi[k] = hi[k].max(v.p[k]);
                    }
                }
                // Wholly in the tile's margin: the neighbour draws it.
                if hi[0] < 0.0 || hi[1] < 0.0 || lo[0] > 1.0 || lo[1] > 1.0 {
                    continue;
                }
                current = Some(Building {
                    // Few buildings have holes.
                    rings: Vec::with_capacity(1),
                    bounds: Bounds {
                        x: (lo[0] + hi[0]) / 2.0,
                        y: (lo[1] + hi[1]) / 2.0,
                        r: (hi[0] - lo[0]).hypot(hi[1] - lo[1]) / 2.0,
                    },
                    base,
                    top: top.max(base + 1.0),
                });
            }
            if let Some(b) = &mut current {
                b.rings.push(verts);
            }
        }
        self.buildings.extend(current);
    }
}

/// Whether `p` lies inside the polygon of `rings`, holes left out.
fn inside(p: [f32; 2], rings: &[Vec<[f32; 2]>]) -> bool {
    let mut odd = false;
    for r in rings {
        for (i, &a) in r.iter().enumerate() {
            let b = r[(i + 1) % r.len()];
            if (a[1] > p[1]) != (b[1] > p[1])
                && p[0] < a[0] + (p[1] - a[1]) * (b[0] - a[0]) / (b[1] - a[1])
            {
                odd = !odd;
            }
        }
    }
    odd
}

/// The pieces of `line` outside every polygon of `areas`, cut where it
/// crosses their edges.
fn dry(line: &[[f32; 2]], areas: &[&[Vec<[f32; 2]>]]) -> Vec<Vec<[f32; 2]>> {
    let mut pieces = Vec::new();
    let mut piece: Vec<[f32; 2]> = Vec::new();
    let mut ts = Vec::new();
    for pair in line.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        let d = [b[0] - a[0], b[1] - a[1]];
        ts.clear();
        ts.extend([0.0, 1.0]);
        for r in areas.iter().flat_map(|rings| rings.iter()) {
            for (i, &p) in r.iter().enumerate() {
                let q = r[(i + 1) % r.len()];
                if p[0].max(q[0]) < a[0].min(b[0])
                    || p[0].min(q[0]) > a[0].max(b[0])
                    || p[1].max(q[1]) < a[1].min(b[1])
                    || p[1].min(q[1]) > a[1].max(b[1])
                {
                    continue;
                }
                let e = [q[0] - p[0], q[1] - p[1]];
                let den = d[0] * e[1] - d[1] * e[0];
                if den == 0.0 {
                    continue;
                }
                let w = [p[0] - a[0], p[1] - a[1]];
                let (t, u) = (
                    (w[0] * e[1] - w[1] * e[0]) / den,
                    (w[0] * d[1] - w[1] * d[0]) / den,
                );
                if (0.0..=1.0).contains(&t) && (0.0..=1.0).contains(&u) {
                    ts.push(t);
                }
            }
        }
        ts.sort_by(f32::total_cmp);
        for t in ts.windows(2) {
            let (p, q) = (lerp(a, b, t[0]), lerp(a, b, t[1]));
            let mid = lerp(a, b, (t[0] + t[1]) / 2.0);
            if areas.iter().any(|rings| inside(mid, rings)) {
                if piece.len() >= 2 {
                    pieces.push(std::mem::take(&mut piece));
                }
                piece.clear();
                continue;
            }
            if piece.last() != Some(&p) {
                piece.push(p);
            }
            piece.push(q);
        }
    }
    if piece.len() >= 2 {
        pieces.push(piece);
    }
    pieces
}

fn vertices(ring: &[TilePoint], extent: i32) -> Vec<Vertex> {
    // Off every street grid, so a building's four walls all differ.
    let sun = (-0.82_f32, 0.57_f32);
    let n = ring.len();
    let scale = 1.0 / extent as f32;
    let outside = |v: i32| v < 0 || v > extent;
    (0..n)
        .map(|i| {
            let (prev, p, next) = (&ring[(i + n - 1) % n], &ring[i], &ring[(i + 1) % n]);
            let d = |a: i16, b: i16| f32::from(a) - f32::from(b);
            let (ex, ey) = (d(next.x, p.x), d(next.y, p.y));
            let (qx, qy) = (d(p.x, prev.x), d(p.y, prev.y));
            let (len, qlen) = (ex.hypot(ey).max(1e-6), qx.hypot(qy).max(1e-6));
            let turn = (ex * qx + ey * qy) / (len * qlen);
            Vertex {
                p: [p.x as f32 * scale, p.y as f32 * scale],
                // The outward normal, y down: (ey, -ex).
                light: (ey * sun.0 - ex * sun.1) / len,
                cut: (p.x == next.x && outside(p.x.into()))
                    || (p.y == next.y && outside(p.y.into())),
                corner: turn < 0.87,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::map::styler::{Schema, Styler};
    use crate::map::tile::decode;
    use crate::theme::ThemeId;

    const SHINJUKU: &[u8] = include_bytes!("../../../../tests/fixtures/shinjuku-14-14549-6451.pbf");

    fn renderer() -> Renderer {
        let styler = Arc::new(Styler::new(ThemeId::Dark, Schema::OpenMapTiles));
        Renderer::new(styler, "en".to_string(), 200, 120)
    }

    fn shinjuku() -> Scene {
        Scene::new(&decode::decode(SHINJUKU), &renderer(), 1990.0)
    }

    #[test]
    fn a_light_scene_holds_what_the_mid_band_draws_and_little_else() {
        use super::super::roads::MID_WAYS;

        for way in WAYS {
            let l = |major, tunnel| Line {
                way,
                major,
                width: 0.0,
                deck: 0.0,
                tunnel,
            };
            assert_eq!(
                mid_way(&l(false, false)),
                MID_WAYS.contains(&way),
                "{way:?}"
            );
            assert!(!mid_way(&l(true, false)) && !mid_way(&l(false, true)));
        }

        let key = TileKey {
            z: 14,
            x: 14549,
            y: 6451,
        };
        let tile = decode::decode(SHINJUKU);
        let full = Scene::at(&tile, &renderer(), &key);
        let light = Scene::light(&tile, &renderer(), &key);
        let tall: Vec<_> = (0..)
            .zip(&full.buildings)
            .filter(|(_, b)| b.top > MID_TOP)
            .collect();
        assert!(tall.len() > 10, "{}", tall.len());
        assert_eq!(
            light.ids,
            tall.iter().map(|(i, _)| *i).collect::<Vec<u32>>()
        );
        assert_eq!(light.buildings.len(), tall.len());
        for (b, (_, f)) in light.buildings.iter().zip(&tall) {
            assert_eq!(format!("{:?}", b.rings), format!("{:?}", f.rings));
            assert_eq!(format!("{:?}", b.bounds), format!("{:?}", f.bounds));
            assert_eq!((b.base, b.top), (f.base, f.top));
        }
        let mid =
            |w: &&Shape<Line>| !w.what.major && !w.what.tunnel && MID_WAYS.contains(&w.what.way);
        let ways: Vec<_> = full.ways.iter().filter(mid).collect();
        assert!(!ways.is_empty());
        assert_eq!(light.ways.len(), ways.len());
        for (w, f) in light.ways.iter().zip(&ways) {
            assert_eq!(w.what, f.what);
            assert_eq!(w.rings, f.rings);
            assert_eq!(format!("{:?}", w.bounds), format!("{:?}", f.bounds));
        }
        assert!(full.ids.is_empty());
        assert!(
            light.bytes() * 20 < full.bytes(),
            "{} {}",
            light.bytes(),
            full.bytes()
        );
    }

    #[test]
    fn shinjuku_has_its_towers() {
        let scene = shinjuku();
        assert!(scene.buildings.iter().any(|b| b.top > 200.0));
    }

    #[test]
    fn every_building_stands() {
        let scene = shinjuku();
        assert!(!scene.buildings.is_empty());
        for b in &scene.buildings {
            assert!(b.top > b.base, "{} > {}", b.top, b.base);
            assert!(b.rings[0].len() >= 3);
            assert!(b.bounds.r > 0.0);
        }
    }

    #[test]
    fn buildings_overlap_the_tile() {
        for b in &shinjuku().buildings {
            let Bounds { x, y, r } = b.bounds;
            assert!(x + r >= 0.0 && y + r >= 0.0 && x - r <= 1.0 && y - r <= 1.0);
        }
    }

    #[test]
    fn shinjuku_has_main_roads_rails_and_streets() {
        let scene = shinjuku();
        for way in [Way::Main, Way::Rail, Way::Street] {
            assert!(scene.ways.iter().any(|w| w.what.way == way), "{way:?}");
        }
    }

    #[test]
    fn roads_paint_in_class_order() {
        let roads = &WAYS[2..];
        assert!(roads.windows(2).all(|w| w[0].min_zoom() >= w[1].min_zoom()));
    }

    #[test]
    fn shinjuku_has_place_or_station_labels() {
        let scene = shinjuku();
        assert!(!scene.labels.is_empty());
        assert!(scene.labels.iter().all(|l| !l.text.is_empty()));
        assert!(scene.labels.iter().any(|l| l.text == "Shinjuku"));
    }

    #[test]
    fn water_lies_over_green() {
        let scene = shinjuku();
        let first_water = scene.ground.iter().position(|g| g.what == Ground::Water);
        if let Some(i) = first_water {
            assert!(scene.ground[i..].iter().all(|g| g.what == Ground::Water));
        }
    }

    #[test]
    fn hidden_layers_are_left_out() {
        let mut r = renderer();
        r.set_layer_visible("building", false);
        let scene = Scene::new(&decode::decode(SHINJUKU), &r, 1990.0);
        assert!(scene.buildings.is_empty());
        assert!(!scene.ways.is_empty());
    }

    /// A tile with one straight line per set of properties in its
    /// `transportation` layer.
    fn roads(lines: &[&[(&str, &str)]]) -> DecodedTile {
        use crate::map::tile::Props;

        use crate::map::tile::decode::TileLayer;

        let features = lines
            .iter()
            .enumerate()
            .map(|(i, props)| {
                let mut p = Props::new();
                p.insert(
                    Arc::from("$type"),
                    PropertyValue::String("LineString".into()),
                );
                for &(k, v) in *props {
                    let v = match v.parse::<f64>() {
                        Ok(n) => PropertyValue::Number(n),
                        Err(_) => PropertyValue::String(v.into()),
                    };
                    p.insert(Arc::from(k), v);
                }
                let y = 100 + 50 * i as i16;
                Feature {
                    layer_name: Arc::from("transportation"),
                    properties: Arc::new(p),
                    points: Arc::new(vec![vec![TilePoint { x: 0, y }, TilePoint { x: 4096, y }]]),
                    min_x: 0.0,
                    max_x: 4096.0,
                    min_y: f64::from(y),
                    max_y: f64::from(y),
                }
            })
            .collect();
        let mut tile = DecodedTile::empty();
        tile.layers.insert(
            "transportation".to_string(),
            TileLayer {
                extent: 4096,
                tree: rstar::RTree::bulk_load(features),
            },
        );
        tile
    }

    #[test]
    fn the_far_ground_keeps_motorways_trunks_and_primaries() {
        let tile = roads(&[
            &[("class", "motorway")],
            &[("class", "trunk")],
            &[("class", "primary")],
            &[("class", "secondary")],
            &[("class", "tertiary")],
            &[("class", "rail")],
            &[("class", "motorway"), ("ramp", "1")],
            &[("class", "primary"), ("brunnel", "tunnel")],
        ]);
        let mut far: Vec<Way> = major_roads(&tile, &renderer())
            .iter()
            .map(|r| r.what)
            .collect();
        far.sort_by_key(|&w| w as u8);
        assert_eq!(far, [Way::Main, Way::Main, Way::Motorway]);
        // Near tiles hold them all, the tunnel too, and know which go on.
        let scene = Scene::new(&tile, &renderer(), 1990.0);
        assert_eq!(scene.ways.len(), 8);
        assert_eq!(scene.ways.iter().filter(|w| w.what.major).count(), 3);
        let mut hidden = renderer();
        hidden.set_layer_visible("transportation", false);
        assert!(major_roads(&tile, &hidden).is_empty());
    }

    #[test]
    fn hide_3d_buildings_are_skipped_and_heights_default() {
        use crate::map::tile::Props;

        use crate::map::tile::decode::TileLayer;

        let square = |hide: bool, height: Option<f64>| {
            let mut props = Props::new();
            props.insert(Arc::from("$type"), PropertyValue::String("Polygon".into()));
            if hide {
                props.insert(Arc::from("hide_3d"), PropertyValue::Bool(true));
            }
            if let Some(h) = height {
                props.insert(Arc::from("render_height"), PropertyValue::Number(h));
            }
            let ring = [(100, 100), (200, 100), (200, 200), (100, 200)]
                .map(|(x, y)| TilePoint { x, y })
                .to_vec();
            Feature {
                layer_name: Arc::from("building"),
                properties: Arc::new(props),
                points: Arc::new(vec![ring]),
                min_x: 100.0,
                max_x: 200.0,
                min_y: 100.0,
                max_y: 200.0,
            }
        };
        let mut tile = DecodedTile::empty();
        tile.layers.insert(
            "building".to_string(),
            TileLayer {
                extent: 4096,
                tree: rstar::RTree::bulk_load(vec![square(true, Some(40.0)), square(false, None)]),
            },
        );
        let scene = Scene::new(&tile, &renderer(), 1990.0);
        assert_eq!(scene.buildings.len(), 1);
        assert_eq!(
            (scene.buildings[0].base, scene.buildings[0].top),
            (0.0, 5.0)
        );
    }

    #[test]
    fn a_light_scene_holds_the_mid_roads_decks_as_high_as_their_known_bridge() {
        use crate::map::tile::Props;
        use crate::map::tile::decode::TileLayer;

        // Rainbow Bridge's main span: its lower road at layer 3, a mid
        // road, under the expressway at layer 4.
        let key = TileKey {
            z: 14,
            x: 14552,
            y: 6454,
        };
        let span = [
            [139.767127, 35.635215],
            [139.766306, 35.635475],
            [139.760667, 35.637263],
        ];
        let road = |class: &str, layer: f64| {
            let mut props = Props::new();
            for (k, v) in [
                ("$type", "LineString"),
                ("class", class),
                ("brunnel", "bridge"),
            ] {
                props.insert(Arc::from(k), PropertyValue::String(v.into()));
            }
            props.insert(Arc::from("layer"), PropertyValue::Number(layer));
            let ring: Vec<_> = span
                .iter()
                .map(|&[lon, lat]| {
                    let t = crate::geo::ll2tile(lon, lat, key.z);
                    TilePoint {
                        x: ((t.x - f64::from(key.x)) * 4096.0) as i16,
                        y: ((t.y - f64::from(key.y)) * 4096.0) as i16,
                    }
                })
                .collect();
            let xs = ring.iter().map(|p| f64::from(p.x));
            let ys = ring.iter().map(|p| f64::from(p.y));
            Feature {
                layer_name: Arc::from("transportation"),
                properties: Arc::new(props),
                min_x: xs.clone().fold(f64::MAX, f64::min),
                max_x: xs.fold(f64::MIN, f64::max),
                min_y: ys.clone().fold(f64::MAX, f64::min),
                max_y: ys.fold(f64::MIN, f64::max),
                points: Arc::new(vec![ring]),
            }
        };
        let mut tile = DecodedTile::empty();
        tile.layers.insert(
            "transportation".to_string(),
            TileLayer {
                extent: 4096,
                tree: rstar::RTree::bulk_load(vec![road("motorway", 4.0), road("secondary", 3.0)]),
            },
        );
        // Each mid road's deck, by its line rather than its place.
        let decks = |s: &Scene| -> Vec<String> {
            (s.decks.iter())
                .filter(|d| mid_way(&s.ways[d.way].what))
                .map(|d| {
                    format!(
                        "{:?} {:?}",
                        s.ways[d.way].rings,
                        Deck {
                            way: 0,
                            ..d.clone()
                        }
                    )
                })
                .collect()
        };
        let full = Scene::at(&tile, &renderer(), &key);
        let light = Scene::light(&tile, &renderer(), &key);
        assert_eq!(full.decks.len(), 2);
        let lifted = |s: &Scene| {
            (s.decks.iter()).any(|d| mid_way(&s.ways[d.way].what) && !d.lift.is_empty())
        };
        assert!(lifted(&full));
        assert_eq!(decks(&light), decks(&full));
        assert_eq!(light.ways.len(), 1);
    }

    /// A feature of `layer` with `class`, as a line or a polygon of `ring`.
    fn water_feature(layer: &str, class: &str, ring: &[(i16, i16)]) -> Feature {
        use crate::map::tile::Props;

        let kind = if layer == "water" {
            "Polygon"
        } else {
            "LineString"
        };
        let mut p = Props::new();
        p.insert(Arc::from("$type"), PropertyValue::String(kind.into()));
        p.insert(Arc::from("class"), PropertyValue::String(class.into()));
        let (xs, ys) = (
            ring.iter().map(|q| f64::from(q.0)),
            ring.iter().map(|q| f64::from(q.1)),
        );
        Feature {
            layer_name: Arc::from(layer),
            properties: Arc::new(p),
            points: Arc::new(vec![
                ring.iter().map(|&(x, y)| TilePoint { x, y }).collect(),
            ]),
            min_x: xs.clone().fold(f64::MAX, f64::min),
            max_x: xs.fold(f64::MIN, f64::max),
            min_y: ys.clone().fold(f64::MAX, f64::min),
            max_y: ys.fold(f64::MIN, f64::max),
        }
    }

    #[test]
    fn waterways_are_as_wide_as_their_class_is_guessed() {
        let width = |class: &str| {
            let f = water_feature("waterway", class, &[(0, 0), (10, 0)]);
            line("waterway", &f).unwrap()
        };
        let [river, canal, stream, ditch, drain] =
            ["river", "canal", "stream", "ditch", "drain"].map(width);
        assert!(river.width > canal.width && canal.width > stream.width);
        assert!(stream.width > ditch.width && ditch.width > 0.0);
        assert_eq!(drain.width, ditch.width);
        // A ditch is drawn as a stream is, not as a river.
        assert_eq!((ditch.way, drain.way), (Way::Stream, Way::Stream));
    }

    #[test]
    fn a_river_line_is_left_out_inside_its_area_and_kept_outside() {
        use crate::map::tile::decode::TileLayer;

        let area = water_feature(
            "water",
            "river",
            &[
                (1000, 1000),
                (3000, 1000),
                (3000, 3000),
                (1000, 3000),
                (1000, 1000),
            ],
        );
        let river = water_feature(
            "waterway",
            "river",
            &[(0, 2000), (2000, 2000), (4096, 2000)],
        );
        let mut tile = DecodedTile::empty();
        for (name, f) in [("water", area), ("waterway", river)] {
            tile.layers.insert(
                name.to_string(),
                TileLayer {
                    extent: 4096,
                    tree: rstar::RTree::bulk_load(vec![f]),
                },
            );
        }
        let scene = Scene::new(&tile, &renderer(), 1990.0);
        let rings: Vec<_> = scene
            .ways
            .iter()
            .filter(|w| w.what.way == Way::River)
            .flat_map(|w| &w.rings)
            .collect();
        let len: f32 = rings
            .iter()
            .flat_map(|r| r.windows(2))
            .map(|p| (p[1][0] - p[0][0]).hypot(p[1][1] - p[0][1]))
            .sum();
        assert!((len - 2096.0 / 4096.0).abs() < 1e-4, "{len}");
        let (lo, hi) = (1000.0 / 4096.0 + 1e-4, 3000.0 / 4096.0 - 1e-4);
        for p in rings.iter().flat_map(|r| r.windows(2)) {
            let mid = (p[0][0] + p[1][0]) / 2.0;
            assert!(!(lo..hi).contains(&mid), "{p:?}");
        }
    }
    #[test]
    fn a_waterway_answers_as_drawn_and_into_its_area_with_no_gap() {
        use crate::map::tile::decode::TileLayer;

        let area = water_feature(
            "water",
            "lake",
            &[
                (2000, 1000),
                (4000, 1000),
                (4000, 3000),
                (2000, 3000),
                (2000, 1000),
            ],
        );
        let river = water_feature("waterway", "river", &[(0, 2000), (3000, 2000)]);
        let ditch = water_feature("waterway", "ditch", &[(0, 500), (4000, 500)]);
        let mut culvert = water_feature("waterway", "stream", &[(0, 3500), (4000, 3500)]);
        let mut props = (*culvert.properties).clone();
        props.insert(Arc::from("brunnel"), PropertyValue::String("tunnel".into()));
        culvert.properties = Arc::new(props);
        let mut tile = DecodedTile::empty();
        tile.layers.insert(
            "water".to_string(),
            TileLayer {
                extent: 4096,
                tree: rstar::RTree::bulk_load(vec![area]),
            },
        );
        tile.layers.insert(
            "waterway".to_string(),
            TileLayer {
                extent: 4096,
                tree: rstar::RTree::bulk_load(vec![river, ditch, culvert]),
            },
        );
        let m = 1000.0;
        let scene = Scene::new(&tile, &renderer(), m);
        // The ground falls 100 m eastward across the tile.
        let ground = |p: [f32; 2]| 100.0 * (1.0 - p[0]);
        let at = |x: f64, y: f64| scene.blocks.stream([x / 4096.0, y / 4096.0], m, ground);
        let (width, surface, along) = at(1000.0, 2000.0).unwrap();
        assert_eq!(
            width,
            line("waterway", &water_feature("waterway", "river", &[]))
                .unwrap()
                .width
        );
        assert!(
            (surface - ground([1000.0 / 4096.0, 0.0])).abs() < 1e-3,
            "{surface}"
        );
        assert_eq!(along, [1.0, 0.0]);
        // Level across: 8 m off its middle, the middle's surface.
        let off = at(1000.0, 2000.0 + 8.0 / m as f64 * 4096.0).unwrap().1;
        assert!((off - surface).abs() < 1e-3, "{off} {surface}");
        assert_eq!(
            at(1000.0, 2000.0 + 12.0 / m as f64 * 4096.0),
            None,
            "past its bank"
        );
        // Its band is not drawn in the lake, but it answers there.
        for x in [1990.0, 2000.0, 2010.0, 2500.0] {
            assert!(at(x, 2000.0).is_some(), "{x}");
        }
        assert_eq!(at(1000.0, 500.0), None, "a ditch");
        assert_eq!(at(1000.0, 3500.0), None, "a culvert");
    }
}
