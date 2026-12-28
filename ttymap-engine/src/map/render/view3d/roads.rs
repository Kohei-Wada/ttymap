//! Roads in the 3D view: the near tiles' ways, and past them the mid
//! band's and the far ground's, thinning out into the fog.

use super::bridges::Known;
use super::camera::{
    CORNERS, Camera, Placement, ROUNDING, Surface, box_outside, clip, cross_near, hypot,
};
use super::cover::Patch;
use super::deck::{Deck, Laid, band, lerp, mitres};
use super::fog::Fog;
use super::globe::SEA_DENS;
use super::look::Colors;
use super::record::{self, Edge, MOUTH, Out, Segment};
use super::scene::{Scene, Shape, WAYS, Way};
use super::stream::level;
use super::terrain::{self, TileGround};
use super::{Bands, Painter};
use crate::theme::Color;
use crate::theme::palette::mix;
use std::ops::Range;

/// Dashes a tunnel's line takes along the camera's distance, and as many
/// gaps.
const DASHES: f32 = 60.0;
/// The most dashes one segment of a tunnel takes; a longer one gets
/// longer dashes.
const MAX_DASHES: usize = 512;

/// The dashes, `dash` metres long with gaps as long, along a segment
/// `len` metres long that starts `at` metres along its line: each as
/// the shares of the segment it starts and ends at.
fn dashes(at: f32, len: f32, dash: f32) -> impl Iterator<Item = (f32, f32)> {
    let dash = dash.max(len / MAX_DASHES as f32 / 2.0);
    let ok = len > 0.0 && dash > 0.0 && at.is_finite();
    let (k0, k1) = if ok {
        (
            (at / dash).floor() as i64,
            ((at + len) / dash).ceil() as i64,
        )
    } else {
        (0, 0)
    };
    let t = move |d: f64| ((d - f64::from(at)) / f64::from(len)).clamp(0.0, 1.0) as f32;
    (k0..k1)
        .filter(|k| k % 2 == 0)
        .map(move |k| {
            (
                t(k as f64 * f64::from(dash)),
                t((k + 1) as f64 * f64::from(dash)),
            )
        })
        .filter(|(a, b)| a < b)
}

/// Metres a portal stands, and the least it spans: a railway has no width.
const PORTAL_H: f32 = 6.0;
const PORTAL_W: f32 = 8.0;
/// Dots across under which a portal is left out: about two cells.
const PORTAL_DOTS: f32 = 4.0;

/// Whether a portal `half` metres across either way of its middle, `y`
/// ahead on the turned ground, spans `PORTAL_DOTS` when it stands as near
/// as the highest ground in sight would put it.
fn portal_seen(cam: &Camera, half: f32, y: f32) -> bool {
    2.0 * half * cam.f >= PORTAL_DOTS * cam.depth(y, cam.zhi).max(cam.near())
}

/// Fog past which a major road is left out: farther on, more and more
/// roads crowd into each row and pile up into level stripes, so the
/// smaller ones stop sooner.
fn road_fog(way: Way) -> f32 {
    match way {
        Way::Motorway => 0.6,
        _ => 0.3,
    }
}

/// Fog past which a known bridge's road is left out: as far as the far
/// ground shows, to the horizon. A bridge alone crowds no row, as the far
/// roads would.
const KNOWN_FOG: f32 = 1.0;

/// Whether deck `d`, of a way drawn as `way`, is on a known bridge and so
/// carries on as a line in the air past its end: not a path's, too small.
fn known(d: &Deck, way: Way) -> bool {
    !d.lift.is_empty() && way != Way::Path
}

/// Metres off a known bridge's way a far road's line may lie and still be
/// that way: a coarse tile moves a line that much.
const ON_KNOWN: f32 = 30.0;

/// Whether the segment from `a` to `b` (metres east and north) runs
/// along one of the `known` bridges' ways, within `ON_KNOWN` of it.
fn on_known(known: &[&Known], a: [f32; 2], b: [f32; 2]) -> bool {
    let off = |p: [f32; 2], s: &[[f32; 3]]| {
        let (e, q) = (
            [s[1][0] - s[0][0], s[1][1] - s[0][1]],
            [p[0] - s[0][0], p[1] - s[0][1]],
        );
        let t =
            ((q[0] * e[0] + q[1] * e[1]) / (e[0] * e[0] + e[1] * e[1]).max(1e-6)).clamp(0.0, 1.0);
        (q[0] - e[0] * t).hypot(q[1] - e[1] * t)
    };
    let near = |p: [f32; 2]| {
        known
            .iter()
            .any(|k| k.pts.windows(2).any(|s| off(p, s) <= ON_KNOWN))
    };
    near(a) && near(b) && near([(a[0] + b[0]) / 2.0, (a[1] + b[1]) / 2.0])
}

/// Camera distances of depth past which a way of the near tiles is left
/// out, or for the mid band's roads starts to thin out; as much farther
/// as the near range's floor in metres stretches it.
pub(super) fn way_end(cam: &Camera, way: Way) -> f32 {
    cam.seen(
        cam.stretch()
            * match way {
                Way::Path => 0.9,
                Way::Street => 1.4,
                Way::Tertiary => 1.8,
                Way::Main | Way::Rail | Way::Stream | Way::River => 2.3,
                Way::Motorway => 2.8,
            },
    )
}

/// The roads the mid band carries on past their end in the near tiles,
/// in paint order: tertiary ones, then secondary ones (the main roads
/// that are not major).
pub(super) const MID_WAYS: [Way; 2] = [Way::Tertiary, Way::Main];

/// Fog, thickening from a mid road's own end, past which it is left out;
/// it thins out all the way there. Looking along the ground, tertiary
/// roads are gone about where the near range ends, crowding the rows
/// there otherwise, and secondary ones reach on into the mid band.
fn mid_fog(way: Way) -> f32 {
    match way {
        Way::Tertiary => 0.3,
        _ => 0.45,
    }
}

/// Screen dots a road must span to be drawn as a band, else one line.
const BAND_DOTS: f32 = 4.0;

/// Which of a near way's segment to draw: up to the near range's end,
/// what carries on past it under the fog, or both.
#[derive(Clone, Copy, PartialEq)]
enum Part {
    Near,
    Beyond,
    Both,
}

/// What the segments of one near way share.
struct NearWay<'a> {
    place: Placement,
    lift: Option<TileGround<'a>>,
    /// Camera distances of depth past which it is left out.
    end: f32,
    color: Color,
    /// Its class, the index of its `Way` in `WAYS`.
    class: usize,
    /// Under the `fog`, the fog past which it is left out once it
    /// carries on past `end`, and its index in `MID_WAYS` if it thins
    /// out as the mid band's roads do; `None` where it stops at `end`.
    cut: Option<(f32, Option<usize>)>,
    fog: Option<Fog>,
}

/// Metres over its ground the plane a band is filled on stands, at most
/// half way up to the eye: the terrain bulges over a band's straight
/// quad, by metres where a road is cut into a hillside, and would hide
/// the fill, most of all seen along it from low down.
const BAND_LIFT: f32 = 3.0;

/// Density, in eighths, of a band's fill.
pub(super) const BAND_DENS: u8 = 2;

/// A band's quad (tile units): left start, left end, right end, right
/// start.
type Quad = [[f32; 2]; 4];

/// A line of a near way a frame draws: the `ring`th of the `way`th way
/// of the `tile`th near tile, what of it carries on past its end, and
/// its quads in [`Kerbs`].
struct Chosen {
    tile: usize,
    way: usize,
    ring: usize,
    /// Its place in the tile's `decks` when it is raised.
    deck: Option<usize>,
    cut: Option<(f32, Option<usize>)>,
    quads: Range<usize>,
}

/// The lines of one class of ways a frame draws, each with where it is
/// drawn as a band, worked out once for its fill and its kerbs, in space
/// kept from one frame to the next.
#[derive(Default)]
pub(super) struct Kerbs {
    offs: Vec<[f32; 2]>,
    depths: Vec<f32>,
    quads: Vec<Option<Quad>>,
    lines: Vec<Chosen>,
}

impl Kerbs {
    /// For each segment of `line` (tile units) a band's quad where the
    /// road `width` metres wide spans at least `BAND_DOTS` on screen,
    /// `None` where it stays a line, kept after those of the lines
    /// before it; none for a road with no width.
    fn of(
        &mut self,
        cam: &Camera,
        place: Placement,
        lift: Option<TileGround<'_>>,
        line: &[[f32; 2]],
        width: f32,
        end: f32,
    ) -> Range<usize> {
        let Kerbs {
            offs,
            depths,
            quads,
            ..
        } = self;
        let from = quads.len();
        let n = line.len();
        if width <= 0.0 || n < 2 {
            return from..from;
        }
        offs.clear();
        mitres(line, width / 2.0 / place.scale, offs);
        depths.clear();
        depths.extend(line.iter().map(|&p| {
            let turned = place.ground(cam, p);
            cam.depth(turned[1], terrain::z_at(cam, place, lift, p, turned))
        }));
        quads.extend((0..n - 1).map(|i| {
            // The nearer end decides: a long straight block runs on from it.
            let d = depths[i].min(depths[i + 1]);
            if d > cam.dist * end {
                return None;
            }
            let dots = width * cam.f / d.max(cam.near());
            (dots >= BAND_DOTS).then(|| band(line, offs, i))
        }));
        from..quads.len()
    }
}

/// The piece of a band's quad, and of its middle from `a` to `b`, from
/// `from` to `t` along it.
fn piece(
    quad: Quad,
    (a, b): ([f32; 2], [f32; 2]),
    from: f32,
    t: f32,
) -> (Quad, ([f32; 2], [f32; 2])) {
    (
        [
            lerp(quad[0], quad[1], from),
            lerp(quad[0], quad[1], t),
            lerp(quad[3], quad[2], t),
            lerp(quad[3], quad[2], from),
        ],
        (lerp(a, b, from), lerp(a, b, t)),
    )
}

/// Where the ground under each corner of a band's quad is read: under
/// the corner, or for a water band under its middle from `a` to `b`.
fn read_at(quad: Quad, centre: Option<([f32; 2], [f32; 2])>) -> Quad {
    match centre {
        Some((a, b)) => {
            let (s, e) = (level(a, b, 0.0), level(a, b, 1.0));
            [s, e, e, s]
        }
        None => quad,
    }
}

