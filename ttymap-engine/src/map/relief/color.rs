//! Red relief colors in xterm-256.
//!
//! A red relief pixel is a point in a two-parameter family: `sat`
//! (slope, 0..1) reddens it and `light` (openness, 0.15..1) darkens
//! it. [`Lut`] maps (sat, light, Bayer-4 rank) to the xterm index
//! that is CIELAB-nearest to the dithered target color, among the
//! 240 non-system colors (16..=255). The dither offsets and the
//! color formula follow the prototype in the red relief note.

use std::sync::OnceLock;

/// Quantisation steps of `sat` and `light` in the table.
const N: usize = 64;
/// Lightness floor: fully closed terrain is 15 % bright, not black.
pub const LIGHT_MIN: f32 = 0.15;
/// Amplitude of the Bayer offset added to the target before lookup.
const DITHER: f32 = 0.16;

/// 4×4 Bayer matrix: the rank of each pixel of a 4×4 block.
pub const BAYER4: [[u8; 4]; 4] = [[0, 8, 2, 10], [12, 4, 14, 6], [3, 11, 1, 9], [15, 7, 13, 5]];

/// sRGB (0..1) of an xterm-256 color.
pub fn xterm_rgb(idx: u8) -> [f32; 3] {
    const SYSTEM: [[u8; 3]; 16] = [
        [0, 0, 0],
        [128, 0, 0],
        [0, 128, 0],
        [128, 128, 0],
        [0, 0, 128],
        [128, 0, 128],
        [0, 128, 128],
        [192, 192, 192],
        [128, 128, 128],
        [255, 0, 0],
        [0, 255, 0],
        [255, 255, 0],
        [0, 0, 255],
        [255, 0, 255],
        [0, 255, 255],
        [255, 255, 255],
    ];
    const LEVELS: [u8; 6] = [0, 95, 135, 175, 215, 255];
    let rgb = match idx {
        0..=15 => SYSTEM[idx as usize],
        16..=231 => {
            let i = (idx - 16) as usize;
            [LEVELS[i / 36], LEVELS[i / 6 % 6], LEVELS[i % 6]]
        }
        _ => {
            let v = 8 + 10 * (idx - 232);
            [v, v, v]
        }
    };
    rgb.map(|c| c as f32 / 255.0)
}

/// Relative luminance (0..1) of an xterm color.
pub fn luminance(idx: u8) -> f32 {
    let [r, g, b] = xterm_rgb(idx).map(linear);
    0.2126 * r + 0.7152 * g + 0.0722 * b
}

fn linear(c: f32) -> f32 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

fn lab(rgb: [f32; 3]) -> [f32; 3] {
    let [r, g, b] = rgb.map(linear);
    let x = (0.4124 * r + 0.3576 * g + 0.1805 * b) / 0.95047;
    let y = 0.2126 * r + 0.7152 * g + 0.0722 * b;
    let z = (0.0193 * r + 0.1192 * g + 0.9505 * b) / 1.08883;
    let f = |t: f32| {
        const D: f32 = 6.0 / 29.0;
        if t > D * D * D {
            t.cbrt()
        } else {
            t / (3.0 * D * D) + 4.0 / 29.0
        }
    };
    let (fx, fy, fz) = (f(x), f(y), f(z));
    [116.0 * fy - 16.0, 500.0 * (fx - fy), 200.0 * (fy - fz)]
}

/// The red relief color (sRGB, 0..1) for slope `sat` and openness
/// `light`: white on flats, red on slopes, darker where closed in.
pub fn target(sat: f32, light: f32) -> [f32; 3] {
    let s = sat.clamp(0.0, 1.0);
    let l = light.clamp(0.0, 1.0);
    [1.0 - 0.15 * s, 1.0 - 0.95 * s, 1.0 - 0.95 * s].map(|c| (c * l).clamp(0.0, 1.0))
}

pub struct Lut {
    /// `[sat][light][rank]` → xterm index.
    table: Vec<u8>,
}

