//! Rain, snow and lightning as braille dots by cell: drops in a box
//! around the eye, each at its own place in the world, so that a flight
//! goes through them. See docs/3d-renderer.md.

use super::camera::Camera;
use crate::geo::LonLat;
use crate::map::render::braille::BRAILLE_MAP;

/// Most drops or flakes in a frame.
const MOST: usize = 45_000;
/// Metres across the box the drops and the flakes fall in, met again past
/// its sides.
const RAIN_BOX: f64 = 40.0;
const SNOW_BOX: f64 = 18.0;
/// Metres a second they fall and drift east.
const RAIN_SPEED: [f64; 2] = [9.0, 1.5];
const SNOW_SPEED: [f64; 2] = [1.3, 0.4];
/// Seconds of a drop's way its streak shows.
const STREAK: f32 = 0.05;
/// Speeds the drops fall at.
const SPEEDS: usize = 8;
/// Most metres a second of a flight the streaks lean by.
const LEAN: f32 = 30.0;
/// Seconds between strokes of lightning, and that one shows.
const STROKES: f64 = 7.0;
const STROKE: f64 = 0.28;
/// Seconds past which two frames say nothing of the eye's speed, and the
/// speed over which it was put elsewhere.
const FRAMES: f64 = 0.5;
const JUMP: f64 = 3_000.0;

/// Where the eye was, for how fast it flies.
#[derive(Default)]
pub(super) struct Flown {
    was: Option<([f64; 3], f64)>,
    speed: [f32; 3],
}

impl Flown {
    /// The eye's metres a second from the last frame to `at` at `time`.
    pub(super) fn to(&mut self, at: [f64; 3], time: f64) -> [f32; 3] {
        if let Some((was, then)) = self.was.replace((at, time))
            && time != then
        {
            let dt = time - then;
            let v: [f64; 3] = std::array::from_fn(|k| (at[k] - was[k]) / dt);
            let fast = v.iter().map(|v| v * v).sum::<f64>().sqrt();
            self.speed = if (0.0..FRAMES).contains(&dt) && fast < JUMP {
                std::array::from_fn(|k| (self.speed[k] + v[k] as f32) / 2.0)
            } else {
                [0.0; 3]
            };
        }
        self.speed
    }
}

/// Where the eye stands, metres east, north and up.
pub(super) fn eye(cam: &Camera, at: LonLat, high: f32) -> [f64; 3] {
    const DEGREE: f64 = 111_320.0;
    let east = DEGREE * at.lat.round().to_radians().cos();
    let [e, n] = if cam.eye {
        [0.0; 2]
    } else {
        cam.unturn([0.0, -cam.dist * cam.cos_p])
    };
    [
        at.lon * east + f64::from(e),
        at.lat * DEGREE + f64::from(n),
        f64::from(high),
    ]
}

/// What falls in a frame.
pub(super) struct Falling {
    /// Drops and flakes in the box.
    pub(super) rain: usize,
    pub(super) snow: usize,
    pub(super) thunder: bool,
    pub(super) at: [f64; 3],
    pub(super) speed: [f32; 3],
    pub(super) time: f64,
}

/// What fell in one cell.
#[derive(Clone, Copy, Default)]
pub(super) struct Fell {
    /// Braille bits.
    pub(super) rain: u8,
    pub(super) snow: u8,
    pub(super) bolt: u8,
    /// How near the nearest of them is, 0 to 1.
    pub(super) glow: f32,
}

impl Fell {
    pub(super) fn and(self, o: Self) -> Self {
        Fell {
            rain: self.rain | o.rain,
            snow: self.snow | o.snow,
            bolt: self.bolt | o.bolt,
            glow: self.glow.max(o.glow),
        }
    }
}

/// What fell by cell of the canvas, `w` by `h` dots.
struct Sheet {
    w: f32,
    h: f32,
    cells: Vec<Fell>,
}

impl Sheet {
    fn dot(&mut self, x: f32, y: f32, put: impl Fn(&mut Fell, u8)) {
        if x >= 0.0 && y >= 0.0 && x < self.w && y < self.h {
            let (x, y) = (x as usize, y as usize);
            let k = y / 4 * (self.w as usize / 2) + x / 2;
            if let Some(cell) = self.cells.get_mut(k) {
                put(cell, BRAILLE_MAP[y % 4][x % 2]);
            }
        }
    }

