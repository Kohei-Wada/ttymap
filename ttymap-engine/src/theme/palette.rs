//! Palette data — `ColorPalette` struct + `DARK` / `BRIGHT` consts.
//!
//! Values are [`Color`]s: xterm-256 indices, or 24-bit. No ratatui dependency,
//! so both the map renderer (via `styler::Styler`) and the UI layer
//! (via [`crate::theme::UiTheme`]) read from here.

use serde::{Deserialize, Serialize};

/// All colours used by a single theme.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ColorPalette {
    // background
    pub background: Color,
    // shared (used by both map renderer and UI chrome)
    pub accent: Color,
    pub accent_alt: Color,
    /// The focused border and the selected row.
    pub focus: Color,
    /// Windows mark text by weight and underline, not by the accents.
    pub quiet_text: bool,
    pub fg: Color,
    pub muted: Color,
    // natural
    pub water: Color,
    pub waterway: Color,
    pub waterway_deep: Color,
    pub landuse_park: Color,
    pub landuse_wood: Color,
    pub landuse_cemetery: Color,
    pub landuse_hospital: Color,
    pub landuse_school: Color,
    pub landuse_overlay: Color,
    // structures
    pub building: Color,
    /// Buildings over 90 m in the 3D view.
    pub building_tall: Color,
    // 3D terrain: slope dots by elevation, from the sea up to the snow
    // line at 3500 m, and the outline of big ridges.
    pub terrain_low: Color,
    pub terrain_mid: Color,
    pub terrain_high: Color,
    pub terrain_rock: Color,
    pub terrain_snow: Color,
    pub terrain_ridge: Color,
    /// The haze the 3D view's far ground fades into, and the sky just
    /// above its horizon.
    pub sky: Color,
    /// The 3D view's ground, behind all it draws.
    pub ground: Color,
    /// The 3D view's building faces, behind their dots.
    pub building_face: Color,
    /// The 3D view's building edges and dots.
    pub building_edge: Color,
    /// `ground`, `building_face`, `building_edge` and `sky` without
    /// 24-bit colors, picked by hand.
    pub xterm_3d: Xterm3d,
    /// The 3D view's sky at each time of day.
    pub sky_morning: SkyColors,
    pub sky_noon: SkyColors,
    pub sky_evening: SkyColors,
    pub sky_night: SkyColors,
    /// The sky without 24-bit colors, one xterm color picked by hand for
    /// each time of day: morning, noon, evening, night.
    pub sky_xterm: [Color; 4],
    pub aeroway: Color,
    /// Live aircraft.
    pub aircraft: Color,
    // roads
    pub road_motorway: Color,
    pub road_trunk_primary: Color,
    pub road_street: Color,
    pub road_path_pedestrian: Color,
    pub road_rail: Color,
    // tunnels
    pub tunnel_motorway: Color,
    pub tunnel_link: Color,
    // admin boundaries
    pub admin_level_2: Color,
    pub admin_level_3: Color,
    pub admin_level_4: Color,
    pub admin_disputed: Color,
    pub admin_maritime_2: Color,
    pub admin_maritime_3: Color,
    // labels
    pub place_city: Color,
    pub place_town: Color,
    pub place_village: Color,
    pub place_other: Color,
    pub marine_label: Color,
    pub water_label: Color,
    pub poi_label_1: Color,
    pub poi_label_2: Color,
    pub poi_label_3: Color,
    pub poi_label_4: Color,
    pub rail_station_label: Color,
    pub airport_label: Color,
    pub road_label: Color,
    pub housenum_label: Color,
}

/// A terminal color: an xterm-256 index, 0 being the terminal's own
/// color, or a 24-bit one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Color {
    Indexed(u8),
    Rgb([u8; 3]),
}

pub use Color::Indexed;

impl ColorPalette {
    /// The colors the 3D view draws with: its ground as the background,
    /// its building edges as `building`, its haze as `sky`, each picked by
    /// hand where the terminal has no 24-bit colors.
    pub(crate) fn in_3d(&self, truecolor: bool) -> ColorPalette {
        let x = if truecolor {
            Xterm3d {
                ground: self.ground,
                face: self.building_face,
                edge: self.building_edge,
                haze: self.sky,
            }
        } else {
            self.xterm_3d
        };
        ColorPalette {
            background: x.ground,
            ground: x.ground,
            building_face: x.face,
            building: x.edge,
            building_edge: x.edge,
            sky: x.haze,
            ..*self
        }
    }
}

