//! Colors the user sets with `ttymap.opt.colors`, laid over the active
//! theme's [`ColorPalette`].

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::{ColorPalette, ThemeId};

type Get = fn(&ColorPalette) -> u8;
type Apply = fn(&mut ColorPalette, u8);

/// Every public name and what it sets. A name cannot be changed once
/// released.
#[rustfmt::skip]
const NAMES: &[(&str, Get, Apply)] = &[
    ("background", |p| p.background, |p, c| p.background = c),
    ("text", |p| p.fg, |p, c| p.fg = c),
    ("muted", |p| p.muted, |p, c| p.muted = c),
    ("focus", |p| p.focus, |p, c| p.focus = c),
    ("accent", |p| p.accent, |p, c| p.accent = c),
    ("accent_alt", |p| p.accent_alt, |p, c| p.accent_alt = c),
    ("water", |p| p.water, |p, c| p.water = c),
    ("river", |p| p.waterway, |p, c| [p.waterway, p.waterway_deep] = [c; 2]),
    ("park", |p| p.landuse_park, |p, c| [p.landuse_park, p.landuse_overlay] = [c; 2]),
    ("wood", |p| p.landuse_wood, |p, c| p.landuse_wood = c),
    ("building", |p| p.building, |p, c| p.building = c),
    ("building_tall", |p| p.building_tall, |p, c| p.building_tall = c),
    ("terrain_low", |p| p.terrain_low, |p, c| p.terrain_low = c),
    ("terrain_mid", |p| p.terrain_mid, |p, c| p.terrain_mid = c),
    ("terrain_high", |p| p.terrain_high, |p, c| p.terrain_high = c),
    ("terrain_rock", |p| p.terrain_rock, |p, c| p.terrain_rock = c),
    ("terrain_snow", |p| p.terrain_snow, |p, c| p.terrain_snow = c),
    ("terrain_ridge", |p| p.terrain_ridge, |p, c| p.terrain_ridge = c),
    ("sky", |p| p.sky, |p, c| p.sky = c),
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
];

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ColorOverrides(BTreeMap<String, u8>);

impl ColorOverrides {
    /// Whether `name` is one of the public names.
    pub fn has(name: &str) -> bool {
        NAMES.iter().any(|(n, ..)| *n == name)
    }

    /// The color `name` sets in `palette`, or `None` if there is no
    /// color `name`. A name that sets several colors gives the first.
    pub fn get(palette: &ColorPalette, name: &str) -> Option<u8> {
        NAMES
            .iter()
            .find(|(n, ..)| *n == name)
            .map(|(_, get, _)| get(palette))
    }

    /// `false` if there is no color `name`.
    pub fn set(&mut self, name: &str, color: u8) -> bool {
        let known = Self::has(name);
        if known {
            // The map takes 0 for "no color"; 16 is the same black.
            let color = if color == 0 { 16 } else { color };
            self.0.insert(name.to_string(), color);
        }
        known
    }

