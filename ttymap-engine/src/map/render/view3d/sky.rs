//! The sky over the 3D view's ground, painted as the cells' background:
//! morning, noon, evening or night by the sun's height and whether it
//! rises or sets at the map's center, blended between them. See
//! docs/3d-renderer.md.

use super::camera::{Camera, Rolled};
use crate::config::{Sky, SkyTime};
use crate::geo::LonLat;
use crate::theme::palette::mix;
use crate::theme::{Color, ColorPalette, SkyColors};

/// How the 3D view draws its sky: the time it is drawn for, and what the
/// terminal draws.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SkyLook {
    pub when: Sky,
    /// Block elements on the skyline, else cells part sky take the sky's
    /// color behind their braille.
    pub blocks: bool,
    /// A gradient in 24-bit colors, else one xterm color.
    pub truecolor: bool,
}

impl SkyLook {
    pub const OFF: SkyLook = SkyLook {
        when: Sky::Off,
        blocks: true,
        truecolor: false,
    };

    /// Unix seconds the sky is drawn for at `lon`, `now` being the time
    /// the frame is drawn for, or `None` for no sky or one look held. The clock is taken to the
    /// minute.
    pub(crate) fn time(&self, lon: f64, now: f64) -> Option<f64> {
        const DAY: f64 = 86_400.0;
        let now = (now / 60.0).floor() * 60.0;
        match self.when {
            Sky::Off | Sky::Look(_) => None,
            Sky::Clock => Some(now),
            Sky::At(t) => Some(t as f64),
            Sky::SolarTime(minutes) => {
                // Mean solar time runs `lon / 15` hours ahead of UTC.
                let ahead = lon / 360.0 * DAY;
                let day = ((now + ahead) / DAY).floor() * DAY;
                Some(day + f64::from(minutes) * 60.0 - ahead)
            }
        }
    }
}

impl SkyLook {
    /// The sun's height and hour angle the sky is drawn for, as `sun`
    /// gives them; for a look held, where the sun stands in it.
    fn sun(&self, lon: f64, lat: f64, now: f64) -> Option<(f64, f64)> {
        match self.when {
            Sky::Off => None,
            Sky::Look(SkyTime::Morning) => Some((-1.0, -1.0)),
            Sky::Look(SkyTime::Noon) => Some((90.0, 0.0)),
            Sky::Look(SkyTime::Evening) => Some((-1.0, 1.0)),
            Sky::Look(SkyTime::Night) => Some((-90.0, 0.0)),
            _ => self.time(lon, now).map(|t| sun(lon, lat, t)),
        }
    }
}

/// Where the sun stands at `lon`, `lat` and unix time `t`: its
/// elevation in degrees, low precision (about 0.5°), and the sine of its
/// hour angle, below 0 while it rises and above while it sets.
pub(crate) fn sun(lon: f64, lat: f64, t: f64) -> (f64, f64) {
    let rad = f64::to_radians;
    let (ra, dec, gmst) = crate::geo::sun_at(t);
    let ha = rad(gmst * 15.0 + lon) - ra;
    let lat = rad(lat);
    let el = (lat.sin() * dec.sin() + lat.cos() * dec.cos() * ha.cos()).asin();
    (el.to_degrees(), ha.sin())
}

/// Most of the way the night side of the earth goes toward the sky of
/// space.
const NIGHT: f32 = 0.75;
/// Metres over the sea from which the night side darkens, all of the
/// way by [`SPACE`]: lower down a view sees one sun all over, and the
/// sky shows the time of day.
const DARK_FROM: f64 = 30_000.0;
/// The sun's heights, degrees, between which the ground seen from high
/// up turns from night to day: the line between them on the ball lies
/// where the sun is on the horizon.
const DAWN: (f64, f64) = (-6.0, 6.0);

/// The sun lighting the earth seen from high up: its night side
/// darkens by the sun at each point.
#[derive(Clone, Copy, Debug)]
pub(super) struct Daylight {
    /// The way to the sun from the earth's center: x to 0°E on the
    /// equator, z to the north pole.
    sun: [f64; 3],
    /// How far the night side darkens, 0 to 1, by the eye's height.
    share: f32,
}