impl Color {
    /// The terminal's own color; where a color is needed, none.
    pub const NONE: Color = Indexed(0);

    /// `"#rrggbb"` or `"#rgb"`.
    pub fn from_hex(color: &str) -> Option<Self> {
        let digits = color
            .strip_prefix('#')?
            .chars()
            .map(|c| c.to_digit(16).map(|d| d as u8))
            .collect::<Option<Vec<_>>>()?;
        let rgb = match digits[..] {
            [r, g, b] => [r * 17, g * 17, b * 17],
            [r1, r2, g1, g2, b1, b2] => [r1 * 16 + r2, g1 * 16 + g2, b1 * 16 + b2],
            _ => return None,
        };
        Some(Self::Rgb(rgb))
    }

    /// The xterm index, or for a 24-bit color the nearest of 16-255.
    pub fn indexed(self) -> u8 {
        match self {
            Self::Indexed(index) => index,
            Self::Rgb(rgb) => nearest(rgb.map(i32::from)),
        }
    }

    pub(crate) fn rgb(self) -> [i32; 3] {
        match self {
            Self::Indexed(index) => xterm_rgb(index),
            Self::Rgb(rgb) => rgb.map(i32::from),
        }
    }

    /// This color as text on `bg`, made lighter or darker in its own
    /// hue until it stands out from `bg` by WCAG's 4.5:1 and, when it
    /// is a gray, from the gray `muted` text beside it by 1.6:1. An
    /// xterm color stays one, a gray a gray, a hue within 20°.
    pub fn readable_on(self, bg: Color, muted: Color) -> Color {
        const ON_BG: f64 = 4.5;
        const FROM_MUTED: f64 = 1.6;
        let (bg_l, muted_l) = (luminance(bg.rgb()), luminance(muted.rgb()));
        let rgb = self.rgb();
        let gray = is_gray(rgb);
        let fits = |c: Color| {
            let l = luminance(c.rgb());
            ratio(l, bg_l) >= ON_BG && (!gray || ratio(l, muted_l) >= FROM_MUTED)
        };
        if fits(self) {
            return self;
        }
        let (h, s, l) = hsl(rgb);
        // Snapping to the nearest xterm color can drop the hue, so only
        // the xterm colors of the same kind and hue are candidates.
        let alike: Vec<u8> = (16..=255)
            .filter(|&i| {
                let near = xterm_rgb(i);
                is_gray(near) == gray && (gray || hue_apart(hsl(near).0, h) <= 20.0)
            })
            .collect();
        let step = if bg_l < 0.5 { 0.02 } else { -0.02 };
        let mut light = l;
        loop {
            light = (light + step).clamp(0.0, 1.0);
            let rgb = from_hsl(h, s, light);
            let c = match self {
                Self::Indexed(_) => Indexed(
                    *alike
                        .iter()
                        .min_by_key(|&&i| {
                            let near = xterm_rgb(i);
                            (0..3).map(|k| (rgb[k] - near[k]).pow(2)).sum::<i32>()
                        })
                        .unwrap_or(&nearest(rgb)),
                ),
                Self::Rgb(_) => Self::Rgb(rgb.map(|c| c as u8)),
            };
            if fits(c) || light <= 0.0 || light >= 1.0 {
                return c;
            }
        }
    }
}

fn is_gray(rgb: [i32; 3]) -> bool {
    rgb.iter().max().unwrap() - rgb.iter().min().unwrap() < 40
}

fn hue_apart(a: f64, b: f64) -> f64 {
    let d = (a - b).abs();
    d.min(360.0 - d)
}