    fn line(&mut self, a: (f32, f32), b: (f32, f32), put: impl Fn(&mut Fell, u8)) {
        let (dx, dy) = (b.0 - a.0, b.1 - a.1);
        let n = dx.abs().max(dy.abs()).ceil().clamp(1.0, 600.0);
        for i in 0..n as usize {
            let t = i as f32 / n;
            self.dot(a.0 + dx * t, a.1 + dy * t, &put);
        }
    }
}

pub(super) fn hash(n: u32) -> u32 {
    let mut x = n.wrapping_mul(0x9E37_79B9) ^ 0x5bd1_e995;
    x = (x ^ (x >> 15)).wrapping_mul(0x85EB_CA6B);
    x = (x ^ (x >> 13)).wrapping_mul(0xC2B2_AE35);
    x ^ (x >> 16)
}

fn unit(n: u32) -> f32 {
    hash(n) as f32 / u32::MAX as f32
}

/// Where each drop stands in its box, from the same dice every run.
fn places() -> &'static [[f32; 3]] {
    static PLACES: std::sync::OnceLock<Vec<[f32; 3]>> = std::sync::OnceLock::new();
    PLACES.get_or_init(|| {
        (0..MOST as u32)
            .map(|i| std::array::from_fn(|k| unit(i * 4 + k as u32)))
            .collect()
    })
}

impl Falling {
    pub(super) fn any(&self) -> bool {
        self.rain > 0 || self.snow > 0 || self.thunder
    }

    /// What falls in the cells of `cam`'s canvas, by the drops of share
    /// `part` out of `of`.
    pub(super) fn cast(&self, cam: &Camera, (part, of): (usize, usize)) -> Vec<Fell> {
        let cells = cam.w as usize / 2 * (cam.h as usize / 4);
        let mut out = Sheet {
            w: cam.w,
            h: cam.h,
            cells: vec![Fell::default(); cells],
        };
        self.shower(&mut out, cam, (part, of), false);
        self.shower(&mut out, cam, (part, of), true);
        if self.thunder && part == 0 {
            self.strike(&mut out);
        }
        out.cells
    }

    fn shower(&self, out: &mut Sheet, cam: &Camera, (part, of): (usize, usize), snow: bool) {
        let (many, size, [down, east]) = if snow {
            (self.snow, SNOW_BOX, SNOW_SPEED)
        } else {
            (self.rain, RAIN_BOX, RAIN_SPEED)
        };
        if many == 0 {
            return;
        }
        let near = cam.at_eye();
        // The same rain at every zoom: the box grows with the view.
        let scale = if cam.eye {
            1.0
        } else {
            2f64.powf((f64::from(cam.dist) / 300.0).max(1.0).log2().floor())
        };
        let fast = self.speed.iter().map(|v| v * v).sum::<f32>().sqrt() / scale as f32;
        let lean = (LEAN / fast.max(LEAN)) / scale as f32;
        // How far each class of drops has come, as shares of the box, and
        // the way its streaks point.
        let classes: [([f32; 3], [f32; 3]); SPEEDS] = std::array::from_fn(|c| {
            let own = 0.85 + 0.3 * c as f64 / (SPEEDS - 1) as f64;
            let v = [east * own, 0.0, -down * own];
            let off = |k: usize| ((v[k] * self.time - self.at[k] / scale) / size).rem_euclid(1.0);
            (
                std::array::from_fn(|k| off(k) as f32),
                std::array::from_fn(|k| (v[k] as f32 - self.speed[k] * lean) * STREAK),
            )
        });
        let sway = (self.time * 1.1).rem_euclid(std::f64::consts::TAU) as f32;
        let size = size as f32;
        let show = |p: [f32; 3]| {
            let [x, y] = near.turn(p[0], p[1]);
            let d = near.depth(y, p[2]);
            (d > 1.5 && x.abs() * near.f < d * near.w).then(|| (near.screen(x, y, p[2], d), d))
        };
        let drops = places().iter().take(many).enumerate();
        for (i, at) in drops.skip(part).step_by(of) {
            let (off, streak) = &classes[i % SPEEDS];
            let mut p: [f32; 3] = std::array::from_fn(|k| {
                let c = at[k] + off[k];
                (c - c.floor() - 0.5) * size
            });
            if snow {
                let (s, c) = (sway + at[0] * 40.0).sin_cos();
                p[0] += 0.35 * s;
                p[1] += 0.35 * c;
            }
            let Some((a, d)) = show(p) else { continue };
            let glow = (1.25 - d / (size / 2.0)).clamp(0.3, 1.0);
            if snow {
                let put = |f: &mut Fell, bit| {
                    f.snow |= bit;
                    f.glow = f.glow.max(glow.max(0.65));
                };
                let wide = (13.0 / d).clamp(2.0, 4.0) as usize;
                for y in 0..wide {
                    for x in 0..wide {
                        // A big one without its corners is round.
                        let corner = x % (wide - 1) == 0 && y % (wide - 1) == 0;
                        if wide == 2 || !corner {
                            out.dot(a.0 + x as f32, a.1 + y as f32, put);
                        }
                    }
                }
            } else if let Some((b, _)) = show(std::array::from_fn(|k| p[k] - streak[k])) {
                out.line(a, b, |f, bit| {
                    f.rain |= bit;
                    f.glow = f.glow.max(glow);
                });
            }
        }
    }

