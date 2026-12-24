//! How the ground past the near tiles fades: the earth's curve, the
//! horizon, and the distance fog.

use crate::geo;

/// Refraction low in the air: light bends with a radius this share of
/// the earth's.
const REFRACTION: f32 = 0.13;
/// The air's scale height in metres: from much higher than this, the
/// sight line to the horizon bends only in its last stretch.
const AIR_M: f32 = 8_500.0;
/// Share of braille cells that keep their dots on far terrain where it
/// starts and at the horizon.
const FAR_DOTS: (f32, f32) = (0.8, 0.25);
/// Share of braille cells that keep the far ground's dots where the
/// fog starts and where it is thickest.
const FOG_DOTS: (f32, f32) = (1.0, 0.3);
/// How far toward the sky's color the fog turns what it covers.
const FOG_TINT: f32 = 0.7;
/// Share of the way to the horizon from which the top of the ground is
/// taken for the horizon, not a nearer edge.
pub(super) const HORIZON_SHARE: f32 = 0.6;
/// Share of the way to the horizon past which far terrain gets no
/// outline, so its cut edge does not draw a false skyline.
const FAR_OUTLINE: f32 = 0.85;

/// Earth's radius in metres as an eye `height` metres up sees it, bent
/// by refraction: the low air's up to about 34 km, then less as the
/// sight line to the horizon runs through the air for a smaller share
/// of its length (`2 * sqrt(AIR_M / height)`).
pub(super) fn earth_r(height: f32) -> f32 {
    let share = (2.0 * (AIR_M / height.max(1.0)).sqrt()).min(1.0);
    geo::EARTH_MEAN_RADIUS_M / (1.0 - REFRACTION * share)
}

/// How the ground drops with the earth's curve, more and more away from
/// the camera's foot, `back` metres behind the map center on the turned
/// ground, the earth `r` metres round as the eye sees it; all of it
/// raised by `base` metres.
#[derive(Clone, Copy, PartialEq)]
pub(super) struct Bend {
    pub(super) back: f32,
    pub(super) r: f32,
    pub(super) base: f32,
}

impl Bend {
    /// Metres the ground at a turned point lies below a flat earth.
    pub(super) fn drop(&self, x: f32, y: f32) -> f32 {
        (x * x + (y + self.back) * (y + self.back)) / (2.0 * self.r) - self.base
    }
}

/// Far terrain on screen: where it starts and the horizon, as inverse
/// depths.
#[derive(Clone, Copy, PartialEq)]
pub(super) struct Far {
    pub(super) seam: f32,
    pub(super) horizon: f32,
}

impl Far {
    /// Share of braille cells that keep their dots at inverse depth `g`,
    /// fading toward the horizon; `None` on near ground.
    pub(super) fn dots(&self, g: f32) -> Option<f32> {
        if g >= self.seam {
            return None;
        }
        let t =
            ((1.0 / g - 1.0 / self.seam) / (1.0 / self.horizon - 1.0 / self.seam)).clamp(0.0, 1.0);
        Some(FAR_DOTS.0 + (FAR_DOTS.1 - FAR_DOTS.0) * t)
    }

    /// Whether far terrain at inverse depth `g` may get an outline.
    pub(super) fn outlined(&self, g: f32) -> bool {
        g * FAR_OUTLINE > self.horizon
    }
}

/// How far the sea's horizon lies from an eye `height` metres above
/// it, in metres, on an earth `r` metres round.
pub(super) fn horizon(height: f32, r: f32) -> f32 {
    (2.0 * r * height.max(0.0)).sqrt()
}

/// Degrees the horizon lies under the level of an eye `height` metres
/// over the sea, the ground drawn out to `reach` metres on an earth `r`
/// metres round.
pub(super) fn dip(height: f32, reach: f32, r: f32) -> f64 {
    f64::from(height / reach + reach / (2.0 * r))
        .atan()
        .to_degrees()
}

/// Distance fog: nothing up to `start` metres of depth, thickest at
/// `end`, the horizon. It thickens with inverse depth, as the screen
/// shows depth: fast past the start, slowly toward the horizon.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Fog {
    pub(super) start: f32,
    pub(super) end: f32,
}

impl Fog {
    /// How thick the fog is at `depth` metres, 0 to 1.
    pub(super) fn at(&self, depth: f32) -> f32 {
        let end = self.end.max(self.start + 1.0);
        ((1.0 / self.start - 1.0 / depth) / (1.0 / self.start - 1.0 / end)).clamp(0.0, 1.0)
    }

    /// Share of braille cells that keep their dots under fog `t`.
    pub(super) fn keep(t: f32) -> f32 {
        FOG_DOTS.0 + (FOG_DOTS.1 - FOG_DOTS.0) * t
    }

