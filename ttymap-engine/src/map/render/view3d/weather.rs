//! The weather over the 3D view, laid on its packed cells strip by strip:
//! a gray sky, clouds, the air's murk by depth, and what falls. The colors it starts
//! from are the sky's own. See docs/3d-renderer.md.

use super::camera::Camera;
use super::falling::{Falling, Fell, hash};
use super::layers::Dots;
use crate::config::Weather;
use crate::map::render::frame::MapCell;
use crate::theme::palette::mix;
use crate::theme::{Color, ColorPalette, SkyColors};

/// Seconds one weather takes to turn into the next.
const EASE: f64 = 3.0;
/// Metres over the sea between which an eye climbs out of the weather.
const TOPS: (f32, f32) = (6_000.0, 12_000.0);
/// Metres of visibility between which the air goes from thick to clear.
const MURK: (f32, f32) = (1_000.0, 20_000.0);
/// Metres in which an overcast sky's gray takes the ground.
const OVERCAST_M: f32 = 20_000.0;
/// Most of the way the ground goes to the air's gray, under an overcast
/// sky and in fog: a mountain keeps the rest, and shows.
const MOST: (f32, f32) = (0.5, 0.74);
/// How far lines and dots go with the ground behind them: less, so that
/// roads stay readable in fog.
const LINES: f32 = 0.85;
/// Least light the fog of the dark style has, so that a night's does not
/// take the map with it.
const FOG_GLOW: Color = Color::Rgb([0x37, 0x3d, 0x46]);

/// Drops at 1 mm of rain an hour, flakes at 1 mm of water in snow, and
/// the most of either: more with the root of it, as the eye judges.
const DROPS: f32 = 10_000.0;
const FLAKES: f32 = 28_000.0;
const DROPS_MOST: f32 = 45_000.0;
/// How far snow pales the map's own dots, for the flakes to stand out.
const PALE: f32 = 0.4;

fn smooth((a, b): (f32, f32), x: f32) -> f32 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// The weather asked for, eased from the one shown before.
#[derive(Default)]
pub(super) struct Eased {
    from: Weather,
    to: Weather,
    shown: Weather,
    /// When the first frame on the way was drawn.
    since: Option<f64>,
}

impl Eased {
    pub(super) fn set(&mut self, to: Weather) {
        (self.from, self.to, self.since) = (self.shown, to, None);
    }

    /// The weather at `time`, unix seconds, and whether it is still on
    /// its way.
    pub(super) fn at(&mut self, time: f64) -> (Weather, bool) {
        let t = (time - *self.since.get_or_insert(time)) / EASE;
        if self.from == self.to || !(0.0..1.0).contains(&t) {
            (self.from, self.shown) = (self.to, self.to);
            return (self.to, false);
        }
        self.shown = self.from.toward(self.to, t as f32);
        (self.shown, true)
    }
}

/// How much of the weather an eye `high` metres over the sea is under,
/// 1 to 0.
pub(super) fn under(high: f32) -> f32 {
    1.0 - smooth(TOPS, high)
}

/// The weather an eye sees, as shares of how far it colors the sky and
/// the ground.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Look {
    /// How far the sky's colors go to gray, and the grays to one gray.
    pub(super) gray: f32,
    flat: f32,
    /// How thick the clouds are drawn.
    cover: f32,
    /// How foggy the air is.
    fog: f32,
    /// How fast the air takes the ground by the metre, and the most it takes.
    murk: f32,
    most: f32,
    /// How dark a rainy sky is.
    dim: f32,
    /// How far the map's own dots pale under snow.
    pale: f32,
    /// Drops and flakes about the eye, and whether lightning strikes.
    rain: f32,
    snow: f32,
    thunder: bool,
}