/// WCAG relative luminance of an sRGB color.
fn luminance(rgb: [i32; 3]) -> f64 {
    let lin = |c: i32| {
        let c = f64::from(c) / 255.0;
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * lin(rgb[0]) + 0.7152 * lin(rgb[1]) + 0.0722 * lin(rgb[2])
}

/// WCAG contrast ratio of two luminances.
fn ratio(a: f64, b: f64) -> f64 {
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

fn hsl(rgb: [i32; 3]) -> (f64, f64, f64) {
    let [r, g, b] = rgb.map(|c| f64::from(c) / 255.0);
    let (max, min) = (r.max(g).max(b), r.min(g).min(b));
    let l = (max + min) / 2.0;
    let d = max - min;
    if d == 0.0 {
        return (0.0, 0.0, l);
    }
    let s = d / (1.0 - (2.0 * l - 1.0).abs());
    let h = if max == r {
        ((g - b) / d).rem_euclid(6.0)
    } else if max == g {
        (b - r) / d + 2.0
    } else {
        (r - g) / d + 4.0
    };
    (h * 60.0, s, l)
}

fn from_hsl(h: f64, s: f64, l: f64) -> [i32; 3] {
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let x = c * (1.0 - ((h / 60.0).rem_euclid(2.0) - 1.0).abs());
    let (r, g, b) = match (h / 60.0) as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let m = l - c / 2.0;
    [r, g, b].map(|v| ((v + m) * 255.0).round().clamp(0.0, 255.0) as i32)
}

/// `a` blended `t` of the way toward `b`: 24-bit if either is, else the
/// nearest xterm color.
pub(crate) fn mix(a: Color, b: Color, t: f32) -> Color {
    if t <= 0.0 {
        return a;
    }
    if t >= 1.0 {
        return b;
    }
    let (ra, rb) = (a.rgb(), b.rgb());
    let rgb = [0, 1, 2].map(|i| ra[i] + ((rb[i] - ra[i]) as f32 * t).round() as i32);
    match (a, b) {
        (Indexed(_), Indexed(_)) => Indexed(nearest(rgb)),
        _ => Color::Rgb(rgb.map(|c| c as u8)),
    }
}

/// How far apart `a` and `b` are in lightness, 0 to 1.
pub(crate) fn contrast(a: Color, b: Color) -> f32 {
    let light = |c: Color| c.rgb().iter().sum::<i32>();
    (light(a) - light(b)).abs() as f32 / 765.0
}

/// The nearest of xterm colors 16-255 to `rgb`.
fn nearest(rgb: [i32; 3]) -> u8 {
    (16..=255)
        .min_by_key(|&index| {
            let near = xterm_rgb(index);
            (0..3).map(|i| (rgb[i] - near[i]).pow(2)).sum::<i32>()
        })
        .expect("nonempty")
}

/// The color of `index`: xterm's default 16 colors, the 6x6x6 cube,
/// then the grays.
pub fn xterm_rgb(index: u8) -> [i32; 3] {
    const CUBE_LEVELS: [i32; 6] = [0, 95, 135, 175, 215, 255];
    #[rustfmt::skip]
    const SYSTEM: [[i32; 3]; 16] = [
        [0, 0, 0], [205, 0, 0], [0, 205, 0], [205, 205, 0],
        [0, 0, 238], [205, 0, 205], [0, 205, 205], [229, 229, 229],
        [127, 127, 127], [255, 0, 0], [0, 255, 0], [255, 255, 0],
        [92, 92, 255], [255, 0, 255], [0, 255, 255], [255, 255, 255],
    ];
    match index {
        ..16 => SYSTEM[usize::from(index)],
        232.. => [8 + 10 * i32::from(index - 232); 3],
        _ => {
            let i = usize::from(index - 16);
            [i / 36, i / 6 % 6, i % 6].map(|level| CUBE_LEVELS[level])
        }
    }
}

// The sky, in 24 bits so it can shade smoothly.
const SKY_MORNING: SkyColors = SkyColors {
    high: Color::Rgb([0x1c, 0x3a, 0x66]),
    low: Color::Rgb([0x4a, 0x73, 0x98]),
    glow: Color::Rgb([0x58, 0x78, 0x9a]),
    horizon: Color::Rgb([0xa2, 0x73, 0x57]),
};
const SKY_NOON: SkyColors = SkyColors {
    high: Color::Rgb([0x14, 0x3a, 0x72]),
    low: Color::Rgb([0x3a, 0x74, 0xa8]),
    glow: Color::Rgb([0x3a, 0x74, 0xa8]),
    horizon: Color::Rgb([0x3a, 0x74, 0xa8]),
};
const SKY_EVENING: SkyColors = SkyColors {
    high: Color::Rgb([0x09, 0x19, 0x3c]),
    low: Color::Rgb([0x14, 0x2f, 0x59]),
    glow: Color::Rgb([0x5a, 0x3a, 0x6a]),
    horizon: Color::Rgb([0xc5, 0x66, 0x31]),
};
const SKY_NIGHT: SkyColors = SkyColors {
    high: Color::Rgb([0x07, 0x0f, 0x1c]),
    low: Color::Rgb([0x17, 0x32, 0x4e]),
    glow: Color::Rgb([0x18, 0x2a, 0x42]),
    horizon: Color::Rgb([0x5a, 0x4a, 0x44]),
};

// The bright style's sky, pale as on a paper map, so its dark lines
// stand out on it.
const LIGHT_SKY_MORNING: SkyColors = SkyColors {
    high: Color::Rgb([0xb4, 0xd0, 0xec]),
    low: Color::Rgb([0xdc, 0xe8, 0xf2]),
    glow: Color::Rgb([0xf2, 0xe8, 0xd6]),
    horizon: Color::Rgb([0xf6, 0xdc, 0xb4]),
};
const LIGHT_SKY_NOON: SkyColors = SkyColors {
    high: Color::Rgb([0x9c, 0xc4, 0xec]),
    low: Color::Rgb([0xd4, 0xe8, 0xf8]),
    glow: Color::Rgb([0xd4, 0xe8, 0xf8]),
    horizon: Color::Rgb([0xd4, 0xe8, 0xf8]),
};
const LIGHT_SKY_EVENING: SkyColors = SkyColors {
    high: Color::Rgb([0xc8, 0xbc, 0xe0]),
    low: Color::Rgb([0xe6, 0xcf, 0xe0]),
    glow: Color::Rgb([0xf6, 0xd0, 0xbc]),
    horizon: Color::Rgb([0xf8, 0xc4, 0x9c]),
};
const LIGHT_SKY_NIGHT: SkyColors = SkyColors {
    high: Color::Rgb([0x9c, 0xa9, 0xc2]),
    low: Color::Rgb([0xb6, 0xc0, 0xd2]),
    glow: Color::Rgb([0xbe, 0xc6, 0xd4]),
    horizon: Color::Rgb([0xc8, 0xc8, 0xd2]),
};

/// The 3D view's colors without 24-bit colors.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Xterm3d {
    pub ground: Color,
    pub face: Color,
    pub edge: Color,
    pub haze: Color,
}

/// One time of day's sky, from the top of the screen down to the
/// horizon.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SkyColors {
    /// High up.
    pub high: Color,
    /// Near the horizon.
    pub low: Color,
    /// Over the horizon, fading up and down.
    pub glow: Color,
    /// The band right on the horizon.
    pub horizon: Color,
}