/// Whether all of the segment from `a` to `b` (tile units) lies deeper
/// than `end` camera distances, however high the ground under it: in
/// `lift`'s grid's range, or flat, and dropped by the earth's curve.
fn past(
    cam: &Camera,
    place: Placement,
    lift: Option<TileGround<'_>>,
    a: [f32; 2],
    b: [f32; 2],
    end: f32,
) -> bool {
    let middle = [(a[0] + b[0]) / 2.0, (a[1] + b[1]) / 2.0];
    let half = hypot(b[0] - a[0], b[1] - a[1]) / 2.0;
    // On the ground it lies within `r` of its middle.
    let r = place.stretch(middle, half) * half;
    let [x, y] = place.ground(cam, middle);
    let (lo, hi) = match lift.and_then(|g| Some((g.grid?, g.pivot))) {
        Some((g, pivot)) => (g.lo - pivot, g.hi - pivot),
        None => (0.0, 0.0),
    };
    // The curve drops the ground more the farther from where it bends.
    let bend = cam.bend();
    let from = hypot(x, y + bend.back);
    let drop = |d: f32| d * d / (2.0 * bend.r) - bend.base;
    let z = if cam.sin_p >= 0.0 {
        hi - drop((from - r).max(0.0))
    } else {
        lo - drop(from + r)
    };
    let least = cam.depth(y, z) - r * cam.cos_p.abs();
    let size = y.abs() + r + (z - cam.zp).abs() + cam.dist * (1.0 + end);
    least - ROUNDING * size > cam.dist * end
}

/// Whether no dot of the segment from `a` to `b` (tile units) short of
/// `end` camera distances can be on screen, however high the ground
/// under it. Every point of it lies in a box: within `r` of its middle
/// across, and up and down between the lowest ground of `lift`'s grid
/// dropped the most the earth's curve drops anything that far out and
/// the highest dropped the least. The box being wholly outside one side
/// of the view, its corners all are; slack for rounding.
fn unseen(
    cam: &Camera,
    place: Placement,
    lift: Option<TileGround<'_>>,
    a: [f32; 2],
    b: [f32; 2],
    end: f32,
) -> bool {
    let middle = [(a[0] + b[0]) / 2.0, (a[1] + b[1]) / 2.0];
    let half = hypot(b[0] - a[0], b[1] - a[1]) / 2.0;
    let r = place.stretch(middle, half) * half;
    let [x, y] = place.ground(cam, middle);
    let (lo, hi) = match lift.and_then(|g| Some((g.grid?, g.pivot))) {
        Some((g, pivot)) => (g.lo - pivot, g.hi - pivot),
        None => (0.0, 0.0),
    };
    let bend = cam.bend();
    let from = hypot(x, y + bend.back);
    let drop = |d: f32| d * d / (2.0 * bend.r) - bend.base;
    let (lo, hi) = (lo - drop(from + r), hi - drop((from - r).max(0.0)));
    let slack = ROUNDING * (hypot(x, y) + r + lo.abs().max(hi.abs()) + cam.dist * (1.0 + end));
    let r = r + slack;
    let square = [[-r, -r], [r, -r], [r, r], [-r, r]].map(|[u, v]| [x + u, y + v]);
    box_outside(cam, &square, lo - slack, hi + slack, cam.dist * end)
}

/// Inverse depth as `a*x + b*y + c` through the first three points of
/// `pts` that span a triangle.
pub(super) fn plane_of(pts: &[(f32, f32, f32)]) -> Option<[f32; 3]> {
    let p0 = pts[0];
    for j in 1..pts.len() {
        for k in j + 1..pts.len() {
            let (p1, p2) = (pts[j], pts[k]);
            let (ux, uy, uz) = (p1.0 - p0.0, p1.1 - p0.1, p1.2 - p0.2);
            let (vx, vy, vz) = (p2.0 - p0.0, p2.1 - p0.1, p2.2 - p0.2);
            let det = ux * vy - uy * vx;
            if det.abs() < 1e-3 {
                continue;
            }
            let a = (uz * vy - vz * uy) / det;
            let b = (ux * vz - vx * uz) / det;
            return Some([a, b, p0.2 - a * p0.0 - b * p0.1]);
        }
    }
    None
}

/// A mid or far tile in one frame, and where it lies on the tile its
/// roads come from.
struct BandTile<'a> {
    place: Placement,
    ground: TileGround<'a>,
    /// Where the tile lies on the roads' tile, in its units.
    off: [f32; 2],
    scale: f32,
    /// Those of the known bridges' ways that may lie on it.
    known: Vec<&'a Known>,
}

impl BandTile<'_> {
    /// Depth where the tile comes nearest, allowing for its highest ground.
    fn nearest(&self, cam: &Camera) -> f32 {
        let g = &self.ground;
        let rise = match g.grid {
            Some(grid) if cam.sin_p < 0.0 => (grid.lo - g.pivot).min(0.0) * cam.sin_p,
            grid => grid.map_or(0.0, |grid| (grid.hi - g.pivot).max(0.0)) * cam.sin_p,
        };
        CORNERS
            .map(|c| cam.depth(self.place.ground(cam, c)[1], 0.0) - rise)
            .into_iter()
            .fold(f32::MAX, f32::min)
    }
}

/// Those of the `known` bridges' ways that may lie on the tile at `place`.
fn known_on(place: Placement, known: &[Known]) -> Vec<&Known> {
    if known.is_empty() {
        return Vec::new();
    }
    let c = CORNERS.map(|c| place.at(c));
    let lo = |i: usize| c.iter().map(|c| c[i]).fold(f32::MAX, f32::min) - ON_KNOWN;
    let hi = |i: usize| c.iter().map(|c| c[i]).fold(f32::MIN, f32::max) + ON_KNOWN;
    known
        .iter()
        .filter(|k| {
            k.bbox[0] <= hi(0) && k.bbox[2] >= lo(0) && k.bbox[1] <= hi(1) && k.bbox[3] >= lo(1)
        })
        .collect()
}

impl<O: Out> Painter<O> {
    /// This painter's share of the near tiles' ways class by class, then
    /// past them, under the fog, of the mid band's roads and the far
    /// ground's major ones.
    pub(super) fn draw_roads(
        &mut self,
        cam: &Camera,
        bands: &Bands,
        zoom: f64,
        colors: &Colors,
        fog: Option<Fog>,
    ) {
        for (c, way) in WAYS.into_iter().enumerate() {
            if zoom < way.min_zoom() {
                continue;
            }
            self.rec.set_slot(record::WAYS + 2 * c);
            let faint = mix(colors.way(way), colors.bg, 0.15);
            self.draw_ways(cam, bands, c, (colors.way(way), faint, colors.water), fog);
        }
        // A known bridge's lines in the air pale from where its decks end.
        let air = fog.map(|fog| Fog {
            start: cam.dist * way_end(cam, Way::Motorway),
            ..fog
        });
        self.draw_decks(cam, bands, zoom, colors, air);
        self.draw_portals(cam, bands, zoom, colors);
        let (Some(fog), Some(air)) = (fog, air) else {
            return;
        };
        self.draw_known(cam, bands, colors, air);
        for i in self.mine(bands.far.len()) {
            let t = &bands.far[i];
            if let Some((c, key, on)) = &t.cover {
                let Patch { off, scale, .. } = Patch::of(&c.water, key, on);
                let tile = BandTile {
                    place: t.place,
                    ground: bands.band(cam, &t.grid, t.place, t.cells),
                    off,
                    scale,
                    known: known_on(t.place, &bands.known),
                };
                self.far_ways(cam, &tile, &c.roads, zoom, colors, fog);
            }
        }
        for i in self.mine(bands.mid.len()) {
            let m = &bands.mid[i];
            let tile = BandTile {
                place: m.place,
                ground: bands.band(cam, &m.grid, m.place, m.cells),
                off: [0.0, 0.0],
                scale: 1.0,
                known: known_on(m.place, &bands.known),
            };
            self.mid_ways(cam, &tile, &m.scene, zoom, colors, fog);
        }
    }

    /// This painter's share of the near tiles' ways of the `c`th class;
    /// under the `fog`, those that carry on past their end are queued for
    /// later. Roads near enough to span `BAND_DOTS` are drawn as bands of
    /// their width.
    fn draw_ways(
        &mut self,
        cam: &Camera,
        bands: &Bands,
        c: usize,
        (color, faint, water_color): (Color, Color, Color),
        fog: Option<Fog>,
    ) {
        let (way, carry) = (WAYS[c], fog.is_some());
        let end = way_end(cam, way);
        let mid = MID_WAYS.iter().position(|&m| m == way);
        let mut kerbs = std::mem::take(&mut self.kerbs);
        kerbs.quads.clear();
        kerbs.lines.clear();
        let mut tunnels = Vec::new();
        for i in self.mine(bands.scenes.len()) {
            let (scene, place) = &bands.scenes[i];
            let (place, lift) = (*place, bands.lift(cam, i));
            for (j, w) in scene.ways.iter().enumerate() {
                if w.what.way != way {
                    continue;
                }
                if w.what.tunnel {
                    if place.sees(cam, w.bounds, 0.0, end) {
                        tunnels.push((i, j));
                    }
                    continue;
                }
                // Under the fog, major roads carry on to where the far ones
                // take over, and the mid band's ones thin out into it.
                let cut = if w.what.major {
                    Some((road_fog(way), None))
                } else {
                    mid.map(|k| (mid_fog(way), Some(k)))
                };
                let cut = cut.filter(|_| carry && lift.is_some());
                let on = cut.is_some();
                if !place.sees(cam, w.bounds, 0.0, if on { f32::MAX } else { end }) {
                    continue;
                }
                for (ring, line) in w.rings.iter().enumerate() {
                    let quads = kerbs.of(cam, place, lift, line, w.what.width, end);
                    // From inside a building its walls would hide the decks.
                    let deck = self
                        .marks
                        .then(|| {
                            scene
                                .decks
                                .binary_search_by_key(&(j, ring), |d| (d.way, d.ring))
                                .ok()
                        })
                        .flatten();
                    kerbs.lines.push(Chosen {
                        tile: i,
                        way: j,
                        ring,
                        deck,
                        cut,
                        quads,
                    });
                }
            }
        }
        let water = matches!(way, Way::River | Way::Stream);
        // Fills first, so no band's fill covers another's kerbs.
        for l in kerbs.lines.iter().filter(|l| l.deck.is_none()) {
            let (scene, place) = &bands.scenes[l.tile];
            let (place, lift) = (*place, bands.lift(cam, l.tile));
            let line = &scene.ways[l.way].rings[l.ring];
            let color = if water { water_color } else { color };
            for (k, quad) in kerbs.quads[l.quads.clone()].iter().enumerate() {
                let Some(quad) = quad else { continue };
                let centre = water.then(|| (line[k], line[k + 1]));
                self.band_fill(cam, place, lift, *quad, centre, color);
            }
        }
        self.rec.set_slot(record::WAYS + 2 * c + 1);
        let dash = cam.dist / DASHES;
        for &(i, j) in &tunnels {
            let (scene, place) = &bands.scenes[i];
            let near = NearWay {
                place: *place,
                lift: bands.lift(cam, i),
                end,
                color: faint,
                class: c,
                cut: None,
                fog,
            };
            for line in &scene.ways[j].rings {
                let mut at = 0.0;
                for pair in line.windows(2) {
                    let len =
                        (pair[1][0] - pair[0][0]).hypot(pair[1][1] - pair[0][1]) * place.scale;
                    for (ta, tb) in dashes(at, len, dash) {
                        let (a, b) = (lerp(pair[0], pair[1], ta), lerp(pair[0], pair[1], tb));
                        self.way_segment(cam, &near, (a, b, Part::Near));
                    }
                    at += len;
                }
            }
        }
        for l in &kerbs.lines {
            let (scene, place) = &bands.scenes[l.tile];
            let near = NearWay {
                place: *place,
                lift: bands.lift(cam, l.tile),
                end,
                color,
                class: c,
                cut: l.cut,
                fog,
            };
            let segs = &kerbs.quads[l.quads.clone()];
            let line = &scene.ways[l.way].rings[l.ring];
            if let Some(d) = l.deck {
                // A known bridge's carries on in the air, with its deck.
                if known(&scene.decks[d], way) {
                    continue;
                }
                for pair in line.windows(2) {
                    self.way_segment(cam, &near, (pair[0], pair[1], Part::Beyond));
                }
                continue;
            }
            for (k, pair) in line.windows(2).enumerate() {
                // A band's two kerbs, carried on past the near range
                // as its one line; else the way's one line.
                let (a, b) = (pair[0], pair[1]);
                let (n, pieces) = match segs.get(k).copied().flatten() {
                    Some([l0, l1, r1, r0]) => (
                        3,
                        [
                            (l0, l1, Part::Near),
                            (r0, r1, Part::Near),
                            (a, b, Part::Beyond),
                        ],
                    ),
                    None => (1, [(a, b, Part::Both); 3]),
                };
                for &(p, q, part) in &pieces[..n] {
                    if water && part == Part::Near {
                        let near = NearWay {
                            color: water_color,
                            ..near
                        };
                        self.water_kerb(cam, &near, (p, q), (a, b));
                    } else {
                        self.way_segment(cam, &near, (p, q, part));
                    }
                }
            }
        }
        self.kerbs = kerbs;
    }

