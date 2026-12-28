//! Plugin points, labels and lines, projected through the camera and
//! drawn in front of everything else, and the objects' models, hidden
//! behind nearer terrain and buildings.

use crate::theme::Color;
use unicode_width::UnicodeWidthChar;

use super::camera::{Anchor, Dot, clip, cross_near};
use super::globe::Globe;
use super::layers::Layers;
use super::place::Place;
use super::sky::Daylight;
use super::world::World;
use crate::geo::LonLat;
use crate::map::render::frame::MapCell;
use crate::map::render::objects::{Model, Pose};
use crate::map::render::overlay::{UserMark, UserPolyline};
use crate::theme::palette::mix;

/// Ground length of the pieces a line is cut into, in camera distances,
/// so it can follow ground that is not flat.
const PIECE: f32 = 0.05;
const MAX_PIECES: usize = 64;
/// A line's steps in degrees, and the most one segment is cut into.
const STEP_DEG: f64 = 0.1;
const MAX_STEPS: usize = 512;
/// How far past the sides of the screen a line is kept before it is cut.
const SIDE_SLACK: f32 = 1.05;
/// Metres from the camera within which a model is drawn whole even past
/// the ball's seam: that near, the flat ground's placement is true.
const NEAR_MODEL: f32 = 50_000.0;
/// Below this size on screen, in dots, a model shows as one dot.
const MODEL_MIN_DOTS: f32 = 3.0;
/// Where the light on a model's faces comes from, east, north and up:
/// high in the north-west, as on the buildings' walls.
const LIGHT: [f32; 3] = [-0.82 * 0.6, 0.57 * 0.6, 1.0];
/// How much of a model's color a face keeps, turned from the light and
/// facing it.
const SHADE: (f32, f32) = (0.35, 0.7);
/// How dark a model's shadow makes what is under it, 0 to 1.
const SHADOW: f32 = 0.5;
/// Metres over the ground a shadow lies, so the ground does not hide it.
const SHADOW_LIFT: f32 = 0.2;
/// Steps between them in 256 colors.
pub(super) const SHADES: usize = 5;

/// A model color's shades in 256 colors, from turned from the light to
/// facing it. Each takes a search of the palette, so the 3D view keeps
/// them.
pub(super) fn shades(color: Color) -> [Color; SHADES] {
    let (lo, hi) = SHADE;
    std::array::from_fn(|i| {
        mix(
            Color::Indexed(16),
            color,
            lo + (hi - lo) * i as f32 / (SHADES - 1) as f32,
        )
    })
}

/// Where world coordinates land around the map center, and how marks
/// and models are painted there.
#[derive(Clone, Copy)]
pub(super) struct Ground<'a> {
    pub(super) place: Place<'a>,
    /// Whether colors may be 24-bit, for the shades of models' faces.
    pub(super) truecolor: bool,
    /// The shades in 256 colors of the colors models' faces have, as
    /// [`shades`] makes them.
    pub(super) shades: &'a [(Color, [Color; SHADES])],
    /// High up, the sun that lights models' faces.
    pub(super) daylight: Option<Daylight>,
    /// Where an eye stands.
    pub(super) eye: Option<Eye>,
    /// The decks and roofs shadows lie on.
    pub(super) world: &'a World,
}

/// Where an eye stands, how many metres over the pivot, and the way it
/// faces there.
#[derive(Clone, Copy)]
pub(super) struct Eye {
    pub(super) at: LonLat,
    pub(super) high: f64,
    pub(super) heading: f64,
}

/// The frame's models laid out on the screen: faces, lines and shadows,
/// in the order they draw. Laid out once a frame, they are only filled
/// into each strip.
#[derive(Default)]
pub(super) struct Laid(Vec<Piece>);

enum Piece {
    Line(Dot, Dot, Color, bool),
    Face([Dot; 3], Color),
    ShadowFace([Dot; 3], u8),
    ShadowLine(Dot, Dot, u8),
}

impl Laid {
    /// Fill the models into `layers`, the rows of its strip.
    pub(super) fn fill(&self, layers: &mut Layers) {
        for piece in &self.0 {
            match *piece {
                Piece::Line(a, b, color, faced) => layers.model_line(a, b, color, faced),
                Piece::Face(k, fill) => layers.model_face(k, fill),
                Piece::ShadowFace(k, dark) => layers.shadow_face(k, dark),
                Piece::ShadowLine(a, b, dark) => layers.shadow_line(a, b, dark),
            }
        }
    }
}