pub const DARK: ColorPalette = ColorPalette {
    background: NAVY,
    accent: Indexed(226),    // Yellow (#ff0)
    accent_alt: Indexed(14), // Cyan
    focus: Indexed(81),      // light blue (#5fd7ff)
    quiet_text: true,
    fg: Indexed(231),               // White
    muted: Indexed(244),            // #808080
    water: Indexed(69),             // #5f87ff
    waterway: Indexed(153),         // #a0c8f0
    waterway_deep: Indexed(153),    // same as waterway in dark
    landuse_park: Indexed(107),     // #7b5
    landuse_wood: Indexed(71),      // #6a4
    landuse_cemetery: Indexed(254), // #e0e4dd
    landuse_hospital: Indexed(175), // #d9b
    landuse_school: Indexed(255),   // #f0e8f8
    landuse_overlay: Indexed(188),  // #d8e8c8
    building: Indexed(103),         // #99b
    building_tall: Indexed(67),     // #5f87af
    terrain_low: Indexed(65),       // #5f875f
    terrain_mid: Indexed(137),      // #af875f
    terrain_high: Indexed(95),      // #875f5f
    terrain_rock: Indexed(145),     // #afafaf
    terrain_snow: Indexed(231),     // #fff
    terrain_ridge: Indexed(250),    // #bcbcbc
    sky: Indexed(60),               // #5f5f87
    // Navy ground and lighter faces with pale edges, so buildings read
    // as volumes.
    ground: NAVY,
    building_face: Color::Rgb([0x1f, 0x25, 0x40]),
    building_edge: LAVENDER,
    xterm_3d: Xterm3d {
        ground: Indexed(234),
        face: Indexed(236),
        edge: Indexed(146),
        haze: Indexed(60),
    },
    sky_morning: SKY_MORNING, // high #1c3a66
    sky_noon: SKY_NOON,       // high #143a72
    sky_evening: SKY_EVENING, // high #09193c
    sky_night: SKY_NIGHT,     // high #070f1c
    sky_xterm: [Indexed(24), Indexed(25), Indexed(60), Indexed(17)],
    aeroway: Indexed(255),              // #f0ede9
    aircraft: Indexed(213),             // #ff87ff
    road_motorway: Indexed(222),        // #fc8
    road_trunk_primary: Indexed(229),   // #fea
    road_street: Indexed(231),          // #fff
    road_path_pedestrian: Indexed(181), // #cba
    road_rail: Indexed(250),            // #bbb
    tunnel_motorway: Indexed(223),      // #ffdaa6
    tunnel_link: Indexed(230),          // #fff4c6
    admin_level_2: Indexed(231),        // #fff
    admin_level_3: Indexed(146),        // #aac
    admin_level_4: Indexed(146),        // same as level_3 in dark
    admin_disputed: Indexed(231),       // #fff
    admin_maritime_2: Indexed(111),     // #9bf
    admin_maritime_3: Indexed(111),     // #8af
    place_city: Indexed(196),           // #f00
    place_town: Indexed(167),           // #d33
    place_village: Indexed(167),        // #c33
    place_other: Indexed(131),          // #b33
    marine_label: Indexed(110),         // #74aee9
    water_label: Indexed(110),          // #74aee9
    poi_label_1: Indexed(226),          // #ff0
    poi_label_2: Indexed(226),          // #ee0
    poi_label_3: Indexed(184),          // #cc0
    poi_label_4: Indexed(142),          // #aa0
    rail_station_label: Indexed(243),   // #767676
    airport_label: Indexed(243),        // #767676
    road_label: Indexed(95),            // #765
    housenum_label: Indexed(103),       // #88a
};