impl Look {
    /// `None` where an eye `high` metres over the sea sees no weather.
    pub(super) fn new(w: &Weather, high: f32) -> Option<Self> {
        let under = under(high);
        let cloud = w.cloud.clamp(0.0, 1.0) * under;
        let fog = w.visibility.map_or(0.0, |v| 1.0 - smooth(MURK, v)) * under;
        let many = |mm: f32, at_one: f32| (at_one * mm.max(0.0).sqrt() * under).min(DROPS_MOST);
        let (rain, snow) = (many(w.rain, DROPS), many(w.snow, FLAKES));
        let thunder = w.thunder * under;
        if cloud <= 0.0 && fog <= 0.0 && rain < 1.0 && snow < 1.0 && thunder <= 0.0 {
            return None;
        }
        // From high up fog is a layer under the eye, not all the way to
        // the ground: what the eye stands over stays in sight.
        let seen = w.visibility.map_or(f32::INFINITY, |v| v.max(high * 2.0));
        Some(Look {
            gray: (0.9 * cloud).max(0.95 * fog),
            flat: fog,
            cover: cloud * (1.0 - fog),
            fog,
            murk: cloud / OVERCAST_M + fog / seen,
            most: (MOST.0 * cloud).max(MOST.1 * fog),
            dim: (0.12 * w.rain.max(0.0).sqrt() * under)
                .min(0.35)
                .max(0.5 * thunder),
            pale: PALE * (snow / FLAKES).min(1.0),
            rain,
            snow,
            thunder: thunder >= 0.5,
        })
    }

    /// `p` with its skies under this weather.
    pub(super) fn palette(&self, p: &ColorPalette, truecolor: bool) -> ColorPalette {
        let mut out = *p;
        if truecolor {
            for c in [
                &mut out.sky_morning,
                &mut out.sky_noon,
                &mut out.sky_evening,
                &mut out.sky_night,
            ] {
                *c = self.sky(*c, light(p));
            }
        } else if self.gray >= 0.5 {
            out.sky_xterm = if light(p) {
                [251, 252, 251, 248]
            } else {
                [237, 240, 237, 234]
            }
            .map(|k| Color::Indexed(k - (self.dim * 4.0).round() as u8));
        }
        out
    }

    fn sky(&self, c: SkyColors, light: bool) -> SkyColors {
        let mean = gray(mix(c.high, c.low, 0.6));
        let to = |c: Color| {
            let g = mix(gray(c), mean, self.flat);
            let g = if light { g } else { mix(g, lit(g), self.fog) };
            // Dark text over a bright sky needs its light.
            let dim = if light { self.dim * 0.5 } else { self.dim };
            mix(mix(c, g, self.gray), Color::Rgb([0; 3]), dim)
        };
        SkyColors {
            high: to(c.high),
            low: to(c.low),
            glow: to(c.glow),
            horizon: to(c.horizon),
        }
    }

    /// How far the air takes what stands at inverse depth `near`.
    fn taken(&self, near: f32, start: f32) -> f32 {
        if near <= 0.0 {
            return self.most;
        }
        let x = (1.0 / near - start).max(0.0) * self.murk;
        self.most * (1.0 - 1.0 / (1.0 + x + 0.5 * x * x))
    }
}

/// `c`, or [`FOG_GLOW`] where that is lighter.
fn lit(c: Color) -> Color {
    if luminance(c) < luminance(FOG_GLOW) {
        FOG_GLOW
    } else {
        c
    }
}

fn light(p: &ColorPalette) -> bool {
    p.background.rgb()[1] > 128
}

fn luminance(c: Color) -> f32 {
    let [r, g, b] = c.rgb().map(|c| {
        let c = c as f32 / 255.0;
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    });
    0.2126 * r + 0.7152 * g + 0.0722 * b
}

/// The gray as light as `c`, a little blue, so lines over it keep their
/// contrast.
fn gray(c: Color) -> Color {
    let y = luminance(c);
    let s = if y <= 0.003_130_8 {
        12.92 * y
    } else {
        1.055 * y.powf(1.0 / 2.4) - 0.055
    } * 255.0;
    let tint = if s > 150.0 { 0.015 } else { 0.05 };
    Color::Rgb([s * (1.0 - tint), s, s * (1.0 + tint)].map(|c| c.round().min(255.0) as u8))
}

