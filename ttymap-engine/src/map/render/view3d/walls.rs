//! Near low walls: dots fixed to the wall, finer as it nears so they keep
//! about the same density on screen, sparser on walls turned from the
//! light; dotted floor lines closer still. From far away or high over
//! the roofs they fade out, leaving the outlines.

use super::Bands;
use super::camera::Camera;
use super::look::{Colors, MARKS};
use super::record::{Edge, Out};
use super::terrain;
use crate::theme::Color;

/// Metres from the ground to the first floor, and between floors above.
const GROUND_FLOOR: f32 = 3.5;
const FLOOR: f32 = 3.0;
/// About this wide, in metres, are the bays a wall is cut into.
const BAY: f32 = 3.0;
/// Spacings, in metres, of a wall's dots, coarse to fine: each finer one
/// comes in between the dots of the one before as the wall nears.
const STEPS: [f32; 3] = [1.0, 0.5, 0.25];
const FINE: f32 = STEPS[STEPS.len() - 1];
/// Screen dots between a lit wall's dots, and a dark one's, over which a
/// spacing comes in; a floor line's dots come in closer together.
const LIT: (f32, f32) = (4.0, 6.0);
const DARK: (f32, f32) = (6.0, 9.0);
const FLOOR_DOTS: (f32, f32) = (2.0, 3.0);
/// Screen rows a floor spans over which floor lines come in.
const FLOOR_ROWS: (f32, f32) = (8.0, 14.0);
/// How much nearer than its wall, in inverse depth, a dot is tested.
const NEARER: f32 = 1.01;
/// Metres away over which walls lose their dots, however fine the screen.
const FAR: (f32, f32) = (100.0, 160.0);
/// Metres the eye stands over a roof over which its walls' dots fade out.
const HIGH: (f32, f32) = (20.0, 45.0);

/// One wall of a low building, on the turned ground.
pub(super) struct Wall<'a> {
    pub(super) p: [f32; 2],
    pub(super) q: [f32; 2],
    /// The wall's foot from `p` to `q`, as its fill draws it: over a
    /// bump in the ground it rises between the corners.
    pub(super) foot: &'a [[f32; 3]],
    /// Where `p` lies in its tile, so the wall's dots keep their places.
    pub(super) anchor: [f32; 2],
    pub(super) lit: bool,
    /// The ground under the building, the floors' level.
    pub(super) ground: f32,
    pub(super) base: f32,
    pub(super) top: f32,
    /// The building stands on the ground, so it has a ground floor.
    pub(super) shop: bool,
    /// How much of its dots a building shows by the eye's height over it.
    pub(super) high: f32,
}

impl Wall<'_> {
    /// Height of the foot `t` of the way from `p` to `q`.
    fn foot_at(&self, t: f32) -> f32 {
        let (p, d) = (self.p, [self.q[0] - self.p[0], self.q[1] - self.p[1]]);
        let len2 = (d[0] * d[0] + d[1] * d[1]).max(1e-9);
        let along = |v: &[f32; 3]| ((v[0] - p[0]) * d[0] + (v[1] - p[1]) * d[1]) / len2;
        let f = self.foot;
        let k = f.partition_point(|v| along(v) <= t).clamp(1, f.len() - 1);
        let (a, b) = (f[k - 1], f[k]);
        let (sa, sb) = (along(&a), along(&b));
        let u = if sb > sa {
            ((t - sa) / (sb - sa)).clamp(0.0, 1.0)
        } else {
            0.0
        };
        a[2] + (b[2] - a[2]) * u
    }
}

/// Whether the eye stands inside a building of two floors or more:
/// walls are then left without dots, as the ones seen through its own
/// would be noise. Under a lower roof, such as a shopping arcade's, the
/// street around still shows.
pub(super) fn inside(cam: &Camera, bands: &Bands) -> bool {
    let eye = [0.0, -cam.dist * cam.cos_p];
    let z = cam.eye_z();
    let [east, north] = cam.unturn(eye);
    bands.scenes.iter().enumerate().any(|(i, (scene, place))| {
        let lift = bands.lift(cam, i);
        // The eye in the tile's units, as the buildings' bounds are.
        let (x, y) = (
            (east - place.east) / place.scale,
            (place.north - north) / place.scale,
        );
        scene.buildings.iter().any(|b| {
            let r = b.bounds.r;
            if (b.bounds.x - x).powi(2) + (b.bounds.y - y).powi(2) > r * r {
                return false;
            }
            let at = [b.bounds.x, b.bounds.y];
            let lz = lift.map_or_else(|| terrain::flat_z(cam, *place, at), |g| g.z(at));
            if b.top < GROUND_FLOOR + FLOOR || z < b.base + lz || z > b.top + lz {
                return false;
            }
            // Even-odd over the rings: holes count as outside.
            let mut within = false;
            for ring in &b.rings {
                for (k, v) in ring.iter().enumerate() {
                    let p = place.ground(cam, v.p);
                    let q = place.ground(cam, ring[(k + 1) % ring.len()].p);
                    if (p[1] > eye[1]) != (q[1] > eye[1])
                        && eye[0] < p[0] + (q[0] - p[0]) * (eye[1] - p[1]) / (q[1] - p[1])
                    {
                        within = !within;
                    }
                }
            }
            within
        })
    })
}