    /// The colors of `theme`, with these in place of its own.
    pub fn palette(&self, theme: ThemeId) -> ColorPalette {
        let mut palette = *theme.palette();
        for (name, _, apply) in NAMES {
            if let Some(color) = self.0.get(*name) {
                apply(&mut palette, *color);
            }
        }
        palette
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::{BRIGHT, DARK};

    #[test]
    fn no_colors_keep_the_styles() {
        let colors = ColorOverrides::default();
        assert_eq!(colors.palette(ThemeId::Dark), DARK);
        assert_eq!(colors.palette(ThemeId::Bright), BRIGHT);
    }

    #[test]
    fn each_name_sets_its_colors_and_no_others() {
        let d = DARK;
        #[rustfmt::skip]
        let cases = [
            ("background", ColorPalette { background: 9, ..d }),
            ("text", ColorPalette { fg: 9, ..d }),
            ("muted", ColorPalette { muted: 9, ..d }),
            ("focus", ColorPalette { focus: 9, ..d }),
            ("accent", ColorPalette { accent: 9, ..d }),
            ("accent_alt", ColorPalette { accent_alt: 9, ..d }),
            ("water", ColorPalette { water: 9, ..d }),
            ("river", ColorPalette { waterway: 9, waterway_deep: 9, ..d }),
            ("park", ColorPalette { landuse_park: 9, landuse_overlay: 9, ..d }),
            ("wood", ColorPalette { landuse_wood: 9, ..d }),
            ("building", ColorPalette { building: 9, ..d }),
            ("building_tall", ColorPalette { building_tall: 9, ..d }),
            ("terrain_low", ColorPalette { terrain_low: 9, ..d }),
            ("terrain_mid", ColorPalette { terrain_mid: 9, ..d }),
            ("terrain_high", ColorPalette { terrain_high: 9, ..d }),
            ("terrain_rock", ColorPalette { terrain_rock: 9, ..d }),
            ("terrain_snow", ColorPalette { terrain_snow: 9, ..d }),
            ("terrain_ridge", ColorPalette { terrain_ridge: 9, ..d }),
            ("sky", ColorPalette { sky: 9, ..d }),
            ("road_motorway", ColorPalette { road_motorway: 9, tunnel_motorway: 9, ..d }),
            ("road_main", ColorPalette { road_trunk_primary: 9, tunnel_link: 9, ..d }),
            ("road_street", ColorPalette { road_street: 9, ..d }),
            ("road_path", ColorPalette { road_path_pedestrian: 9, ..d }),
            ("road_rail", ColorPalette { road_rail: 9, ..d }),
            ("border", ColorPalette {
                admin_level_2: 9, admin_level_3: 9, admin_level_4: 9,
                admin_disputed: 9, admin_maritime_2: 9, admin_maritime_3: 9, ..d
            }),
            ("label_city", ColorPalette { place_city: 9, ..d }),
            ("label_town", ColorPalette { place_town: 9, place_village: 9, ..d }),
            ("label_place", ColorPalette { place_other: 9, ..d }),
            ("label_water", ColorPalette { marine_label: 9, water_label: 9, ..d }),
            ("label_poi", ColorPalette {
                poi_label_1: 9, poi_label_2: 9, poi_label_3: 9, poi_label_4: 9, ..d
            }),
            ("label_station", ColorPalette { rail_station_label: 9, ..d }),
            ("label_road", ColorPalette { road_label: 9, ..d }),
        ];
        for (name, expected) in cases {
            let mut colors = ColorOverrides::default();
            assert!(colors.set(name, 9), "{name}");
            assert_eq!(colors.palette(ThemeId::Dark), expected, "{name}");
        }
    }

    #[test]
    fn get_reads_what_set_writes() {
        for (name, ..) in NAMES {
            let mut colors = ColorOverrides::default();
            colors.set(name, 9);
            let palette = colors.palette(ThemeId::Bright);
            assert_eq!(ColorOverrides::get(&palette, name), Some(9), "{name}");
        }
        assert_eq!(ColorOverrides::get(&DARK, "north"), None);
    }

    #[test]
    fn colors_apply_to_both_styles() {
        let mut colors = ColorOverrides::default();
        colors.set("water", 9);
        colors.set("text", 10);
        for theme in [ThemeId::Dark, ThemeId::Bright] {
            let expected = ColorPalette {
                water: 9,
                fg: 10,
                ..*theme.palette()
            };
            assert_eq!(colors.palette(theme), expected);
        }
    }

    #[test]
    fn an_unknown_name_is_refused() {
        let mut colors = ColorOverrides::default();
        for name in ["", "Water", "landuse_park", "quiet_text"] {
            assert!(!colors.set(name, 9), "{name}");
        }
        assert_eq!(colors, ColorOverrides::default());
    }

    /// A map cell of color 0 is drawn in the terminal's own color.
    #[test]
    fn black_is_not_the_maps_no_color() {
        let mut colors = ColorOverrides::default();
        colors.set("background", 0);
        assert_eq!(colors.palette(ThemeId::Bright).background, 16);
    }
}