impl Daylight {
    /// The sun of `look` at `now` for an eye `eye` metres over the sea
    /// at `at`; `None` low down, without a sky or with a look held.
    pub(super) fn new(look: &SkyLook, eye: f64, at: LonLat, now: f64) -> Option<Self> {
        let share = smooth(
            0.0,
            1.0,
            (eye.max(1.0) / DARK_FROM).ln() / (SPACE / DARK_FROM).ln(),
        );
        if share <= 0.0 {
            return None;
        }
        let s = crate::geo::subsolar(look.time(at.lon, now)?);
        let (lon, lat) = (s.lon.to_radians(), s.lat.to_radians());
        Some(Daylight {
            sun: [lat.cos() * lon.cos(), lat.cos() * lon.sin(), lat.sin()],
            share,
        })
    }

    /// How far toward night the ground whose way up from the earth's
    /// center is `up`, a unit vector, darkens: 0 by day.
    pub(super) fn dark(&self, up: [f64; 3]) -> f32 {
        let s = self.sun;
        let el = (up[0] * s[0] + up[1] * s[1] + up[2] * s[2])
            .clamp(-1.0, 1.0)
            .asin()
            .to_degrees();
        self.share * NIGHT * (1.0 - smooth(DAWN.0, DAWN.1, el))
    }

    /// The way to the sun at `ll` as east, north and up, as far as the
    /// night side darkens; the rest of the way `light`.
    pub(super) fn light(&self, ll: LonLat, light: [f32; 3]) -> [f32; 3] {
        let (lon, lat) = (ll.lon.to_radians(), ll.lat.to_radians());
        let ((sp, cp), (sl, cl)) = (lat.sin_cos(), lon.sin_cos());
        let s = self.sun;
        let sun = [
            -sl * s[0] + cl * s[1],
            -sp * cl * s[0] - sp * sl * s[1] + cp * s[2],
            cp * cl * s[0] + cp * sl * s[1] + sp * s[2],
        ]
        .map(|c| c as f32);
        let n = light.iter().map(|c| c * c).sum::<f32>().sqrt();
        std::array::from_fn(|k| light[k] / n + (sun[k] - light[k] / n) * self.share)
    }
}

/// The color the night side of the earth darkens toward: the sky of
/// space.
pub(super) fn night(p: &ColorPalette, truecolor: bool) -> Color {
    if truecolor {
        p.sky_night.high
    } else {
        p.sky_xterm[3]
    }
}

fn smooth(a: f64, b: f64, x: f64) -> f32 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    (t * t * (3.0 - 2.0 * t)) as f32
}

/// Share of the way up the sky the band on the horizon fades out by.
const BAND: f64 = 0.25;
/// Least degrees over the horizon the top of the screen is taken to be,
/// so a sliver of sky still runs from the horizon's color to the top's.
const LEAST_SPAN: f64 = 1.0;
/// The sun's heights, degrees, between which night turns to morning or
/// evening, and those between which morning or evening turns to noon.
const DUSK: (f64, f64) = (-12.0, -4.0);
const DAY: (f64, f64) = (2.0, 20.0);

/// Metres over the sea the sky starts to darken from, and those its top
/// and the rest are black by: from a fighter's cruise up, the air thins.
const THIN_AIR: f64 = 10_000.0;
const SPACE_TOP: f64 = 50_000.0;
const SPACE: f64 = 100_000.0;

/// How far the sky's top and the rest have gone to space at `eye`
/// metres over the sea, 0 to 1 by the log of the height.
fn space(eye: f64) -> (f32, f32) {
    let by = |end: f64| {
        smooth(
            0.0,
            1.0,
            (eye.max(1.0) / THIN_AIR).ln() / (end / THIN_AIR).ln(),
        )
    };
    (by(SPACE_TOP), by(SPACE))
}

/// The sky `c` seen from `eye` metres over the sea: toward the night's
/// top, the darkest sky the style has, as the air thins.
fn thin(p: &ColorPalette, c: SkyColors, eye: f64) -> SkyColors {
    let (top, rest) = space(eye);
    let black = p.sky_night.high;
    SkyColors {
        high: mix(c.high, black, top),
        low: mix(c.low, black, rest),
        glow: mix(c.glow, black, rest),
        horizon: mix(c.horizon, black, rest),
    }
}

fn blend(a: SkyColors, b: SkyColors, t: f32) -> SkyColors {
    SkyColors {
        high: mix(a.high, b.high, t),
        low: mix(a.low, b.low, t),
        glow: mix(a.glow, b.glow, t),
        horizon: mix(a.horizon, b.horizon, t),
    }
}

/// The sky with the sun `el` degrees high, `setting` the sine of its
/// hour angle: night, morning or evening, and noon, each blended into
/// the next as the sun climbs, so that the day runs on without a jump.
fn colors(p: &ColorPalette, el: f64, setting: f64) -> SkyColors {
    let twilight = blend(p.sky_morning, p.sky_evening, smooth(-0.3, 0.3, setting));
    let day = blend(twilight, p.sky_noon, smooth(DAY.0, DAY.1, el));
    blend(p.sky_night, day, smooth(DUSK.0, DUSK.1, el))
}

