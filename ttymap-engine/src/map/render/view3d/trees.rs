//! Trees standing in the near woods as cones, thinning out with
//! distance into the woods' dots beyond.

use super::Painter;
use super::camera::Camera;
use super::look::{Colors, SHADES};
use super::record::{self, Out};
use super::stands::{FAR_M, NEAR_M, TALL, WIDE, drawn, tall, unit};
use super::terrain::{Curve, TileGround};
use crate::theme::Color;

/// Sides of a cone, and the dots across under which they are not told
/// apart.
const SIDES: usize = 6;
const SMALL: f32 = 12.0;
/// Dither of a near tree and of one about to leave, in eighths.
const DENS: (f32, f32) = (8.0, 2.0);
/// As the buildings' walls take the light, from the west-southwest.
const SUN: (f32, f32) = (-0.82, -0.57);

/// The inverse depths across the screen of the plane through three
/// projected points, or `None` for one seen edge on.
fn plane(k: [(f32, f32, f32); 3]) -> Option<[f32; 3]> {
    let [p, q, r] = k;
    let (ux, uy, uw) = (q.0 - p.0, q.1 - p.1, q.2 - p.2);
    let (vx, vy, vw) = (r.0 - p.0, r.1 - p.1, r.2 - p.2);
    let det = ux * vy - uy * vx;
    if det.abs() < 1e-6 {
        return None;
    }
    let a = (uw * vy - uy * vw) / det;
    let b = (ux * vw - uw * vx) / det;
    Some([a, b, p.2 - a * p.0 - b * p.1])
}

/// What the camera may see of a tree standing at a point on the turned
/// ground, told without the ground's height there.
struct Sight {
    /// The farthest a tree's foot or top can be in depth, by its `y`.
    depth: (f32, f32),
    near: f32,
    /// Dots from the screen's middle to its farthest corner, times depth.
    reach: f32,
}

impl Sight {
    fn new(cam: &Camera) -> Self {
        let z = if cam.sin_p >= 0.0 {
            cam.zlo - 1.0
        } else {
            cam.zhi + TALL.1 + 1.0
        };
        let corner = (cam.w / 2.0).hypot(cam.cy.max(cam.h - cam.cy) * cam.f / cam.fy);
        Sight {
            depth: (cam.cos_p, cam.depth(0.0, z)),
            near: cam.near(),
            reach: corner / cam.f,
        }
    }

    fn may_see(&self, x: f32, y: f32) -> bool {
        let depth = y * self.depth.0 + self.depth.1;
        depth > self.near && x.abs() - TALL.1 * WIDE < depth * self.reach
    }
}

impl<O: Out> Painter<O> {
    /// This painter's share of the trees in the near woods on terrain.
    pub(super) fn draw_trees(&mut self, cam: &Camera, bands: &super::Bands, colors: &Colors) {
        self.rec.set_slot(record::BUILDINGS);
        let back = -cam.dist * cam.cos_p;
        let [east, north] = cam.unturn([0.0, back]);
        let sun = cam.turn(SUN.0, SUN.1);
        let eye = [0.0, back, cam.eye_z()];
        let sight = Sight::new(cam);
        let mut count = 0;
        for (i, t) in bands.ground.iter().enumerate() {
            if i % self.part.1 != self.part.0 {
                continue;
            }
            let Some(lattice) = t.cover.as_deref().map(|c| &c.trees) else {
                continue;
            };
            if lattice.n == 0 {
                continue;
            }
            let ground = TileGround {
                grid: t.grid.as_deref(),
                pivot: bands.pivot,
                curve: Some(Curve::new(cam, t.place)),
                far: None,
            };
            let c = t.place.local(east, north);
            for (p, h) in lattice.within(c, FAR_M / t.place.scale) {
                let [x, y] = t.place.ground(cam, p);
                // Ruled out before the ground's height is looked up.
                if !drawn((x - eye[0]).hypot(y - eye[1]), h) || !sight.may_see(x, y) {
                    continue;
                }
                let z = ground.z_at(t.place, p, [x, y]);
                let d = (x - eye[0]).hypot(y - eye[1]).hypot(z - eye[2]);
                if !drawn(d, h) {
                    continue;
                }
                let fade = ((d - NEAR_M) / (FAR_M - NEAR_M)).clamp(0.0, 1.0);
                let dens = (DENS.0 + (DENS.1 - DENS.0) * fade).round() as u8;
                let shade = ((unit(h >> 16) * SHADES as f32) as usize).min(SHADES - 1);
                let sides = [colors.trees[0][shade], colors.trees[1][shade]];
                if self.tree(cam, [x, y, z], tall(h), eye, sun, sides, dens) {
                    count += 1;
                }
            }
        }
        log::debug!("trees: {count}");
    }

