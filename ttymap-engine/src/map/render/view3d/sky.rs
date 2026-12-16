//! The sky over the 3D view's ground, painted as the cells' background:
//! colored by the sun's height at the map's center, darker toward the
//! top, with an orange band on the horizon around sunset and sunrise.
//! Over a light background there is none. See docs/3d-view.md.

use std::time::{SystemTime, UNIX_EPOCH};

use super::camera::Camera;
use crate::config::Sky;
use crate::theme::palette::{contrast, mix};
use crate::theme::{Color, ColorPalette, Indexed};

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

    /// Unix seconds the sky is drawn for at `lon`, `now` being the clock,
    /// or `None` for no sky. The clock is taken to the minute.
    pub(crate) fn time(&self, lon: f64, now: f64) -> Option<f64> {
        const DAY: f64 = 86_400.0;
        let now = (now / 60.0).floor() * 60.0;
        match self.when {
            Sky::Off => None,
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

/// Seconds since the epoch on the clock.
pub(crate) fn now() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64())
}

/// The sun's elevation and azimuth (clockwise from north), degrees, at
/// `lon`, `lat` and unix time `t`. Low precision (about 0.5°).
pub(crate) fn sun(lon: f64, lat: f64, t: f64) -> (f64, f64) {
    let d = t / 86_400.0 - 10_957.5;
    let rad = f64::to_radians;
    let g = rad(357.529 + 0.985_600_28 * d);
    let q = 280.459 + 0.985_647_36 * d;
    let l = rad(q + 1.915 * g.sin() + 0.020 * (2.0 * g).sin());
    let e = rad(23.439 - 0.000_000_36 * d);
    let ra = (e.cos() * l.sin()).atan2(l.cos());
    let dec = (e.sin() * l.sin()).asin();
    let gmst = (18.697_374_558 + 24.065_709_824_419_08 * d).rem_euclid(24.0);
    let ha = rad(gmst * 15.0 + lon) - ra;
    let lat = rad(lat);
    let el = (lat.sin() * dec.sin() + lat.cos() * dec.cos() * ha.cos()).asin();
    let az = (-ha.sin()).atan2(dec.tan() * lat.cos() - lat.sin() * ha.cos());
    (el.to_degrees(), az.to_degrees().rem_euclid(360.0))
}

fn smooth(a: f64, b: f64, x: f64) -> f32 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    (t * t * (3.0 - 2.0 * t)) as f32
}

/// Share of the way up the sky the orange band of a sunset fades out by.
const BAND: f64 = 0.25;
/// Least degrees over the horizon the top of the screen is taken to be,
/// so a sliver of sky still runs from the horizon's color to the top's.
const LEAST_SPAN: f64 = 1.0;
/// How far up the sky one xterm color is taken from.
const FLAT_UP: f64 = 0.3;

/// The sky's color with the sun `el` degrees high, `up` of the way from
/// the horizon to the top of the screen.
fn color(p: &ColorPalette, el: f64, up: f64) -> Color {
    let day = mix(p.sky_day_low, p.sky_day, smooth(0.0, 1.0, up));
    let night = mix(
        mix(p.sky_night, p.sky_day_low, 0.2),
        p.sky_night,
        smooth(0.0, 0.6, up),
    );
    let c = mix(night, day, smooth(-14.0, 8.0, el));
    // Sunset and sunrise: purple over the horizon, orange right on it.
    let glow = 1.0 - smooth(0.5, 9.0, el.abs());
    let hump = (1.0 - (up - 0.3).abs() / 0.45).max(0.0) as f32;
    let c = mix(c, p.sky_twilight, glow * 0.85 * hump);
    let band = ((1.0 - up / BAND).max(0.0).powi(2)) as f32;
    mix(c, p.sky_sunset, glow * band)
}

/// The xterm color nearest `c` off the gray ramp: grays read as fog,
/// not as sky.
fn xterm(c: Color) -> Color {
    let Color::Rgb(rgb) = c else { return c };
    let rgb = rgb.map(i32::from);
    let index = (16..=231u8)
        .filter(|&i| {
            let [r, g, b] = crate::theme::palette::xterm_rgb(i);
            r != g || g != b
        })
        .min_by_key(|&i| {
            let near = crate::theme::palette::xterm_rgb(i);
            (0..3).map(|k| (rgb[k] - near[k]).pow(2)).sum::<i32>()
        })
        .expect("nonempty");
    Indexed(index)
}