    /// This painter's share of the near tiles' raised ways, each with its
    /// deck at its height over the ground, or over the straight line
    /// between the ground at its ends where that is higher, coming down
    /// or going up at `RAMP` to where it meets another way: a face where
    /// it is a band, so it hides what is under it, and its kerbs or its
    /// line as edges.
    /// Past its end it carries on on the ground, with the other ways.
    /// A known bridge's carries on past its end under the `fog` as a line
    /// at the same height.
    fn draw_decks(
        &mut self,
        cam: &Camera,
        bands: &Bands,
        zoom: f64,
        colors: &Colors,
        fog: Option<Fog>,
    ) {
        if !self.marks {
            return;
        }
        let mut kerbs = std::mem::take(&mut self.kerbs);
        for (c, way) in WAYS.into_iter().enumerate() {
            if zoom < way.min_zoom() {
                continue;
            }
            self.rec.set_slot(record::DECKS + c);
            let (end, color) = (way_end(cam, way), colors.way(way));
            for i in self.mine(bands.scenes.len()) {
                let (scene, place) = &bands.scenes[i];
                let (place, lift) = (*place, bands.lift(cam, i));
                for d in &scene.decks {
                    let w = &scene.ways[d.way];
                    if WAYS[c] != w.what.way {
                        continue;
                    }
                    // All of a known bridge's decks give way to lines alike.
                    let on = fog.filter(|_| known(d, w.what.way));
                    let (end, far) = match on {
                        Some(_) => (way_end(cam, Way::Motorway), f32::MAX),
                        None => (end, end),
                    };
                    if !place.sees(cam, w.bounds, w.what.deck.max(d.top()), far) {
                        continue;
                    }
                    let [s0, s1] = d.within;
                    if s0 >= s1 {
                        continue;
                    }
                    kerbs.quads.clear();
                    let line = &w.rings[d.ring];
                    let quads = kerbs.of(cam, place, lift, line, w.what.width, end);
                    let segs = &kerbs.quads[quads];
                    let laid = Laid::new(d, line, w.what.deck, place.scale, |p| {
                        let t = place.ground(cam, p);
                        let q = [t[0], t[1], terrain::z_at(cam, place, lift, p, t)];
                        (q, terrain::sea_z(cam, lift, p, t))
                    });
                    let id = self.next_id;
                    self.next_id += 1;
                    let edge = |rec: &mut O, p, q| {
                        if let Some((a, b)) = clip(cam, p, q) {
                            rec.edge(record::DECK_EDGES + c, Edge { a, b, color, id });
                        }
                    };
                    for step in laid.walk() {
                        let (seg, knee) = (step.seg, step.knee);
                        let [a, b] = step
                            .ends(line[seg], line[seg + 1])
                            .map(|(p, s)| laid.raise(p, s, knee));
                        if cam.depth(a[1], a[2]).min(cam.depth(b[1], b[2])) > cam.dist * end {
                            if let (Some(fog), Some((a, b))) = (on, clip(cam, a, b)) {
                                let road = (a, b, color, KNOWN_FOG);
                                self.rec.raised(road, fog, record::ROAD_FADE);
                            }
                            continue;
                        }
                        let Some(quad) = segs.get(seg).copied().flatten() else {
                            edge(&mut self.rec, a, b);
                            continue;
                        };
                        let corners = step.corners(quad).map(|(p, s)| laid.raise(p, s, knee));
                        self.deck_face(cam, corners, color, id);
                        edge(&mut self.rec, corners[0], corners[1]);
                        edge(&mut self.rec, corners[3], corners[2]);
                    }
                }
            }
        }
        self.kerbs = kerbs;
    }

    /// This painter's share of the known bridges' ways past the near tiles,
    /// each at its height over the sea, under the `fog`.
    fn draw_known(&mut self, cam: &Camera, bands: &Bands, colors: &Colors, fog: Fog) {
        if !self.marks {
            return;
        }
        let sea = if bands.terrain { -bands.pivot } else { 0.0 };
        let bend = cam.bend();
        let at = |p: [f32; 3]| {
            let [x, y] = cam.turn(p[0], p[1]);
            [x, y, p[2] + sea - bend.drop(x, y)]
        };
        for i in self.mine(bands.known.len()) {
            let k = &bands.known[i];
            let color = colors.way(k.class);
            for pair in k.pts.windows(2) {
                if let Some((a, b)) = clip(cam, at(pair[0]), at(pair[1])) {
                    let road = (a, b, color, KNOWN_FOG);
                    self.rec.raised(road, fog, record::ROAD_FADE);
                }
            }
        }
    }

    /// This painter's share of the near tiles' tunnel mouths that face the
    /// camera, each a frame across its way with the dark inside filled.
    fn draw_portals(&mut self, cam: &Camera, bands: &Bands, zoom: f64, colors: &Colors) {
        let eye = [0.0, -cam.dist * cam.cos_p];
        for (c, way) in WAYS.into_iter().enumerate() {
            if zoom < way.min_zoom() {
                continue;
            }
            self.rec.set_slot(record::DECKS + c);
            let (end, color) = (way_end(cam, way), colors.way(way));
            for i in self.mine(bands.scenes.len()) {
                let (scene, place) = &bands.scenes[i];
                let (place, lift) = (*place, bands.lift(cam, i));
                for p in scene.portals.iter().filter(|p| p.way == way) {
                    let t = place.ground(cam, p.p);
                    let ahead =
                        place.ground(cam, [p.p[0] + p.out[0] * 1e-4, p.p[1] + p.out[1] * 1e-4]);
                    let o = [ahead[0] - t[0], ahead[1] - t[1]];
                    let n = o[0].hypot(o[1]).max(1e-9);
                    let o = [o[0] / n, o[1] / n];
                    if (eye[0] - t[0]) * o[0] + (eye[1] - t[1]) * o[1] <= 0.0 {
                        continue;
                    }
                    let half = p.width.max(PORTAL_W) / 2.0 + 1.0;
                    if !portal_seen(cam, half, t[1]) {
                        continue;
                    }
                    let z = terrain::z_at(cam, place, lift, p.p, t);
                    if cam.depth(t[1], z) > cam.dist * end {
                        continue;
                    }
                    let side =
                        |k: f32, up: f32| [t[0] - o[1] * half * k, t[1] + o[0] * half * k, z + up];
                    let [a0, b0, b1, a1] = [
                        side(-1.0, 0.0),
                        side(1.0, 0.0),
                        side(1.0, PORTAL_H),
                        side(-1.0, PORTAL_H),
                    ];
                    let id = self.next_id | MOUTH;
                    self.next_id += 1;
                    self.deck_face(cam, [a0, b0, b1, a1], colors.bg, id);
                    for (p, q) in [(a0, a1), (a1, b1), (b1, b0)] {
                        if let Some((a, b)) = clip(cam, p, q) {
                            self.rec
                                .edge(record::DECK_EDGES + c, Edge { a, b, color, id });
                        }
                    }
                }
            }
        }
    }

    /// A deck's quad on the turned ground filled as a face, depth-tested.
    fn deck_face(&mut self, cam: &Camera, pts: [[f32; 3]; 4], color: Color, id: u32) {
        let near = cam.near();
        let mut ring: Vec<[f32; 3]> = Vec::with_capacity(6);
        for k in 0..4 {
            let (a, b) = (pts[k], pts[(k + 1) % 4]);
            let (da, db) = (cam.depth(a[1], a[2]), cam.depth(b[1], b[2]));
            if da >= near {
                ring.push(a);
            }
            if (da < near) != (db < near) {
                ring.push(cross_near(a, b, da, db, near));
            }
        }
        if ring.len() < 3 {
            return;
        }
        let scr: Vec<(f32, f32, f32)> = ring
            .iter()
            .map(|p| {
                let d = cam.depth(p[1], p[2]).max(near);
                let (x, y) = cam.screen(p[0], p[1], p[2], d);
                (x, y, 1.0 / d)
            })
            .collect();
        if let Some(plane) = plane_of(&scr) {
            let rings = [scr.iter().map(|&(x, y, _)| (x, y)).collect::<Vec<_>>()];
            self.rec.fill(&rings, Some(plane), color, BAND_DENS, id);
        }
    }