    /// How far toward the sky's color fog `t` turns a color.
    pub(super) fn tint(t: f32) -> f32 {
        t * FOG_TINT
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refraction_lifts_the_low_horizon_and_fades_from_high_up() {
        let low = geo::EARTH_MEAN_RADIUS_M / (1.0 - REFRACTION);
        assert_eq!(earth_r(1000.0), low);
        assert_eq!(earth_r(30_000.0), low);
        assert!(
            earth_r(400_000.0) < geo::EARTH_MEAN_RADIUS_M * 1.05,
            "{}",
            earth_r(400_000.0)
        );
        // The true dip of a horizon on a round earth without air.
        let truth = |h: f32| {
            (geo::EARTH_MEAN_RADIUS_M / (geo::EARTH_MEAN_RADIUS_M + h))
                .acos()
                .to_degrees()
        };
        for (h, slack) in [
            (1000.0, 0.1),
            (15_000.0, 0.3),
            (100_000.0, 0.5),
            (400_000.0, 0.7),
        ] {
            let r = earth_r(h);
            let d = dip(h, horizon(h, r), r) as f32;
            assert!(
                d < truth(h) && truth(h) - d < slack,
                "{h} m: {d} against {}",
                truth(h)
            );
        }
    }

    #[test]
    fn the_ground_drops_with_the_earths_curve_from_the_foot() {
        let b = Bend {
            back: 1000.0,
            r: earth_r(1000.0),
            base: 0.0,
        };
        assert_eq!(b.drop(0.0, -1000.0), 0.0);
        // 100 km ahead of the foot: about 0.68 km down.
        let d = b.drop(0.0, 99_000.0);
        assert!((600.0..700.0).contains(&d), "{d}");
        assert_eq!(b.drop(30_000.0, -1000.0), b.drop(0.0, 29_000.0));
    }

    #[test]
    fn far_dots_fade_toward_the_horizon() {
        let f = Far {
            seam: 1.0 / 10_000.0,
            horizon: 1.0 / 150_000.0,
        };
        assert_eq!(f.dots(1.0 / 5_000.0), None, "near ground keeps its own");
        let at = |m: f32| f.dots(1.0 / m).expect("far");
        assert!((at(10_001.0) - FAR_DOTS.0).abs() < 1e-3);
        assert!(at(50_000.0) > at(100_000.0));
        assert!((at(150_000.0) - FAR_DOTS.1).abs() < 1e-3);
        assert!(f.outlined(1.0 / 100_000.0));
        assert!(!f.outlined(1.0 / 140_000.0), "no outline at the cut edge");
    }

    #[test]
    fn the_horizon_lies_farther_the_higher_the_eye() {
        // About 3.57 km times the root of the height in metres, a bit
        // more with refraction.
        for (h, km) in [(2.0, 5.4), (100.0, 38.3), (600.0, 93.7), (3776.0, 235.0)] {
            let d = horizon(h, earth_r(h)) / 1000.0;
            assert!((d - km).abs() < km * 0.01, "{h} m: {d} km");
            assert!(d > 3.57 * h.sqrt() * 1.05, "{h} m: refraction");
        }
        assert_eq!(horizon(0.0, earth_r(0.0)), 0.0);
        assert_eq!(horizon(-50.0, earth_r(-50.0)), 0.0, "under the sea: none");
    }

    #[test]
    fn fog_thickens_with_inverse_depth_up_to_the_horizon() {
        let f = Fog {
            start: 5_000.0,
            end: 80_000.0,
        };
        assert_eq!(f.at(1_000.0), 0.0);
        assert_eq!(f.at(5_000.0), 0.0);
        assert!((f.at(80_000.0) - 1.0).abs() < 1e-6);
        assert_eq!(f.at(200_000.0), 1.0);
        // Halfway in inverse depth, near the start in metres.
        let mid = 2.0 / (1.0 / 5_000.0 + 1.0 / 80_000.0);
        assert!((f.at(mid) - 0.5).abs() < 1e-3, "{}", f.at(mid));
        let mut last = 0.0;
        for d in (5_000..100_000).step_by(1_000) {
            let t = f.at(d as f32);
            assert!(t >= last, "{d}");
            last = t;
        }
        assert_eq!(Fog::keep(0.0), FOG_DOTS.0);
        assert_eq!(Fog::keep(1.0), FOG_DOTS.1);
        assert!(
            Fog::tint(1.0) < 1.0,
            "the far ground keeps a trace of its color"
        );
        // A horizon nearer than the start: fog all at once, no NaN.
        let f = Fog {
            start: 5_000.0,
            end: 3_000.0,
        };
        assert!(f.at(6_000.0).is_finite());
    }
}
