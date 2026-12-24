//! Plugin points, labels and lines, projected through the camera and
//! drawn in front of everything else, and the objects' models, hidden
//! behind nearer terrain and buildings.

use crate::theme::Color;
use unicode_width::UnicodeWidthChar;

use super::camera::{Anchor, Camera, Dot, clip, cross_near};
use super::globe::Globe;
use super::layers::Layers;
use super::lens::Relief;
use super::sky::Daylight;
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

/// Where world coordinates land around the map center.
#[derive(Clone, Copy)]
pub(super) struct Ground<'a> {
    pub(super) cam: &'a Camera,
    /// The terrain marks stand on.
    pub(super) relief: &'a Relief,
    pub(super) at: Anchor,
    /// Whether colors may be 24-bit, for the shades of models' faces.
    pub(super) truecolor: bool,
    /// The shades in 256 colors of the colors models' faces have, as
    /// [`shades`] makes them.
    pub(super) shades: &'a [(Color, [Color; SHADES])],
    /// The ball, seen from far out: what lies past its seam stands on it.
    pub(super) globe: Option<&'a Globe>,
    /// High up, the sun that lights models' faces.
    pub(super) daylight: Option<Daylight>,
    /// Where an eye stands.
    pub(super) eye: Option<Eye>,
}

/// Where an eye stands, how many metres over the pivot, and the way it
/// faces there.
#[derive(Clone, Copy)]
pub(super) struct Eye {
    pub(super) at: LonLat,
    pub(super) high: f64,
    pub(super) heading: f64,
}