    /// One segment of a near way, on the flat ground or cut to the grid.
    fn way_segment(
        &mut self,
        cam: &Camera,
        way: &NearWay<'_>,
        (a, b, part): ([f32; 2], [f32; 2], Part),
    ) {
        let &NearWay {
            place,
            lift,
            end,
            color,
            class,
            cut,
            fog,
        } = way;
        let (near, far) = (part != Part::Beyond, part != Part::Near);
        let carried = far && cut.is_some() && fog.is_some();
        if !carried
            && (!near || past(cam, place, lift, a, b, end) || unseen(cam, place, lift, a, b, end))
        {
            return;
        }
        let Some(lift) = lift else {
            if !near {
                return;
            }
            for (p, q) in terrain::bent(cam, place, a, b) {
                if let Some((a, b)) = terrain::reach(cam, p, q, end) {
                    self.rec.ground_line((a.0, a.1), (b.0, b.1), color);
                }
            }
            return;
        };
        // Cut to the grid, so the way follows the slope.
        let mut stops = std::mem::take(&mut self.stops);
        for (p, q) in terrain::pieces(cam, place, lift, a, b, &mut stops) {
            let (here, beyond) = terrain::split(cam, p, q, end);
            if near && let Some((a, b)) = here.and_then(|(p, q)| clip(cam, p, q)) {
                self.rec.terrain_line(a, b, color);
            }
            if far
                && let (Some((cut, k)), Some((p, q)), Some(fog)) = (cut, beyond, fog)
                && let Some((a, b)) = clip(cam, p, q)
            {
                self.road(cam, fog, Some(class), k, (a, b, color, cut));
            }
        }
        self.stops = stops;
    }

    /// A water band's kerb from `p` to `q` (tile units), level across
    /// with its middle from `a` to `b`: water does not climb its banks.
    fn water_kerb(
        &mut self,
        cam: &Camera,
        way: &NearWay<'_>,
        (p, q): ([f32; 2], [f32; 2]),
        (a, b): ([f32; 2], [f32; 2]),
    ) {
        let &NearWay {
            place,
            lift,
            end,
            color,
            ..
        } = way;
        let Some(lift) = lift else {
            return self.way_segment(cam, way, (p, q, Part::Near));
        };
        if past(cam, place, Some(lift), p, q, end) {
            return;
        }
        let at = |t: f32| {
            let [x, y] = place.ground(cam, lerp(p, q, t));
            [x, y, lift.z_at(place, level(a, b, t), [x, y])]
        };
        let mut stops = std::mem::take(&mut self.stops);
        terrain::grid_stops(a, b, lift.cells(), &mut stops);
        let mut from = at(0.0);
        for &t in &stops {
            let to = at(t);
            if let (Some((u, v)), _) = terrain::split(cam, from, to, end)
                && let Some((u, v)) = clip(cam, u, v)
            {
                self.rec.terrain_line(u, v, color);
            }
            from = to;
        }
        self.stops = stops;
    }

    /// A band's quad (tile units) filled on the ground in sparse dots of
    /// its road's color; a water band's level across with its middle,
    /// `centre`, and in pieces between where that crosses the terrain's
    /// cells, so it follows the ground along its middle as its kerbs do.
    fn band_fill(
        &mut self,
        cam: &Camera,
        place: Placement,
        lift: Option<TileGround<'_>>,
        quad: [[f32; 2]; 4],
        centre: Option<([f32; 2], [f32; 2])>,
        color: Color,
    ) {
        let (Some((a, b)), Some(g)) = (centre, lift) else {
            return self.band_piece(cam, place, lift, quad, centre, color);
        };
        let mut stops = std::mem::take(&mut self.stops);
        terrain::grid_stops(a, b, g.cells(), &mut stops);
        let mut from = 0.0;
        for &t in &stops {
            let (part, middle) = piece(quad, (a, b), from, t);
            self.band_piece(cam, place, lift, part, Some(middle), color);
            from = t;
        }
        self.stops = stops;
    }

    fn band_piece(
        &mut self,
        cam: &Camera,
        place: Placement,
        lift: Option<TileGround<'_>>,
        quad: [[f32; 2]; 4],
        centre: Option<([f32; 2], [f32; 2])>,
        color: Color,
    ) {
        let dens = if centre.is_some() {
            SEA_DENS
        } else {
            BAND_DENS
        };
        let ground = read_at(quad, centre);
        let pts: [[f32; 3]; 4] = std::array::from_fn(|k| {
            let [x, y] = place.ground(cam, quad[k]);
            [x, y, terrain::z_at(cam, place, lift, ground[k], [x, y])]
        });
        let near = cam.near();
        let mut ring: Vec<[f32; 3]> = Vec::with_capacity(6);
        for k in 0..4 {
            let (a, b) = (pts[k], pts[(k + 1) % 4]);
            let (da, db) = (cam.depth(a[1], a[2]), cam.depth(b[1], b[2]));
            if da >= near {
                ring.push(a);
            }
            if (da < near) != (db < near) {
                ring.push(cross_near(a, b, da, db, near));
            }
        }
        if ring.len() < 3 {
            return;
        }
        let scr: Vec<(f32, f32, f32)> = ring
            .iter()
            .map(|p| {
                let d = cam.depth(p[1], p[2]).max(near);
                let (x, y) = cam.screen(p[0], p[1], p[2], d);
                (x, y, 1.0 / d)
            })
            .collect();
        let rings = [scr.iter().map(|&(x, y, _)| (x, y)).collect::<Vec<_>>()];
        match lift {
            None => self.rec.fill(&rings, None, color, dens, 0),
            Some(_) => {
                let top = ring.iter().map(|p| p[2]).fold(f32::MIN, f32::max);
                let up = BAND_LIFT.min((cam.eye_z() - top) / 2.0).max(0.0);
                let raised: Vec<(f32, f32, f32)> = ring
                    .iter()
                    .map(|p| {
                        let z = p[2] + up;
                        let d = cam.depth(p[1], z).max(near);
                        let (x, y) = cam.screen(p[0], p[1], z, d);
                        (x, y, 1.0 / d)
                    })
                    .collect();
                if let Some(plane) = plane_of(&raised) {
                    self.rec
                        .fill_on_terrain(&rings, Surface::Plane(plane), color, dens);
                }
            }
        }
    }

    /// Queue the major roads of a low-zoom tile that lie on the far
    /// terrain tile `tile`, on its terrain and the earth's curve.
    fn far_ways(
        &mut self,
        cam: &Camera,
        tile: &BandTile<'_>,
        roads: &[Shape<Way>],
        zoom: f64,
        colors: &Colors,
        fog: Fog,
    ) {
        let thick = fog.at(tile.nearest(cam).max(1.0));
        for r in roads
            .iter()
            .filter(|r| zoom >= r.what.min_zoom() && thick < road_fog(r.what))
        {
            let color = colors.way(r.what);
            let cut = road_fog(r.what);
            self.band_line(cam, tile, r, color, (cut, None), fog);
        }
    }

    /// Queue the secondary and tertiary roads of a mid tile's scene that
    /// lie on it, as `far_ways` does the major ones.
    fn mid_ways(
        &mut self,
        cam: &Camera,
        tile: &BandTile<'_>,
        scene: &Scene,
        zoom: f64,
        colors: &Colors,
        fog: Fog,
    ) {
        let nearest = tile.nearest(cam).max(1.0);
        for w in scene
            .ways
            .iter()
            .filter(|w| !w.what.major && !w.what.tunnel)
        {
            let way = w.what.way;
            let Some(k) = MID_WAYS.iter().position(|&m| m == way) else {
                continue;
            };
            let from = Fog {
                start: cam.dist * way_end(cam, way),
                ..fog
            };
            let cut = mid_fog(way);
            if zoom >= way.min_zoom() && from.at(nearest) < cut {
                self.band_line(cam, tile, w, colors.way(way), (cut, Some(k)), fog);
            }
        }
    }

    /// Queue the part of a road's lines (in the low-zoom tile's units)
    /// that lies on the far tile `tile`, on its terrain and the earth's
    /// curve; not where it runs along one of the known bridges' ways,
    /// which stand in the air there.
    fn band_line<T>(
        &mut self,
        cam: &Camera,
        tile: &BandTile<'_>,
        road: &Shape<T>,
        color: Color,
        (cut, mid): (f32, Option<usize>),
        fog: Fog,
    ) {
        let (b, rings) = (road.bounds, &road.rings);
        let (off, scale) = (tile.off, tile.scale);
        if b.x + b.r < off[0]
            || b.x - b.r > off[0] + scale
            || b.y + b.r < off[1]
            || b.y - b.r > off[1] + scale
        {
            return;
        }
        let uv = |p: [f32; 2]| [(p[0] - off[0]) / scale, (p[1] - off[1]) / scale];
        for line in rings {
            for pair in line.windows(2) {
                let Some((a, b)) = terrain::on_tile(uv(pair[0]), uv(pair[1])) else {
                    continue;
                };
                let known = &tile.known;
                if !known.is_empty() && on_known(known, tile.place.at(a), tile.place.at(b)) {
                    continue;
                }
                let mut stops = std::mem::take(&mut self.stops);
                for (p, q) in terrain::pieces(cam, tile.place, tile.ground, a, b, &mut stops) {
                    if let Some((p, q)) = clip(cam, p, q) {
                        self.road(cam, fog, None, mid, (p, q, color, cut));
                    }
                }
                self.stops = stops;
            }
        }
    }

    /// Queue a road past the near ones under the `fog`: one of the mid
    /// band's `k`th, or with `None` a major one; `near` the class of near
    /// way it carries on, `None` for a mid or far tile's own.
    fn road(
        &mut self,
        cam: &Camera,
        fog: Fog,
        near: Option<usize>,
        k: Option<usize>,
        road: Segment,
    ) {
        let (slot, fog, fade) = match k {
            Some(k) => {
                let from = Fog {
                    start: cam.dist * way_end(cam, MID_WAYS[k]),
                    ..fog
                };
                let slot = record::MID_ROADS + 2 * k + usize::from(near.is_none());
                (slot, from, 1.0)
            }
            None => {
                let slot = near.map_or(record::FAR_TILE_ROADS, |c| record::FAR_ROADS + c);
                (slot, fog, record::ROAD_FADE)
            }
        };
        self.rec.road(slot, road, fog, fade);
    }
}

#[cfg(test)]
mod tests {
    use super::super::camera::{HORIZON_M, MID_REACH};
    use super::super::deck::{Deck, RAMP, deck_z};
    use super::super::tests::camera;
    use super::*;