const NAVY: Color = Color::Rgb([0x15, 0x1a, 0x2c]);
const LAVENDER: Color = Color::Rgb([0xb8, 0xbc, 0xe0]);

/// Bright theme — white background, dark foreground colors.
pub const BRIGHT: ColorPalette = ColorPalette {
    background: Indexed(231), // white
    accent: Indexed(25),      // dark blue (#005faf)
    accent_alt: Indexed(160), // dark red (#d70000) — pops against accent blue
    focus: Indexed(25),       // same as accent
    quiet_text: false,
    fg: Indexed(16),                // black
    muted: Indexed(245),            // mid gray
    water: Indexed(69),             // #5f87ff (same as dark)
    waterway: Indexed(74),          // steel blue (#5fafd7)
    waterway_deep: Indexed(25),     // dark blue (#005faf)
    landuse_park: Indexed(71),      // green (#5faf5f)
    landuse_wood: Indexed(28),      // dark green (#008700)
    landuse_cemetery: Indexed(249), // light gray (#b2b2b2)
    landuse_hospital: Indexed(217), // light pink (#ffafaf)
    landuse_school: Indexed(183),   // light lavender (#d7afff)
    landuse_overlay: Indexed(151),  // sage (#afd7af)
    building: Indexed(249),         // light gray (#b2b2b2)
    building_tall: Indexed(25),     // dark blue (#005faf)
    terrain_low: Indexed(65),       // #5f875f
    terrain_mid: Indexed(94),       // #875f00
    terrain_high: Indexed(95),      // #875f5f
    terrain_rock: Indexed(102),     // #878787
    terrain_snow: Indexed(67),      // #5f87af
    terrain_ridge: Indexed(242),    // #6c6c6c
    sky: Color::Rgb([0x98, 0xa4, 0xb4]),
    // Cream ground and faces, as on a paper map, so buildings stand as
    // masses.
    ground: Color::Rgb([0xfa, 0xf6, 0xec]),
    building_face: Color::Rgb([0xeb, 0xe4, 0xd4]),
    building_edge: Indexed(245), // #8a8a8a
    xterm_3d: Xterm3d {
        ground: Indexed(231),
        face: Indexed(254),
        edge: Indexed(245),
        haze: Indexed(103),
    },
    sky_morning: LIGHT_SKY_MORNING, // high #b4d0ec
    sky_noon: LIGHT_SKY_NOON,       // high #9cc4ec
    sky_evening: LIGHT_SKY_EVENING, // high #c8bce0
    sky_night: LIGHT_SKY_NIGHT,     // high #9ca9c2
    sky_xterm: [Indexed(195), Indexed(153), Indexed(224), Indexed(146)],
    aeroway: Indexed(250),              // silver (#bcbcbc)
    aircraft: Indexed(127),             // #af00af
    road_motorway: Indexed(166),        // dark orange (#d75f00)
    road_trunk_primary: Indexed(166), // dark orange — matches motorway in bright (was 130 brown, never visible)
    road_street: Indexed(245),        // mid gray (#8a8a8a)
    road_path_pedestrian: Indexed(138), // rosy brown (#af8787)
    road_rail: Indexed(240),          // dark gray (#585858)
    tunnel_motorway: Indexed(166),    // dark orange — uniform with road in bright
    tunnel_link: Indexed(166),        // dark orange — uniform with road in bright
    admin_level_2: Indexed(238),      // dark gray (#444444)
    admin_level_3: Indexed(243),      // mid gray (#767676)
    admin_level_4: Indexed(247),      // light gray (#9e9e9e)
    admin_disputed: Indexed(243),     // mid gray, dashed feel
    admin_maritime_2: Indexed(67),    // slate blue (#5f87af)
    admin_maritime_3: Indexed(103),   // dull blue (#8787af)
    place_city: Indexed(160),         // dark red (#d70000)
    place_town: Indexed(130),         // brown (#af5f00)
    place_village: Indexed(95),       // mauve (#875f5f)
    place_other: Indexed(242),        // gray (#6c6c6c)
    marine_label: Indexed(67),        // slate blue (#5f87af)
    water_label: Indexed(67),         // slate blue
    poi_label_1: Indexed(130),        // brown (#af5f00)
    poi_label_2: Indexed(137),        // tan (#af875f)
    poi_label_3: Indexed(101),        // olive (#87875f)
    poi_label_4: Indexed(243),        // gray (#767676)
    rail_station_label: Indexed(90),  // plum (#870087... actually #8700d7 area)
    airport_label: Indexed(25),       // dark blue (#005faf)
    road_label: Indexed(242),         // gray (#6c6c6c)
    housenum_label: Indexed(247),     // light gray (#9e9e9e)
};