/// 0 to 1, smoothly, as `s` goes from `from` to `to`.
pub(super) fn keep(s: f32, (from, to): (f32, f32)) -> f32 {
    let t = ((s - from) / (to - from)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// How much of its dots a building `top` metres up shows to the camera.
pub(super) fn high(cam: &Camera, top: f32) -> f32 {
    1.0 - keep(cam.eye_z() - top, HIGH)
}

/// Screen rows a floor spans on a wall at ground point `g` from `z` up;
/// large nearer than the near plane.
pub(super) fn floor_rows(cam: &Camera, [x, y]: [f32; 2], z: f32) -> f32 {
    let (d0, d1) = (cam.depth(y, z), cam.depth(y, z + FLOOR));
    if d0.min(d1) < cam.near() {
        return 1e3;
    }
    (cam.screen(x, y, z, d0).1 - cam.screen(x, y, z + FLOOR, d1).1).abs()
}

/// The index into a fade of `MARKS` colors for `k`, 0 to 1.
pub(super) fn level(k: f32) -> usize {
    ((k * (MARKS - 1) as f32).round() as usize).min(MARKS - 1)
}

/// A fixed number in 0..1 for a dot, so it comes and goes in place.
fn hash([x, y]: [f32; 2], a: u32, b: u32) -> f32 {
    let mut h = x.to_bits().wrapping_mul(0x9E37_79B1)
        ^ y.to_bits().wrapping_mul(0x85EB_CA77)
        ^ a.wrapping_mul(0xC2B2_AE3D)
        ^ b.wrapping_mul(0x27D4_EB2F);
    h ^= h >> 15;
    h = h.wrapping_mul(0x2C1B_3C6D);
    h ^= h >> 12;
    (h >> 8) as f32 / (1 << 24) as f32
}

/// The spacing in `STEPS` the `m`th of the finest dots first comes in at.
fn step_of(m: u32) -> usize {
    let fine = STEPS.len() - 1;
    fine - (m.trailing_zeros() as usize).min(fine)
}

/// How far apart the finest dots that show lie, in finest dots, when
/// `px` screen dots make a metre.
fn stride(px: f32, gap: (f32, f32)) -> u32 {
    let shown = (0..STEPS.len())
        .rfind(|&l| STEPS[l] * px > gap.0)
        .unwrap_or(0);
    1 << (STEPS.len() - 1 - shown)
}

/// The dots on `wall`, as edges into `slot`.
pub(super) fn draw<O: Out>(rec: &mut O, slot: usize, cam: &Camera, wall: &Wall, colors: &Colors) {
    dots(cam, wall, colors, |[x, y, z], color| {
        let d = cam.depth(y, z);
        if d >= cam.near() {
            let (x, y) = cam.screen(x, y, z, d);
            // A little nearer than its wall, and no face's own: the wall it
            // lies on keeps it, a nearer wall of the same building hides it.
            let a = (x, y, NEARER / d);
            rec.edge(
                slot,
                Edge {
                    a,
                    b: a,
                    color,
                    id: 0,
                },
            );
        }
    });
}

/// Each dot `cam` sees on `wall`, where it stands and its color.
fn dots(cam: &Camera, wall: &Wall, colors: &Colors, mut dot: impl FnMut([f32; 3], Color)) {
    let (p, q) = (wall.p, wall.q);
    let len = ((q[0] - p[0]).powi(2) + (q[1] - p[1]).powi(2)).sqrt();
    if len < 1.0
        || cam
            .depth(p[1], wall.ground)
            .min(cam.depth(q[1], wall.ground))
            > FAR.1
    {
        return;
    }
    let at = |t: f32, z: f32| [p[0] + (q[0] - p[0]) * t, p[1] + (q[1] - p[1]) * t, z];
    let lit = usize::from(wall.lit);
    let gap = if wall.lit { LIT } else { DARK };
    let first = wall.ground + GROUND_FLOOR;
    let bays = (len / BAY).round().max(1.0) as u32;
    let bay_w = len / bays as f32;
    let cols = (bay_w / FINE) as u32;
    let rows = ((wall.top - wall.ground - 0.7) / FINE).max(0.0) as u32;
    let mut feet = Vec::with_capacity(cols as usize);
    for j in 0..bays {
        let (t0, t1) = (j as f32 / bays as f32, (j + 1) as f32 / bays as f32);
        let mid = at((t0 + t1) / 2.0, 0.0);
        let low = wall.base.max(wall.ground);
        let far = 1.0 - keep(cam.depth(mid[1], low), FAR);
        let up = floor_rows(cam, [mid[0], mid[1]], low) * wall.high * far / FLOOR;
        let x = |t: f32| {
            let v = at(t, low);
            let d = cam.depth(v[1], v[2]);
            (d >= cam.near()).then(|| cam.screen(v[0], v[1], v[2], d).0)
        };
        let across = match (x(t0), x(t1)) {
            (Some(a), Some(b)) => (b - a).abs() / bay_w * wall.high * far,
            _ => 1e3,
        };
        if up * FLOOR < FLOOR_ROWS.0 && up * 2.0 < gap.0 {
            continue;
        }
        let t = |i: u32| t0 + (t1 - t0) * (i as f32 + 0.5) * FINE / bay_w;
        feet.clear();
        feet.extend((0..cols).map(|i| wall.foot_at(t(i))));
        // Dots on the bay's row at `z`, `r`th of the rows, kept by `k`.
        let mut row = |z: f32, r: u32, k: f32, gap: (f32, f32), color: &[[Color; MARKS]; 2]| {
            let step = stride(across, gap);
            let kc = STEPS.map(|s| keep(s * across, gap).min(k));
            for i in (0..cols).step_by(step as usize) {
                let k = kc[step_of(i)];
                if z < feet[i as usize] + 0.2 || k == 0.0 || hash(wall.anchor, j * 1024 + i, r) >= k
                {
                    continue;
                }
                dot(at(t(i), z), color[lit][level(k)]);
            }
        };
        let kf = keep(up * FLOOR, FLOOR_ROWS);
        if kf > 0.0 {
            let mut z = first;
            let mut f = 0;
            while z < wall.top - 0.8 {
                if z > wall.base + 0.3 {
                    let fascia = wall.shop && f == 0;
                    let color = if fascia {
                        &colors.fascia
                    } else {
                        &colors.marks
                    };
                    row(z, 4096 + f, kf, FLOOR_DOTS, color);
                }
                z += FLOOR;
                f += 1;
            }
        }
        // The ground floor a spacing finer, so it reads apart.
        let step = stride(up * 2.0, gap);
        for r in (0..rows).step_by(step as usize) {
            let z = wall.ground + 0.5 + r as f32 * FINE;
            if z <= wall.base || z >= wall.top - 0.2 {
                continue;
            }
            let dense = if wall.shop && z < first - 0.3 {
                2.0
            } else {
                1.0
            };
            let k = keep(STEPS[step_of(r)] * up * dense, gap);
            if k > 0.0 {
                let gap = (gap.0 / dense, gap.1 / dense);
                row(z, r, k, gap, &colors.marks);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::layers::Layers;
    use super::super::pack;
    use super::super::tests::camera;
    use super::*;
    use crate::theme::{BRIGHT, DARK, Indexed};

    /// A wall 12 m wide and 9 m tall facing the camera, `ahead` metres
    /// past the eye, its foot on the ground.
    const FLAT: [[f32; 3]; 2] = [[6.0, 0.0, 0.0], [-6.0, 0.0, 0.0]];

    fn wall(cam: &Camera, ahead: f32, lit: bool) -> Wall<'static> {
        let y = ahead - cam.dist * cam.cos_p;
        Wall {
            p: [6.0, y],
            q: [-6.0, y],
            foot: &FLAT,
            anchor: [0.25, 0.5],
            lit,
            ground: 0.0,
            base: 0.0,
            top: 9.0,
            shop: true,
            high: 1.0,
        }
    }

    /// A camera whose eye stands 2 m over the ground, looking level.
    fn eye() -> Camera {
        let mut cam = camera(400, 200);
        cam.eye = true;
        (cam.sin_p, cam.cos_p, cam.zp) = (0.0, 1.0, 2.0);
        cam
    }

    fn seen(cam: &Camera, w: &Wall) -> Vec<[u32; 3]> {
        let mut out = Vec::new();
        dots(cam, w, &Colors::new(&DARK), |v, _| {
            out.push(v.map(|c| (c * 100.0).round().to_bits()))
        });
        out.sort();
        out
    }

    #[test]
    fn nearer_a_wall_gets_more_dots_and_keeps_those_it_had() {
        let cam = eye();
        let far = seen(&cam, &wall(&cam, 60.0, true));
        let near = seen(&cam, &wall(&cam, 15.0, true));
        assert!(!far.is_empty());
        assert!(near.len() > far.len(), "{} {}", near.len(), far.len());
        // The same wall moved nearer: its dots stand where they stood.
        let far_at: Vec<_> = far.iter().map(|v| [v[0], v[2]]).collect();
        let near_at: Vec<_> = near.iter().map(|v| [v[0], v[2]]).collect();
        assert!(far_at.iter().all(|v| near_at.contains(v)));
    }

    #[test]
    fn no_dot_hangs_below_a_foot_that_rises_over_a_bump() {
        let cam = eye();
        let w = wall(&cam, 12.0, true);
        let y = w.p[1];
        let bump = [
            [6.0, y, 0.0],
            [2.0, y, 0.5],
            [0.0, y, 3.0],
            [-2.0, y, 0.5],
            [-6.0, y, 0.0],
        ];
        let w = Wall { foot: &bump, ..w };
        let mut low = 0;
        // The foot under `x`, read off `bump` (its x falls along it).
        let under = |x: f32| {
            let k = bump
                .iter()
                .position(|v| v[0] <= x)
                .unwrap_or(bump.len() - 1)
                .max(1);
            let (a, b) = (bump[k - 1], bump[k]);
            a[2] + (b[2] - a[2]) * (x - a[0]) / (b[0] - a[0])
        };
        dots(&cam, &w, &Colors::new(&DARK), |v, _| {
            assert!(
                v[2] >= under(v[0]) + 0.2 - 1e-4,
                "{v:?} under {}",
                under(v[0])
            );
            low += usize::from(v[2] < 1.0);
        });
        // Near the corners, where the foot stays low, the bottom rows stay.
        assert!(low > 0);
    }

    #[test]
    fn far_walls_and_walls_seen_from_high_above_get_none() {
        let cam = eye();
        assert!(seen(&cam, &wall(&cam, FAR.1 + 1.0, true)).is_empty());
        let w = Wall {
            high: high(&cam, -HIGH.1),
            ..wall(&cam, 15.0, true)
        };
        assert_eq!(w.high, 0.0);
        assert!(seen(&cam, &w).is_empty());
    }

    #[test]
    fn a_wall_turned_from_the_light_gets_fewer_dots() {
        let cam = eye();
        let lit = seen(&cam, &wall(&cam, 30.0, true)).len();
        let dark = seen(&cam, &wall(&cam, 30.0, false)).len();
        assert!(dark < lit, "{dark} {lit}");
    }

    #[test]
    fn a_nearer_wall_of_the_same_building_hides_the_dots_behind_it() {
        let cam = eye();
        let (w, h) = (cam.w as usize, cam.h as usize);
        let draw = |ahead: f32| {
            let mut l = Layers::default();
            l.reset(w, h);
            // The near wall, 10 m ahead, filling the screen as face 7.
            let near = 1.0 / 10.0;
            let rect = vec![vec![
                (0.0, 0.0),
                (w as f32, 0.0),
                (w as f32, h as f32),
                (0.0, h as f32),
            ]];
            l.fill(&rect, Some([0.0, 0.0, near]), Indexed(1), 0, 7);
            let mut rec = super::super::record::Recorder::default();
            rec.reset(w, h, h);
            rec.set_slot(super::super::record::EDGES);
            draw_into(&mut rec, &cam, &wall(&cam, ahead, true));
            let mut tints = super::super::layers::Tints::new(Indexed(0));
            super::super::record::play(
                &[&rec],
                super::super::record::EDGES..super::super::record::SLOTS,
                0,
                &mut l,
                &[],
                &mut tints,
            );
            pack::cells(&l.dots(), Indexed(0), Indexed(0), None)
                .iter()
                .filter(|c| c.fg != Indexed(1) && c.fg != Indexed(0))
                .count()
        };
        // Its own dots, on it, show; those of a wall 20 m behind it do not.
        assert!(draw(10.0) > 0);
        assert_eq!(draw(30.0), 0);
    }

    fn draw_into(rec: &mut super::super::record::Recorder, cam: &Camera, w: &Wall) {
        draw(
            rec,
            super::super::record::EDGES,
            cam,
            w,
            &Colors::new(&DARK),
        );
    }

    #[test]
    fn roofs_turn_louder_less_on_a_bright_map() {
        use crate::theme::palette::{contrast, mix};
        let louder =
            |p: &crate::theme::ColorPalette| contrast(Colors::new(p).roof[MARKS - 1], p.building);
        let on_black = crate::theme::ColorPalette {
            background: crate::theme::Indexed(16),
            building: crate::theme::Indexed(103),
            ..DARK
        };
        assert!(louder(&BRIGHT) < louder(&on_black));
        let half = contrast(mix(BRIGHT.building, BRIGHT.fg, 0.5), BRIGHT.building);
        assert!(louder(&BRIGHT) < half / 2.0, "{} {half}", louder(&BRIGHT));
    }
}