impl Ground<'_> {
    pub(super) fn line(&self, line: &UserPolyline, layers: &mut Layers) {
        let alt = |i: usize| line.alts.get(i).copied().unwrap_or(0.0);
        if let Some(g) = self.place.globe {
            self.ball_line(g, line, layers);
            return;
        }
        for (i, pair) in line.coords.windows(2).enumerate() {
            let (p, q) = (pair[0], pair[1]);
            // The short way round, in steps short enough that the line
            // keeps to its course as the true distances bend it.
            let dlon = (q.lon - p.lon + 540.0).rem_euclid(360.0) - 180.0;
            let n = ((dlon.abs().max((q.lat - p.lat).abs()) / STEP_DEG).ceil() as usize)
                .clamp(1, MAX_STEPS);
            let point = |k: usize| {
                let t = k as f64 / n as f64;
                let ll = LonLat {
                    lon: p.lon + dlon * t,
                    lat: p.lat + (q.lat - p.lat) * t,
                };
                let [east, north] = self.place.at.place(ll)?;
                let up = alt(i) + (alt(i + 1) - alt(i)) * t as f32;
                Some([east as f32, north as f32, up])
            };
            let mut a = point(0);
            for k in 1..=n {
                let b = point(k);
                if let (Some(a), Some(b)) = (a, b) {
                    self.segment(a, b, line.color, layers);
                }
                a = b;
            }
        }
    }

    /// A line seen from far out, in steps from point to point as they
    /// land, on the ball or nearer.
    fn ball_line(&self, g: &Globe, line: &UserPolyline, layers: &mut Layers) {
        let alt = |i: usize| line.alts.get(i).copied().unwrap_or(0.0);
        for (i, pair) in line.coords.windows(2).enumerate() {
            let (p, q) = (pair[0], pair[1]);
            let dlon = (q.lon - p.lon + 540.0).rem_euclid(360.0) - 180.0;
            let n = ((dlon.abs().max((q.lat - p.lat).abs()) / STEP_DEG).ceil() as usize)
                .clamp(1, MAX_STEPS);
            let mut last = None;
            for k in 0..=n {
                let t = k as f64 / n as f64;
                let ll = LonLat {
                    lon: p.lon + dlon * t,
                    lat: p.lat + (q.lat - p.lat) * t,
                };
                let up = alt(i) + (alt(i + 1) - alt(i)) * t as f32;
                let here = self.place.spot(g, ll, up, false).map(|(x, y, _)| (x, y));
                if let (Some(from), Some(to)) = (last, here) {
                    layers.mark_line(from, to, line.color);
                }
                last = here;
            }
        }
    }

    /// Seen from far out, the screen dot and inverse depth of a point
    /// `alt` metres above the ground (the sea with `sea`): as the nearer
    /// ground has it short of the ball's seam, else on the ball; `None`
    /// where hidden or behind the camera.
    /// Where a model at `p` stands from the eye, on the ground turned
    /// its way, and the ways east and north there: laid out round the
    /// eye as nearer ground is round the center.
    fn by_eye(&self, eye: Eye, p: &Pose) -> Option<([f32; 3], [[f32; 2]; 2])> {
        let c = crate::geo::ll2tile(eye.at.lon, eye.at.lat, self.place.at.z);
        let round = Anchor::new(c.x, c.y, self.place.at.z);
        let (s, c) = eye.heading.to_radians().sin_cos();
        let turn = |e: f64, n: f64| [(e * c - n * s) as f32, (e * s + n * c) as f32];
        let [east, north] = round.place(p.at)?;
        let d2 = east * east + north * north;
        let drop = d2 / (2.0 * f64::from(self.place.cam.bend().r));
        let ground = match self.place.at.place(p.at) {
            Some([e, n]) if !p.sea => f64::from(
                self.place.relief.height(&self.place.at, e as f32, n as f32)
                    + self.place.relief.pivot,
            ),
            _ => 0.0,
        };
        let up = p.alt + ground - drop - f64::from(self.place.relief.pivot) - eye.high;
        let [x, y] = turn(east, north);
        let [de, dn] = self.north(&round, p.at)?;
        Some(([x, y, up as f32], [turn(dn, -de), turn(de, dn)]))
    }

    /// The way north at `ll` on ground laid out round `round`: round a far
    /// center the meridians close in from that center's north.
    fn north(&self, round: &Anchor, ll: LonLat) -> Option<[f64; 2]> {
        let step = if ll.lat > 0.0 { -1e-5 } else { 1e-5 };
        let [e0, n0] = round.place(ll)?;
        let [e1, n1] = round.place(LonLat {
            lat: ll.lat + step,
            ..ll
        })?;
        let (de, dn) = ((e1 - e0) * step.signum(), (n1 - n0) * step.signum());
        let k = de.hypot(dn);
        Some([de / k, dn / k])
    }

    /// Cut a segment to the part in front of the camera and on screen,
    /// then draw it in pieces that follow the ground.
    fn segment(&self, a: [f32; 3], b: [f32; 3], color: Color, layers: &mut Layers) {
        let cam = self.place.cam;
        let ([ax, ay], [bx, by]) = (cam.turn(a[0], a[1]), cam.turn(b[0], b[1]));
        let (da, db) = (cam.depth(ay, a[2]), cam.depth(by, b[2]));
        let side = match cam.rolled() {
            Some(_) => SIDE_SLACK * cam.spread()[0],
            None => SIDE_SLACK * cam.w / 2.0 / cam.f,
        };
        let (mut t0, mut t1) = (0.0_f32, 1.0_f32);
        // Each bound keeps where `va + (vb - va) * t >= 0`.
        for (va, vb) in [
            (da - cam.near(), db - cam.near()),
            (cam.dist * cam.near_end - da, cam.dist * cam.near_end - db),
            (da * side - ax, db * side - bx),
            (da * side + ax, db * side + bx),
        ] {
            if va < 0.0 && vb < 0.0 {
                return;
            }
            if va < 0.0 {
                t0 = t0.max(va / (va - vb));
            } else if vb < 0.0 {
                t1 = t1.min(va / (va - vb));
            }
        }
        if t0.is_nan() || t1.is_nan() || t0 >= t1 {
            return;
        }
        let length = (b[0] - a[0]).hypot(b[1] - a[1]) * (t1 - t0);
        let pieces = ((length / (cam.dist * PIECE)).ceil() as usize).clamp(1, MAX_PIECES);
        let mut last = None;
        for s in 0..=pieces {
            let t = t0 + (t1 - t0) * s as f32 / pieces as f32;
            let p = [0, 1, 2].map(|k| a[k] + (b[k] - a[k]) * t);
            let up = p[2] + self.place.height(p[0], p[1]);
            let here = self.place.screen(p[0], p[1], up);
            if let (Some(from), Some(to)) = (last, here) {
                layers.mark_line(from, to, color);
            }
            last = here;
        }
    }

    /// Lay out `models` turned and placed: all their faces, then all
    /// their segments, so that every model's faces can hide every model's
    /// lines.
    pub(super) fn models<'m>(&self, models: impl Iterator<Item = &'m Model>) -> Laid {
        let models: Vec<_> = models.collect();
        let mut laid = Laid::default();
        for faces in [true, false] {
            for m in &models {
                self.model(m, &mut laid, faces);
            }
        }
        laid
    }

    /// Lay out a model's faces, or with `faces` false its segments. A
    /// model too small to show its shape draws as one dot where it
    /// stands.
    fn model(&self, m: &Model, laid: &mut Laid, faces: bool) {
        #[cfg(test)]
        tests::count_laid(m, faces);
        let p = &m.pose;
        let alt = p.alt as f32;
        let from_eye;
        let mut g = *self;
        // An eye lays the nearer ground out round itself: far out, f32
        // metres from the center it faces are too few for a model by it.
        let near = match self.eye {
            Some(eye) => {
                from_eye = self.place.cam.at_eye();
                g.place.cam = &from_eye;
                self.by_eye(eye, p)
            }
            None => self.place.near(p.at, alt, p.sea).and_then(|o| {
                let [de, dn] = self.north(&self.place.at, p.at)?;
                let (de, dn) = (de as f32, dn as f32);
                Some((
                    o,
                    [self.place.cam.turn(dn, -de), self.place.cam.turn(de, dn)],
                ))
            }),
        };
        // A model past the ball's seam stands on the ball, upright there;
        // one nearer, or beside a camera high up, on the nearer ground.
        let (o, [east, north, up]) = if let Some(ball) = self.place.globe
            && !near.is_some_and(|(q, _)| g.place.cam.depth(q[1], q[2]) < ball.seam.max(NEAR_MODEL))
        {
            let Some(f) = ball.frame(p.at, p.alt, self.eye.map(|e| (e.at, e.high))) else {
                return;
            };
            f
        } else {
            let Some((o, [[ex, ey], [nx, ny]])) = near else {
                return;
            };
            (o, [[ex, ey, 0.0], [nx, ny, 0.0], [0.0, 0.0, 1.0]])
        };
        let [h, pt, r] = [p.heading, p.pitch, p.roll].map(f32::to_radians);
        let (sh, ch, sp, cp, sr, cr) = (h.sin(), h.cos(), pt.sin(), pt.cos(), r.sin(), r.cos());
        // Metres east, north and up of where it stands.
        let turned = |x: f32, y: f32, z: f32| {
            let (x, y, z) = (x * m.scale, y * m.scale, z * m.scale);
            let (x, z) = (x * cr + z * sr, -x * sr + z * cr);
            let (y, z) = (y * cp - z * sp, y * sp + z * cp);
            [x * ch + y * sh, -x * sh + y * ch, z]
        };
        let put = |[e, n, z]: [f32; 3]| -> [f32; 3] {
            std::array::from_fn(|k| o[k] + east[k] * e + north[k] * n + up[k] * z)
        };
        let world = |x: f32, y: f32, z: f32| put(turned(x, y, z));
        if faces && m.shadow && self.place.globe.is_none() {
            g.shadow(m, &turned, &put, laid);
        }
        let mut span = (f32::MAX, f32::MIN, f32::MAX, f32::MIN);
        let mut lines = Vec::with_capacity(m.segments.len());
        for s in m.segments.iter() {
            let Some((a, b)) = clip(
                g.place.cam,
                world(s[0], s[1], s[2]),
                world(s[3], s[4], s[5]),
            ) else {
                continue;
            };
            for d in [a, b] {
                span = (
                    span.0.min(d.0),
                    span.1.max(d.0),
                    span.2.min(d.1),
                    span.3.max(d.1),
                );
            }
            lines.push((a, b));
        }
        if lines.is_empty() && m.faces.is_empty() {
            return;
        }
        if !lines.is_empty() && (span.1 - span.0).max(span.3 - span.2) < MODEL_MIN_DOTS {
            let o = world(0.0, 0.0, 0.0);
            if !faces && let Some((a, _)) = clip(g.place.cam, o, o) {
                laid.0.push(Piece::Line(a, a, m.color, false));
            }
            return;
        }
        if faces {
            let light = self.daylight.map(|d| {
                let [le, ln, lu] = d.light(p.at, LIGHT);
                std::array::from_fn(|k| east[k] * le + north[k] * ln + up[k] * lu)
            });
            let mut ring = Vec::new();
            for (i, face) in m.faces.iter().enumerate() {
                ring.clear();
                ring.extend(face.iter().map(|c| world(c[0], c[1], c[2])));
                let color = m.face_colors.get(i).copied().unwrap_or(m.color);
                let fill = if m.unlit {
                    color
                } else {
                    g.fill(color, &ring, light)
                };
                g.face(&ring, |k| laid.0.push(Piece::Face(k, fill)));
            }
            return;
        }
        let faced = !m.faces.is_empty();
        laid.0.extend(
            lines
                .into_iter()
                .map(|(a, b)| Piece::Line(a, b, m.color, faced)),
        );
    }

    /// The shadow of model `m` on the ground straight below it: its faces,
    /// or its lines if it has none, `turned` to metres east, north and up
    /// of where it stands and `put` on the turned ground there. It fades
    /// as it rises and is gone a hundred times its size up, about where
    /// the sun's width blurs a real one away.
    fn shadow(
        &self,
        m: &Model,
        turned: &dyn Fn(f32, f32, f32) -> [f32; 3],
        put: &dyn Fn([f32; 3]) -> [f32; 3],
        out: &mut Laid,
    ) {
        let p = &m.pose;
        let Some([e0, n0]) = self.place.at.place(p.at) else {
            return;
        };
        let relief = self.place.relief;
        let terrain = |e: f32, n: f32| {
            relief.height(&self.place.at, e0 as f32 + e, n0 as f32 + n) + relief.pivot
        };
        let stand = p.alt as f32 + if p.sea { 0.0 } else { terrain(0.0, 0.0) };
        // In a bore its floor would lie under the hill: none, not one on the hill.
        if self.world.tunnel(p.at, stand).flatten().is_some() {
            return;
        }
        // The highest of the ground, a deck and a roof under it.
        let ground = |e: f32, n: f32| {
            let per_deg = 6_378_137.0 * std::f64::consts::PI / 180.0;
            let ll = LonLat {
                lon: p.at.lon + f64::from(e) / (per_deg * p.at.lat.to_radians().cos()),
                lat: p.at.lat + f64::from(n) / per_deg,
            };
            let deck = self.world.deck(ll, stand).flatten();
            let roof = self.world.roof(ll).flatten().filter(|&r| r <= stand);
            deck.into_iter().chain(roof).fold(terrain(e, n), f32::max)
        };
        let under = ground(0.0, 0.0);
        let corners = m.faces.iter().flatten().copied();
        let ends = m
            .segments
            .iter()
            .flat_map(|s| [[s[0], s[1], s[2]], [s[3], s[4], s[5]]]);
        let (mut lo, mut hi) = ([f32::MAX; 2], [f32::MIN; 2]);
        for [x, y, _] in corners.chain(ends) {
            (lo, hi) = ([lo[0].min(x), lo[1].min(y)], [hi[0].max(x), hi[1].max(y)]);
        }
        let size = (hi[0] - lo[0]).max(hi[1] - lo[1]) * m.scale;
        let fade = 1.0 - (stand - under) / (100.0 * size);
        if !(stand >= under && fade > 0.0) {
            return;
        }
        let dark = (SHADOW * fade * 255.0) as u8;
        let laid = |[x, y, z]: [f32; 3]| {
            let [e, n, _] = turned(x, y, z);
            put([e, n, ground(e, n) - stand + SHADOW_LIFT])
        };
        if !m.faces.is_empty() {
            let mut ring = Vec::new();
            for face in m.faces.iter() {
                ring.clear();
                ring.extend(face.iter().map(|&c| laid(c)));
                self.face(&ring, |k| out.0.push(Piece::ShadowFace(k, dark)));
            }
            return;
        }
        for s in m.segments.iter() {
            let (a, b) = (laid([s[0], s[1], s[2]]), laid([s[3], s[4], s[5]]));
            if let Some((a, b)) = clip(self.place.cam, a, b) {
                out.0.push(Piece::ShadowLine(a, b, dark));
            }
        }
    }

    /// The fill of a model's face of `color` with corners `ring` on the
    /// turned ground: darker the more it turns from the light. In 24-bit colors
    /// it darkens smoothly, so that a rolling aircraft's faces do not
    /// jump from one step to the next.
    fn fill(&self, color: Color, ring: &[[f32; 3]], light: Option<[f32; 3]>) -> Color {
        let lit = self.light(ring, light);
        if self.truecolor {
            return mix(
                Color::Rgb([0, 0, 0]),
                color,
                SHADE.0 + (SHADE.1 - SHADE.0) * lit,
            );
        }
        let made;
        let tones = match self.shades.iter().find(|(c, _)| *c == color) {
            Some((_, t)) => t,
            None => {
                made = shades(color);
                &made
            }
        };
        tones[(lit * (SHADES - 1) as f32).round() as usize]
    }

    /// How much the side of a face the camera sees faces the light, 0
    /// to 1: `light`, on the turned ground, or else [`LIGHT`].
    fn light(&self, ring: &[[f32; 3]], light: Option<[f32; 3]>) -> f32 {
        if ring.len() < 3 {
            return 0.0;
        }
        let sub = |a: [f32; 3], b: [f32; 3]| [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
        let dot = |a: [f32; 3], b: [f32; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
        // Newell's normal, good for a ring a little out of plane.
        let mut n = [0.0f32; 3];
        for (i, a) in ring.iter().enumerate() {
            let b = ring[(i + 1) % ring.len()];
            n[0] += (a[1] - b[1]) * (a[2] + b[2]);
            n[1] += (a[2] - b[2]) * (a[0] + b[0]);
            n[2] += (a[0] - b[0]) * (a[1] + b[1]);
        }
        let len = dot(n, n).sqrt();
        if len == 0.0 {
            return 0.0;
        }
        let k = 1.0 / ring.len() as f32;
        let mid = ring.iter().fold([0.0; 3], |m, c| {
            [m[0] + c[0] * k, m[1] + c[1] * k, m[2] + c[2] * k]
        });
        let cam = self.place.cam;
        let eye = [0.0, -cam.dist * cam.cos_p, cam.zp + cam.dist * cam.sin_p];
        let toward = if dot(n, sub(eye, mid)) < 0.0 {
            -1.0
        } else {
            1.0
        };
        let l = light.unwrap_or_else(|| {
            let [le, ln, lu] = LIGHT;
            let [lx, ly] = cam.turn(le, ln);
            [lx, ly, lu]
        });
        (toward * dot(n, l) / len / dot(l, l).sqrt()).max(0.0)
    }

    /// A face with corners `ring` on the turned ground, cut at the near
    /// plane and handed to `tri` as triangles from its first corner.
    fn face(&self, ring: &[[f32; 3]], mut tri: impl FnMut([Dot; 3])) {
        let cam = self.place.cam;
        let near = cam.near();
        let mut dots: Vec<Dot> = Vec::with_capacity(ring.len() + 2);
        let mut put = |p: [f32; 3], d: f32| {
            let (x, y) = cam.screen(p[0], p[1], p[2], d);
            dots.push((x, y, 1.0 / d));
        };
        for (i, &a) in ring.iter().enumerate() {
            let b = ring[(i + 1) % ring.len()];
            let (da, db) = (cam.depth(a[1], a[2]), cam.depth(b[1], b[2]));
            if da >= near {
                put(a, da);
            }
            if (da < near) != (db < near) {
                put(cross_near(a, b, da, db, near), near);
            }
        }
        for k in 1..dots.len().saturating_sub(1) {
            tri([dots[0], dots[k], dots[k + 1]]);
        }
    }

    /// Write a mark's text at its projected cell, cut at the right edge.
    pub(super) fn mark(&self, mark: &UserMark, cells: &mut [MapCell], cols: usize, bg: Color) {
        let Some((x, y)) = self.place.at(mark.at, mark.alt, mark.sea) else {
            return;
        };
        let row = (y / 4.0) as usize;
        let mut col = (x / 2.0) as usize + usize::from(mark.skip);
        for ch in mark.text.chars() {
            let w = ch.width().unwrap_or(0);
            if w == 0 {
                continue;
            }
            if col + w > cols {
                break;
            }
            let i = row * cols + col;
            cells[i] = MapCell {
                ch,
                fg: mark.color,
                bg,
            };
            if w == 2 {
                cells[i + 1] = MapCell {
                    ch: ' ',
                    fg: Color::NONE,
                    bg,
                };
            }
            col += w;
        }
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::super::camera::{Camera, tile_zoom};
    use super::super::pack;
    use super::super::relief::Relief;
    use super::*;
    use crate::geo;
    use crate::map::{View3d, Viewport};
    use crate::theme::Indexed;

    const W: usize = 200;
    const H: usize = 120;
    const COLS: usize = W / 2;
    const CENTER: LonLat = LonLat {
        lon: 139.6917,
        lat: 35.6896,
    };
    /// Degrees of latitude per meter, near enough.
    const DEG_PER_M: f64 = 1.0 / 111_000.0;

    /// Each model laid out, by address, and whether its faces were.
    static LAID: std::sync::Mutex<Vec<(usize, bool)>> = std::sync::Mutex::new(Vec::new());

    pub(super) fn count_laid(m: &Model, faces: bool) {
        LAID.lock()
            .unwrap()
            .push((std::ptr::from_ref(m) as usize, faces));
    }

    /// How many times `m`'s faces and its lines were laid out since the
    /// last call.
    pub(in crate::map::render::view3d) fn times_laid(m: &Model) -> (usize, usize) {
        let at = std::ptr::from_ref(m) as usize;
        let mut laid = LAID.lock().unwrap();
        let faces = laid.iter().filter(|&&l| l == (at, true)).count();
        let lines = laid.iter().filter(|&&l| l == (at, false)).count();
        laid.retain(|l| l.0 != at);
        (faces, lines)
    }

    /// Lay out `m`'s faces or lines alone and fill them into `layers`.
    fn lay(g: &Ground, m: &Model, layers: &mut Layers, faces: bool) {
        let mut laid = Laid::default();
        g.model(m, &mut laid, faces);
        laid.fill(layers);
    }

    fn with_ground<T>(f: impl FnOnce(&Ground) -> T) -> T {
        with_colors(false, &[], f)
    }

    fn with_colors<T>(
        truecolor: bool,
        shades: &[(Color, [Color; SHADES])],
        f: impl FnOnce(&Ground) -> T,
    ) -> T {
        with_view(35.0, truecolor, shades, f)
    }

    fn with_view<T>(
        pitch: f64,
        truecolor: bool,
        shades: &[(Color, [Color; SHADES])],
        f: impl FnOnce(&Ground) -> T,
    ) -> T {
        let vp = Viewport {
            aspect: 1.0,
            center: CENTER,
            zoom: 15.5,
            width: W,
            height: H,
            heading: 0.0,
            view3d: None,
            hold: None,
        };
        let z = tile_zoom(vp.zoom, W);
        let cam = Camera::new(
            vp.center.lat,
            vp.zoom,
            View3d {
                heading: 0.0,
                pitch,
                alt: None,
                ..View3d::default()
            },
            W,
            H,
            z,
        );
        let c = geo::ll2tile(CENTER.lon, CENTER.lat, z);
        f(&Ground {
            place: Place {
                cam: &cam,
                relief: &Relief::new(W, H, cam.near_end, 0.0),
                at: Anchor::new(c.x, c.y, z),
                globe: None,
            },
            truecolor,
            shades,
            daylight: None,
            eye: None,
            world: &World::default(),
        })
    }

    fn north(m: f64) -> LonLat {
        LonLat {
            lon: CENTER.lon,
            lat: CENTER.lat + m * DEG_PER_M,
        }
    }

    fn blank() -> Vec<MapCell> {
        vec![
            MapCell {
                ch: '\u{2800}',
                fg: Indexed(0),
                bg: Indexed(0),
            };
            COLS * (H / 4)
        ]
    }

    fn mark(at: LonLat, alt: f32, text: &str) -> UserMark {
        UserMark {
            at,
            alt,
            sea: false,
            text: text.to_string(),
            color: Indexed(201),
            skip: 0,
        }
    }

    /// The cell `X` lands on, as (col, row).
    fn spot(at: LonLat, alt: f32) -> Option<(usize, usize)> {
        let mut cells = blank();
        with_ground(|g| g.mark(&mark(at, alt, "X"), &mut cells, COLS, Indexed(0)));
        let i = cells.iter().position(|c| c.ch == 'X')?;
        Some((i % COLS, i / COLS))
    }

    /// Cells a line colors.
    fn line_cells(coords: Vec<LonLat>, alts: Vec<f32>) -> usize {
        let mut layers = Layers::default();
        layers.reset(W, H);
        let line = UserPolyline {
            coords,
            color: Indexed(201),
            alts,
            halo: true,
        };
        with_ground(|g| g.line(&line, &mut layers));
        pack::cells(&layers.dots(), Indexed(0), Indexed(0), None)
            .iter()
            .filter(|c| c.fg == Indexed(201))
            .count()
    }

    fn model(at: LonLat, alt: f64, heading: f32, scale: f32) -> Model {
        use crate::map::render::objects::Pose;
        Model {
            pose: Pose {
                at,
                alt,
                sea: false,
                heading,
                pitch: 0.0,
                roll: 0.0,
            },
            // An arrow 40 m long pointing ahead, 20 m across.
            segments: std::sync::Arc::from([
                [0.0, -20.0, 0.0, 0.0, 20.0, 0.0],
                [-10.0, 10.0, 0.0, 0.0, 20.0, 0.0],
                [10.0, 10.0, 0.0, 0.0, 20.0, 0.0],
            ]),
            faces: std::sync::Arc::from([]),
            face_colors: std::sync::Arc::from([]),
            unlit: false,
            shadow: false,
            scale,
            color: Indexed(201),
        }
    }

    /// The dots a model colors.
    fn model_dots(m: &Model) -> Vec<(usize, usize)> {
        let mut layers = Layers::default();
        layers.reset(W, H);
        with_ground(|g| {
            lay(g, m, &mut layers, true);
            lay(g, m, &mut layers, false);
        });
        let cells = pack::cells(&layers.dots(), Indexed(0), Indexed(0), None);
        let mut out: Vec<_> = cells
            .iter()
            .enumerate()
            .filter(|(_, c)| c.fg == Indexed(201))
            .map(|(i, _)| (i % COLS, i / COLS))
            .collect();
        out.sort();
        out
    }

    #[test]
    fn a_model_turns_scales_and_shrinks_to_a_dot() {
        let ahead = model_dots(&model(CENTER, 50.0, 0.0, 1.0));
        let across = model_dots(&model(CENTER, 50.0, 90.0, 1.0));
        let cols = |d: &[(usize, usize)]| {
            d.iter().map(|c| c.0).max().unwrap() - d.iter().map(|c| c.0).min().unwrap()
        };
        assert!(!ahead.is_empty());
        assert!(
            cols(&across) > cols(&ahead),
            "turned east it spans more columns: {} vs {}",
            cols(&across),
            cols(&ahead)
        );
        let big = model_dots(&model(CENTER, 50.0, 90.0, 4.0));
        assert!(cols(&big) > 2 * cols(&across));
        assert_eq!(
            model_dots(&model(CENTER, 50.0, 0.0, 0.01)).len(),
            1,
            "a model a few centimetres long is one cell"
        );
    }

    /// The fills of a model of two squares lying side by side, 20 m
    /// each: the left one's and the right one's, in 24-bit colors or 256.
    fn square_fills(color: Color, face_colors: &[Color], truecolor: bool) -> (Color, Color) {
        let mut m = model(CENTER, 50.0, 0.0, 1.0);
        let square = |x: f32| {
            vec![
                [x, -10.0, 0.0],
                [x + 20.0, -10.0, 0.0],
                [x + 20.0, 10.0, 0.0],
                [x, 10.0, 0.0],
            ]
        };
        m.faces = std::sync::Arc::from([square(-20.0), square(0.0)]);
        m.face_colors = std::sync::Arc::from(face_colors);
        m.color = color;
        let mut layers = Layers::default();
        layers.reset(W, H);
        with_colors(truecolor, &[], |g| lay(g, &m, &mut layers, true));
        let cells = pack::cells(&layers.dots(), Indexed(0), Indexed(0), None);
        let fills = |cols: std::ops::Range<usize>| {
            let mut seen: Vec<Color> = Vec::new();
            for (i, cell) in cells.iter().enumerate() {
                for c in [cell.fg, cell.bg] {
                    if cols.contains(&(i % COLS)) && c != Indexed(0) && !seen.contains(&c) {
                        seen.push(c);
                    }
                }
            }
            assert_eq!(seen.len(), 1, "one fill a square: {seen:?}");
            seen[0]
        };
        (fills(0..COLS / 2 - 1), fills(COLS / 2 + 1..COLS))
    }

    #[test]
    fn each_face_is_filled_from_its_own_color() {
        let (red, blue, green) = (
            Color::Rgb([200, 40, 40]),
            Color::Rgb([40, 40, 200]),
            Color::Rgb([40, 200, 40]),
        );
        for truecolor in [true, false] {
            let (plain_red, same) = square_fills(red, &[], truecolor);
            assert_eq!(plain_red, same, "without face colors, the model's");
            let (plain_blue, _) = square_fills(blue, &[], truecolor);
            let (plain_green, _) = square_fills(green, &[], truecolor);
            assert_ne!(plain_red, plain_blue);
            assert_eq!(
                square_fills(green, &[red, blue], truecolor),
                (plain_red, plain_blue),
                "each shaded as a model of its color"
            );
            assert_eq!(
                square_fills(green, &[red], truecolor),
                (plain_red, plain_green),
                "a face past the colors' end takes the model's"
            );
        }
    }

    /// How many cells of a model of one white face alone, lit or not, are white.
    fn white_cells(unlit: bool) -> usize {
        let white = Color::Rgb([255, 255, 255]);
        let mut m = model(CENTER, 50.0, 0.0, 1.0);
        m.segments = std::sync::Arc::from([]);
        m.faces = std::sync::Arc::from([vec![
            [-20.0, -10.0, 0.0],
            [20.0, -10.0, 0.0],
            [20.0, 10.0, 0.0],
            [-20.0, 10.0, 0.0],
        ]]);
        m.color = white;
        m.unlit = unlit;
        let mut layers = Layers::default();
        layers.reset(W, H);
        with_colors(true, &[], |g| lay(g, &m, &mut layers, true));
        pack::cells(&layers.dots(), Indexed(0), Indexed(0), None)
            .iter()
            .filter(|c| c.fg == white || c.bg == white)
            .count()
    }

    #[test]
    fn an_unlit_face_fills_in_its_own_color_without_any_segment() {
        assert!(white_cells(true) > 0, "drawn with no segment, in white");
    }

    #[test]
    fn a_lit_face_is_shaded_darker_than_its_color_as_before() {
        assert_eq!(white_cells(false), 0);
    }

    #[test]
    fn high_up_a_face_is_lit_by_the_sun() {
        use super::super::sky::SkyLook;
        use crate::config::Sky;
        // 2026-12-16 03:00 UTC, noon in Tokyo, and midnight.
        const NOON: i64 = 1_797_390_000;
        let mut m = model(CENTER, 50.0, 0.0, 1.0);
        let flat = vec![
            [-10.0, -10.0, 0.0],
            [10.0, -10.0, 0.0],
            [10.0, 10.0, 0.0],
            [-10.0, 10.0, 0.0],
        ];
        m.faces = std::sync::Arc::from([flat]);
        m.color = Color::Rgb([200, 200, 200]);
        let fill = |t: Option<i64>| {
            let mut layers = Layers::default();
            layers.reset(W, H);
            with_colors(true, &[], |g| {
                let look = SkyLook {
                    when: Sky::Clock,
                    ..SkyLook::OFF
                };
                let daylight = t.and_then(|t| Daylight::new(&look, 100_000.0, CENTER, t as f64));
                let g = Ground {
                    daylight,
                    shades: g.shades,
                    ..*g
                };
                lay(&g, &m, &mut layers, true);
            });
            let cells = pack::cells(&layers.dots(), Indexed(0), Indexed(0), None);
            let c = cells.iter().flat_map(|c| [c.fg, c.bg]);
            c.filter(|&c| c != Indexed(0))
                .map(|c| c.rgb()[0])
                .max()
                .expect("a face")
        };
        let (fixed, noon, night) = (fill(None), fill(Some(NOON)), fill(Some(NOON + 43_200)));
        assert!(fixed > noon && noon > night, "{fixed} {noon} {night}");
    }

    /// The dots, column and row, a segment of a model drawn level at
    /// `heading` colors, seen from an eye `high` metres over the sea at
    /// `at` looking the same way 20° down, the model 2 km ahead in the
    /// middle of the view.
    fn seen_from_eye(at: LonLat, high: f32, heading: f64, seg: [f32; 6]) -> Vec<(usize, usize)> {
        use crate::map::Alt;
        use crate::map::render::objects::Pose;
        let (pitch, ahead) = (20.0_f64, 2000.0_f64);
        let view = View3d {
            heading,
            pitch,
            alt: Some(Alt {
                m: f64::from(high),
                sea: true,
                eye: true,
            }),
            ..View3d::default()
        };
        let (mut cam, anchor, _) = super::super::camera::frame(at, 16.0, view, (W, H, 1.0), high);
        cam.set_sea(0.0);
        let (sh, ch) = heading.to_radians().sin_cos();
        let m = Model {
            pose: Pose {
                at: LonLat {
                    lon: at.lon + ahead * sh * DEG_PER_M / at.lat.to_radians().cos(),
                    lat: at.lat + ahead * ch * DEG_PER_M,
                },
                alt: f64::from(high) - ahead * pitch.to_radians().tan(),
                sea: true,
                heading: heading as f32,
                pitch: 0.0,
                roll: 0.0,
            },
            segments: std::sync::Arc::from([seg]),
            faces: std::sync::Arc::from([]),
            face_colors: std::sync::Arc::from([]),
            unlit: false,
            shadow: false,
            scale: 1.0,
            color: Indexed(201),
        };
        let mut layers = Layers::default();
        layers.reset(W, H);
        let g = Ground {
            place: Place {
                cam: &cam,
                relief: &Relief::new(W, H, cam.near_end, 0.0),
                at: anchor,
                globe: None,
            },
            truecolor: false,
            shades: &[],
            daylight: None,
            eye: None,
            world: &World::default(),
        };
        lay(&g, &m, &mut layers, false);
        let dots = layers.dots();
        (0..dots.over.len())
            .filter(|&k| dots.over[k] == Indexed(201))
            .map(|k| (k % dots.w, k / dots.w))
            .collect()
    }

    #[test]
    fn a_level_model_far_from_where_an_eye_faces_looks_level_and_ahead() {
        // From orbit an eye faces ground over 1000 km ahead, where north
        // is not north under the model.
        for high in [500.0, 400_000.0] {
            for lat in [0.0, 30.0, 50.0, 70.0, -50.0] {
                for heading in [0.0, 45.0, 90.0, 135.0, 180.0, 270.0] {
                    let at = LonLat { lon: -30.0, lat };
                    let case = format!("{high} m, {lat}°, heading {heading}");
                    let wing =
                        seen_from_eye(at, high, heading, [-300.0, 0.0, 0.0, 300.0, 0.0, 0.0]);
                    let left = wing.iter().min().expect("the wing shows");
                    let right = wing.iter().max().expect("the wing shows");
                    assert!(
                        right.0 - left.0 > 40 && left.1.abs_diff(right.1) <= 1,
                        "{case}: the wing runs from {left:?} to {right:?}"
                    );
                    let nose = seen_from_eye(at, high, heading, [0.0, 0.0, 0.0, 0.0, 300.0, 0.0]);
                    let cols = nose.iter().map(|d| d.0.abs_diff(W / 2));
                    assert!(
                        cols.max().is_some_and(|c| c <= 1),
                        "{case}: the nose runs over columns {:?}",
                        nose.iter().map(|d| d.0).collect::<Vec<_>>()
                    );
                }
            }
        }
    }

    #[test]
    fn a_model_behind_the_camera_draws_nothing() {
        let behind = with_ground(|g| -2.0 * g.place.cam.dist / g.place.cam.cos_p);
        assert!(model_dots(&model(north(f64::from(behind)), 0.0, 0.0, 1.0)).is_empty());
    }

    #[test]
    fn the_center_lands_where_the_camera_looks() {
        let cy = with_ground(|g| g.place.cam.cy);
        assert_eq!(spot(CENTER, 0.0), Some((COLS / 2, (cy / 4.0) as usize)));
    }

    #[test]
    fn altitude_raises_a_mark() {
        let (col, row) = spot(CENTER, 0.0).unwrap();
        let (high_col, high_row) = spot(CENTER, 300.0).unwrap();
        assert_eq!(high_col, col);
        assert!(high_row + 5 < row, "{high_row} vs {row}");
    }

    #[test]
    fn marks_behind_the_camera_or_off_the_side_are_dropped() {
        let behind = with_ground(|g| -2.0 * g.place.cam.dist / g.place.cam.cos_p);
        assert_eq!(spot(north(f64::from(behind)), 0.0), None);
        let side = LonLat {
            lon: CENTER.lon + 0.2,
            lat: CENTER.lat,
        };
        assert_eq!(spot(side, 0.0), None);
        assert!(spot(north(200.0), 0.0).is_some());
    }

    #[test]
    fn a_mark_over_the_sea_draws_past_the_near_ground() {
        let drawn = |sea: bool| {
            with_view(5.0, false, &[], |g| {
                let at = north(f64::from(2.0 * g.place.cam.dist * g.place.cam.near_end));
                let mut cells = blank();
                let mut m = mark(at, 0.0, "X");
                m.sea = sea;
                g.mark(&m, &mut cells, COLS, Indexed(0));
                cells.iter().any(|c| c.ch == 'X')
            })
        };
        assert!(!drawn(false));
        assert!(drawn(true));
    }

    #[test]
    fn over_the_sea_far_off_is_lowered_by_the_earths_curve() {
        with_view(5.0, false, &[], |g| {
            let north_m = 20.0 * g.place.cam.dist * g.place.cam.near_end;
            let (_, y) = g
                .place
                .at(north(f64::from(north_m)), 0.0, true)
                .expect("on screen");
            let [tx, ty] = g.place.cam.turn(0.0, north_m);
            let (_, flat, _) = g.place.cam.project(tx, ty, 0.0, f32::INFINITY).unwrap();
            assert!(y > flat + 0.5, "{y} vs {flat}");
        });
    }

    #[test]
    fn text_is_cut_at_the_right_edge() {
        let mut cells = blank();
        let (col, row) = spot(CENTER, 0.0).unwrap();
        let mut m = mark(
            CENTER,
            0.0,
            "東京東京東京東京東京東京東京東京東京東京東京東京東京東京",
        );
        m.skip = 1;
        with_ground(|g| g.mark(&m, &mut cells, COLS, Indexed(0)));
        let line = &cells[row * COLS..(row + 1) * COLS];
        assert_eq!(line[col + 1].ch, '東');
        assert_ne!(line[COLS - 1].ch, '東', "half a character off the edge");
        assert_eq!(
            line[..=col].iter().filter(|c| c.fg == Indexed(201)).count(),
            0
        );
    }

    #[test]
    fn a_line_crossing_the_camera_keeps_its_front_part() {
        let behind = with_ground(|g| -2.0 * g.place.cam.dist / g.place.cam.cos_p);
        let whole = line_cells(vec![north(f64::from(behind)), north(300.0)], Vec::new());
        let front = line_cells(vec![CENTER, north(300.0)], Vec::new());
        assert!(front > 0);
        assert!(whole >= front, "{whole} vs {front}");
        let back = north(f64::from(behind) * 2.0);
        assert_eq!(
            line_cells(vec![back, north(f64::from(behind))], Vec::new()),
            0
        );
    }

    #[test]
    fn a_raised_line_is_drawn_higher() {
        let row_of = |alts: Vec<f32>| {
            let mut layers = Layers::default();
            layers.reset(W, H);
            let line = UserPolyline {
                coords: vec![
                    LonLat {
                        lon: CENTER.lon - 0.001,
                        lat: CENTER.lat,
                    },
                    LonLat {
                        lon: CENTER.lon + 0.001,
                        lat: CENTER.lat,
                    },
                ],
                color: Indexed(201),
                alts,
                halo: true,
            };
            with_ground(|g| g.line(&line, &mut layers));
            let cells = pack::cells(&layers.dots(), Indexed(0), Indexed(0), None);
            cells.iter().position(|c| c.fg == Indexed(201)).unwrap() / COLS
        };
        assert!(row_of(vec![300.0, 300.0]) + 5 < row_of(Vec::new()));
    }

    #[test]
    fn a_line_around_the_world_does_not_jump() {
        let around = (0..=72)
            .map(|i| LonLat {
                lon: -180.0 + f64::from(i) * 5.0,
                lat: CENTER.lat,
            })
            .collect();
        let short = vec![
            LonLat {
                lon: CENTER.lon - 0.01,
                lat: CENTER.lat,
            },
            LonLat {
                lon: CENTER.lon + 0.01,
                lat: CENTER.lat,
            },
        ];
        assert_eq!(
            line_cells(around, Vec::new()),
            line_cells(short, Vec::new())
        );
    }

    const GROUND: Color = Color::Rgb([40, 60, 120]);

    /// The cells model `m` darkens on ground of `GROUND`, by darkness:
    /// with `wall`, behind a building's face that fills the view; with
    /// `ball`, seen as from far out.
    fn shadow_cells(m: &Model, wall: bool, ball: bool) -> Vec<(usize, f32)> {
        shadow_cells_on(m, wall, ball, &World::default(), None)
    }

    /// As `shadow_cells`, with `world`'s decks, roofs and bores, and on
    /// `relief`'s ground if given.
    fn shadow_cells_on(
        m: &Model,
        wall: bool,
        ball: bool,
        world: &World,
        relief: Option<&Relief>,
    ) -> Vec<(usize, f32)> {
        let mut layers = Layers::default();
        layers.reset(W, H);
        if wall {
            let all = vec![vec![
                (0.0, 0.0),
                (W as f32, 0.0),
                (W as f32, H as f32),
                (0.0, H as f32),
            ]];
            layers.fill(&all, Some([0.0, 0.0, 1e3]), Indexed(5), 0, 1);
        }
        with_ground(|g| {
            let own;
            let mut g = *g;
            g.world = world;
            if let Some(r) = relief {
                g.place.relief = r;
            }
            if ball {
                own = super::super::globe::Globe::new(g.place.cam, &g.place.at, 0.0);
                g.place.globe = Some(&own);
            }
            lay(&g, m, &mut layers, true);
            lay(&g, m, &mut layers, false);
        });
        let mut cells = pack::cells(&layers.dots(), GROUND, GROUND, None);
        pack::shadow(
            &mut cells,
            COLS,
            W,
            layers.shadow_dots(),
            layers.model_dots().iter().copied(),
            |c, t| mix(c, Color::Rgb([0, 0, 0]), t),
        );
        cells
            .iter()
            .enumerate()
            .map(|(i, c)| (i, 1.0 - c.bg.rgb()[2] as f32 / 120.0))
            .filter(|&(_, dark)| dark > 0.0)
            .collect()
    }

    fn shadowed(alt: f64) -> Model {
        let mut m = model(CENTER, alt, 0.0, 1.0);
        m.shadow = true;
        m
    }

    fn darkest(cells: &[(usize, f32)]) -> f32 {
        cells.iter().map(|c| c.1).fold(0.0, f32::max)
    }

    #[test]
    fn a_shadow_darkens_the_ground_straight_below_in_its_own_colors() {
        // High enough that the shadow shows beside the model's lines.
        let cells = shadow_cells(&shadowed(20.0), false, false);
        assert!(!cells.is_empty(), "lines alone cast one");
        let mut on = model(CENTER, 0.0, 0.0, 1.0);
        on.color = Indexed(201);
        let under: Vec<usize> = model_dots(&on).iter().map(|(c, r)| r * COLS + c).collect();
        for (i, _) in &cells {
            assert!(
                under
                    .iter()
                    .any(|u| (u % COLS).abs_diff(i % COLS) <= 1
                        && (u / COLS).abs_diff(i / COLS) <= 1),
                "cell {i} is not under the model"
            );
        }
        assert!(
            shadow_cells(&model(CENTER, 20.0, 0.0, 1.0), false, false).is_empty(),
            "only with shadow"
        );
    }

    /// A square 160 m across lying level at `alt`, rolled `roll`.
    fn square(alt: f64, roll: f32) -> Model {
        let mut m = shadowed(alt);
        m.segments = std::sync::Arc::from([]);
        m.faces = std::sync::Arc::from([vec![
            [-20.0, -20.0, 0.0],
            [20.0, -20.0, 0.0],
            [20.0, 20.0, 0.0],
            [-20.0, 20.0, 0.0],
        ]]);
        m.pose.roll = roll;
        m.scale = 4.0;
        m
    }

    #[test]
    fn a_shadow_is_the_faces_outline_turned_by_roll() {
        let level = shadow_cells(&square(20.0, 0.0), false, false).len();
        let edge_on = shadow_cells(&square(20.0, 90.0), false, false).len();
        assert!(level > 0 && edge_on * 4 < level, "{edge_on} of {level}");
    }

    #[test]
    fn a_shadow_fades_with_height_and_is_gone_a_hundred_sizes_up() {
        let low = darkest(&shadow_cells(&square(20.0, 0.0), false, false));
        let mid = darkest(&shadow_cells(&square(8000.0, 0.0), false, false));
        assert!(low > mid && mid > 0.0, "{low} {mid}");
        assert!(shadow_cells(&square(16100.0, 0.0), false, false).is_empty());
    }

    #[test]
    fn a_shadow_behind_a_building_or_from_far_out_is_not_drawn() {
        assert!(shadow_cells(&shadowed(20.0), true, false).is_empty());
        assert!(shadow_cells(&shadowed(20.0), false, true).is_empty());
    }

    #[test]
    fn a_shadow_lies_on_a_deck_under_the_model() {
        use super::super::blocks::{Blocks, Slab};
        use super::super::deck::Deck;
        use crate::map::tile::TileKey;
        let z = tile_zoom(15.5, W);
        let t = geo::ll2tile(CENTER.lon, CENTER.lat, z);
        let key = TileKey {
            z,
            x: t.x as i32,
            y: t.y as i32,
        };
        let y = (t.y - t.y.floor()) as f32;
        // Across the tile under the center, 200 m wide and 60 m up.
        let deck = Slab {
            line: vec![[0.0, y], [1.0, y]],
            width: 200.0,
            high: 60.0,
            deck: Deck {
                way: 0,
                ring: 0,
                ends: [60.0, 60.0],
                inset: [0.0; 2],
                along: vec![0.0, 1.0],
                within: [0.0, 1.0],
                lift: Vec::new(),
            },
            joined: Vec::new(),
        };
        let mut relief = Relief::new(100, 100, 1.0, 0.0);
        relief.add_blocks(
            &key,
            &std::sync::Arc::new(Blocks::new(&[], vec![deck], Vec::new(), 4096)),
        );
        let world = World::ground(z, std::sync::Arc::new(relief));
        // The model hides the shadow's far edge: its near one tells.
        let low =
            |cells: &[(usize, f32)]| cells.iter().map(|c| c.0 / COLS).max().expect("a shadow");
        let ground = low(&shadow_cells(&square(100.0, 0.0), false, false));
        let deck = low(&shadow_cells_on(
            &square(100.0, 0.0),
            false,
            false,
            &world,
            None,
        ));
        assert!(
            deck < ground,
            "laid higher, on the deck: row {deck} against {ground}"
        );
    }

    /// The ground under the center: `ground` metres up, `hill` more from
    /// `from` metres east of it on, with a road tunnel's bore from its mouth
    /// at the center 600 m east if `bore`; as the shadow's world and ground.
    fn hill(ground: f32, hill: f32, from: f64, bore: bool) -> (World, Relief) {
        use super::super::blocks::Blocks;
        use super::super::tunnel::Bore;
        use crate::map::terrain::grid::Grid;
        use crate::map::tile::TileKey;
        let z = tile_zoom(15.5, W);
        let t = geo::ll2tile(CENTER.lon, CENTER.lat, z);
        let key = TileKey {
            z,
            x: t.x as i32,
            y: t.y as i32,
        };
        let [x, y] = [(t.x - t.x.floor()) as f32, (t.y - t.y.floor()) as f32];
        let per_m = (1.0 / geo::tile_meters(CENTER.lat, z)) as f32;
        let bores: Vec<Bore> = bore
            .then(|| Bore {
                line: vec![[x, y], [x + 600.0 * per_m, y]],
                width: 10.0,
                mouth: [true, true],
                way: 6,
            })
            .into_iter()
            .collect();
        let start = x + from as f32 * per_m;
        let height = move |[px, _]: [f32; 2]| ground + if px >= start { hill } else { 0.0 };
        let make = || {
            let mut relief = Relief::new(W, H, 1.0, 0.0);
            let blocks = Blocks::new(&[], Vec::new(), bores.clone(), 4096);
            relief.add_blocks(&key, &std::sync::Arc::new(blocks));
            relief.add(&key, &std::sync::Arc::new(Grid::from_fn(height)));
            relief
        };
        (World::ground(z, std::sync::Arc::new(make())), make())
    }

    #[test]
    fn a_model_in_a_road_tunnel_casts_no_shadow_even_at_its_mouth() {
        // At its mouth a bore's floor is the ground: a car there stands on
        // it. Its faces are drawn 20 m up so as not to hide its shadow.
        let mut car = square(0.5, 0.0);
        car.pose.sea = true;
        car.pose.alt = 100.5;
        car.faces = std::sync::Arc::from([car.faces[0]
            .iter()
            .map(|&[x, y, _]| [x, y, 5.0])
            .collect::<Vec<_>>()]);
        let (open, ground) = hill(100.0, 60.0, 150.0, false);
        let open = shadow_cells_on(&car, false, false, &open, Some(&ground));
        assert!(!open.is_empty(), "out of a bore it casts one");
        let (world, ground) = hill(100.0, 60.0, 150.0, true);
        assert!(shadow_cells_on(&car, false, false, &world, Some(&ground)).is_empty());
    }

    #[test]
    fn an_aircraft_over_a_hill_lays_its_shadow_on_the_hill_not_the_bore_under_it() {
        let mut plane = square(0.5, 0.0);
        plane.pose.sea = true;
        plane.pose.alt = 180.0;
        let (bare, ground) = hill(100.0, 60.0, -300.0, false);
        let bare = shadow_cells_on(&plane, false, false, &bare, Some(&ground));
        let (bored, ground) = hill(100.0, 60.0, -300.0, true);
        let bored = shadow_cells_on(&plane, false, false, &bored, Some(&ground));
        assert!(!bare.is_empty());
        assert_eq!(bored, bare);
    }
}