#[cfg(test)]
mod tests {
    use super::*;

    fn c(hex: &str) -> Color {
        Indexed(nearest_hex(hex).unwrap())
    }

    fn nearest_hex(hex: &str) -> Option<u8> {
        Color::from_hex(hex).map(Color::indexed)
    }

    fn mix(a: u8, b: u8, t: f32) -> u8 {
        match super::mix(Indexed(a), Indexed(b), t) {
            Indexed(index) => index,
            rgb => panic!("{rgb:?}"),
        }
    }

    fn contrast(a: u8, b: u8) -> f32 {
        super::contrast(Indexed(a), Indexed(b))
    }

    #[test]
    fn the_3d_view_without_24_bit_colors_takes_the_picks_by_hand() {
        for p in [DARK, BRIGHT] {
            let x = p.in_3d(false);
            let used = [x.background, x.ground, x.building_face, x.building, x.sky];
            assert!(used.iter().all(|c| matches!(c, Indexed(_))), "{used:?}");
        }
        for p in [DARK, BRIGHT] {
            let x = p.in_3d(true);
            assert_eq!(
                [x.background, x.building_face, x.building],
                [p.ground, p.building_face, p.building_edge]
            );
        }
        // The flat map's buildings stay as they were.
        assert_eq!(
            [DARK.building, BRIGHT.building],
            [Indexed(103), Indexed(249)]
        );
    }

    #[test]
    fn hex_becomes_the_nearest_xterm_color() {
        for (hex, index) in [
            ("#ff0000", 196),
            ("#f00", 196),
            ("#FFFFFF", 231),
            ("#000", 16),
            ("#808080", 244),
            ("#90daee", 117),
            ("#abc", 146),
            ("#0d0d0e", 233),
            ("#eeeeee", 255),
        ] {
            assert_eq!(nearest_hex(hex), Some(index), "{hex}");
        }
    }

    #[test]
    fn every_fixed_xterm_color_is_nearest_to_itself() {
        for index in 16..=255u8 {
            let [r, g, b] = xterm_rgb(index);
            let found = nearest_hex(&format!("#{r:02x}{g:02x}{b:02x}")).unwrap();
            assert_eq!(xterm_rgb(found), [r, g, b], "{index}");
        }
    }

