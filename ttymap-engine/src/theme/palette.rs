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
    /// The 3D view's sky over a dark background: by day high up and
    /// near the horizon, at sunset and sunrise over the horizon and the
    /// band right on it, and at night.
    pub sky_day: Color,
    pub sky_day_low: Color,
    pub sky_twilight: Color,
    pub sky_sunset: Color,
    pub sky_night: Color,
    pub aeroway: Color,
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

    fn rgb(self) -> [i32; 3] {
        match self {
            Self::Indexed(index) => xterm_rgb(index),
            Self::Rgb(rgb) => rgb.map(i32::from),
        }
    }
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

// The sky, in 24 bits so it can shade smoothly; the bright style has
// the same, though it draws none.
const SKY_DAY: Color = Color::Rgb([0x0c, 0x2a, 0x6a]);
const SKY_DAY_LOW: Color = Color::Rgb([0x1e, 0x4a, 0x8c]);
const SKY_TWILIGHT: Color = Color::Rgb([0x5a, 0x3a, 0x6a]);
const SKY_SUNSET: Color = Color::Rgb([0xc5, 0x66, 0x31]);
const SKY_NIGHT: Color = Color::Rgb([0x05, 0x07, 0x0d]);

pub const DARK: ColorPalette = ColorPalette {
    background: Indexed(16), // #000
    accent: Indexed(226),    // Yellow (#ff0)
    accent_alt: Indexed(14), // Cyan
    focus: Indexed(81),      // light blue (#5fd7ff)
    quiet_text: true,
    fg: Indexed(231),                   // White
    muted: Indexed(242),                // DarkGray
    water: Indexed(69),                 // #5f87ff
    waterway: Indexed(153),             // #a0c8f0
    waterway_deep: Indexed(153),        // same as waterway in dark
    landuse_park: Indexed(107),         // #7b5
    landuse_wood: Indexed(71),          // #6a4
    landuse_cemetery: Indexed(254),     // #e0e4dd
    landuse_hospital: Indexed(175),     // #d9b
    landuse_school: Indexed(255),       // #f0e8f8
    landuse_overlay: Indexed(188),      // #d8e8c8
    building: Indexed(103),             // #99b
    building_tall: Indexed(67),         // #5f87af
    terrain_low: Indexed(65),           // #5f875f
    terrain_mid: Indexed(137),          // #af875f
    terrain_high: Indexed(95),          // #875f5f
    terrain_rock: Indexed(145),         // #afafaf
    terrain_snow: Indexed(231),         // #fff
    terrain_ridge: Indexed(250),        // #bcbcbc
    sky: Indexed(60),                   // #5f5f87
    sky_day: SKY_DAY,                   // #0c2a6a
    sky_day_low: SKY_DAY_LOW,           // #1e4a8c
    sky_twilight: SKY_TWILIGHT,         // #5a3a6a
    sky_sunset: SKY_SUNSET,             // #c56631
    sky_night: SKY_NIGHT,               // #05070d
    aeroway: Indexed(255),              // #f0ede9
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
    rail_station_label: Indexed(241),   // #666
    airport_label: Indexed(241),        // #666
    road_label: Indexed(95),            // #765
    housenum_label: Indexed(103),       // #88a
};

/// Bright theme — white background, dark foreground colors.
pub const BRIGHT: ColorPalette = ColorPalette {
    background: Indexed(231), // white
    accent: Indexed(25),      // dark blue (#005faf)
    accent_alt: Indexed(160), // dark red (#d70000) — pops against accent blue
    focus: Indexed(25),       // same as accent
    quiet_text: false,
    fg: Indexed(16),                    // black
    muted: Indexed(245),                // mid gray
    water: Indexed(69),                 // #5f87ff (same as dark)
    waterway: Indexed(74),              // steel blue (#5fafd7)
    waterway_deep: Indexed(25),         // dark blue (#005faf)
    landuse_park: Indexed(71),          // green (#5faf5f)
    landuse_wood: Indexed(28),          // dark green (#008700)
    landuse_cemetery: Indexed(249),     // light gray (#b2b2b2)
    landuse_hospital: Indexed(217),     // light pink (#ffafaf)
    landuse_school: Indexed(183),       // light lavender (#d7afff)
    landuse_overlay: Indexed(151),      // sage (#afd7af)
    building: Indexed(249),             // light gray (#b2b2b2)
    building_tall: Indexed(25),         // dark blue (#005faf)
    terrain_low: Indexed(65),           // #5f875f
    terrain_mid: Indexed(94),           // #875f00
    terrain_high: Indexed(95),          // #875f5f
    terrain_rock: Indexed(102),         // #878787
    terrain_snow: Indexed(67),          // #5f87af
    terrain_ridge: Indexed(242),        // #6c6c6c
    sky: Indexed(153),                  // #afd7ff
    sky_day: SKY_DAY,                   // #0c2a6a
    sky_day_low: SKY_DAY_LOW,           // #1e4a8c
    sky_twilight: SKY_TWILIGHT,         // #5a3a6a
    sky_sunset: SKY_SUNSET,             // #c56631
    sky_night: SKY_NIGHT,               // #05070d
    aeroway: Indexed(250),              // silver (#bcbcbc)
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
        assert_eq!(p.background, c("#000"));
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
        assert_eq!(p.rail_station_label, c("#666"));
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
}