/// The color `up` of the way from the horizon to the top of the screen:
/// low to high, the glow over the horizon, the band right on it.
fn color(c: &SkyColors, up: f64) -> Color {
    let sky = mix(c.low, c.high, smooth(0.0, 1.0, up));
    let hump = (1.0 - (up - 0.3).abs() / 0.45).max(0.0) as f32;
    let sky = mix(sky, c.glow, 0.85 * hump);
    let band = ((1.0 - up / BAND).max(0.0).powi(2)) as f32;
    mix(sky, c.horizon, band)
}

/// Without 24-bit colors, one xterm color for the whole sky, picked by
/// hand for each time of day: the nearest to a blend can be anything,
/// a magenta at dusk among them.
fn flat(p: &ColorPalette, el: f64, setting: f64, eye: f64) -> Color {
    let mid = |(a, b): (f64, f64)| (a + b) / 2.0;
    let [morning, noon, evening, night] = p.sky_xterm;
    if el < mid(DUSK) || space(eye).1 >= 0.5 {
        night
    } else if el >= mid(DAY) {
        noon
    } else if setting >= 0.0 {
        evening
    } else {
        morning
    }
}

/// What the sky looks like at `lon`, `lat` at `now`: its colors on the
/// horizon and at the top, `None` without a sky.
#[cfg(test)]
pub(super) fn key(
    look: &SkyLook,
    palette: &ColorPalette,
    lon: f64,
    lat: f64,
    now: f64,
) -> Option<[Color; 2]> {
    let (el, setting) = look.sun(lon, lat, now)?;
    Some(if look.truecolor {
        let c = colors(palette, el, setting);
        [color(&c, 0.0), color(&c, 1.0)]
    } else {
        [flat(palette, el, setting, 0.0); 2]
    })
}