    #[test]
    fn mixing_nothing_keeps_the_color() {
        for index in [0, 9, 16, 67, 103, 196, 231, 232, 244, 255] {
            assert_eq!(mix(index, 231, 0.0), index, "{index}");
            assert_eq!(mix(16, index, 1.0), index, "{index}");
        }
        for index in [16, 67, 103, 231, 244] {
            assert_eq!(mix(index, 16, 0.01), index, "{index}");
        }
    }

    #[test]
    fn black_and_white_mix_to_gray() {
        assert_eq!(mix(16, 231, 0.5), 244);
        assert_eq!(mix(231, 16, 0.5), 244);
        assert_eq!(mix(16, 231, 0.25), 238);
    }

    #[test]
    fn contrast_runs_from_black_to_white() {
        assert_eq!(contrast(16, 231), 1.0);
        assert_eq!(contrast(231, 16), 1.0);
        assert_eq!(contrast(67, 67), 0.0);
        assert!((contrast(244, 16) - 0.5).abs() < 0.01);
    }

    #[test]
    fn system_colors_mix_too() {
        assert_eq!(mix(0, 15, 0.5), 244);
        assert_eq!(mix(9, 16, 0.5), 88);
    }

    #[test]
    fn hex_is_24_bit() {
        assert_eq!(
            Color::from_hex("#90daee"),
            Some(Color::Rgb([0x90, 0xda, 0xee]))
        );
        assert_eq!(
            Color::from_hex("#aBc"),
            Some(Color::Rgb([0xaa, 0xbb, 0xcc]))
        );
        assert_eq!(Color::from_hex("#90daee").map(Color::indexed), Some(117));
        assert_eq!(Indexed(5).indexed(), 5);
    }

    #[test]
    fn mixing_a_24_bit_color_stays_24_bit() {
        let (black, white) = (Color::Rgb([0, 0, 0]), Color::Rgb([255, 255, 255]));
        assert_eq!(super::mix(black, white, 0.5), Color::Rgb([128, 128, 128]));
        assert_eq!(
            super::mix(Indexed(16), white, 0.25),
            Color::Rgb([64, 64, 64])
        );
        assert_eq!(
            super::mix(black, Indexed(231), 0.75),
            Color::Rgb([191, 191, 191])
        );
        assert_eq!(super::mix(black, Indexed(231), 0.0), black);
        assert_eq!(super::contrast(black, Indexed(231)), 1.0);
    }

    #[test]
    fn malformed_hex_is_refused() {
        for hex in [
            "", "#", "f00", "##f00", "#12345", "#1234567", "#gg0000", "#+f+f+f", "#é0", "#é00",
            "water",
        ] {
            assert_eq!(Color::from_hex(hex), None, "{hex}");
        }
    }

    // ── palette tests ────────────────────────────────────────────────────

    #[test]
    fn dark_palette_matches_hex() {
        let p = &DARK;
        assert_eq!(Some(p.background), Color::from_hex("#151a2c"));
        assert_eq!(p.water, c("#5f87ff"));
        assert_eq!(p.waterway, c("#a0c8f0"));
        assert_eq!(p.landuse_park, c("#7b5"));
        assert_eq!(p.landuse_wood, c("#6a4"));
        assert_eq!(p.landuse_cemetery, c("#e0e4dd"));
        assert_eq!(p.landuse_hospital, c("#d9b"));
        assert_eq!(p.landuse_school, c("#f0e8f8"));
        assert_eq!(p.landuse_overlay, c("#d8e8c8"));
        assert_eq!(p.building, c("#99b"));
        assert_eq!(p.aeroway, c("#f0ede9"));
        assert_eq!(p.road_motorway, c("#fc8"));
        assert_eq!(p.road_trunk_primary, c("#fea"));
        assert_eq!(p.road_street, c("#fff"));
        assert_eq!(p.road_path_pedestrian, c("#cba"));
        assert_eq!(p.road_rail, c("#bbb"));
        assert_eq!(p.tunnel_motorway, c("#ffdaa6"));
        assert_eq!(p.tunnel_link, c("#fff4c6"));
        assert_eq!(p.admin_level_2, c("#fff"));
        assert_eq!(p.admin_level_3, c("#aac"));
        assert_eq!(p.admin_maritime_2, c("#9bf"));
        assert_eq!(p.accent, c("#ff0"));
        assert_eq!(p.place_city, c("#f00"));
        assert_eq!(p.place_town, c("#d33"));
        assert_eq!(p.place_village, c("#c33"));
        assert_eq!(p.place_other, c("#b33"));
        assert_eq!(p.marine_label, c("#74aee9"));
        assert_eq!(p.water_label, c("#74aee9"));
        assert_eq!(p.poi_label_1, c("#ff0"));
        assert_eq!(p.poi_label_3, c("#cc0"));
        assert_eq!(p.poi_label_4, c("#aa0"));
        assert_eq!(p.rail_station_label, c("#777"));
        assert_eq!(p.road_label, c("#765"));
        assert_eq!(p.housenum_label, c("#88a"));
    }