/// The weather of one frame, laid on the cells by [`lay`].
pub(super) struct Air<'a> {
    cam: &'a Camera,
    look: Look,
    /// The color of the air far off.
    far: Color,
    /// Inverse depth across the screen of ground at the pivot's height.
    level: [f32; 3],
    light: bool,
    truecolor: bool,
    /// What falls by cell of the canvas, in shares.
    pub(super) fell: Vec<Vec<Fell>>,
}

impl<'a> Air<'a> {
    pub(super) fn new(
        cam: &'a Camera,
        look: Look,
        far: Color,
        palette: &ColorPalette,
        truecolor: bool,
    ) -> Self {
        Air {
            cam,
            look,
            far,
            level: cam.level(0.0).unwrap_or_default(),
            light: light(palette),
            truecolor,
            fell: Vec::new(),
        }
    }

    /// What falls about the eye `at`, flying at `speed`, at `time`.
    pub(super) fn falling(&self, at: [f64; 3], speed: [f32; 3], time: f64) -> Falling {
        Falling {
            rain: self.look.rain as usize,
            snow: self.look.snow as usize,
            thunder: self.look.thunder,
            at,
            speed,
            time,
        }
    }

    /// Lay what fell in it on `cell`, `open` where it shows only sky.
    fn wet(&self, cell: &mut MapCell, fell: Fell, open: bool) {
        let braille = |bits: u8| char::from_u32(0x2800 + u32::from(bits)).unwrap_or(' ');
        let dots = ('\u{2800}'..='\u{28ff}').contains(&cell.ch);
        if !(open || dots || cell.ch == ' ') {
            return;
        }
        let on = if cell.ch == '▀' && self.truecolor {
            mix(cell.fg, cell.bg, 0.5)
        } else {
            cell.bg
        };
        let pick = |[dark, bright]: [([u8; 3], u8); 2]| {
            let (rgb, xterm) = if self.light { bright } else { dark };
            if self.truecolor {
                Color::Rgb(rgb)
            } else {
                Color::Indexed(xterm)
            }
        };
        let far = |c: Color| {
            if self.truecolor {
                mix(on, c, 0.25 + 0.65 * fell.glow)
            } else {
                c
            }
        };
        if fell.bolt != 0 && open {
            let fg = pick([([0xff, 0xf6, 0xc8], 230), ([0x5a, 0x3c, 0xc8], 62)]);
            (cell.ch, cell.fg, cell.bg) = (braille(fell.bolt), fg, on);
        } else if fell.snow != 0 {
            let c = pick([([0xff, 0xff, 0xff], 255), ([0x2c, 0x50, 0x8c], 61)]);
            (cell.ch, cell.fg, cell.bg) = (braille(fell.snow), far(c), on);
        } else if fell.rain != 0 {
            let c = far(pick([([0x7a, 0xae, 0xe8], 75), ([0x37, 0x66, 0xb2], 26)]));
            if dots && cell.ch != '\u{2800}' && !open {
                cell.ch = char::from_u32(cell.ch as u32 | u32::from(fell.rain)).unwrap_or(' ');
                if self.truecolor {
                    cell.fg = mix(cell.fg, c, 0.5);
                }
            } else {
                (cell.ch, cell.fg, cell.bg) = (braille(fell.rain), c, on);
            }
        }
    }

