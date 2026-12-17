//! Colors the user sets with `ttymap.opt.colors`, laid over the active
//! theme's [`ColorPalette`].

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::{Color, ColorPalette, Indexed, ThemeId};

type Get = fn(&ColorPalette) -> Color;
type Apply = fn(&mut ColorPalette, Color);

/// Every public name and what it sets. A name cannot be changed once
/// released.
#[rustfmt::skip]
const NAMES: &[(&str, Get, Apply)] = &[
    ("background", |p| p.background, |p, c| {
        [p.background, p.ground, p.building_face] = [c; 3];
        [p.xterm_3d.ground, p.xterm_3d.face] = [c; 2];
    }),
    ("ground", |p| p.ground, |p, c| [p.ground, p.xterm_3d.ground] = [c; 2]),
    ("building_face", |p| p.building_face, |p, c| [p.building_face, p.xterm_3d.face] = [c; 2]),
    ("text", |p| p.fg, |p, c| p.fg = c),
    ("muted", |p| p.muted, |p, c| p.muted = c),
    ("focus", |p| p.focus, |p, c| p.focus = c),
    ("accent", |p| p.accent, |p, c| p.accent = c),
    ("accent_alt", |p| p.accent_alt, |p, c| p.accent_alt = c),
    ("water", |p| p.water, |p, c| p.water = c),
    ("river", |p| p.waterway, |p, c| [p.waterway, p.waterway_deep] = [c; 2]),
    ("park", |p| p.landuse_park, |p, c| [p.landuse_park, p.landuse_overlay] = [c; 2]),
    ("wood", |p| p.landuse_wood, |p, c| p.landuse_wood = c),
    ("building", |p| p.building, |p, c| {
        [p.building, p.building_edge, p.xterm_3d.edge] = [c; 3];
    }),
    ("building_tall", |p| p.building_tall, |p, c| p.building_tall = c),
    ("terrain_low", |p| p.terrain_low, |p, c| p.terrain_low = c),
    ("terrain_mid", |p| p.terrain_mid, |p, c| p.terrain_mid = c),
    ("terrain_high", |p| p.terrain_high, |p, c| p.terrain_high = c),
    ("terrain_rock", |p| p.terrain_rock, |p, c| p.terrain_rock = c),
    ("terrain_snow", |p| p.terrain_snow, |p, c| p.terrain_snow = c),
    ("terrain_ridge", |p| p.terrain_ridge, |p, c| p.terrain_ridge = c),
    ("sky", |p| p.sky, |p, c| [p.sky, p.xterm_3d.haze] = [c; 2]),
    ("sky_morning", |p| p.sky_morning.high, |p, c| p.sky_morning.high = c),
    ("sky_morning_low", |p| p.sky_morning.low, |p, c| p.sky_morning.low = c),
    ("sky_morning_glow", |p| p.sky_morning.glow, |p, c| p.sky_morning.glow = c),
    ("sky_morning_horizon", |p| p.sky_morning.horizon, |p, c| p.sky_morning.horizon = c),
    ("sky_noon", |p| p.sky_noon.high, |p, c| p.sky_noon.high = c),
    ("sky_noon_low", |p| p.sky_noon.low, |p, c| p.sky_noon.low = c),
    ("sky_noon_glow", |p| p.sky_noon.glow, |p, c| p.sky_noon.glow = c),
    ("sky_noon_horizon", |p| p.sky_noon.horizon, |p, c| p.sky_noon.horizon = c),
    ("sky_evening", |p| p.sky_evening.high, |p, c| p.sky_evening.high = c),
    ("sky_evening_low", |p| p.sky_evening.low, |p, c| p.sky_evening.low = c),
    ("sky_evening_glow", |p| p.sky_evening.glow, |p, c| p.sky_evening.glow = c),
    ("sky_evening_horizon", |p| p.sky_evening.horizon, |p, c| p.sky_evening.horizon = c),
    ("sky_night", |p| p.sky_night.high, |p, c| p.sky_night.high = c),
    ("sky_night_low", |p| p.sky_night.low, |p, c| p.sky_night.low = c),
    ("sky_night_glow", |p| p.sky_night.glow, |p, c| p.sky_night.glow = c),
    ("sky_night_horizon", |p| p.sky_night.horizon, |p, c| p.sky_night.horizon = c),
    ("road_motorway", |p| p.road_motorway, |p, c| [p.road_motorway, p.tunnel_motorway] = [c; 2]),
    ("road_main", |p| p.road_trunk_primary, |p, c| [p.road_trunk_primary, p.tunnel_link] = [c; 2]),
    ("road_street", |p| p.road_street, |p, c| p.road_street = c),
    ("road_path", |p| p.road_path_pedestrian, |p, c| p.road_path_pedestrian = c),
    ("road_rail", |p| p.road_rail, |p, c| p.road_rail = c),
    ("border", |p| p.admin_level_2, |p, c| {
        [p.admin_level_2, p.admin_level_3, p.admin_level_4] = [c; 3];
        [p.admin_disputed, p.admin_maritime_2, p.admin_maritime_3] = [c; 3];
    }),
    ("label_city", |p| p.place_city, |p, c| p.place_city = c),
    ("label_town", |p| p.place_town, |p, c| [p.place_town, p.place_village] = [c; 2]),
    ("label_place", |p| p.place_other, |p, c| p.place_other = c),
    ("label_water", |p| p.marine_label, |p, c| [p.marine_label, p.water_label] = [c; 2]),
    ("label_poi", |p| p.poi_label_1, |p, c| {
        [p.poi_label_1, p.poi_label_2, p.poi_label_3, p.poi_label_4] = [c; 4];
    }),
    ("label_station", |p| p.rail_station_label, |p, c| p.rail_station_label = c),
    ("label_road", |p| p.road_label, |p, c| p.road_label = c),
    ("aircraft", |p| p.aircraft, |p, c| p.aircraft = c),
];

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ColorOverrides {
    colors: BTreeMap<String, Color>,
    /// The terminal draws no 24-bit colors.
    xterm: bool,
}