/// What the sky looks like at `lon`, `lat` at `now`, to tell whether it
/// has changed: its colors on the horizon and at the top, `None` without
/// a sky.
pub(super) fn key(
    look: &SkyLook,
    palette: &ColorPalette,
    lon: f64,
    lat: f64,
    now: f64,
) -> Option<[Color; 2]> {
    let (el, _) = sun(lon, lat, look.time(lon, now)?);
    Some(if look.truecolor {
        [color(palette, el, 0.0), color(palette, el, 1.0)]
    } else {
        [xterm(color(palette, el, FLAT_UP)); 2]
    })
}

/// The sky of one frame: a color for each row of cells, and how it meets
/// the ground.
pub(super) struct Paint {
    rows: Vec<Color>,
    blocks: bool,
}

impl Paint {
    /// `None` without a sky: none asked for, a light background, or no
    /// sky on screen. The horizon lies `dip` degrees under the eye's
    /// level, where the earth curves away.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn new(
        look: &SkyLook,
        palette: &ColorPalette,
        cam: &Camera,
        dip: f64,
        lon: f64,
        lat: f64,
        now: f64,
    ) -> Option<Self> {
        if contrast(palette.background, Indexed(16)) > 0.5 {
            return None;
        }
        let t = look.time(lon, now)?;
        // Degrees over the horizon a dot row `y` looks, the horizon
        // `dip` under the eye.
        let pitch = f64::from(cam.sin_p.atan2(cam.cos_p));
        let over = |y: f32| dip - (pitch + f64::from((y - cam.cy) / cam.f).atan()).to_degrees();
        let top = over(0.0);
        if top <= 0.0 {
            return None;
        }
        let span = top.max(LEAST_SPAN);
        let (el, _) = sun(lon, lat, t);
        let flat = (!look.truecolor).then(|| xterm(color(palette, el, FLAT_UP)));
        let rows = (0..cam.h as usize / 4)
            .map(|r| {
                flat.unwrap_or_else(|| {
                    let up = (over(r as f32 * 4.0 + 2.0) / span).clamp(0.0, 1.0);
                    color(palette, el, up)
                })
            })
            .collect();
        Some(Paint {
            rows,
            blocks: look.blocks,
        })
    }

    /// A sky of one color per row of cells.
    #[cfg(test)]
    pub(super) fn with_rows(rows: Vec<Color>, blocks: bool) -> Self {
        Paint { rows, blocks }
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
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::DARK;

    /// 2026-12-16 03:00 UTC, noon in Tokyo.
    const NOON: f64 = 1_797_390_000.0;

    #[test]
    fn the_sun_is_high_at_noon_in_tokyo_and_down_at_night() {
        let (el, az) = sun(139.7, 35.7, NOON);
        assert!((25.0..35.0).contains(&el), "{el}");
        assert!((160.0..200.0).contains(&az), "{az}");
        let (el, _) = sun(139.7, 35.7, NOON + 9.0 * 3600.0);
        assert!(el < -30.0, "{el}");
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
        let horizon = rgb(color(&DARK, 0.0, 0.0));
        assert_eq!(horizon, rgb(DARK.sky_sunset));
        let above = rgb(color(&DARK, 0.0, BAND));
        assert!(above[0] < horizon[0] - 60, "{above:?}");
        // By day there is no band.
        assert_eq!(color(&DARK, 30.0, 0.0), DARK.sky_day_low);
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
    fn no_sky_over_a_light_background_or_off_screen() {
        use crate::geo::LonLat;
        use crate::map::{View3d, Viewport};
        let vp = Viewport {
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
            };
            Camera::new(&vp, view, 200, 120, 15)
        };
        let look = SkyLook {
            when: Sky::At(NOON as i64),
            truecolor: true,
            blocks: true,
        };
        let paint =
            |p: &ColorPalette, pitch| Paint::new(&look, p, &cam(pitch), 0.0, 139.7, 35.7, NOON);
        let low = paint(&DARK, 12.0).expect("a sky over the horizon");
        assert_eq!(low.rows.len(), 30);
        assert_eq!(low.bg(0, 8, DARK.background), DARK.sky_day, "the top");
        assert_eq!(low.bg(0, 0, DARK.background), DARK.background, "no sky dot");
        assert!(paint(&crate::theme::BRIGHT, 12.0).is_none(), "bright");
        assert!(paint(&DARK, 60.0).is_none(), "looking down");
        let none = SkyLook {
            when: Sky::Off,
            ..look
        };
        assert!(Paint::new(&none, &DARK, &cam(12.0), 0.0, 139.7, 35.7, NOON).is_none());
    }

    #[test]
    fn one_xterm_sky_is_blue_by_day_and_never_gray() {
        assert_eq!(xterm(color(&DARK, 30.0, FLAT_UP)), Indexed(24));
        assert_eq!(xterm(color(&DARK, 0.0, FLAT_UP)), Indexed(60));
        assert_eq!(xterm(color(&DARK, -30.0, FLAT_UP)), Indexed(17));
    }
}