    /// The color of the sky `c` with its clouds at the dot `x`, `y`, and
    /// how much of it they hide.
    fn clouds(&self, c: Color, x: f32, y: f32) -> (Color, f32) {
        let [e, n, u] = self.way(x, y);
        let at = |up: f32| billows([e * 5.0, n * 5.0, (u + up) * 13.0]);
        let v = at(0.0);
        let cover = self.look.cover;
        // From a few heaps to a sky without a gap.
        let edge = 0.86 - 0.78 * cover;
        let share = smooth((edge, edge + 0.16), v) * smooth((0.0, 0.03), u);
        if share <= 0.0 {
            return (c, 0.0);
        }
        // Thinner cloud above lets the light in: lit tops, dark feet.
        let lit = ((v - at(0.05)) * 4.0 + 0.35 * (1.0 - v)).clamp(-1.0, 1.0);
        // A sky without a gap has less light and shade in it.
        let lit = lit * (1.0 - 0.45 * cover);
        let (white, gloom) = if self.light {
            ([0xfb, 0xfc, 0xfd], [0x8d, 0x97, 0xa5])
        } else {
            ([0xc9, 0xd1, 0xdb], [0x12, 0x16, 0x1c])
        };
        let g = mix(c, gray(c), 0.8);
        // The clouds of a dark sky are dark too.
        let day = if self.light {
            1.0
        } else {
            (g.rgb()[1] as f32 / 80.0).clamp(0.3, 1.0)
        };
        let body = if lit > 0.0 {
            mix(g, Color::Rgb(white), (0.1 + 0.5 * lit) * day)
        } else {
            mix(g, Color::Rgb(gloom), 0.5 * -lit)
        };
        (mix(c, body, share * cover.sqrt()), share * cover.sqrt())
    }

    /// The way the eye looks through the dot `x`, `y`: east, north and up,
    /// one long.
    fn way(&self, x: f32, y: f32) -> [f32; 3] {
        let [r, a, u] = self.cam.ray(x, y);
        let n = (r * r + a * a + u * u).sqrt();
        let [e, no] = self.cam.unturn([r / n, a / n]);
        [e, no, u / n]
    }
}

/// Smooth noise from 0 to 1, its hills one apart.
fn noise(p: [f32; 3]) -> f32 {
    let cell = p.map(f32::floor);
    let t: [f32; 3] = std::array::from_fn(|k| {
        let f = p[k] - cell[k];
        f * f * (3.0 - 2.0 * f)
    });
    let at = |dx: i32, dy: i32, dz: i32| {
        let k = (cell[0] as i32 + dx).wrapping_mul(7_919)
            ^ (cell[1] as i32 + dy).wrapping_mul(104_729)
            ^ (cell[2] as i32 + dz).wrapping_mul(1_299_709);
        (hash(k as u32) & 0xffff) as f32 / 65_535.0
    };
    let lerp = |a: f32, b: f32, t: f32| a + (b - a) * t;
    let row = |y, z| lerp(at(0, y, z), at(1, y, z), t[0]);
    let side = |z| lerp(row(0, z), row(1, z), t[1]);
    lerp(side(0), side(1), t[2])
}

/// How thick the clouds are at `p`, 0 to 1: heaps on heaps.
fn billows(p: [f32; 3]) -> f32 {
    let (mut v, mut size, mut q) = (0.0, 0.5, p);
    for k in 0..4 {
        // Turned from one size to the next, or the noise's grid shows as
        // straight edges.
        let [x, y, z] = q;
        let (x, y) = (0.8 * x - 0.6 * y, 0.6 * x + 0.8 * y);
        let (y, z) = (0.8 * y - 0.6 * z, 0.6 * y + 0.8 * z);
        q = [x, y, z];
        let n = noise(q.map(|c| c + 17.0 * k as f32));
        // Round heaps with creases between them, the big ones smooth.
        let n = if k == 0 {
            n
        } else {
            1.0 - (2.0 * n - 1.0).abs()
        };
        v += size * n;
        size *= 0.55;
        q = q.map(|c| c * 2.1);
    }
    v.clamp(0.0, 1.0)
}

