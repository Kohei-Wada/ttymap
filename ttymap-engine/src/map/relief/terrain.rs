//! Slope and openness on a height grid (NaN = no data).
//!
//! The red relief value of a pixel is its slope and its
//! (above − below) / 2 openness, after Chiba et al. Openness looks
//! `radius` metres out along the eight compass directions; a
//! direction with no valid sample counts as level.

pub struct Grid {
    pub w: usize,
    pub h: usize,
    pub z: Vec<f32>,
}

impl Grid {
    fn at(&self, x: usize, y: usize) -> f32 {
        self.z[y * self.w + x]
    }
}

const DIRS: [(isize, isize); 8] = [
    (0, 1),
    (1, 1),
    (1, 0),
    (1, -1),
    (0, -1),
    (-1, -1),
    (-1, 0),
    (-1, 1),
];

/// Slope in degrees at (`x`, `y`) with pixel size `res` metres,
/// central differences where both neighbours are valid, one-sided
/// otherwise.
pub fn slope(g: &Grid, x: usize, y: usize, res: f32) -> f32 {
    let c = g.at(x, y);
    let diff = |a: Option<f32>, b: Option<f32>| match (
        a.filter(|v| !v.is_nan()),
        b.filter(|v| !v.is_nan()),
    ) {
        (Some(a), Some(b)) => (b - a) / (2.0 * res),
        (Some(a), None) => (c - a) / res,
        (None, Some(b)) => (b - c) / res,
        (None, None) => 0.0,
    };
    let left = x.checked_sub(1).map(|x| g.at(x, y));
    let right = (x + 1 < g.w).then(|| g.at(x + 1, y));
    let up = y.checked_sub(1).map(|y| g.at(x, y));
    let down = (y + 1 < g.h).then(|| g.at(x, y + 1));
    let gx = diff(left, right);
    let gy = diff(up, down);
    gx.hypot(gy).atan().to_degrees()
}

/// Openness sampler for one pixel size and radius: per direction,
/// the reciprocal distance of each step out to `radius`.
pub struct Openness {
    dirs: Vec<((isize, isize), Vec<f32>)>,
}

impl Openness {
    pub fn new(res: f32, radius: f32) -> Self {
        let dirs = DIRS
            .iter()
            .map(|&(dy, dx)| {
                let step = res * ((dx * dx + dy * dy) as f32).sqrt();
                let n = ((radius / step) as usize).max(1);
                ((dy, dx), (1..=n).map(|k| 1.0 / (k as f32 * step)).collect())
            })
            .collect();
        Self { dirs }
    }

    /// (above − below) / 2 openness in degrees at (`x`, `y`): positive
    /// on ridges and edges, negative in valleys and cuts, 0 on a plane.
    pub fn at(&self, g: &Grid, x: usize, y: usize) -> f32 {
        let c = g.at(x, y);
        let mut sum = 0.0;
        for ((dy, dx), inv) in &self.dirs {
            let mut up = f32::NEG_INFINITY;
            let mut down = f32::NEG_INFINITY;
            for (k, inv) in inv.iter().enumerate() {
                let k = k as isize + 1;
                let (sx, sy) = (x as isize + dx * k, y as isize + dy * k);
                if sx < 0 || sy < 0 || sx as usize >= g.w || sy as usize >= g.h {
                    break;
                }
                let v = g.at(sx as usize, sy as usize);
                if v.is_nan() {
                    continue;
                }
                let t = (v - c) * inv;
                up = up.max(t);
                down = down.max(-t);
            }
            if up.is_finite() {
                // above = 90° − atan(up), below = 90° − atan(down)
                sum += atan(down) - atan(up);
            }
        }
        sum.to_degrees() / 16.0
    }
}

/// atan within 0.004 rad (0.22°), several times cheaper than `f32::atan`;
/// openness sums sixteen of them per pixel.
fn atan(x: f32) -> f32 {
    use std::f32::consts::FRAC_PI_2 as HALF_PI;
    use std::f32::consts::FRAC_PI_4 as QUARTER_PI;
    let a = x.abs();
    let r = if a <= 1.0 {
        a * (QUARTER_PI + 0.273 * (1.0 - a))
    } else {
        let b = 1.0 / a;
        HALF_PI - b * (QUARTER_PI + 0.273 * (1.0 - b))
    };
    r.copysign(x)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn grid(w: usize, h: usize, f: impl Fn(f32, f32) -> f32) -> Grid {
        let z = (0..h)
            .flat_map(|y| (0..w).map(move |x| (x, y)))
            .map(|(x, y)| f(x as f32, y as f32))
            .collect();
        Grid { w, h, z }
    }

    #[test]
    fn plane_slope_matches_its_gradient_and_has_no_openness() {
        // 1 m rise per 1 m east: 45°.
        let g = grid(21, 21, |x, _| x);
        assert!((slope(&g, 10, 10, 1.0) - 45.0).abs() < 1e-3);
        assert!(Openness::new(1.0, 5.0).at(&g, 10, 10).abs() < 1e-3);
        // Same grid at 2 m pixels: half the gradient.
        assert!((slope(&g, 10, 10, 2.0) - 0.5f32.atan().to_degrees()).abs() < 1e-3);
    }

    #[test]
    fn ridge_is_positive_valley_negative() {
        let ridge = grid(21, 21, |x, _| -(x - 10.0).abs());
        let valley = grid(21, 21, |x, _| (x - 10.0).abs());
        let r = Openness::new(1.0, 5.0).at(&ridge, 10, 10);
        let v = Openness::new(1.0, 5.0).at(&valley, 10, 10);
        assert!(r > 10.0, "ridge {r}");
        assert!((r + v).abs() < 1e-3, "symmetric: {r} vs {v}");
    }

    #[test]
    fn terrace_edge_shows_on_the_rim_only() {
        // A 3 m step at x = 10: flat both sides.
        let g = grid(31, 11, |x, _| if x < 10.0 { 3.0 } else { 0.0 });
        let rim = Openness::new(1.0, 5.0).at(&g, 9, 5);
        let foot = Openness::new(1.0, 5.0).at(&g, 10, 5);
        let far = Openness::new(1.0, 5.0).at(&g, 25, 5);
        assert!(rim > 5.0 && foot < -5.0, "rim {rim} foot {foot}");
        assert!(far.abs() < 1e-3);
        assert!(slope(&g, 9, 5, 1.0) > 50.0);
        assert!(slope(&g, 25, 5, 1.0) < 1e-3);
    }

    #[test]
    fn fast_atan_is_close() {
        for i in -400..=400 {
            let x = i as f32 / 20.0;
            assert!((atan(x) - x.atan()).abs() < 0.005, "{x}");
        }
    }

    #[test]
    fn no_data_neighbours_are_skipped() {
        let mut g = grid(11, 11, |_, _| 5.0);
        g.z[5 * 11 + 6] = f32::NAN;
        assert_eq!(slope(&g, 5, 5, 1.0), 0.0);
        assert_eq!(Openness::new(1.0, 3.0).at(&g, 5, 5), 0.0);
        let all_nan = Grid {
            w: 3,
            h: 3,
            z: vec![f32::NAN; 9],
        };
        assert_eq!(Openness::new(1.0, 3.0).at(&all_nan, 1, 1), 0.0);
    }
}
