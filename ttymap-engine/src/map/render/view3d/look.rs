//! Style B: building edges plus a sparse ordered-dither dot pattern on
//! their faces, by height class.

use super::scene::{Building, Way};
use crate::theme::ThemeId;

/// Dot colors, on the terminal's own background.
pub(super) struct Ink {
    /// Edges of low, mid and tall buildings, near.
    pub(super) edge: [f32; 3],
    /// Gray level edges fade toward with distance.
    pub(super) edge_far: f32,
    /// Face dots: walls dark and lit, then the roof.
    pub(super) low: [u8; 3],
    pub(super) mid: [u8; 3],
    pub(super) tall: [u8; 3],
    pub(super) water: u8,
    /// Ground dots under parks and woods.
    pub(super) green: u8,
}

pub(super) const DARK_INK: Ink = Ink {
    edge: [244.0, 249.0, 253.0],
    edge_far: 238.0,
    low: [240, 241, 242],
    mid: [241, 243, 246],
    tall: [61, 67, 110],
    water: 31,
    green: 65,
};

pub(super) const BRIGHT_INK: Ink = Ink {
    edge: [244.0, 240.0, 236.0],
    edge_far: 250.0,
    low: [250, 248, 246],
    mid: [248, 246, 243],
    tall: [103, 67, 32],
    water: 31,
    green: 71,
};

pub(super) fn ink(theme: ThemeId) -> &'static Ink {
    match theme {
        ThemeId::Dark => &DARK_INK,
        ThemeId::Bright => &BRIGHT_INK,
    }
}

/// Ordered-dither rank of each dot in a braille cell, out of 8.
pub(super) const BAYER: [[u8; 2]; 4] = [[0, 4], [6, 2], [1, 5], [7, 3]];

pub(super) fn gray(level: f32) -> u8 {
    level.round().clamp(232.0, 255.0) as u8
}

pub(super) fn way_color(way: Way, theme: ThemeId) -> u8 {
    match (way, theme) {
        (Way::Motorway, ThemeId::Dark) => 215,
        (Way::Primary, ThemeId::Dark) => 144,
        (Way::Rail, ThemeId::Dark) => 97,
        (Way::Tertiary, ThemeId::Dark) => 241,
        (Way::Street, ThemeId::Dark) => 238,
        (Way::Path, ThemeId::Dark) => 237,
        (Way::Motorway, ThemeId::Bright) => 166,
        (Way::Primary, ThemeId::Bright) => 136,
        (Way::Rail, ThemeId::Bright) => 97,
        (Way::Tertiary, ThemeId::Bright) => 244,
        (Way::Street, ThemeId::Bright) => 247,
        (Way::Path, ThemeId::Bright) => 250,
    }
}

/// Station and place names, which stand out of the dots better than
/// their flat-map colors.
pub(super) fn label_color(layer: &str, theme: ThemeId) -> Option<u8> {
    match (layer, theme) {
        ("poi", ThemeId::Dark) => Some(231),
        ("place", ThemeId::Dark) => Some(180),
        ("poi", ThemeId::Bright) => Some(16),
        ("place", ThemeId::Bright) => Some(94),
        _ => None,
    }
}

/// How one building is drawn.
pub(super) struct Look {
    /// Color and dither density of the dark and the lit wall.
    walls: [(u8, u8); 2],
    tall: bool,
    pub(super) roof: (u8, u8),
    pub(super) edge: Option<u8>,
    pub(super) verticals: bool,
    pub(super) base: bool,
    /// Least screen distance between two drawn corners.
    pub(super) corner_gap: f32,
}

impl Look {
    /// Color and dither density of a wall by its sunlight.
    pub(super) fn wall(&self, light: f32) -> (u8, u8) {
        // Tall walls light up on both sides, so a tower reads as two tones.
        let lit = if self.tall {
            light.abs() > 0.707
        } else {
            light > 0.0
        };
        self.walls[usize::from(lit)]
    }
}

/// Edges for every building big enough to show one, and dither on the
/// faces, sparser the lower and farther the building, so low-rise blocks
/// stay quiet.
pub(super) fn look(
    b: &Building,
    ink: &Ink,
    depth: f32,
    fade: f32,
    wide: f32,
    rise: f32,
    heights: bool,
) -> Look {
    let class = match b.top {
        _ if !heights => 0,
        h if h > 90.0 => 2,
        h if h > 35.0 => 1,
        _ => 0,
    };
    let size = wide.max(rise);
    // Far low-rise would be a carpet of edges with nothing to read in it.
    let shown = class > 0 || (size >= 6.0 && depth < 1.5);
    let edge = shown.then(|| {
        let near = ink.edge[class];
        // Low blocks dim sooner, so the tall ones stand out of them.
        let fade = if class == 0 {
            (depth - 0.6).clamp(0.0, 0.9) / 0.9
        } else {
            fade
        };
        gray(near + (ink.edge_far - near) * fade)
    });
    let colors = [ink.low, ink.mid, ink.tall][class];
    // Eighths for dark wall, lit wall and roof.
    let mut dens: [u8; 3] = match class {
        2 => [1, 2, 3],
        1 => [1, 2, 2],
        _ if b.top > 15.0 && depth < 1.3 && size > 8.0 => [0, 0, 1],
        _ => [0, 0, 0],
    };
    if fade > 0.5 {
        dens = dens.map(|d| d.saturating_sub(1));
    }
    Look {
        walls: [(colors[0], dens[0]), (colors[1], dens[1])],
        tall: class == 2,
        roof: (colors[2], dens[2]),
        edge,
        verticals: rise > 3.0 && (class > 0 || rise > 10.0),
        base: rise > 4.0 && (class > 0 || size > 16.0) && depth < 1.6,
        corner_gap: 6.0,
    }
}

#[cfg(test)]
mod tests {
    use super::super::scene::Bounds;
    use super::*;

    fn building(top: f32) -> Building {
        Building {
            rings: Vec::new(),
            bounds: Bounds {
                x: 0.5,
                y: 0.5,
                r: 0.01,
            },
            base: 0.0,
            top,
        }
    }

    #[test]
    fn height_classes_pick_their_ink() {
        let tall = look(&building(120.0), &DARK_INK, 1.0, 0.0, 10.0, 10.0, true);
        assert_eq!(tall.roof, (110, 3));
        assert_eq!(tall.wall(0.9), (67, 2));
        assert_eq!(tall.wall(-0.9), (67, 2));
        assert_eq!(tall.wall(0.1), (61, 1));
        let mid = look(&building(60.0), &DARK_INK, 1.0, 0.0, 10.0, 10.0, true);
        assert_eq!(mid.roof, (246, 2));
        assert_eq!(mid.wall(-0.9), (241, 1));
        let low = look(&building(10.0), &DARK_INK, 1.0, 0.0, 10.0, 10.0, true);
        assert_eq!(low.roof, (242, 0));
    }

    #[test]
    fn without_heights_every_building_is_low() {
        let l = look(&building(120.0), &DARK_INK, 2.0, 0.0, 3.0, 3.0, false);
        assert_eq!(l.edge, None);
        assert_eq!(l.roof, (242, 0));
    }
}
