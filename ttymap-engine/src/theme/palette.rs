//! Palette data — `ColorPalette` struct + `DARK` / `BRIGHT` consts.
//!
//! Values are xterm-256 colour indices (`u8`). No ratatui dependency,
//! so both the map renderer (via `styler::Styler`) and the UI layer
//! (via [`crate::theme::UiTheme`]) read from here.

/// All colours used by a single theme.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ColorPalette {
    // background
    pub background: u8,
    // shared (used by both map renderer and UI chrome)
    pub accent: u8,
    pub accent_alt: u8,
    /// The focused border and the selected row.
    pub focus: u8,
    /// Windows mark text by weight and underline, not by the accents.
    pub quiet_text: bool,
    pub fg: u8,
    pub muted: u8,
    /// The compass needle and its N.
    pub north: u8,
    // natural
    pub water: u8,
    pub waterway: u8,
    pub waterway_deep: u8,
    pub landuse_park: u8,
    pub landuse_wood: u8,
    pub landuse_cemetery: u8,
    pub landuse_hospital: u8,
    pub landuse_school: u8,
    pub landuse_overlay: u8,
    // structures
    pub building: u8,
    /// Buildings over 90 m in the 3D view.
    pub building_tall: u8,
    // 3D terrain: slope dots by elevation, from the sea up to the snow
    // line at 3500 m, and the outline of big ridges.
    pub terrain_low: u8,
    pub terrain_mid: u8,
    pub terrain_high: u8,
    pub terrain_rock: u8,
    pub terrain_snow: u8,
    pub terrain_ridge: u8,
    /// The haze the 3D view's far ground fades into, and the sky just
    /// above its horizon.
    pub sky: u8,
    pub aeroway: u8,
    // roads
    pub road_motorway: u8,
    pub road_trunk_primary: u8,
    pub road_street: u8,
    pub road_path_pedestrian: u8,
    pub road_rail: u8,
    // tunnels
    pub tunnel_motorway: u8,
    pub tunnel_link: u8,
    // admin boundaries
    pub admin_level_2: u8,
    pub admin_level_3: u8,
    pub admin_level_4: u8,
    pub admin_disputed: u8,
    pub admin_maritime_2: u8,
    pub admin_maritime_3: u8,
    // labels
    pub place_city: u8,
    pub place_town: u8,
    pub place_village: u8,
    pub place_other: u8,
    pub marine_label: u8,
    pub water_label: u8,
    pub poi_label_1: u8,
    pub poi_label_2: u8,
    pub poi_label_3: u8,
    pub poi_label_4: u8,
    pub rail_station_label: u8,
    pub airport_label: u8,
    pub road_label: u8,
    pub housenum_label: u8,
}

/// The nearest of xterm colors 16-255 to `"#rrggbb"` or `"#rgb"`.
pub fn xterm_from_hex(color: &str) -> Option<u8> {
    let digits = color
        .strip_prefix('#')?
        .chars()
        .map(|c| c.to_digit(16).map(|d| d as i32))
        .collect::<Option<Vec<_>>>()?;
    let rgb = match digits[..] {
        [r, g, b] => [r * 17, g * 17, b * 17],
        [r1, r2, g1, g2, b1, b2] => [r1 * 16 + r2, g1 * 16 + g2, b1 * 16 + b2],
        _ => return None,
    };
    Some(nearest(rgb))
}

/// `a` blended `t` of the way toward `b`, as the nearest xterm color.
pub(crate) fn mix(a: u8, b: u8, t: f32) -> u8 {
    if t <= 0.0 {
        return a;
    }
    if t >= 1.0 {
        return b;
    }
    let (a, b) = (xterm_rgb(a), xterm_rgb(b));
    nearest([0, 1, 2].map(|i| a[i] + ((b[i] - a[i]) as f32 * t).round() as i32))
}