    #[test]
    fn mid_roads_thin_out_from_their_near_end() {
        // Looking along the ground, the near range ends soonest.
        let cam = camera(200, 120);
        let seam = cam.dist * cam.near_end;
        let fog = |way| Fog {
            start: cam.dist * way_end(&cam, way),
            end: HORIZON_M,
        };
        for way in MID_WAYS {
            assert!(way_end(&cam, way) < cam.near_end, "{way:?}");
            assert!(fog(way).at(seam) > 0.0, "{way:?}");
        }
        assert!(fog(Way::Tertiary).at(seam * 1.05) >= mid_fog(Way::Tertiary));
        let secondary = fog(Way::Main);
        assert!(secondary.at(seam * MID_REACH) < mid_fog(Way::Main));
    }

    #[test]
    fn a_near_road_is_a_band_and_a_far_one_a_line() {
        let cam = camera(200, 120);
        // A primary road straight ahead from the pivot, in 20 m steps.
        let place = Placement::square(-0.5, 4000.0, 1.0);
        let line: Vec<[f32; 2]> = (0..200).map(|k| [0.5, 4000.0 - 20.0 * k as f32]).collect();
        let end = way_end(&cam, Way::Main);
        let mut kerbs = Kerbs::default();
        let quads = kerbs.of(&cam, place, None, &line, 16.0, end);
        let segs = &kerbs.quads[quads];
        assert!(16.0 * cam.f / cam.dist >= BAND_DOTS);
        assert!(segs[0].is_some(), "a band at the pivot");
        let first_line = segs
            .iter()
            .position(Option::is_none)
            .expect("a line farther");
        assert!(segs[first_line..].iter().all(Option::is_none));
        let depth = cam.depth(20.0 * first_line as f32, 0.0);
        assert!(depth < cam.dist * end, "a line before the way ends");
        // The band is as wide as the road, at both sides of its middle.
        let [l0, _, _, r0] = segs[0].unwrap();
        assert!(((r0[0] - l0[0]).abs() - 16.0).abs() < 1e-3, "{l0:?} {r0:?}");
        assert!((l0[0] + r0[0] - 1.0).abs() < 1e-3, "{l0:?} {r0:?}");
    }

    #[test]
    fn a_segment_left_out_has_no_part_short_of_its_end() {
        use super::super::terrain::{Curve, bent, pieces};
        use super::super::tests::{Rng, somewhere};
        use crate::map::terrain::grid::Grid;
        let mut rng = Rng(11);
        let (mut left_out, mut kept) = (0, 0);
        let mut stops = Vec::new();
        for _ in 0..1500 {
            let (cam, tiles) = somewhere(&mut rng);
            let pivot = rng.within(-50.0, 2000.0);
            let (base, amp, k) = (
                rng.within(-100.0, 3000.0),
                rng.within(0.0, 1500.0),
                rng.within(1.0, 20.0),
            );
            let grid =
                Grid::from_fn(|[u, v]| base + amp * (u * k).sin() * (v * k * 0.7 + 1.0).cos());
            for place in tiles {
                // Flat ground, terrain whose grid is on its way, or hills.
                let ground = match rng.unit() {
                    t if t < 0.3 => None,
                    t if t < 0.4 => Some(None),
                    _ => Some(Some(&grid)),
                };
                let lift = ground.map(|grid| TileGround {
                    grid,
                    pivot,
                    curve: Some(Curve::new(&cam, place)),
                    far: None,
                });
                for _ in 0..20 {
                    let a = [rng.within(-0.05, 1.05), rng.within(-0.05, 1.05)];
                    let (len, turn) = (rng.within(0.0, 0.4), rng.within(0.0, 6.3));
                    let b = [a[0] + len * turn.cos(), a[1] + len * turn.sin()];
                    let end = rng.within(0.1, 6.0);
                    if !past(&cam, place, lift, a, b, end) {
                        kept += 1;
                        continue;
                    }
                    left_out += 1;
                    let short = |(p, q): ([f32; 3], [f32; 3])| {
                        [p, q]
                            .iter()
                            .any(|p| cam.depth(p[1], p[2]) <= cam.dist * end)
                    };
                    let any = match lift {
                        None => bent(&cam, place, a, b).any(short),
                        Some(g) => pieces(&cam, place, g, a, b, &mut stops).any(short),
                    };
                    assert!(!any, "{a:?} {b:?} at {place:?}, end {end}");
                }
            }
        }
        assert!(
            left_out > kept / 10 && kept > left_out / 10,
            "{left_out} {kept}"
        );
    }

    /// Whether any dot of the segment from `a` to `b` falls on the
    /// canvas, cut and clipped as `way_segment` draws it short of `end`.
    fn shows(
        cam: &Camera,
        place: Placement,
        lift: Option<TileGround<'_>>,
        (a, b): ([f32; 2], [f32; 2]),
        end: f32,
    ) -> bool {
        use super::super::camera::Dot;
        use super::super::terrain::{bent, pieces, reach, split};
        let on = |d: Option<(Dot, Dot)>| {
            d.is_some_and(|(p, q)| {
                let (mut t0, mut t1) = (0.0_f32, 1.0_f32);
                for (d, lo, hi) in [
                    (q.0 - p.0, -p.0, cam.w - 0.01 - p.0),
                    (q.1 - p.1, -p.1, cam.h - 0.01 - p.1),
                ] {
                    if d == 0.0 {
                        if lo > 0.0 || hi < 0.0 {
                            return false;
                        }
                        continue;
                    }
                    let (u, v) = (lo / d, hi / d);
                    (t0, t1) = (t0.max(u.min(v)), t1.min(u.max(v)));
                }
                t0 <= t1
            })
        };
        match lift {
            None => bent(cam, place, a, b).any(|(p, q)| on(reach(cam, p, q, end))),
            Some(g) => pieces(cam, place, g, a, b, &mut Vec::new())
                .any(|(p, q)| on(split(cam, p, q, end).0.and_then(|(p, q)| clip(cam, p, q)))),
        }
    }

    #[test]
    fn a_segment_left_out_as_unseen_has_no_dot_on_screen() {
        use super::super::terrain::Curve;
        use super::super::tests::{Rng, somewhere};
        use crate::map::terrain::grid::Grid;
        let mut rng = Rng(23);
        let (mut left_out, mut kept, mut past_alone) = (0, 0, 0);
        for _ in 0..1500 {
            let (cam, tiles) = somewhere(&mut rng);
            let pivot = rng.within(-50.0, 2000.0);
            let (base, amp, k) = (
                rng.within(-100.0, 3000.0),
                rng.within(0.0, 1500.0),
                rng.within(1.0, 20.0),
            );
            let grid =
                Grid::from_fn(|[u, v]| base + amp * (u * k).sin() * (v * k * 0.7 + 1.0).cos());
            for place in tiles {
                let ground = match rng.unit() {
                    t if t < 0.3 => None,
                    t if t < 0.4 => Some(None),
                    _ => Some(Some(&grid)),
                };
                let lift = ground.map(|grid| TileGround {
                    grid,
                    pivot,
                    curve: Some(Curve::new(&cam, place)),
                    far: None,
                });
                for _ in 0..20 {
                    let a = [rng.within(-0.05, 1.05), rng.within(-0.05, 1.05)];
                    let (len, turn) = (rng.within(0.0, 0.4), rng.within(0.0, 6.3));
                    let b = [a[0] + len * turn.cos(), a[1] + len * turn.sin()];
                    let end = rng.within(0.1, 6.0);
                    if !unseen(&cam, place, lift, a, b, end) {
                        kept += 1;
                        continue;
                    }
                    left_out += 1;
                    past_alone += usize::from(!past(&cam, place, lift, a, b, end));
                    assert!(
                        !shows(&cam, place, lift, (a, b), end),
                        "{a:?} {b:?} at {place:?}, end {end}"
                    );
                }
            }
        }
        assert!(
            left_out > kept / 10 && kept > left_out / 10 && past_alone > left_out / 4,
            "{left_out} {kept} {past_alone}"
        );
    }