    /// A cone `tall` metres high standing at `at` on the turned ground,
    /// its sides facing `eye` lit or dark by the `sun`; whether it shows.
    /// One under `SMALL` dots across is its outline alone, one triangle.
    #[allow(clippy::too_many_arguments)]
    fn tree(
        &mut self,
        cam: &Camera,
        at: [f32; 3],
        tall: f32,
        eye: [f32; 3],
        sun: [f32; 2],
        [lit, dark]: [Color; 2],
        dens: u8,
    ) -> bool {
        let top = [at[0], at[1], at[2] + tall];
        let r = tall * WIDE;
        let project = |p: [f32; 3]| {
            let depth = cam.depth(p[1], p[2]);
            (depth > cam.near()).then(|| {
                let (sx, sy) = cam.screen(p[0], p[1], p[2], depth);
                (sx, sy, 1.0 / depth)
            })
        };
        let Some(apex) = project(top) else {
            return false;
        };
        let small = 2.0 * r * cam.f * apex.2 < SMALL;
        let rim: [[f32; 3]; SIDES] = if small {
            // Across the line of sight, so the outline is as wide as the cone.
            let (dx, dy) = (eye[0] - at[0], eye[1] - at[1]);
            let l = dx.hypot(dy).max(1e-3);
            let a = [-dy / l * r, dx / l * r];
            std::array::from_fn(|k| {
                let s = if k == 0 { 1.0 } else { -1.0 };
                [at[0] + s * a[0], at[1] + s * a[1], at[2]]
            })
        } else {
            std::array::from_fn(|k| {
                let a = k as f32 * std::f32::consts::TAU / SIDES as f32;
                [at[0] + r * a.cos(), at[1] + r * a.sin(), at[2]]
            })
        };
        let n = if small { 2 } else { SIDES };
        let mut base = [(0.0, 0.0, 0.0); SIDES];
        for (b, p) in base.iter_mut().zip(&rim[..n]) {
            let Some(s) = project(*p) else { return false };
            *b = s;
        }
        let (x0, x1) = base[..n]
            .iter()
            .fold((apex.0, apex.0), |(lo, hi), b| (lo.min(b.0), hi.max(b.0)));
        let (y0, y1) = base[..n]
            .iter()
            .fold((apex.1, apex.1), |(lo, hi), b| (lo.min(b.1), hi.max(b.1)));
        if x1 < 0.0 || y1 < 0.0 || x0 > cam.w || y0 > cam.h {
            return false;
        }
        if self.rings.is_empty() {
            self.rings.push(Vec::new());
        }
        if small {
            let toward = (eye[0] - at[0]) * sun[0] + (eye[1] - at[1]) * sun[1];
            self.facet(
                [apex, base[0], base[1]],
                if toward > 0.0 { lit } else { dark },
                dens,
            );
            return true;
        }
        for k in 0..SIDES {
            let (p, q) = (rim[k], rim[(k + 1) % SIDES]);
            // Outward across the side: from the axis to its middle, and up.
            let mid = [(p[0] + q[0]) / 2.0 - at[0], (p[1] + q[1]) / 2.0 - at[1]];
            let out = [mid[0] * tall, mid[1] * tall, r * r];
            let to_eye = [eye[0] - p[0], eye[1] - p[1], eye[2] - p[2]];
            if out[0] * to_eye[0] + out[1] * to_eye[1] + out[2] * to_eye[2] <= 0.0 {
                continue;
            }
            let color = if mid[0] * sun[0] + mid[1] * sun[1] > 0.0 {
                lit
            } else {
                dark
            };
            self.facet([apex, base[k], base[(k + 1) % SIDES]], color, dens);
        }
        true
    }

    /// One flat triangle of a tree, by its corners on the screen.
    fn facet(&mut self, k3: [(f32, f32, f32); 3], color: Color, dens: u8) {
        let Some(plane) = plane(k3) else { return };
        let tri = &mut self.rings[0];
        tri.clear();
        tri.extend(k3.iter().map(|&(x, y, _)| (x, y)));
        self.rec.fill(&self.rings[..1], Some(plane), color, dens, 0);
    }
}