impl ColorOverrides {
    /// Whether `name` is one of the public names.
    pub fn has(name: &str) -> bool {
        NAMES.iter().any(|(n, ..)| *n == name)
    }

    /// The color `name` sets in `palette`, or `None` if there is no
    /// color `name`. A name that sets several colors gives the first.
    pub fn get(palette: &ColorPalette, name: &str) -> Option<Color> {
        NAMES
            .iter()
            .find(|(n, ..)| *n == name)
            .map(|(_, get, _)| get(palette))
    }

    /// `false` if there is no color `name`.
    pub fn set(&mut self, name: &str, color: Color) -> bool {
        let known = Self::has(name);
        if known {
            // The map takes 0 for "no color"; 16 is the same black.
            let color = if color == Indexed(0) {
                Indexed(16)
            } else {
                color
            };
            self.colors.insert(name.to_string(), color);
        }
        known
    }

    /// Draw the styles' 24-bit colors as the nearest xterm colors.
    pub fn without_truecolor(mut self) -> Self {
        self.xterm = true;
        self
    }

    /// The colors of `theme`, with these in place of its own.
    pub fn palette(&self, theme: ThemeId) -> ColorPalette {
        let mut palette = *theme.palette();
        if self.xterm {
            palette.background = Indexed(palette.background.indexed());
        }
        for (name, _, apply) in NAMES {
            if let Some(color) = self.colors.get(*name) {
                apply(&mut palette, *color);
            }
        }
        palette
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::{BRIGHT, DARK, SkyColors, Xterm3d};

    const N: Color = Indexed(9);

    #[test]
    fn no_colors_keep_the_styles() {
        let colors = ColorOverrides::default();
        assert_eq!(colors.palette(ThemeId::Dark), DARK);
        assert_eq!(colors.palette(ThemeId::Bright), BRIGHT);
    }

    #[test]
    fn without_truecolor_the_dark_background_is_the_nearest_xterm_color() {
        let colors = ColorOverrides::default().without_truecolor();
        let dark = colors.palette(ThemeId::Dark);
        assert_eq!(dark.background, Indexed(234));
        assert_eq!(
            ColorPalette {
                background: DARK.background,
                ..dark
            },
            DARK
        );
        assert_eq!(colors.palette(ThemeId::Bright), BRIGHT);
    }

    #[test]
    fn each_name_sets_its_colors_and_no_others() {
        let d = DARK;
        #[rustfmt::skip]
        let cases = [
            ("background", ColorPalette {
                background: N, ground: N, building_face: N,
                xterm_3d: Xterm3d { ground: N, face: N, ..d.xterm_3d }, ..d
            }),
            ("ground", ColorPalette { ground: N, xterm_3d: Xterm3d { ground: N, ..d.xterm_3d }, ..d }),
            ("building_face", ColorPalette {
                building_face: N, xterm_3d: Xterm3d { face: N, ..d.xterm_3d }, ..d
            }),
            ("text", ColorPalette { fg: N, ..d }),
            ("muted", ColorPalette { muted: N, ..d }),
            ("focus", ColorPalette { focus: N, ..d }),
            ("accent", ColorPalette { accent: N, ..d }),
            ("accent_alt", ColorPalette { accent_alt: N, ..d }),
            ("water", ColorPalette { water: N, ..d }),
            ("river", ColorPalette { waterway: N, waterway_deep: N, ..d }),
            ("park", ColorPalette { landuse_park: N, landuse_overlay: N, ..d }),
            ("wood", ColorPalette { landuse_wood: N, ..d }),
            ("building", ColorPalette {
                building: N, building_edge: N, xterm_3d: Xterm3d { edge: N, ..d.xterm_3d }, ..d
            }),
            ("building_tall", ColorPalette { building_tall: N, ..d }),
            ("terrain_low", ColorPalette { terrain_low: N, ..d }),
            ("terrain_mid", ColorPalette { terrain_mid: N, ..d }),
            ("terrain_high", ColorPalette { terrain_high: N, ..d }),
            ("terrain_rock", ColorPalette { terrain_rock: N, ..d }),
            ("terrain_snow", ColorPalette { terrain_snow: N, ..d }),
            ("terrain_ridge", ColorPalette { terrain_ridge: N, ..d }),
            ("sky", ColorPalette { sky: N, xterm_3d: Xterm3d { haze: N, ..d.xterm_3d }, ..d }),
            ("sky_morning", ColorPalette { sky_morning: SkyColors { high: N, ..d.sky_morning }, ..d }),
            ("sky_morning_low", ColorPalette { sky_morning: SkyColors { low: N, ..d.sky_morning }, ..d }),
            ("sky_morning_glow", ColorPalette { sky_morning: SkyColors { glow: N, ..d.sky_morning }, ..d }),
            ("sky_morning_horizon", ColorPalette { sky_morning: SkyColors { horizon: N, ..d.sky_morning }, ..d }),
            ("sky_noon", ColorPalette { sky_noon: SkyColors { high: N, ..d.sky_noon }, ..d }),
            ("sky_noon_low", ColorPalette { sky_noon: SkyColors { low: N, ..d.sky_noon }, ..d }),
            ("sky_noon_glow", ColorPalette { sky_noon: SkyColors { glow: N, ..d.sky_noon }, ..d }),
            ("sky_noon_horizon", ColorPalette { sky_noon: SkyColors { horizon: N, ..d.sky_noon }, ..d }),
            ("sky_evening", ColorPalette { sky_evening: SkyColors { high: N, ..d.sky_evening }, ..d }),
            ("sky_evening_low", ColorPalette { sky_evening: SkyColors { low: N, ..d.sky_evening }, ..d }),
            ("sky_evening_glow", ColorPalette { sky_evening: SkyColors { glow: N, ..d.sky_evening }, ..d }),
            ("sky_evening_horizon", ColorPalette { sky_evening: SkyColors { horizon: N, ..d.sky_evening }, ..d }),
            ("sky_night", ColorPalette { sky_night: SkyColors { high: N, ..d.sky_night }, ..d }),
            ("sky_night_low", ColorPalette { sky_night: SkyColors { low: N, ..d.sky_night }, ..d }),
            ("sky_night_glow", ColorPalette { sky_night: SkyColors { glow: N, ..d.sky_night }, ..d }),
            ("sky_night_horizon", ColorPalette { sky_night: SkyColors { horizon: N, ..d.sky_night }, ..d }),
            ("road_motorway", ColorPalette { road_motorway: N, tunnel_motorway: N, ..d }),
            ("road_main", ColorPalette { road_trunk_primary: N, tunnel_link: N, ..d }),
            ("road_street", ColorPalette { road_street: N, ..d }),
            ("road_path", ColorPalette { road_path_pedestrian: N, ..d }),
            ("road_rail", ColorPalette { road_rail: N, ..d }),
            ("border", ColorPalette {
                admin_level_2: N, admin_level_3: N, admin_level_4: N,
                admin_disputed: N, admin_maritime_2: N, admin_maritime_3: N, ..d
            }),
            ("label_city", ColorPalette { place_city: N, ..d }),
            ("label_town", ColorPalette { place_town: N, place_village: N, ..d }),
            ("label_place", ColorPalette { place_other: N, ..d }),
            ("label_water", ColorPalette { marine_label: N, water_label: N, ..d }),
            ("label_poi", ColorPalette {
                poi_label_1: N, poi_label_2: N, poi_label_3: N, poi_label_4: N, ..d
            }),
            ("label_station", ColorPalette { rail_station_label: N, ..d }),
            ("label_road", ColorPalette { road_label: N, ..d }),
            ("aircraft", ColorPalette { aircraft: N, ..d }),
        ];
        for (name, expected) in cases {
            let mut colors = ColorOverrides::default();
            assert!(colors.set(name, N), "{name}");
            assert_eq!(colors.palette(ThemeId::Dark), expected, "{name}");
        }
    }

    #[test]
    fn get_reads_what_set_writes() {
        for (name, ..) in NAMES {
            let mut colors = ColorOverrides::default();
            colors.set(name, N);
            let palette = colors.palette(ThemeId::Bright);
            assert_eq!(ColorOverrides::get(&palette, name), Some(N), "{name}");
        }
        assert_eq!(ColorOverrides::get(&DARK, "north"), None);
    }

    #[test]
    fn colors_apply_to_both_styles() {
        let mut colors = ColorOverrides::default();
        colors.set("water", N);
        colors.set("text", Indexed(10));
        for theme in [ThemeId::Dark, ThemeId::Bright] {
            let expected = ColorPalette {
                water: N,
                fg: Indexed(10),
                ..*theme.palette()
            };
            assert_eq!(colors.palette(theme), expected);
        }
    }

    #[test]
    fn an_unknown_name_is_refused() {
        let mut colors = ColorOverrides::default();
        for name in ["", "Water", "landuse_park", "quiet_text"] {
            assert!(!colors.set(name, N), "{name}");
        }
        assert_eq!(colors, ColorOverrides::default());
    }

    /// A map cell of color 0 is drawn in the terminal's own color.
    #[test]
    fn black_is_not_the_maps_no_color() {
        let mut colors = ColorOverrides::default();
        colors.set("background", Indexed(0));
        assert_eq!(colors.palette(ThemeId::Bright).background, Indexed(16));
    }
}