impl Ground<'_> {
    /// Height above the pivot of the ground drawn `east` and `north`
    /// metres from the center, lowered by the earth's curve.
    pub(super) fn height(&self, east: f32, north: f32) -> f32 {
        self.relief.height(&self.at, east, north) - self.drop(east, north)
    }

    /// Metres the earth's curve lowers the ground `east` and `north`
    /// metres from the center.
    pub(super) fn drop(&self, east: f32, north: f32) -> f32 {
        let [x, y] = self.cam.turn(east, north);
        self.cam.bend().drop(x, y)
    }

    /// Height above the pivot of a point `alt` metres above the sea,
    /// lowered by the earth's curve as the far ground is.
    pub(super) fn over_sea(&self, east: f32, north: f32, alt: f32) -> f32 {
        alt - self.relief.pivot - self.drop(east, north)
    }

    /// Screen dots of a point `up` meters above the ground at the center,
    /// or `None` behind the camera or past the far end.
    fn screen(&self, east: f32, north: f32, up: f32) -> Option<(f32, f32)> {
        let [x, y] = self.cam.turn(east, north);
        let (sx, sy, _) = self.cam.project(x, y, up, self.cam.near_end)?;
        Some((sx, sy))
    }

    pub(super) fn line(&self, line: &UserPolyline, layers: &mut Layers) {
        let alt = |i: usize| line.alts.get(i).copied().unwrap_or(0.0);
        if let Some(g) = self.globe {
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
                let [east, north] = self.at.place(ll)?;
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
                let here = self.spot(g, ll, up, false).map(|(x, y, _)| (x, y));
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
    fn spot(&self, g: &Globe, ll: LonLat, alt: f32, sea: bool) -> Option<Dot> {
        let cam = self.cam;
        if let Some(p) = self.near(ll, alt, sea)
            && cam.depth(p[1], p[2]) < g.seam
        {
            let (x, y, d) = cam.project(p[0], p[1], p[2], f32::MAX)?;
            return Some((x, y, 1.0 / d));
        }
        let p = g.place(ll, alt)?;
        let (x, y, d) = cam.project(p[0], p[1], p[2], f32::MAX)?;
        Some((x, y, 1.0 / d))
    }

    /// Where a model at `p` stands from the eye, on the ground turned
    /// its way, and the ways east and north there: laid out round the
    /// eye as nearer ground is round the center.
    fn by_eye(&self, eye: Eye, p: &Pose) -> Option<([f32; 3], [[f32; 2]; 2])> {
        let c = crate::geo::ll2tile(eye.at.lon, eye.at.lat, self.at.z);
        let round = Anchor::new(c.x, c.y, self.at.z);
        let (s, c) = eye.heading.to_radians().sin_cos();
        let turn = |e: f64, n: f64| [(e * c - n * s) as f32, (e * s + n * c) as f32];
        let [east, north] = round.place(p.at)?;
        let d2 = east * east + north * north;
        let drop = d2 / (2.0 * f64::from(self.cam.bend().r));
        let ground = match self.at.place(p.at) {
            Some([e, n]) if !p.sea => {
                f64::from(self.relief.height(&self.at, e as f32, n as f32) + self.relief.pivot)
            }
            _ => 0.0,
        };
        let up = p.alt + ground - drop - f64::from(self.relief.pivot) - eye.high;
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

    /// A point `alt` metres above the ground (the sea with `sea`) at `ll`
    /// on the turned ground, as nearer ground has it.
    pub(super) fn near(&self, ll: LonLat, alt: f32, sea: bool) -> Option<[f32; 3]> {
        let [east, north] = self.at.place(ll)?;
        let (east, north) = (east as f32, north as f32);
        let up = if sea {
            self.over_sea(east, north, alt)
        } else {
            alt + self.height(east, north)
        };
        let [x, y] = self.cam.turn(east, north);
        Some([x, y, up])
    }

    /// Cut a segment to the part in front of the camera and on screen,
    /// then draw it in pieces that follow the ground.
    fn segment(&self, a: [f32; 3], b: [f32; 3], color: Color, layers: &mut Layers) {
        let cam = self.cam;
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
            let up = p[2] + self.height(p[0], p[1]);
            let here = self.screen(p[0], p[1], up);
            if let (Some(from), Some(to)) = (last, here) {
                layers.mark_line(from, to, color);
            }
            last = here;
        }
    }

    /// Draw a model turned and placed: its faces, or with `faces` false
    /// its segments, so that every model's faces can hide every model's
    /// lines. A model too small to show its shape draws as one dot
    /// where it stands.
    pub(super) fn model(&self, m: &Model, layers: &mut Layers, faces: bool) {
        let p = &m.pose;
        let alt = p.alt as f32;
        let from_eye;
        let mut g = *self;
        // An eye lays the nearer ground out round itself: far out, f32
        // metres from the center it faces are too few for a model by it.
        let near = match self.eye {
            Some(eye) => {
                from_eye = self.cam.at_eye();
                g.cam = &from_eye;
                self.by_eye(eye, p)
            }
            None => self.near(p.at, alt, p.sea).and_then(|o| {
                let [de, dn] = self.north(&self.at, p.at)?;
                let (de, dn) = (de as f32, dn as f32);
                Some((o, [self.cam.turn(dn, -de), self.cam.turn(de, dn)]))
            }),
        };
        // A model past the ball's seam stands on the ball, upright there;
        // one nearer, or beside a camera high up, on the nearer ground.
        let (o, [east, north, up]) = if let Some(ball) = self.globe
            && !near.is_some_and(|(q, _)| g.cam.depth(q[1], q[2]) < ball.seam.max(NEAR_MODEL))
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
        let world = |x: f32, y: f32, z: f32| {
            let (x, y, z) = (x * m.scale, y * m.scale, z * m.scale);
            let (x, z) = (x * cr + z * sr, -x * sr + z * cr);
            let (y, z) = (y * cp - z * sp, y * sp + z * cp);
            let (e, n) = (x * ch + y * sh, -x * sh + y * ch);
            std::array::from_fn(|k| o[k] + east[k] * e + north[k] * n + up[k] * z)
        };
        let mut span = (f32::MAX, f32::MIN, f32::MAX, f32::MIN);
        let mut lines = Vec::with_capacity(m.segments.len());
        for s in m.segments.iter() {
            let Some((a, b)) = clip(g.cam, world(s[0], s[1], s[2]), world(s[3], s[4], s[5])) else {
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
        if lines.is_empty() {
            return;
        }
        if (span.1 - span.0).max(span.3 - span.2) < MODEL_MIN_DOTS {
            let o = world(0.0, 0.0, 0.0);
            if !faces && let Some((a, _)) = clip(g.cam, o, o) {
                layers.model_line(a, a, m.color, false);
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
                g.face(&ring, g.fill(color, &ring, light), layers);
            }
            return;
        }
        for (a, b) in lines {
            layers.model_line(a, b, m.color, !m.faces.is_empty());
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
        let cam = self.cam;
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
    /// plane and filled as triangles from its first corner.
    fn face(&self, ring: &[[f32; 3]], fill: Color, layers: &mut Layers) {
        let cam = self.cam;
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
            layers.model_face([dots[0], dots[k], dots[k + 1]], fill);
        }
    }

    /// Screen dots of a point `alt` meters above the ground, or `None`
    /// behind the camera, past the far end or off screen. With `sea`,
    /// `alt` meters above the sea, with no far end.
    pub(super) fn at(&self, ll: LonLat, alt: f32, sea: bool) -> Option<(f32, f32)> {
        if let Some(g) = self.globe {
            let (x, y, _) = self.spot(g, ll, alt, sea)?;
            return self.cam.on_screen(x, y).then_some((x, y));
        }
        let [east, north] = self.at.place(ll)?;
        let (east, north) = (east as f32, north as f32);
        let (x, y) = if sea {
            let [tx, ty] = self.cam.turn(east, north);
            let up = self.over_sea(east, north, alt);
            let (x, y, _) = self.cam.project(tx, ty, up, f32::INFINITY)?;
            (x, y)
        } else {
            self.screen(east, north, alt + self.height(east, north))?
        };
        self.cam.on_screen(x, y).then_some((x, y))
    }

    /// Write a mark's text at its projected cell, cut at the right edge.
    pub(super) fn mark(&self, mark: &UserMark, cells: &mut [MapCell], cols: usize, bg: Color) {
        let Some((x, y)) = self.at(mark.at, mark.alt, mark.sea) else {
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
mod tests {
    use super::super::camera::tile_zoom;
    use super::super::pack;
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
            cam: &cam,
            relief: &Relief::new(W, H, cam.near_end, 0.0),
            at: Anchor::new(c.x, c.y, z),
            truecolor,
            shades,
            globe: None,
            daylight: None,
            eye: None,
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
            scale,
            color: Indexed(201),
        }
    }

    /// The dots a model colors.
    fn model_dots(m: &Model) -> Vec<(usize, usize)> {
        let mut layers = Layers::default();
        layers.reset(W, H);
        with_ground(|g| {
            g.model(m, &mut layers, true);
            g.model(m, &mut layers, false);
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
        with_colors(truecolor, &[], |g| g.model(&m, &mut layers, true));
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
                    globe: g.globe,
                    ..*g
                };
                g.model(&m, &mut layers, true);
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
            scale: 1.0,
            color: Indexed(201),
        };
        let mut layers = Layers::default();
        layers.reset(W, H);
        let g = Ground {
            cam: &cam,
            relief: &Relief::new(W, H, cam.near_end, 0.0),
            at: anchor,
            truecolor: false,
            shades: &[],
            globe: None,
            daylight: None,
            eye: None,
        };
        g.model(&m, &mut layers, false);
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
        let behind = with_ground(|g| -2.0 * g.cam.dist / g.cam.cos_p);
        assert!(model_dots(&model(north(f64::from(behind)), 0.0, 0.0, 1.0)).is_empty());
    }

    #[test]
    fn the_center_lands_where_the_camera_looks() {
        let cy = with_ground(|g| g.cam.cy);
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
        let behind = with_ground(|g| -2.0 * g.cam.dist / g.cam.cos_p);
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
                let at = north(f64::from(2.0 * g.cam.dist * g.cam.near_end));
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
            let north_m = 20.0 * g.cam.dist * g.cam.near_end;
            let (_, y) = g
                .at(north(f64::from(north_m)), 0.0, true)
                .expect("on screen");
            let [tx, ty] = g.cam.turn(0.0, north_m);
            let (_, flat, _) = g.cam.project(tx, ty, 0.0, f32::INFINITY).unwrap();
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
        let behind = with_ground(|g| -2.0 * g.cam.dist / g.cam.cos_p);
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
}