    #[test]
    fn a_segment_just_off_the_view_is_unseen_and_one_just_on_it_is_not() {
        use super::super::terrain::Curve;
        use super::super::tests::Rng;
        use crate::map::terrain::grid::Grid;
        let cam = camera(200, 120);
        assert_eq!(cam.turn(1.0, 0.0), [1.0, 0.0], "east is right, north ahead");
        // Tile units 2 km across, the pivot in its middle.
        let place = Placement::square(-1000.0, 1000.0, 2000.0);
        let at = |[x, y]: [f32; 2]| place.local(x, y);
        let end = 6.0;
        let flat = None;
        // Slopes rising 300 m over the tile to the north and to the
        // south, through the pivot's height.
        let (north, south) = (
            Grid::from_fn(|[_, v]| 300.0 * (0.5 - v)),
            Grid::from_fn(|[_, v]| 300.0 * (v - 0.5)),
        );
        let slope = |grid| {
            Some(TileGround {
                grid: Some(grid),
                pivot: 0.0,
                curve: Some(Curve::new(&cam, place)),
                far: None,
            })
        };
        let hill = slope(&north);
        let seg = |m: [f32; 2], along: [f32; 2], half: f32| {
            let [ax, ay] = [m[0] - along[0] * half, m[1] - along[1] * half];
            let [bx, by] = [m[0] + along[0] * half, m[1] + along[1] * half];
            (at([ax, ay]), at([bx, by]))
        };
        // Where a short segment across `out`, the way off screen from the
        // point ahead, stops showing.
        let edge = |lift: Option<TileGround<'_>>, from: [f32; 2], out: [f32; 2]| {
            let across = [-out[1], out[0]];
            let shows_at = |t: f32| {
                let m = [from[0] + out[0] * t, from[1] + out[1] * t];
                shows(&cam, place, lift, seg(m, across, 1.0), end)
            };
            let (mut lo, mut hi) = (0.0, 20_000.0);
            assert!(shows_at(lo) && !shows_at(hi));
            for _ in 0..40 {
                let t = (lo + hi) / 2.0;
                if shows_at(t) { lo = t } else { hi = t }
            }
            (lo + hi) / 2.0
        };
        let ahead = [0.0, 300.0];
        // Left, right, the bottom edge and, over the hill, the top.
        let sides = [
            (flat, ahead, [-1.0, 0.0]),
            (flat, ahead, [1.0, 0.0]),
            (flat, ahead, [0.0, -1.0]),
            (hill, ahead, [0.0, 1.0]),
        ];
        for (lift, from, out) in sides {
            let t = edge(lift, from, out);
            let across = [-out[1], out[0]];
            for (off, half) in [(-0.5, 1.0), (-0.5, 300.0), (3.0, 1.0)] {
                let m = [from[0] + out[0] * (t + off), from[1] + out[1] * (t + off)];
                let (a, b) = seg(m, across, half);
                let on = shows(&cam, place, lift, (a, b), end);
                assert_eq!(on, off < 0.0, "{out:?} {off} {half}");
                assert!(
                    !(on && unseen(&cam, place, lift, a, b, end)),
                    "{out:?} {off} {half}"
                );
                // Over the hill the box stands as high as all of its grid.
                if half == 1.0 && off > 0.0 && lift.is_none() {
                    assert!(
                        unseen(&cam, place, lift, a, b, end),
                        "{out:?} off by {off} m"
                    );
                }
            }
        }
        // Across the bottom left corner, its ends off either side.
        let tl = edge(flat, ahead, [-1.0, 0.0]);
        let tb = edge(flat, ahead, [0.0, -1.0]);
        let corner = [-tl, ahead[1] - tb];
        let inward = [tl.recip(), tb.recip()];
        let n = hypot(inward[0], inward[1]);
        let diag = [inward[0] / n, inward[1] / n];
        let mut rng = Rng(5);
        for _ in 0..200 {
            let into = rng.within(-5.0, 40.0);
            let m = [corner[0] + diag[0] * into, corner[1] + diag[1] * into];
            let (a, b) = seg(m, [-diag[1], diag[0]], rng.within(1.0, 200.0));
            if unseen(&cam, place, flat, a, b, end) {
                assert!(!shows(&cam, place, flat, (a, b), end), "{into}");
            }
        }
        // Straight under the camera, and a long one across the whole view.
        let foot = [0.0, -cam.dist * cam.cos_p];
        let (a, b) = seg(foot, [1.0, 0.0], 5.0);
        assert!(!shows(&cam, place, flat, (a, b), end));
        assert!(unseen(&cam, place, flat, a, b, end), "under the camera");
        let (a, b) = seg(ahead, [1.0, 0.0], 3000.0);
        assert!(shows(&cam, place, flat, (a, b), end));
        assert!(!unseen(&cam, place, flat, a, b, end), "across the view");
        // Off the bottom on flat ground, a slope lifts it into view.
        let m = [ahead[0], ahead[1] - tb - 3.0];
        let (a, b) = seg(m, [1.0, 0.0], 1.0);
        assert!(!shows(&cam, place, flat, (a, b), end));
        assert!(shows(&cam, place, slope(&south), (a, b), end));
        assert!(
            !unseen(&cam, place, slope(&south), a, b, end),
            "on the slope"
        );
    }

    #[test]
    fn a_river_band_reads_the_ground_at_its_middle_and_lies_level_across() {
        let (a, b) = ([0.1, 0.5], [0.3, 0.5]);
        let quad = [[0.1, 0.49], [0.3, 0.49], [0.3, 0.51], [0.1, 0.51]];
        assert_eq!(read_at(quad, Some((a, b))), [a, b, b, a]);
        assert_eq!(read_at(quad, None), quad);
    }

    #[test]
    fn a_river_band_is_filled_in_pieces_level_along_the_ground_of_its_middle() {
        use crate::map::terrain::grid::{Grid, N};
        let grid = Grid::from_fn(|[u, v]| 40.0 * (u * 9.0).sin() * (v * 7.0 + 1.0).cos());
        let (a, b) = ([0.1, 0.2], [0.6, 0.45]);
        let quad = [[0.1, 0.19], [0.6, 0.44], [0.6, 0.46], [0.1, 0.21]];
        let mid = |(p, q): ([f32; 2], [f32; 2])| {
            (grid.at(lerp(p, q, 0.5)) - (grid.at(p) + grid.at(q)) / 2.0).abs()
        };
        assert!(mid((a, b)) > 1.0, "the ground is not straight under it");
        let mut stops = Vec::new();
        terrain::grid_stops(a, b, [N, N], &mut stops);
        let mut from = 0.0;
        let mut last = [quad[0], quad[3]];
        for &t in &stops {
            let (p, middle) = piece(quad, (a, b), from, t);
            assert_eq!([p[0], p[3]], last, "pieces meet");
            assert!(mid(middle) < 1e-3, "{from}..{t}: {}", mid(middle));
            last = [p[1], p[2]];
            from = t;
        }
        let gap = |p: [f32; 2], q: [f32; 2]| (p[0] - q[0]).hypot(p[1] - q[1]);
        assert!(gap(last[0], quad[1]) < 1e-6 && gap(last[1], quad[2]) < 1e-6);
    }

    #[test]
    fn a_oneway_road_is_half_as_wide() {
        use crate::map::tile::decode::Feature;
        use crate::map::tile::{PropertyValue, Props};
        use std::sync::Arc;
        let road = |oneway: bool| {
            let mut p = Props::new();
            p.insert(Arc::from("class"), PropertyValue::String("primary".into()));
            if oneway {
                p.insert(Arc::from("oneway"), PropertyValue::Number(1.0));
            }
            let f = Feature {
                layer_name: Arc::from("transportation"),
                properties: Arc::new(p),
                points: Arc::new(Vec::new()),
                min_x: 0.0,
                max_x: 0.0,
                min_y: 0.0,
                max_y: 0.0,
            };
            super::super::scene::line("transportation", &f)
                .unwrap()
                .width
        };
        assert_eq!(road(false), 16.0);
        assert_eq!(road(true), 8.0);
    }

    #[test]
    fn ways_reach_as_far_into_the_floor_as_into_the_near_range() {
        let close = camera(200, 120);
        let mut far = camera(200, 120);
        (far.near_end, far.haze) = (close.haze, close.haze);
        assert!(close.dist * close.haze < 1000.0);
        for way in WAYS {
            let (a, b) = (way_end(&close, way), way_end(&far, way));
            assert!(a > 2.0 * b, "{way:?}");
            assert!(
                (a / close.near_end - b / far.near_end).abs() < 1e-6,
                "{way:?}"
            );
        }
        // Main roads run on to about where the near buildings end.
        assert!(close.dist * way_end(&close, Way::Main) > 1500.0);
    }

    /// A line's properties and its points in tile coordinates.
    type Drawn<'a> = (&'a [(&'a str, &'a str)], &'a [(i16, i16)]);

    /// A scene of `transportation` lines.
    fn lines(ways: &[Drawn<'_>]) -> Scene {
        use std::sync::Arc;

        use crate::map::render::renderer::Renderer;
        use crate::map::styler::{Schema, Styler};
        use crate::map::tile::decode::{DecodedTile, Feature, TileLayer, TilePoint};
        use crate::map::tile::{PropertyValue, Props};
        use crate::theme::ThemeId;

        let features = ways
            .iter()
            .map(|(props, points)| {
                let mut p = Props::new();
                p.insert(
                    Arc::from("$type"),
                    PropertyValue::String("LineString".into()),
                );
                p.insert(Arc::from("class"), PropertyValue::String("primary".into()));
                for &(k, v) in *props {
                    let v = match v.parse::<f64>() {
                        Ok(n) => PropertyValue::Number(n),
                        Err(_) => PropertyValue::String(v.into()),
                    };
                    p.insert(Arc::from(k), v);
                }
                let (xs, ys) = (
                    points.iter().map(|p| f64::from(p.0)),
                    points.iter().map(|p| f64::from(p.1)),
                );
                Feature {
                    layer_name: Arc::from("transportation"),
                    properties: Arc::new(p),
                    points: Arc::new(vec![
                        points.iter().map(|&(x, y)| TilePoint { x, y }).collect(),
                    ]),
                    min_x: xs.clone().fold(f64::MAX, f64::min),
                    max_x: xs.fold(f64::MIN, f64::max),
                    min_y: ys.clone().fold(f64::MAX, f64::min),
                    max_y: ys.fold(f64::MIN, f64::max),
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
        let styler = Arc::new(Styler::new(ThemeId::Dark, Schema::OpenMapTiles));
        Scene::new(
            &tile,
            &Renderer::new(styler, "en".to_string(), 200, 120),
            2400.0,
        )
    }

    /// The deck of the way starting at `start`, with that way's height.
    fn deck_from(scene: &Scene, start: (i16, i16)) -> (&Deck, f32) {
        let at = [f32::from(start.0) / 4096.0, f32::from(start.1) / 4096.0];
        let d = scene
            .decks
            .iter()
            .find(|d| scene.ways[d.way].rings[d.ring][0] == at)
            .expect("a deck there");
        (d, scene.ways[d.way].what.deck)
    }

    #[test]
    fn a_way_stands_six_metres_a_layer_and_a_bridge_one_at_least() {
        let cases: [(&[(&str, &str)], f32); 6] = [
            (&[], 0.0),
            (&[("brunnel", "bridge"), ("layer", "1")], 6.0),
            (&[("brunnel", "bridge"), ("layer", "2")], 12.0),
            (&[("layer", "3")], 18.0),
            (&[("brunnel", "bridge")], 6.0),
            (&[("layer", "-1")], 0.0),
        ];
        let ys: Vec<i16> = (0..cases.len() as i16).map(|i| 500 + 300 * i).collect();
        let pts: Vec<[(i16, i16); 2]> = ys.iter().map(|&y| [(1000, y), (2000, y)]).collect();
        let ways: Vec<_> = cases
            .iter()
            .zip(&pts)
            .map(|((p, _), q)| (*p, &q[..]))
            .collect();
        let scene = lines(&ways);
        for ((props, want), y) in cases.iter().zip(&ys) {
            let w = scene
                .ways
                .iter()
                .find(|w| w.rings[0][0][1] == f32::from(*y) / 4096.0)
                .expect("the way");
            assert_eq!(w.what.deck, *want, "{props:?}");
        }
        assert_eq!(scene.decks.len(), 4);
    }

    #[test]
    fn a_deck_comes_down_to_the_lower_way_it_meets_with_no_step() {
        let scene = lines(&[
            (&[], &[(500, 1000), (1000, 1000)]),
            (
                &[("brunnel", "bridge"), ("layer", "1")],
                &[(1000, 1000), (2000, 1000), (3000, 1000)],
            ),
            (
                &[("brunnel", "bridge"), ("layer", "2")],
                &[(2000, 1000), (2000, 3000)],
            ),
        ]);
        let (one, h1) = deck_from(&scene, (1000, 1000));
        // Down to the ground road at one end; nothing at the other.
        assert_eq!(one.ends, [0.0, 0.0]);
        let (two, h2) = deck_from(&scene, (2000, 1000));
        // Down to the bridge below it where they meet.
        assert_eq!(two.ends, [h1, 0.0]);
        let m = 2400.0;
        for z in [0.0, 250.0] {
            assert_eq!(
                deck_z(one, h1, m, 0.0, z, [z, z], [0.0, 0.0]),
                z,
                "meets the road"
            );
            assert_eq!(
                deck_z(two, h2, m, 0.0, z, [z, z], [0.0, 0.0]),
                z + h1,
                "meets the bridge"
            );
            let mid = one.along[1];
            assert_eq!(
                deck_z(one, h1, m, mid, z, [z, z], [mid, mid]),
                z + h1,
                "up between"
            );
        }
        // Coming down no steeper than the ramp.
        let len = one.along[2];
        let ss: Vec<f32> = (0..=100).map(|k| len * k as f32 / 100.0).collect();
        for p in ss.windows(2) {
            let rise = deck_z(one, h1, m, p[1], 0.0, [0.0, 0.0], [p[1], p[1]])
                - deck_z(one, h1, m, p[0], 0.0, [0.0, 0.0], [p[0], p[0]]);
            assert!(rise.abs() <= RAMP * m * (p[1] - p[0]) + 1e-4, "{rise}");
        }
    }

    #[test]
    fn a_deck_runs_straight_over_a_dip() {
        let scene = lines(&[(
            &[("brunnel", "bridge"), ("layer", "2")],
            &[(1000, 1000), (2000, 1000), (3000, 1000)],
        )]);
        let (d, h) = deck_from(&scene, (1000, 1000));
        let (m, len) = (2400.0, d.along[2]);
        // Ground 300 m at both ends, a valley 200 m deep between them.
        let ground = |s: f32| 300.0 - 200.0 * (std::f32::consts::PI * s / len).sin();
        let chord = [ground(0.0), ground(len)];
        let ramp = h / (RAMP * m);
        for k in 0..=20 {
            let s = len * k as f32 / 20.0;
            let z = deck_z(d, h, m, s, ground(s), chord, [s, s]);
            let want = 300.0 + h.min(s / ramp * h).min((len - s) / ramp * h);
            assert!((z - want).abs() < 1e-3, "{s}: {z} {want}");
        }
    }

    #[test]
    fn a_deck_cut_at_the_border_stands_the_same_in_both_tiles() {
        // One bridge, clipped to each tile's buffer, over the curved
        // side of a valley: x 4096 in the west tile is 0 in the east.
        let bridge: &[(&str, &str)] = &[("brunnel", "bridge"), ("layer", "1")];
        let west = lines(&[(bridge, &[(3000, 2000), (4160, 2000)])]);
        let east = lines(&[(bridge, &[(-64, 2000), (1500, 2000)])]);
        let (w, h) = deck_from(&west, (3000, 2000));
        let (e, _) = deck_from(&east, (-64, 2000));
        assert_eq!((w.ends[1], e.ends[0]), (h, h), "cut ends keep their height");
        let ground = |x: f32| 400.0 * (x - 0.7).powi(2);
        let m = 2400.0;
        let tile = 1.0 / 4096.0;
        let wz = |s: f32| {
            let x = 3000.0 * tile + s;
            deck_z(
                w,
                h,
                m,
                s,
                ground(x),
                [ground(3000.0 * tile), ground(1.0)],
                [s, s],
            )
        };
        let ez = |s: f32| {
            let x = 1.0 - 64.0 * tile + s;
            deck_z(
                e,
                h,
                m,
                s,
                ground(x),
                [ground(1.0), ground(1.0 + 1500.0 * tile)],
                [s, s],
            )
        };
        assert_eq!(w.within[1], 1096.0 * tile);
        assert_eq!(e.within[0], 64.0 * tile);
        assert!((wz(w.within[1]) - ez(e.within[0])).abs() < 1e-3);
    }

    #[test]
    fn a_deck_is_drawn_as_high_as_it_answers() {
        drawn_as_answered(false, 0.0, f32::NEG_INFINITY);
    }

    #[test]
    fn a_known_bridge_is_drawn_as_high_as_it_answers() {
        drawn_as_answered(true, 25.0, f32::NEG_INFINITY);
    }

    #[test]
    fn a_known_bridge_landing_under_its_height_is_drawn_as_high_as_it_answers() {
        drawn_as_answered(true, 25.0, 75.0);
    }

    /// Draws a ramp up from a street to a level bridge, and a higher
    /// bridge that goes on from its middle, over hills, the level one
    /// `lifted` as a known bridge no lower than `least` m above sea and
    /// the view's pivot `pivot` m up, and asks where each was drawn how
    /// high its deck stands.
    fn drawn_as_answered(lifted: bool, pivot: f32, least: f32) {
        use super::super::blocks::{Blocks, Slab};
        use super::super::{Bands, Painter};
        use crate::map::terrain::grid::Grid;
        use std::sync::Arc;

        let mut scene = lines(&[
            (&[], &[(500, 1000), (1000, 1000)]),
            (
                &[("brunnel", "bridge"), ("layer", "1")],
                &[(1000, 1000), (2000, 1000), (3000, 1000)],
            ),
            (
                &[("brunnel", "bridge"), ("layer", "2")],
                &[(2000, 1000), (2000, 200)],
            ),
        ]);
        let slabs = |scene: &Scene| {
            let slabs = scene.decks.iter().map(|d| {
                let w = &scene.ways[d.way];
                Slab {
                    line: w.rings[d.ring].clone(),
                    width: w.what.width,
                    high: w.what.deck,
                    deck: d.clone(),
                    joined: Vec::new(),
                }
            });
            Arc::new(Blocks::new(&[], slabs.collect(), Vec::new(), 4096))
        };
        let own = slabs(&scene);
        if lifted {
            // Up to 90 m above sea in its middle, in from the ramp.
            let d = &mut scene.decks[0];
            let len = d.along[d.along.len() - 1];
            d.lift = (0..=40)
                .map(|i| {
                    let s = len * i as f32 / 40.0;
                    [s, (90.0 - 300.0 * (s / len - 0.5).abs()).max(least)]
                })
                .collect();
            scene.blocks = slabs(&scene);
        }
        let scene = Arc::new(scene);
        // A known bridge comes down at RAMP to where it lands: hills it rises over.
        let hills = if lifted { 5.0 } else { 30.0 };
        let grid = Arc::new(Grid::from_fn(|[u, v]| {
            40.0 + hills * (u * 9.0).sin() * (v * 7.0 + 1.0).cos()
        }));
        let ground = |p: [f32; 2]| grid.at(p);
        // Near enough that each is a band: drawn as one line, a deck stands
        // on the ground along its middle, not its kerbs'.
        let view = crate::map::View3d {
            pitch: 60.0,
            ..Default::default()
        };
        let (m, cam) = (2400.0, Camera::new(35.69, 17.0, view, 160, 400, 17));
        // Back from the screen to the turned ground, and the height there.
        let back = |(sx, sy, inv): (f32, f32, f32)| {
            let d = 1.0 / inv;
            let v = (cam.cy - sy) * d / cam.fy;
            [
                (sx - cam.w / 2.0) * d / cam.f,
                v * cam.sin_p + (d - cam.dist) * cam.cos_p,
                v * cam.cos_p - (d - cam.dist) * cam.sin_p + cam.zp,
            ]
        };
        let (mut ramp, mut level, mut joint, mut high) = (0, 0, 0, 0);
        // Looking at the ramp, the level deck, and where the higher one
        // leaves it, each from the south.
        for x in [1080.0, 1500.0, 2000.0] {
            let place = Placement::square(-x / 4096.0 * m, 1050.0 / 4096.0 * m, m);
            let mut bands = Bands::new(true, pivot);
            bands.scenes.push((scene.clone(), place));
            bands.grids.push(Some(grid.clone()));
            let mut p: Painter = Painter {
                part: (0, 1),
                marks: true,
                ..Default::default()
            };
            p.rec.reset(cam.w as usize, cam.h as usize, cam.h as usize);
            p.draw_decks(&cam, &bands, 18.0, &Colors::new(&crate::theme::DARK), None);
            for c in 0..WAYS.len() {
                let edges: Vec<_> = p.rec.edges(record::DECK_EDGES + c).collect();
                // A band's kerbs, one piece at a time.
                for pair in edges.chunks(2) {
                    let [l, r] = pair else {
                        panic!("a kerb alone");
                    };
                    let [la, lb, ra, rb] = [l.a, l.b, r.a, r.b].map(back);
                    let across = (ra[0] - la[0]).hypot(ra[1] - la[1]);
                    assert!((across - 16.0).abs() < 0.5, "not a band: {across} m across");
                    // Just inside each corner: pieces meet at their edges.
                    for (s, t) in [(1e-3, 1e-3), (1e-3, 0.999), (0.999, 1e-3), (0.999, 0.999)] {
                        let [x, y, z] = [0, 1, 2].map(|k| {
                            let a = la[k] + (lb[k] - la[k]) * s;
                            a + (ra[k] + (rb[k] - ra[k]) * s - a) * t
                        });
                        let [east, north] = cam.unturn([x, y]);
                        let at = [(east - place.east) / m, (place.north - north) / m];
                        let drawn = z + cam.bend().drop(x, y) + pivot;
                        // The top as high as drawn, of the lower one where decks
                        // meet; where none answers, as at its ends, the ground.
                        let answer = scene
                            .blocks
                            .deck(at.map(f64::from), drawn + 0.01, m, ground)
                            .unwrap_or(ground(at));
                        let [u, v] = at.map(|v| v * 4096.0);
                        assert!(
                            (answer - drawn).abs() < 0.01,
                            "at {u}, {v}: drawn {drawn}, answered {answer}"
                        );
                        let plain = own.deck(at.map(f64::from), f32::INFINITY, m, ground);
                        if answer > plain.unwrap_or(ground(at)) + 1.0 {
                            high += 1;
                        }
                        match (u, v) {
                            (1010.0..1160.0, 980.0..1020.0) => ramp += 1,
                            (1300.0..1900.0, 980.0..1020.0) => level += 1,
                            (1980.0..2020.0, 870.0..990.0) => joint += 1,
                            _ => {}
                        }
                    }
                }
            }
        }
        assert!(ramp > 0 && level > 0 && joint > 0, "{ramp} {level} {joint}");
        assert_eq!(high > 0, lifted, "{high} points over its own height");
    }

    #[test]
    fn a_known_bridge_goes_on_past_its_decks_end_in_the_air() {
        known_past_end(true);
    }

    #[test]
    fn a_bridge_not_known_ends_with_its_deck() {
        known_past_end(false);
    }

    /// Draws a bridge running north from the map center for about 2.3 km
    /// over hills, `lifted` as a known one, and asks how high each line
    /// past its deck's end stands where it was drawn.
    fn known_past_end(lifted: bool) {
        use super::super::blocks::{Blocks, Slab};
        use super::super::{Bands, Painter};
        use crate::map::terrain::grid::Grid;
        use std::sync::Arc;

        let mut scene = lines(&[(
            &[("brunnel", "bridge"), ("layer", "1")],
            &[(2000, 4000), (2000, 2000), (2000, 100)],
        )]);
        if lifted {
            let d = &mut scene.decks[0];
            let len = d.along[d.along.len() - 1];
            d.lift = (0..=40)
                .map(|i| {
                    let s = len * i as f32 / 40.0;
                    [s, 40.0 - 60.0 * (s / len - 0.5).abs()]
                })
                .collect();
        }
        let d = &scene.decks[0];
        let w = &scene.ways[d.way];
        let slab = Slab {
            line: w.rings[d.ring].clone(),
            width: w.what.width,
            high: w.what.deck,
            deck: d.clone(),
            joined: Vec::new(),
        };
        scene.blocks = Arc::new(Blocks::new(&[], vec![slab], Vec::new(), 4096));
        let scene = Arc::new(scene);
        let grid = Arc::new(Grid::from_fn(|[u, v]| {
            20.0 + 15.0 * (u * 9.0).sin() * (v * 7.0 + 1.0).cos()
        }));
        let ground = |p: [f32; 2]| grid.at(p);
        let view = crate::map::View3d {
            pitch: 20.0,
            ..Default::default()
        };
        let (m, cam) = (2400.0, Camera::new(35.69, 17.0, view, 160, 400, 17));
        let back = |(sx, sy, inv): (f32, f32, f32)| {
            let d = 1.0 / inv;
            let v = (cam.cy - sy) * d / cam.fy;
            [
                (sx - cam.w / 2.0) * d / cam.f,
                v * cam.sin_p + (d - cam.dist) * cam.cos_p,
                v * cam.cos_p - (d - cam.dist) * cam.sin_p + cam.zp,
            ]
        };
        let place = Placement::square(-2000.0 / 4096.0 * m, 4000.0 / 4096.0 * m, m);
        let mut bands = Bands::new(true, 0.0);
        bands.scenes.push((scene.clone(), place));
        bands.grids.push(Some(grid.clone()));
        let mut p: Painter = Painter {
            part: (0, 1),
            marks: true,
            ..Default::default()
        };
        p.rec.reset(cam.w as usize, cam.h as usize, cam.h as usize);
        let fog = Fog {
            start: cam.dist,
            end: 1e6,
        };
        p.draw_decks(
            &cam,
            &bands,
            18.0,
            &Colors::new(&crate::theme::DARK),
            Some(fog),
        );
        let end = cam.dist * way_end(&cam, Way::Motorway);
        let raised: Vec<_> = p.rec.raised_roads().collect();
        if !lifted {
            assert!(raised.is_empty(), "{} lines in the air", raised.len());
            return;
        }
        assert!(raised.len() > 10, "{} lines in the air", raised.len());
        let (mut nearest, mut on) = (f32::MAX, 0);
        for &&(a, b, ..) in &raised {
            for dot in [a, b] {
                nearest = nearest.min(1.0 / dot.2);
                let [x, y, z] = back(dot);
                let [east, north] = cam.unturn([x, y]);
                let at = [(east - place.east) / m, (place.north - north) / m];
                let drawn = z + cam.bend().drop(x, y);
                // Where the deck answers: its far ramp meets coarser ground.
                let Some(answer) = scene
                    .blocks
                    .deck(at.map(f64::from), drawn + 0.01, m, ground)
                else {
                    continue;
                };
                assert!(
                    (answer - drawn).abs() < 0.05,
                    "drawn {drawn}, answered {answer}"
                );
                on += 1;
            }
        }
        assert!(on > 10, "{on} on the deck");
        // They begin where the deck ends, a step of it away at most.
        assert!((nearest - end).abs() < 0.02 * end, "{nearest} from {end}");
    }

    #[test]
    fn a_road_or_railway_tunnel_is_kept_with_a_portal_where_it_comes_out() {
        let tunnel = [("brunnel", "tunnel"), ("layer", "-1")];
        let scene = lines(&[
            (&[], &[(0, 2000), (1000, 2000)]),
            (&tunnel, &[(1000, 2000), (3000, 2000)]),
            (&[], &[(3000, 2000), (4000, 2000)]),
            (
                &[("class", "rail"), ("brunnel", "tunnel")],
                &[(0, 3000), (4000, 3000)],
            ),
            (
                &[("class", "transit"), ("brunnel", "tunnel")],
                &[(0, 1000), (4000, 1000)],
            ),
            (
                &[("class", "path"), ("brunnel", "tunnel")],
                &[(0, 500), (4000, 500)],
            ),
            (
                &[("class", "service"), ("brunnel", "tunnel")],
                &[(0, 700), (4000, 700)],
            ),
        ]);
        let tunnels: Vec<Way> = scene
            .ways
            .iter()
            .filter(|w| w.what.tunnel)
            .map(|w| w.what.way)
            .collect();
        assert_eq!(tunnels, [Way::Main, Way::Rail]);
        assert!(scene.ways.iter().all(|w| !(w.what.tunnel && w.what.major)));
        let u = |v: i16| f32::from(v) / 4096.0;
        let mut mouths: Vec<_> = scene.portals.iter().map(|p| (p.p, p.out)).collect();
        mouths.sort_by(|a, b| a.0[0].total_cmp(&b.0[0]));
        assert_eq!(
            mouths,
            [
                ([u(1000), u(2000)], [-1.0, 0.0]),
                ([u(3000), u(2000)], [1.0, 0.0])
            ]
        );
    }

    #[test]
    fn a_road_tunnel_is_a_bore_with_its_mouths_where_ways_on_the_ground_reach_it() {
        let tunnel = [("brunnel", "tunnel"), ("layer", "-1")];
        let scene = lines(&[
            (&[], &[(0, 2000), (1000, 2000)]),
            (&tunnel, &[(1000, 2000), (3000, 2000)]),
            (&[], &[(3000, 2000), (4000, 2000)]),
            // Cut at the tile's buffer, it comes out on this side only.
            (&tunnel, &[(-64, 3000), (2000, 3000)]),
            (&[], &[(2000, 3000), (2500, 3000)]),
            (
                &[("class", "rail"), ("brunnel", "tunnel")],
                &[(0, 1000), (4000, 1000)],
            ),
            // A road along over a tunnel cuts its dashes, not its bore.
            (&tunnel, &[(500, 3500), (3500, 3500)]),
            (&[], &[(500, 3510), (3500, 3510)]),
        ]);
        let u = |v: i16| f32::from(v) / 4096.0;
        let mut bores: Vec<_> = scene
            .blocks
            .bores()
            .iter()
            .map(|b| (b.line.clone(), b.mouth))
            .collect();
        bores.sort_by(|a, b| a.0[0][1].total_cmp(&b.0[0][1]));
        assert_eq!(
            bores,
            [
                (vec![[u(1000), u(2000)], [u(3000), u(2000)]], [true, true]),
                (vec![[u(-64), u(3000)], [u(2000), u(3000)]], [false, true]),
                (vec![[u(500), u(3500)], [u(3500), u(3500)]], [false, false]),
            ]
        );
    }

    #[test]
    fn a_tunnel_s_dashes_end_however_long_or_far_it_is() {
        let all = |at: f32, len: f32, dash: f32| dashes(at, len, dash).collect::<Vec<_>>();
        assert!(all(0.0, 0.0, 10.0).is_empty());
        assert!(all(100.0, 0.0, 10.0).is_empty());
        // Where s / dash rounds below a whole number, as a loop on floats stalled.
        let d = all(4281.315, 500.0, 8.494_673);
        assert!(!d.is_empty() && d.len() <= 31, "{}", d.len());
        for (at, len, dash) in [
            (0.0, 5.0e6, 0.5),
            (1.0e9, 3000.0, 2.0),
            (1.0e9, 1.0e9, 1.0e-3),
        ] {
            let d = all(at, len, dash);
            assert!(d.len() <= MAX_DASHES, "{at} {len} {dash}: {}", d.len());
            assert!(
                d.iter()
                    .all(|&(a, b)| (0.0..=1.0).contains(&a) && a < b && b <= 1.0)
            );
        }
        // Half the line, in dashes as long as the gaps.
        let d = all(0.0, 100.0, 10.0);
        assert_eq!(d.len(), 5);
        assert!((d.iter().map(|(a, b)| b - a).sum::<f32>() - 0.5).abs() < 1e-5);
    }

    #[test]
    fn a_portal_belongs_to_the_tile_it_lies_in() {
        // In the buffer around the tile it is the neighbour's, which draws it.
        let tunnel = [("brunnel", "tunnel")];
        let scene = lines(&[
            (&tunnel, &[(-40, 1000), (2000, 1000)]),
            (&[], &[(-60, 1000), (-40, 1000)]),
            (&tunnel, &[(2000, 3000), (4120, 3000)]),
            (&[], &[(4120, 3000), (4150, 3000)]),
            (&tunnel, &[(1000, 2000), (3000, 2000)]),
            (&[], &[(3000, 2000), (4000, 2000)]),
        ]);
        let at: Vec<_> = scene.portals.iter().map(|p| p.p).collect();
        assert_eq!(at, [[3000.0 / 4096.0, 2000.0 / 4096.0]]);
    }

    #[test]
    fn a_tunnel_under_a_road_along_it_has_no_dashes_there() {
        let tunnel = [("brunnel", "tunnel")];
        // About 10 m beside a road along it, and across under it.
        let scene = lines(&[
            (&[], &[(0, 1000), (4000, 1000)]),
            (&tunnel, &[(500, 1017), (3500, 1017)]),
            (&tunnel, &[(2000, 100), (2000, 3900)]),
        ]);
        let mut left: Vec<f32> = scene
            .ways
            .iter()
            .filter(|w| w.what.tunnel)
            .map(|w| {
                let pairs = w.rings.iter().flat_map(|r| r.windows(2));
                pairs
                    .map(|p| (p[1][0] - p[0][0]).hypot(p[1][1] - p[0][1]))
                    .sum()
            })
            .collect();
        left.sort_by(f32::total_cmp);
        assert!(left[0] < 1e-6, "{left:?}");
        assert!((left[1] - 3800.0 / 4096.0).abs() < 1e-4, "{left:?}");
    }

    #[test]
    fn a_portal_too_small_to_see_is_left_out() {
        let cam = camera(200, 120);
        // As wide as a street, at the pivot and far ahead on the ground.
        let half = PORTAL_W / 2.0 + 1.0;
        assert!(portal_seen(&cam, half, 0.0));
        assert!(!portal_seen(&cam, half, 1.0e6));
    }
}