impl Lut {
    /// The shared table, built on first use (a few ms).
    pub fn get() -> &'static Lut {
        static LUT: OnceLock<Lut> = OnceLock::new();
        LUT.get_or_init(Lut::build)
    }

    fn build() -> Self {
        let palette: Vec<(u8, [f32; 3])> = (16..=255u8).map(|i| (i, lab(xterm_rgb(i)))).collect();
        let mut table = Vec::with_capacity(N * N * 16);
        for si in 0..N {
            for li in 0..N {
                let sat = si as f32 / (N - 1) as f32;
                let light = LIGHT_MIN + (1.0 - LIGHT_MIN) * li as f32 / (N - 1) as f32;
                let base = target(sat, light);
                for rank in 0..16 {
                    let off = (rank as f32 / 16.0 - 15.0 / 32.0) * DITHER;
                    let q = lab(base.map(|c| (c + off).clamp(0.0, 1.0)));
                    let nearest = palette
                        .iter()
                        .min_by(|a, b| dist2(a.1, q).total_cmp(&dist2(b.1, q)))
                        .map(|p| p.0)
                        .unwrap_or(16);
                    table.push(nearest);
                }
            }
        }
        Self { table }
    }

    /// The xterm index for one pixel. `rank` is the pixel's Bayer
    /// rank (0..16), taken from its world position so the pattern
    /// stays put while panning.
    pub fn index(&self, sat: f32, light: f32, rank: u8) -> u8 {
        let si = (sat.clamp(0.0, 1.0) * (N - 1) as f32).round() as usize;
        let l = ((light - LIGHT_MIN) / (1.0 - LIGHT_MIN)).clamp(0.0, 1.0);
        let li = (l * (N - 1) as f32).round() as usize;
        self.table[(si * N + li) * 16 + (rank as usize & 15)]
    }
}

fn dist2(a: [f32; 3], b: [f32; 3]) -> f32 {
    (a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)
}

/// Bayer rank of the world pixel (`x`, `y`).
pub fn bayer_rank(x: i64, y: i64) -> u8 {
    BAYER4[y.rem_euclid(4) as usize][x.rem_euclid(4) as usize]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xterm_cube_and_grey_ramp() {
        assert_eq!(xterm_rgb(16), [0.0, 0.0, 0.0]);
        assert_eq!(xterm_rgb(231), [1.0, 1.0, 1.0]);
        assert_eq!(xterm_rgb(196), [1.0, 0.0, 0.0]);
        assert_eq!(xterm_rgb(232), [8.0 / 255.0; 3]);
    }

    #[test]
    fn flats_are_white_and_steep_open_slopes_red() {
        let lut = Lut::get();
        // Flat, open: white or near-white grey at every rank.
        for rank in 0..16 {
            assert!(luminance(lut.index(0.0, 1.0, rank)) > 0.7);
        }
        // Steep and open: a red with little green or blue.
        let [r, g, b] = xterm_rgb(lut.index(1.0, 1.0, 8));
        assert!(r > 0.7 && g < 0.4 && b < 0.4, "{r} {g} {b}");
        // Closed in: dark.
        assert!(luminance(lut.index(0.0, LIGHT_MIN, 8)) < 0.1);
    }

    #[test]
    fn table_is_deterministic() {
        assert_eq!(Lut::build().table, Lut::get().table);
    }

    #[test]
    fn dither_mixes_neighbours_for_in_between_targets() {
        // Some target between palette entries must dither across ranks.
        let lut = Lut::get();
        let any_mixed = (0..N).any(|i| {
            let light = LIGHT_MIN + (1.0 - LIGHT_MIN) * i as f32 / (N - 1) as f32;
            let first = lut.index(0.3, light, 0);
            (1..16).any(|r| lut.index(0.3, light, r) != first)
        });
        assert!(any_mixed);
    }

    #[test]
    fn bayer_rank_follows_world_position() {
        assert_eq!(bayer_rank(0, 0), 0);
        assert_eq!(bayer_rank(4, 8), 0);
        assert_eq!(bayer_rank(-1, 0), 10);
        assert_eq!(bayer_rank(1, 1), 4);
    }
}