    #[test]
    fn bright_palette_white_background() {
        let p = &BRIGHT;
        assert_eq!(p.background, Indexed(231)); // white
        assert_eq!(p.fg, Indexed(16)); // black
        // Verify key colors are dark enough for white background
        assert!(
            p.accent.indexed() < 200,
            "accent should be dark on white bg"
        );
        assert!(
            p.road_motorway.indexed() < 200,
            "road_motorway should be dark on white bg"
        );
        assert!(
            p.place_city.indexed() < 200,
            "place_city should be dark on white bg"
        );
        assert!(
            p.admin_level_2 != Indexed(231),
            "admin borders should differ from white bg"
        );
    }

    #[test]
    fn a_label_too_dark_or_light_for_the_palette_is_lifted_in_its_own_hue() {
        let fits = |p: &ColorPalette, c: Color| {
            let l = luminance(c.rgb());
            ratio(l, luminance(p.background.rgb())) >= 4.5
        };
        for p in [&DARK, &BRIGHT] {
            let labels = [
                p.accent,
                p.place_city,
                p.place_town,
                p.place_village,
                p.place_other,
                p.marine_label,
                p.water_label,
                p.poi_label_1,
                p.poi_label_2,
                p.poi_label_3,
                p.poi_label_4,
                p.rail_station_label,
                p.airport_label,
                p.road_label,
                p.housenum_label,
            ];
            for c in labels {
                let got = c.readable_on(p.background, p.muted);
                assert!(fits(p, got), "{c:?} -> {got:?}");
                assert!(matches!(got, Indexed(_)));
                let gray = is_gray(c.rgb());
                assert_eq!(is_gray(got.rgb()), gray, "{c:?} -> {got:?}");
                if !gray {
                    let apart = hue_apart(hsl(got.rgb()).0, hsl(c.rgb()).0);
                    assert!(apart <= 20.0, "{c:?} -> {got:?}");
                }
                if fits(p, c) && !gray {
                    assert_eq!(got, c, "a readable color stays");
                }
            }
        }
        // On black, city red and island brown keep their color.
        let black = Indexed(16);
        assert_eq!(
            DARK.place_city.readable_on(black, DARK.muted),
            DARK.place_city
        );
        assert_eq!(
            DARK.place_other.readable_on(black, DARK.muted),
            DARK.place_other
        );
        // The dark station gray is lifted clear of the gray beside it.
        let station = DARK
            .rail_station_label
            .readable_on(DARK.background, DARK.muted);
        let (l, muted) = (luminance(station.rgb()), luminance(DARK.muted.rgb()));
        assert!(ratio(l, muted) >= 1.6 && l > muted, "{station:?}");
        // A dark brown gets lighter, still brown.
        let road = DARK.road_label.readable_on(DARK.background, DARK.muted);
        let (h0, _, l0) = hsl(DARK.road_label.rgb());
        let (h1, _, l1) = hsl(road.rgb());
        assert!(l1 > l0 && (h1 - h0).abs() < 20.0, "{road:?}");
        // On white a light gray gets darker; a 24-bit color stays 24-bit.
        let num = BRIGHT
            .housenum_label
            .readable_on(BRIGHT.background, BRIGHT.muted);
        assert!(luminance(num.rgb()) < luminance(BRIGHT.housenum_label.rgb()));
        let rgb = Color::Rgb([0x30, 0x30, 0x60]).readable_on(DARK.background, DARK.muted);
        assert!(matches!(rgb, Color::Rgb(_)) && fits(&DARK, rgb), "{rgb:?}");
    }
}