/// How far apart `a` and `b` are in lightness, 0 to 1.
pub(crate) fn contrast(a: u8, b: u8) -> f32 {
    let light = |c| xterm_rgb(c).iter().sum::<i32>();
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
fn xterm_rgb(index: u8) -> [i32; 3] {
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

pub const DARK: ColorPalette = ColorPalette {
    background: 16, // #000
    accent: 226,    // Yellow (#ff0)
    accent_alt: 14, // Cyan
    focus: 81,      // light blue (#5fd7ff)
    quiet_text: true,
    fg: 231,                   // White
    north: 196,                // red (#f00)
    muted: 242,                // DarkGray
    water: 69,                 // #5f87ff
    waterway: 153,             // #a0c8f0
    waterway_deep: 153,        // same as waterway in dark
    landuse_park: 107,         // #7b5
    landuse_wood: 71,          // #6a4
    landuse_cemetery: 254,     // #e0e4dd
    landuse_hospital: 175,     // #d9b
    landuse_school: 255,       // #f0e8f8
    landuse_overlay: 188,      // #d8e8c8
    building: 103,             // #99b
    building_tall: 67,         // #5f87af
    terrain_low: 65,           // #5f875f
    terrain_mid: 137,          // #af875f
    terrain_high: 95,          // #875f5f
    terrain_rock: 145,         // #afafaf
    terrain_snow: 231,         // #fff
    terrain_ridge: 250,        // #bcbcbc
    sky: 60,                   // #5f5f87
    aeroway: 255,              // #f0ede9
    road_motorway: 222,        // #fc8
    road_trunk_primary: 229,   // #fea
    road_street: 231,          // #fff
    road_path_pedestrian: 181, // #cba
    road_rail: 250,            // #bbb
    tunnel_motorway: 223,      // #ffdaa6
    tunnel_link: 230,          // #fff4c6
    admin_level_2: 231,        // #fff
    admin_level_3: 146,        // #aac
    admin_level_4: 146,        // same as level_3 in dark
    admin_disputed: 231,       // #fff
    admin_maritime_2: 111,     // #9bf
    admin_maritime_3: 111,     // #8af
    place_city: 196,           // #f00
    place_town: 167,           // #d33
    place_village: 167,        // #c33
    place_other: 131,          // #b33
    marine_label: 110,         // #74aee9
    water_label: 110,          // #74aee9
    poi_label_1: 226,          // #ff0
    poi_label_2: 226,          // #ee0
    poi_label_3: 184,          // #cc0
    poi_label_4: 142,          // #aa0
    rail_station_label: 241,   // #666
    airport_label: 241,        // #666
    road_label: 95,            // #765
    housenum_label: 103,       // #88a
};

/// Bright theme — white background, dark foreground colors.
pub const BRIGHT: ColorPalette = ColorPalette {
    background: 231, // white
    accent: 25,      // dark blue (#005faf)
    accent_alt: 160, // dark red (#d70000) — pops against accent blue
    focus: 25,       // same as accent
    quiet_text: false,
    fg: 16,                    // black
    north: 160,                // dark red (#d70000)
    muted: 245,                // mid gray
    water: 69,                 // #5f87ff (same as dark)
    waterway: 74,              // steel blue (#5fafd7)
    waterway_deep: 25,         // dark blue (#005faf)
    landuse_park: 71,          // green (#5faf5f)
    landuse_wood: 28,          // dark green (#008700)
    landuse_cemetery: 249,     // light gray (#b2b2b2)
    landuse_hospital: 217,     // light pink (#ffafaf)
    landuse_school: 183,       // light lavender (#d7afff)
    landuse_overlay: 151,      // sage (#afd7af)
    building: 249,             // light gray (#b2b2b2)
    building_tall: 25,         // dark blue (#005faf)
    terrain_low: 65,           // #5f875f
    terrain_mid: 94,           // #875f00
    terrain_high: 95,          // #875f5f
    terrain_rock: 102,         // #878787
    terrain_snow: 67,          // #5f87af
    terrain_ridge: 242,        // #6c6c6c
    sky: 153,                  // #afd7ff
    aeroway: 250,              // silver (#bcbcbc)
    road_motorway: 166,        // dark orange (#d75f00)
    road_trunk_primary: 166, // dark orange — matches motorway in bright (was 130 brown, never visible)
    road_street: 245,        // mid gray (#8a8a8a)
    road_path_pedestrian: 138, // rosy brown (#af8787)
    road_rail: 240,          // dark gray (#585858)
    tunnel_motorway: 166,    // dark orange — uniform with road in bright
    tunnel_link: 166,        // dark orange — uniform with road in bright
    admin_level_2: 238,      // dark gray (#444444)
    admin_level_3: 243,      // mid gray (#767676)
    admin_level_4: 247,      // light gray (#9e9e9e)
    admin_disputed: 243,     // mid gray, dashed feel
    admin_maritime_2: 67,    // slate blue (#5f87af)
    admin_maritime_3: 103,   // dull blue (#8787af)
    place_city: 160,         // dark red (#d70000)
    place_town: 130,         // brown (#af5f00)
    place_village: 95,       // mauve (#875f5f)
    place_other: 242,        // gray (#6c6c6c)
    marine_label: 67,        // slate blue (#5f87af)
    water_label: 67,         // slate blue
    poi_label_1: 130,        // brown (#af5f00)
    poi_label_2: 137,        // tan (#af875f)
    poi_label_3: 101,        // olive (#87875f)
    poi_label_4: 243,        // gray (#767676)
    rail_station_label: 90,  // plum (#870087... actually #8700d7 area)
    airport_label: 25,       // dark blue (#005faf)
    road_label: 242,         // gray (#6c6c6c)
    housenum_label: 247,     // light gray (#9e9e9e)
};

#[cfg(test)]
mod tests {
    use super::*;

    fn c(hex: &str) -> u8 {
        xterm_from_hex(hex).unwrap()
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
            assert_eq!(xterm_from_hex(hex), Some(index), "{hex}");
        }
    }

    #[test]
    fn every_fixed_xterm_color_is_nearest_to_itself() {
        for index in 16..=255u8 {
            let [r, g, b] = xterm_rgb(index);
            let found = c(&format!("#{r:02x}{g:02x}{b:02x}"));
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
    fn malformed_hex_is_refused() {
        for hex in [
            "", "#", "f00", "##f00", "#12345", "#1234567", "#gg0000", "#+f+f+f", "#é0", "#é00",
            "water",
        ] {
            assert_eq!(xterm_from_hex(hex), None, "{hex}");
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
        assert_eq!(p.background, 231); // white
        assert_eq!(p.fg, 16); // black
        // Verify key colors are dark enough for white background
        assert!(p.accent < 200, "accent should be dark on white bg");
        assert!(
            p.road_motorway < 200,
            "road_motorway should be dark on white bg"
        );
        assert!(p.place_city < 200, "place_city should be dark on white bg");
        assert!(
            p.admin_level_2 != 231,
            "admin borders should differ from white bg"
        );
    }
}