/// The canvas row of dots the horizon lies on `u` dots right of the
/// screen's middle, `dip` degrees under the eye's level all round: as
/// it curves, lower to the sides than in the middle.
pub(super) fn horizon(cam: &Camera, dip: f64, u: f64) -> f32 {
    let pitch = f64::from(cam.sin_p.atan2(cam.cos_p));
    let (s, c) = pitch.sin_cos();
    let (f, tan) = (f64::from(cam.f), dip.to_radians().tan());
    // How far under the horizon the column `u` looks at `a`
    // under the middle row: more the lower.
    let under = |a: f64| {
        let v = f * a.tan();
        f * s + v * c - tan * (u * u + (f * c - v * s).powi(2)).sqrt()
    };
    let (mut lo, mut hi) = (-1.5_f64, 1.5_f64);
    for _ in 0..40 {
        let mid = (lo + hi) / 2.0;
        if under(mid) < 0.0 {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    cam.cy + cam.fy * lo.tan() as f32
}

/// The sky of one frame: a color for each row of cells, and how it meets
/// the ground.
pub(super) struct Paint {
    rows: Vec<Color>,
    /// With 24-bit colors and blocks, the colors of each row's upper and
    /// lower half, for a cell all sky.
    halves: Vec<[Color; 2]>,
    blocks: bool,
    /// For a banked camera, its screen and the row of cells `rows`
    /// starts at on it.
    roll: Option<(Rolled, isize)>,
}

impl Paint {
    /// `None` without a sky: none asked for, or no sky on screen. The horizon lies `dip` degrees under the eye's
    /// level, where the earth curves away; the eye stands `eye` metres
    /// over the sea at `at`, at `now`, unix seconds.
    pub(super) fn new(
        look: &SkyLook,
        palette: &ColorPalette,
        cam: &Camera,
        dip: f64,
        eye: f64,
        at: LonLat,
        now: f64,
    ) -> Option<Self> {
        let (el, setting) = look.sun(at.lon, at.lat, now)?;
        // Degrees over the horizon a dot row `y` looks, the horizon
        // `dip` under the eye.
        let pitch = f64::from(cam.sin_p.atan2(cam.cos_p));
        let over = |y: f32| dip - (pitch + f64::from((y - cam.cy) / cam.fy).atan()).to_degrees();
        let y0 = cam.rows().0;
        let top = over(y0);
        if top <= 0.0 {
            return None;
        }
        let span = top.max(LEAST_SPAN);
        let c = thin(palette, colors(palette, el, setting), eye);
        Some(Self::rows(look, palette, cam, (el, setting, eye), |y| {
            color(&c, (over(y) / span).clamp(0.0, 1.0))
        }))
    }

    /// The sky round the ball seen with no horizon in sight: all of it
    /// as overhead.
    pub(super) fn zenith(
        look: &SkyLook,
        palette: &ColorPalette,
        cam: &Camera,
        eye: f64,
        at: LonLat,
        now: f64,
    ) -> Option<Self> {
        let (el, setting) = look.sun(at.lon, at.lat, now)?;
        let c = thin(palette, colors(palette, el, setting), eye);
        let top = color(&c, 1.0);
        Some(Self::rows(look, palette, cam, (el, setting, eye), |_| top))
    }

    fn rows(
        look: &SkyLook,
        palette: &ColorPalette,
        cam: &Camera,
        (el, setting, eye): (f64, f64, f64),
        at: impl Fn(f32) -> Color,
    ) -> Self {
        let (y0, y1) = cam.rows();
        let roll = cam.rolled().map(|r| (r, (y0 / 4.0).floor() as isize));
        let (first, n) = match roll {
            Some((_, first)) => (first, ((y1 / 4.0).ceil() as isize - first) as usize),
            None => (0, cam.h as usize / 4),
        };
        let rows = (0..n)
            .map(|r| {
                if look.truecolor {
                    at((first + r as isize) as f32 * 4.0 + 2.0)
                } else {
                    flat(palette, el, setting, eye)
                }
            })
            .collect();
        let halves = if look.truecolor && look.blocks && roll.is_none() {
            (0..n)
                .map(|r| [at(r as f32 * 4.0 + 1.0), at(r as f32 * 4.0 + 3.0)])
                .collect()
        } else {
            Vec::new()
        };
        Paint {
            rows,
            halves,
            blocks: look.blocks,
            roll,
        }
    }

    /// Which of the sky's rows the cell at `col`, `row` takes its color
    /// from: its own, unless the camera is banked.
    pub(super) fn row(&self, col: usize, row: usize) -> usize {
        match self.roll {
            Some((r, first)) => {
                let y = r.row(col as f32 * 2.0 + 1.0, row as f32 * 4.0 + 2.0);
                let last = self.rows.len().saturating_sub(1) as isize;
                ((y / 4.0).floor() as isize - first).clamp(0, last) as usize
            }
            None => row,
        }
    }

    /// A sky of one color per row of cells, and these halves for a cell
    /// all sky.
    #[cfg(test)]
    pub(super) fn with_halves(rows: Vec<Color>, halves: Vec<[Color; 2]>) -> Self {
        Paint {
            rows,
            halves,
            blocks: true,
            roll: None,
        }
    }

    /// A sky of one color per row of cells.
    #[cfg(test)]
    pub(super) fn with_rows(rows: Vec<Color>, blocks: bool) -> Self {
        Paint {
            rows,
            halves: Vec::new(),
            blocks,
            roll: None,
        }
    }

    pub(super) fn blocks(&self) -> bool {
        self.blocks
    }

    /// The background of a cell in row `row` where `open` of its 8 dots
    /// show the sky.
    pub(super) fn bg(&self, row: usize, open: u32, bg: Color) -> Color {
        match self.rows.get(row) {
            Some(&sky) if open > 0 => sky,
            _ => bg,
        }
    }

    /// The colors of the upper and lower half of an empty cell all sky
    /// in row `row`, to draw as `▀`; `None` where the row has one color.
    pub(super) fn halves(&self, row: usize) -> Option<[Color; 2]> {
        self.halves.get(row).copied()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::{DARK, Indexed};

    /// 2026-12-16 03:00 UTC, noon in Tokyo.
    const NOON: f64 = 1_797_390_000.0;
    const TOKYO: LonLat = LonLat {
        lon: 139.7,
        lat: 35.7,
    };

    #[test]
    fn the_sun_is_high_at_noon_in_tokyo_and_down_at_night() {
        let (el, setting) = sun(139.7, 35.7, NOON);
        assert!((25.0..35.0).contains(&el), "{el}");
        assert!(setting.abs() < 0.15, "{setting}");
        let (el, _) = sun(139.7, 35.7, NOON + 9.0 * 3600.0);
        assert!(el < -30.0, "{el}");
        let (_, setting) = sun(139.7, 35.7, NOON - 4.0 * 3600.0);
        assert!(setting < -0.8, "rising in the morning: {setting}");
        let (_, setting) = sun(139.7, 35.7, NOON + 4.0 * 3600.0);
        assert!(setting > 0.8, "setting in the afternoon: {setting}");
    }

    fn up(ll: LonLat) -> [f64; 3] {
        let (lon, lat) = (ll.lon.to_radians(), ll.lat.to_radians());
        [lat.cos() * lon.cos(), lat.cos() * lon.sin(), lat.sin()]
    }

    #[test]
    fn the_sun_stands_over_the_place_where_it_is_noon() {
        let s = crate::geo::subsolar(NOON);
        let (el, _) = sun(s.lon, s.lat, NOON);
        assert!(el > 89.9, "{s:?} {el}");
        // At the December solstice, over the Tropic of Capricorn.
        assert!((s.lat + 23.4).abs() < 0.2, "{s:?}");
    }

    #[test]
    fn under_30_km_the_ground_is_lit_as_by_day() {
        let at = |when| SkyLook {
            when,
            ..SkyLook::OFF
        };
        let clock = at(Sky::Clock);
        for eye in [0.0, 10_000.0, DARK_FROM] {
            assert!(Daylight::new(&clock, eye, TOKYO, NOON).is_none(), "{eye}");
        }
        for eye in [DARK_FROM + 1000.0, SPACE, 4e7] {
            assert!(Daylight::new(&clock, eye, TOKYO, NOON).is_some(), "{eye}");
        }
        // Without a sky, or with one look held, there is no sun.
        for look in [SkyLook::OFF, at(Sky::Look(SkyTime::Night))] {
            assert!(Daylight::new(&look, SPACE, TOKYO, NOON).is_none());
        }
    }

    #[test]
    fn the_night_side_darkens_up_to_the_terminator_plugins_line() {
        let look = SkyLook {
            when: Sky::Clock,
            ..SkyLook::OFF
        };
        // The December and June solstices at 15:20 UTC.
        for t in [NOON + 44_400.0, NOON - 182.0 * 86_400.0 + 44_400.0] {
            let day = Daylight::new(&look, SPACE, TOKYO, t).unwrap();
            let s = crate::geo::subsolar(t);
            assert_eq!(day.dark(up(s)), 0.0);
            let anti = LonLat {
                lon: s.lon + 180.0,
                lat: -s.lat,
            };
            assert_eq!(day.dark(up(anti)), NIGHT);
            // The line `plugin/terminator.lua` draws, by its own sums.
            let days = (t / 86_400.0).floor() - 20_454.0 + 1.0;
            let dec = (23.45_f64.to_radians()
                * (360.0 / 365.0 * (284.0 + days)).to_radians().sin())
            .tan();
            let hour = (t / 3600.0).rem_euclid(24.0);
            for lon in (-180..180).step_by(15).map(f64::from) {
                let lat = (-(lon + 15.0 * (hour - 12.0)).to_radians().cos() / dec)
                    .atan()
                    .to_degrees();
                let ll = LonLat { lon, lat };
                let (el, _) = sun(lon, lat, t);
                assert!(el.abs() < 2.0, "{t} {ll:?} {el}");
                let dark = day.dark(up(ll));
                assert!((0.2..0.8).contains(&(dark / NIGHT)), "{t} {ll:?} {dark}");
            }
        }
    }

    #[test]
    fn high_up_the_light_comes_from_the_sun() {
        let look = SkyLook {
            when: Sky::Clock,
            ..SkyLook::OFF
        };
        let day = Daylight::new(&look, SPACE, TOKYO, NOON).unwrap();
        let s = crate::geo::subsolar(NOON);
        let near = |a: [f32; 3], b: [f32; 3]| (0..3).all(|k| (a[k] - b[k]).abs() < 1e-3);
        let nw = [-0.5, 0.3, 1.0];
        assert!(near(day.light(s, nw), [0.0, 0.0, 1.0]), "overhead");
        let east = LonLat {
            lon: s.lon + 90.0,
            lat: 0.0,
        };
        let l = day.light(east, nw);
        assert!(
            l[0] < -0.9 && l[2].abs() < 0.01,
            "setting in the west: {l:?}"
        );
    }

    #[test]
    fn a_solar_time_is_that_time_today_at_the_place() {
        let look = SkyLook {
            when: Sky::SolarTime(12 * 60),
            ..SkyLook::OFF
        };
        // Tokyo runs 9h19m ahead of UTC in mean solar time; noon there is
        // 02:41 UTC, the same day whatever the hour now.
        for now in [NOON - 2.0 * 3600.0, NOON + 10.0 * 3600.0] {
            let t = look.time(139.75, now).unwrap();
            assert_eq!(t, NOON - 19.0 * 60.0, "now {now}");
        }
    }

    #[test]
    fn the_clock_is_taken_to_the_minute() {
        let look = SkyLook {
            when: Sky::Clock,
            ..SkyLook::OFF
        };
        assert_eq!(look.time(0.0, NOON + 59.5), Some(NOON));
        assert_eq!(SkyLook::OFF.time(0.0, NOON), None);
    }

    #[test]
    fn the_sunset_band_sits_on_the_horizon_and_fades_fast() {
        let rgb = |c: Color| match c {
            Color::Rgb(c) => c.map(i32::from),
            Color::Indexed(_) => panic!("24-bit"),
        };
        let evening = colors(&DARK, -2.0, 1.0);
        assert_eq!(evening, DARK.sky_evening);
        let horizon = rgb(color(&evening, 0.0));
        assert_eq!(horizon, rgb(DARK.sky_evening.horizon));
        let above = rgb(color(&evening, BAND));
        assert!(above[0] < horizon[0] - 60, "{above:?}");
        // At noon the horizon is the sky low down.
        assert_eq!(color(&colors(&DARK, 30.0, 0.0), 0.0), DARK.sky_noon.low);
    }

    #[test]
    fn the_sky_moves_on_at_dusk_and_holds_by_day() {
        let look = SkyLook {
            when: Sky::Clock,
            truecolor: true,
            blocks: true,
        };
        let key = |t: f64| key(&look, &DARK, 139.7, 35.7, t);
        assert_eq!(key(NOON), key(NOON + 60.0), "noon");
        // 16:40 JST, the sun about to set.
        let dusk = NOON + 4.0 * 3600.0 + 40.0 * 60.0;
        assert_ne!(key(dusk), key(dusk + 600.0), "dusk");
        assert_eq!(SkyLook::OFF.time(0.0, NOON), None);
    }

    #[test]
    fn the_horizon_curves_down_to_the_sides_as_much_as_it_dips() {
        let view = crate::map::View3d {
            pitch: 80.0,
            ..crate::map::View3d::default()
        };
        let cam = Camera::new(35.7, 15.0, view, 200, 120, 15);
        let pitch = f64::from(cam.sin_p.atan2(cam.cos_p));
        let side = f64::from(cam.w / 2.0);
        let middle = |dip: f64| cam.cy + cam.f * (dip.to_radians() - pitch).tan() as f32;
        assert!(
            (horizon(&cam, 0.0, side) - middle(0.0)).abs() < 0.5,
            "a flat earth"
        );
        let (low, high) = (horizon(&cam, 1.0, side), horizon(&cam, 19.0, side));
        assert!(low - middle(1.0) < 1.0, "{low} {}", middle(1.0));
        assert!(high - middle(19.0) > 3.0, "{high} {}", middle(19.0));
    }

    #[test]
    fn a_sky_over_any_background_but_not_off_screen() {
        use crate::geo::LonLat;
        use crate::map::{View3d, Viewport};
        use crate::theme::BRIGHT;
        let vp = Viewport {
            aspect: 1.0,
            center: LonLat {
                lon: 139.7,
                lat: 35.7,
            },
            zoom: 15.0,
            width: 200,
            height: 120,
            heading: 0.0,
            view3d: None,
        };
        let cam = |pitch| {
            let view = View3d {
                heading: 0.0,
                pitch,
                alt: None,
                ..View3d::default()
            };
            Camera::new(vp.center.lat, vp.zoom, view, 200, 120, 15)
        };
        let look = SkyLook {
            when: Sky::At(NOON as i64),
            truecolor: true,
            blocks: true,
        };
        let paint =
            |p: &ColorPalette, pitch| Paint::new(&look, p, &cam(pitch), 0.0, 0.0, TOKYO, NOON);
        let low = paint(&DARK, 12.0).expect("a sky over the horizon");
        assert_eq!(low.rows.len(), 30);
        assert_eq!(low.bg(0, 8, DARK.background), DARK.sky_noon.high, "the top");
        assert_eq!(low.bg(0, 0, DARK.background), DARK.background, "no sky dot");
        let bright = paint(&BRIGHT, 12.0).expect("a light sky");
        assert_eq!(bright.bg(0, 8, BRIGHT.background), BRIGHT.sky_noon.high);
        // A light background of the user's own, on the dark style.
        let light = ColorPalette {
            background: Color::Rgb([0xf4, 0xf0, 0xe8]),
            ..DARK
        };
        assert!(paint(&light, 12.0).is_some(), "a light background");
        assert!(paint(&DARK, 60.0).is_none(), "looking down");
        let none = SkyLook {
            when: Sky::Off,
            ..look
        };
        assert!(Paint::new(&none, &DARK, &cam(12.0), 0.0, 0.0, TOKYO, NOON).is_none());
    }

    #[test]
    fn a_row_has_two_halves_only_in_24_bits_with_blocks() {
        use crate::geo::LonLat;
        use crate::map::{View3d, Viewport};
        let vp = Viewport {
            aspect: 1.0,
            center: LonLat {
                lon: 139.7,
                lat: 35.7,
            },
            zoom: 15.0,
            width: 200,
            height: 120,
            heading: 0.0,
            view3d: None,
        };
        let view = View3d {
            heading: 0.0,
            pitch: 12.0,
            alt: None,
            ..View3d::default()
        };
        let cam = Camera::new(vp.center.lat, vp.zoom, view, 200, 120, 15);
        let look = SkyLook {
            when: Sky::Look(SkyTime::Evening),
            truecolor: true,
            blocks: true,
        };
        let paint = |look: &SkyLook| Paint::new(look, &DARK, &cam, 0.0, 0.0, TOKYO, NOON).unwrap();
        let p = paint(&look);
        assert_eq!(p.halves.len(), p.rows.len());
        assert!((0..p.rows.len()).any(|r| p.halves(r).is_some_and(|[up, down]| up != down)));
        for look in [
            SkyLook {
                truecolor: false,
                ..look
            },
            SkyLook {
                blocks: false,
                ..look
            },
        ] {
            assert_eq!(paint(&look).halves(0), None, "{look:?}");
        }
    }

    #[test]
    fn the_bright_style_has_a_light_sky_of_its_own() {
        use crate::theme::BRIGHT;
        use crate::theme::palette::contrast;
        for look in [
            BRIGHT.sky_morning,
            BRIGHT.sky_noon,
            BRIGHT.sky_evening,
            BRIGHT.sky_night,
        ] {
            for c in [look.high, look.low, look.glow, look.horizon] {
                assert!(contrast(c, BRIGHT.fg) > 0.5, "light: {c:?}");
            }
        }
        for c in BRIGHT.sky_xterm {
            assert!(matches!(c, Indexed(_)), "{c:?}");
            assert!(contrast(c, BRIGHT.fg) > 0.5, "light: {c:?}");
            assert!(!DARK.sky_xterm.contains(&c), "{c:?}");
        }
        // Without 24 bits, the bright style's own four, never a blend.
        let look = SkyLook {
            when: Sky::Clock,
            truecolor: false,
            blocks: true,
        };
        for m in 0..24 * 60 {
            let t = NOON + f64::from(m) * 60.0;
            let [c, _] = key(&look, &BRIGHT, 139.7, 35.7, t).unwrap();
            assert!(BRIGHT.sky_xterm.contains(&c), "minute {m}: {c:?}");
        }
    }

    #[test]
    fn a_look_held_is_the_same_anywhere_at_any_time() {
        for (t, colors) in [
            (SkyTime::Morning, DARK.sky_morning),
            (SkyTime::Noon, DARK.sky_noon),
            (SkyTime::Evening, DARK.sky_evening),
            (SkyTime::Night, DARK.sky_night),
        ] {
            let look = SkyLook {
                when: Sky::Look(t),
                truecolor: true,
                blocks: true,
            };
            let want = Some([color(&colors, 0.0), color(&colors, 1.0)]);
            // Tokyo in June at midnight, Tromsø in December at noon.
            assert_eq!(
                key(
                    &look,
                    &DARK,
                    139.7,
                    35.7,
                    NOON - 182.0 * 86_400.0 + 43_200.0
                ),
                want
            );
            assert_eq!(key(&look, &DARK, 18.96, 69.65, NOON), want);
        }
    }

    #[test]
    fn the_four_looks_are_themselves_at_their_times() {
        assert_eq!(colors(&DARK, -2.0, -1.0), DARK.sky_morning);
        assert_eq!(colors(&DARK, 40.0, 0.3), DARK.sky_noon);
        assert_eq!(colors(&DARK, -2.0, 1.0), DARK.sky_evening);
        assert_eq!(colors(&DARK, -30.0, 0.0), DARK.sky_night);
    }

    #[test]
    fn every_minute_of_a_day_takes_one_of_four_xterm_skies_in_turn() {
        // Tokyo in December and June, Tromsø in polar night and midnight
        // sun, the equator, Sydney.
        let places = [
            (139.7, 35.7, 0.0),
            (139.7, 35.7, -182.0),
            (18.96, 69.65, 0.0),
            (18.96, 69.65, -182.0),
            (0.0, 0.0, 0.0),
            (151.2, -33.9, 0.0),
        ];
        let skies = [Indexed(17), Indexed(24), Indexed(25), Indexed(60)];
        for (lon, lat, days) in places {
            let look = SkyLook {
                when: Sky::Clock,
                truecolor: false,
                blocks: true,
            };
            let start = NOON + days * 86_400.0;
            let day: Vec<Color> = (0..24 * 60)
                .map(|m| key(&look, &DARK, lon, lat, start + f64::from(m) * 60.0).unwrap()[0])
                .collect();
            assert!(day.iter().all(|c| skies.contains(c)), "{lat} {days}");
            // Once around the day, never back and forth: night, morning,
            // noon, evening at most, and no change for 30 minutes after one.
            let turns: Vec<usize> = (1..day.len()).filter(|&i| day[i] != day[i - 1]).collect();
            assert!(turns.len() <= 4, "{lat} {days}: {turns:?}");
            for w in turns.windows(2) {
                assert!(w[1] - w[0] >= 30, "{lat} {days}: {turns:?}");
            }
        }
        // In Tromsø in December the sun stays under the horizon: night,
        // and twilight around noon, never the noon sky; in June never night.
        let tromso = |t: f64| flat(&DARK, sun(18.96, 69.65, t).0, sun(18.96, 69.65, t).1, 0.0);
        let hours =
            |days: f64| (0..24).map(move |h| NOON + days * 86_400.0 + f64::from(h) * 3600.0);
        assert!(hours(0.0).all(|t| tromso(t) != Indexed(25)));
        assert!(hours(0.0).any(|t| tromso(t) == Indexed(17)));
        assert!(hours(-182.0).all(|t| tromso(t) != Indexed(17)));
    }

    #[test]
    fn the_24_bit_sky_runs_on_without_a_jump_over_a_day() {
        let rgb = |c: Color| match c {
            Color::Rgb(c) => c.map(i32::from),
            Color::Indexed(_) => panic!("24-bit"),
        };
        for (lon, lat, days) in [
            (139.7, 35.7, 0.0),
            (18.96, 69.65, -182.0),
            (18.96, 69.65, 0.0),
        ] {
            let mut last: Option<[[i32; 3]; 3]> = None;
            for m in 0..24 * 60 {
                let (el, setting) = sun(lon, lat, NOON + days * 86_400.0 + f64::from(m) * 60.0);
                let c = colors(&DARK, el, setting);
                let now = [color(&c, 0.0), color(&c, 0.5), color(&c, 1.0)].map(rgb);
                if let Some(last) = last {
                    let step = (0..3)
                        .flat_map(|k| (0..3).map(move |i| (now[k][i] - last[k][i]).abs()))
                        .max()
                        .unwrap();
                    assert!(step <= 6, "{lat} {days} minute {m}: {step}");
                }
                last = Some(now);
            }
        }
    }

    #[test]
    fn the_sky_holds_to_ten_km_and_is_black_from_a_hundred() {
        use crate::theme::BRIGHT;
        for p in [&DARK, &BRIGHT] {
            for look in [p.sky_morning, p.sky_noon, p.sky_evening, p.sky_night] {
                for eye in [-400.0, 0.0, 3000.0, THIN_AIR] {
                    assert_eq!(thin(p, look, eye), look, "{eye}");
                }
                let high = thin(p, look, 15_000.0);
                assert_ne!(high, look, "a fighter's ceiling");
                for eye in [SPACE, 400_000.0, 4e7] {
                    let night = p.sky_night.high;
                    let all = SkyColors {
                        high: night,
                        low: night,
                        glow: night,
                        horizon: night,
                    };
                    assert_eq!(thin(p, look, eye), all, "{eye}");
                }
            }
            for (el, setting) in [(40.0, 0.0), (-2.0, 1.0)] {
                assert_ne!(flat(p, el, setting, 0.0), p.sky_xterm[3]);
                assert_eq!(flat(p, el, setting, 10_000.0), flat(p, el, setting, 0.0));
                assert_eq!(flat(p, el, setting, SPACE), p.sky_xterm[3]);
            }
        }
        // The top goes first, and both only darken on the way up.
        let mut last = (0.0, 0.0);
        for km in 10..=100 {
            let (top, rest) = space(f64::from(km) * 1000.0);
            assert!(top >= rest && top >= last.0 && rest >= last.1, "{km} km");
            last = (top, rest);
        }
    }
}