/// Lay the weather on the strip's `cells`, which `dots` were packed into.
pub(super) fn lay(cells: &mut [MapCell], dots: &Dots<'_>, air: &Air<'_>) {
    let cols = dots.w / 2;
    // A camera circling a point looks at it: the air takes only what is
    // farther.
    let start = if air.cam.eye { 0.0 } else { air.cam.dist };
    for (k, cell) in cells.iter_mut().enumerate() {
        let (row, col) = (k / cols, k % cols);
        let (mut open, mut near, mut model) = (0, 0.0f32, false);
        for y in 0..4 {
            for x in 0..2 {
                let i = (row * 4 + y) * dots.w + col * 2 + x;
                model |= dots.mnear[i] > 0.0 || dots.over[i] != Color::NONE;
                if dots.sky(i, row * 4 + y) {
                    open += 1;
                } else {
                    near = near.max(dots.depth(i));
                }
            }
        }
        if model {
            continue;
        }
        let (x, y) = (col as f32 * 2.0 + 1.0, (dots.row0 + row * 4) as f32);
        if open < 8 && air.truecolor {
            if near <= 0.0 {
                let [a, b, c] = air.level;
                near = a * x + b * (y + 2.0) + c;
            }
            let t = air.look.taken(near, start);
            if cell.fg != Color::NONE {
                cell.fg = mix(cell.fg, air.far, t * LINES);
            }
            if open == 0 {
                cell.bg = mix(cell.bg, air.far, t);
                cell.fg = match cell.fg {
                    Color::NONE => cell.fg,
                    fg => mix(fg, cell.bg, air.look.pale),
                };
            }
        }
        if open > 0 && air.look.cover > 0.0 && air.truecolor {
            let (bg, hidden) = air.clouds(cell.bg, x, y + 3.0);
            cell.bg = bg;
            if cell.ch == '▀' {
                cell.fg = air.clouds(cell.fg, x, y + 1.0).0;
            } else if open == 8 && cell.fg != Color::NONE {
                cell.fg = mix(cell.fg, bg, hidden);
            }
        }
        if !air.fell.is_empty() {
            let i = (dots.row0 / 4 + row) * cols + col;
            let fell = air.fell.iter().filter_map(|f| f.get(i));
            air.wet(
                cell,
                fell.fold(Fell::default(), |a, b| a.and(*b)),
                open == 8,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FOG: Weather = Weather {
        cloud: 1.0,
        visibility: Some(500.0),
        rain: 0.0,
        snow: 0.0,
        thunder: 0.0,
    };

    #[test]
    fn a_new_weather_comes_in_over_a_few_seconds_from_its_first_frame() {
        let mut w = Eased::default();
        assert_eq!(w.at(50.0), (Weather::default(), false));
        w.set(FOG);
        assert_eq!(w.at(100.0), (Weather::default(), true));
        let (half, easing) = w.at(101.5);
        assert!(easing && half.cloud == 0.5, "{half:?}");
        assert!(half.visibility.unwrap() > 900.0, "{half:?}");
        w.set(Weather::default());
        assert_eq!(w.at(102.0), (half, true), "back from where it was");
        assert_eq!(w.at(105.0), (Weather::default(), false));
        assert_eq!(w.at(90.0), (Weather::default(), false), "done stays done");
    }

    #[test]
    fn clear_air_and_an_eye_over_the_clouds_have_no_look() {
        assert_eq!(Look::new(&Weather::default(), 100.0), None);
        let far = Weather {
            visibility: Some(24_000.0),
            ..Weather::default()
        };
        assert_eq!(Look::new(&far, 100.0), None);
        assert!(Look::new(&FOG, 5_000.0).is_some());
        assert_eq!(Look::new(&FOG, 12_000.0), None);
    }

    #[test]
    fn the_thickest_fog_leaves_a_mountain_a_quarter_of_its_color() {
        let look = Look::new(&FOG, 1_500.0).unwrap();
        assert_eq!(look.taken(0.0, 0.0), MOST.1);
        assert!(look.taken(1.0 / 16_000.0, 0.0) < MOST.1);
        assert_eq!(look.taken(1.0 / 300.0, 400.0), 0.0, "nearer than the start");
    }

    #[test]
    fn a_gray_is_as_light_as_its_color() {
        for c in [[0x14, 0x3a, 0x72], [0xf6, 0xc7, 0xa0], [0x07, 0x0f, 0x1c]] {
            let c = Color::Rgb(c);
            let ratio = crate::theme::palette::contrast(c, gray(c));
            assert!(ratio < 1.05, "{c:?}: {ratio}");
        }
    }
}