    fn strike(&self, out: &mut Sheet) {
        let n = (self.time / STROKES).floor();
        let seed = (n as i64 as u32).wrapping_mul(1_009);
        let dice = |k: u32| unit(seed.wrapping_add(k));
        let since = self.time - n * STROKES - f64::from(dice(0)) * (STROKES - STROKE);
        if !(0.0..STROKE).contains(&since) {
            return;
        }
        let bolt = |f: &mut Fell, bit| f.bolt |= bit;
        let (mut x, mut y) = (out.w * (0.1 + 0.8 * dice(1)), 0.0);
        for k in (0..60).map(|k| k * 4 + 2) {
            let to = (x + (dice(k) - 0.5) * 22.0, y + 5.0 + 7.0 * dice(k + 1));
            out.line((x, y), to, bolt);
            if dice(k + 2) < 0.2 {
                let side = if dice(k + 3) > 0.5 { 1.0 } else { -1.0 };
                let mid = (to.0 + side * 14.0, to.1 + 10.0);
                out.line(to, mid, bolt);
                out.line(mid, (mid.0 + side * 6.0, mid.1 + 14.0), bolt);
            }
            (x, y) = to;
            if y > out.h {
                break;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::View3d;
    use super::*;

    fn cam() -> Camera {
        Camera::eye(View3d::default(), 480, 268, 200.0)
    }

    fn storm(time: f64) -> Falling {
        Falling {
            rain: 15_000,
            snow: 15_000,
            thunder: true,
            at: [1_000.0, 2_000.0, 200.0],
            speed: [0.0; 3],
            time,
        }
    }

    fn whole(f: &Falling, of: usize) -> Vec<[u8; 3]> {
        let shares: Vec<_> = (0..of).map(|k| f.cast(&cam(), (k, of))).collect();
        (0..shares[0].len())
            .map(|i| shares.iter().fold(Fell::default(), |a, s| a.and(s[i])))
            .map(|f| [f.rain, f.snow, f.bolt])
            .collect()
    }

    #[test]
    fn the_shares_of_the_threads_make_the_same_storm() {
        let one = whole(&storm(3.0), 1);
        assert!(one.iter().filter(|c| c[0] != 0).count() > 100);
        assert!(one.iter().filter(|c| c[1] != 0).count() > 100);
        assert!(one == whole(&storm(3.0), 4));
        assert!(one != whole(&storm(3.1), 4), "it falls");
    }

    #[test]
    fn lightning_shows_for_a_moment_now_and_then() {
        let struck = |k: i32| {
            let f = Falling {
                rain: 0,
                snow: 0,
                ..storm(f64::from(k) * 0.1)
            };
            f.cast(&cam(), (0, 1)).iter().any(|c| c.bolt != 0)
        };
        let shown = (0..700).filter(|&k| struck(k)).count();
        assert!((20..=40).contains(&shown), "{shown} of 700");
    }

    #[test]
    fn the_eyes_speed_is_known_from_frame_to_frame_but_not_over_a_jump() {
        let mut f = Flown::default();
        assert_eq!(f.to([0.0; 3], 1.0), [0.0; 3]);
        for k in 1..10 {
            f.to([f64::from(k) * 10.0, 0.0, 0.0], 1.0 + f64::from(k) * 0.1);
        }
        let v = f.to([100.0, 0.0, 0.0], 2.0);
        assert!((v[0] - 100.0).abs() < 1.0, "{v:?}");
        assert_eq!(f.to([1e6, 0.0, 0.0], 2.1), [0.0; 3], "put elsewhere");
    }
}
