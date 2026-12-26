//! Style B: building edges plus a sparse ordered-dither dot pattern on
//! their faces, by height class.

use super::scene::{Building, Way};
use crate::theme::palette::{contrast, mix, xterm_rgb};
use crate::theme::{Color, ColorPalette, Indexed};

/// Steps an edge takes from its near color to its far one.
const FADES: usize = 8;

/// The palette's colors as the 3D view draws them.
#[derive(Clone, PartialEq)]
pub(super) struct Colors {
    pub(super) bg: Color,
    /// Behind cells mostly of building faces.
    pub(super) face: Color,
    pub(super) water: Color,
    /// Countries' borders on the ball seen from far out.
    pub(super) border: Color,
    /// Ground dots under parks.
    pub(super) green: Color,
    pub(super) wood: Color,
    /// A tree's lit and dark sides, each in `SHADES` steps from darker to
    /// lighter.
    pub(super) trees: [[Color; SHADES]; 2],
    /// In `Way` order.
    ways: [Color; 8],
    /// Edges of low, mid and tall buildings, near to far.
    edge: [[Color; FADES]; 3],
    /// Face dots of low, mid and tall buildings: walls dark and lit, then
    /// the roof.
    faces: [[Color; 3]; 3],
    /// Near low walls' dots, on the dark and the lit wall, faint to full.
    pub(super) marks: [[Color; MARKS]; 2],
    /// The line over a ground floor, faint to full.
    pub(super) fascia: [[Color; MARKS]; 2],
    /// A near low roof's edge, faint to full.
    pub(super) roof: [Color; MARKS],
}

/// Steps from the darkest tree to the lightest.
pub(super) const SHADES: usize = 8;
/// How much the wood's color goes toward the background and then gray
/// for a tree, so it is duller than the dots under it, and darker.
const TREE_QUIET: (f32, f32, f32) = (0.15, 0.05, 0.25);
/// How far a tree's dark side goes toward black.
const TREE_DARK: f32 = 0.4;
/// How far the quiet tree goes back toward the brighter green the trees
/// first had, lit side and dark, so they show on a dark ground.
const TREE_BACK: f32 = 0.5;
/// How far the darkest and the lightest tree go toward black and white.
const TREE_VARY: f32 = 0.16;

/// Steps a near wall's marks take from faint to full.
pub(super) const MARKS: usize = 4;

impl Colors {
    pub(super) fn new(p: &ColorPalette) -> Self {
        let (bg, fg) = (p.background, p.fg);
        // Toward the background is quieter, toward the text louder.
        let quiet = |c, t| mix(c, bg, t);
        let loud = |c, t| mix(c, fg, t);
        let b = p.building;
        let far = quiet(b, 0.55);
        let edge = [quiet(b, 0.15), loud(b, 0.45), loud(b, 0.7)]
            .map(|near| std::array::from_fn(|i| mix(near, far, i as f32 / (FADES - 1) as f32)));
        // Fade a minor road by its contrast, so a road already near the
        // background keeps enough of it.
        let minor = |c, t: f32| quiet(c, t * contrast(c, bg));
        let t = p.building_tall;
        let fades = |full: Color| -> [Color; MARKS] {
            std::array::from_fn(|i| mix(full, bg, 0.6 * (1.0 - i as f32 / (MARKS - 1) as f32)))
        };
        let fascia = fades(loud(b, 0.35));
        // Mixed in 24 bits; without them, the nearest green: the xterm
        // colors nearest a dull dark green are grays.
        let xterm = matches!((p.landuse_wood, bg), (Indexed(_), Indexed(_)));
        let full = Color::Rgb(p.landuse_wood.rgb().map(|c| c as u8));
        let (q, g, d) = TREE_QUIET;
        let tree = mix(mix(mix(full, bg, q), Indexed(243), g), Indexed(16), d);
        let lit = mix(tree, mix(p.landuse_wood, Indexed(77), 0.35), TREE_BACK);
        let dark = mix(
            mix(tree, Indexed(16), TREE_DARK),
            mix(p.landuse_wood, Indexed(22), 0.6),
            TREE_BACK,
        );
        let shades = |c: Color| -> [Color; SHADES] {
            std::array::from_fn(|k| {
                let t = (2.0 * k as f32 / (SHADES - 1) as f32 - 1.0) * TREE_VARY;
                let c = if t < 0.0 {
                    mix(c, Indexed(16), -t)
                } else {
                    mix(c, Indexed(231), t)
                };
                if xterm { Indexed(greenest(c.rgb())) } else { c }
            })
        };
        Colors {
            trees: [shades(lit), shades(dark)],
            marks: [fades(quiet(b, 0.3)), fades(b)],
            fascia: [fascia, fascia],
            // As much louder as the buildings stand out of the background,
            // so a bright map's roofs do not turn black.
            roof: fades(loud(b, 0.8 * contrast(b, bg))),
            bg,
            face: p.building_face,
            water: p.water,
            border: p.muted,
            green: p.landuse_park,
            wood: p.landuse_wood,
            ways: [
                p.waterway,
                p.waterway_deep,
                minor(p.road_path_pedestrian, 0.95),
                minor(p.road_street, 0.75),
                minor(p.road_trunk_primary, 0.5),
                p.road_rail,
                p.road_trunk_primary,
                p.road_motorway,
            ],
            edge,
            faces: [
                [quiet(b, 0.5), quiet(b, 0.45), quiet(b, 0.4)],
                [quiet(b, 0.4), quiet(b, 0.35), quiet(b, 0.15)],
                // On a face of its own color a tower's dots go paler, or
                // it takes theirs.
                if p.building_face != bg {
                    [quiet(t, 0.55), quiet(t, 0.45), quiet(t, 0.3)]
                } else {
                    [quiet(t, 0.15), t, loud(t, 0.3)]
                },
            ],
        }
    }

    pub(super) fn way(&self, way: Way) -> Color {
        self.ways[way as usize]
    }
}

/// The xterm color nearest `rgb` of those more green than red or blue.
fn greenest(rgb: [i32; 3]) -> u8 {
    (16..=255)
        .filter(|&i| {
            let [r, g, b] = xterm_rgb(i);
            g > r && g > b
        })
        .min_by_key(|&i| {
            let near = xterm_rgb(i);
            (0..3).map(|k| (rgb[k] - near[k]).pow(2)).sum::<i32>()
        })
        .expect("xterm has greens")
}

/// Least screen distance between two drawn corners.
pub(super) const CORNER_GAP: f32 = 6.0;

/// How one building is drawn.
pub(super) struct Look {
    /// Color and dither density of the dark and the lit wall.
    walls: [(Color, u8); 2],
    tall: bool,
    pub(super) roof: (Color, u8),
    pub(super) edge: Option<Color>,
    pub(super) verticals: bool,
    pub(super) base: bool,
}

impl Look {
    /// Color and dither density of a wall by its sunlight.
    pub(super) fn wall(&self, light: f32) -> (Color, u8) {
        // Tall walls light up on both sides, so a tower reads as two tones.
        let lit = if self.tall {
            light.abs() > 0.707
        } else {
            light > 0.0
        };
        self.walls[usize::from(lit)]
    }

    /// The same look with every color passed through `f`.
    pub(super) fn tinted(self, f: impl Fn(Color) -> Color) -> Self {
        Look {
            walls: self.walls.map(|(c, d)| (f(c), d)),
            roof: (f(self.roof.0), self.roof.1),
            edge: self.edge.map(&f),
            ..self
        }
    }

    /// Whether the building draws no line and no dot.
    pub(super) fn blank(&self) -> bool {
        self.edge.is_none() && self.roof.1 == 0 && self.walls.iter().all(|w| w.1 == 0)
    }
}

/// Depth, in ground distances, from which a low building shows nothing.
const LOW_GONE: f32 = 1.5;

/// A building's height class: low, mid or tall.
fn class(top: f32, heights: bool) -> usize {
    match top {
        _ if !heights => 0,
        h if h > 90.0 => 2,
        h if h > 35.0 => 1,
        _ => 0,
    }
}

/// Whether a building `top` metres tall, `depth` ground distances away,
/// shows no line and no dot however big it is: a low one far off. It
/// holds as well for any lower and farther.
pub(super) fn gone(top: f32, heights: bool, depth: f32) -> bool {
    class(top, heights) == 0 && depth >= LOW_GONE
}

/// Edges for every building big enough to show one, and dither on the
/// faces, sparser the lower and farther the building, so low-rise blocks
/// stay quiet.
pub(super) fn look(
    b: &Building,
    colors: &Colors,
    depth: f32,
    fade: f32,
    wide: f32,
    rise: f32,
    heights: bool,
) -> Look {
    let class = class(b.top, heights);
    let gone = gone(b.top, heights, depth);
    let size = wide.max(rise);
    // Far low-rise would be a carpet of edges with nothing to read in it.
    let shown = !gone && (class > 0 || size >= 6.0);
    let edge = shown.then(|| {
        // Low blocks dim sooner, so the tall ones stand out of them.
        let fade = if class == 0 {
            (depth - 0.6).clamp(0.0, 0.9) / 0.9
        } else {
            fade
        };
        colors.edge[class][(fade * (FADES - 1) as f32).round() as usize]
    });
    let faces = colors.faces[class];
    // Eighths for dark wall, lit wall and roof.
    let mut dens: [u8; 3] = match class {
        _ if gone => [0, 0, 0],
        2 => [1, 2, 3],
        1 => [1, 2, 2],
        _ if b.top > 15.0 && depth < 1.3 && size > 8.0 => [0, 0, 1],
        _ => [0, 0, 0],
    };
    if fade > 0.5 {
        dens = dens.map(|d| d.saturating_sub(1));
    }
    Look {
        walls: [(faces[0], dens[0]), (faces[1], dens[1])],
        tall: class == 2,
        roof: (faces[2], dens[2]),
        edge,
        verticals: rise > 3.0 && (class > 0 || rise > 10.0),
        base: rise > 4.0 && (class > 0 || size > 16.0) && depth < 1.6,
    }
}

#[cfg(test)]
mod tests {
    use super::super::camera::Bounds;
    use super::*;
    use crate::theme::{BRIGHT, DARK};

    #[test]
    fn a_tree_keeps_green_enough_to_show_on_the_dark_ground() {
        let trees = Colors::new(&DARK.in_3d(true)).trees;
        let green = |c: Color| c.rgb()[1];
        let (lit, dark) = (trees[0][SHADES / 2], trees[1][SHADES / 2]);
        assert!(green(lit) >= 135 && green(dark) >= 95, "{lit:?} {dark:?}");
    }

    #[test]
    fn trees_stay_green_with_and_without_24_bit_colors() {
        for p in [DARK, BRIGHT] {
            for truecolor in [false, true] {
                let trees = Colors::new(&p.in_3d(truecolor)).trees;
                for c in trees.as_flattened() {
                    let [r, g, b] = c.rgb();
                    assert!(g > r && g > b, "{truecolor} {c:?}");
                    assert_eq!(matches!(c, Indexed(_)), !truecolor, "{c:?}");
                }
                // Xterm's steps can be coarser than the trees' differences.
                assert!(!truecolor || trees[0][0] != trees[0][SHADES - 1]);
            }
        }
    }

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

    /// The dark style on a black ground, as these colors were picked for.
    fn on_black() -> ColorPalette {
        ColorPalette {
            background: Indexed(16),
            ground: Indexed(16),
            building_face: Indexed(16),
            building: Indexed(103),
            building_edge: Indexed(103),
            ..DARK
        }
    }

    #[test]
    fn height_classes_pick_their_colors() {
        let dark = Colors::new(&on_black());
        let tall = look(&building(120.0), &dark, 1.0, 0.0, 10.0, 10.0, true);
        assert_eq!(tall.roof, (Indexed(110), 3));
        assert_eq!(tall.wall(0.9), (Indexed(67), 2));
        assert_eq!(tall.wall(-0.9), (Indexed(67), 2));
        assert_eq!(tall.wall(0.1), (Indexed(60), 1));
        let mid = look(&building(60.0), &dark, 1.0, 0.0, 10.0, 10.0, true);
        assert_eq!(mid.roof, (Indexed(244), 2));
        assert_eq!(mid.wall(-0.9), (Indexed(240), 1));
        let low = look(&building(10.0), &dark, 1.0, 0.0, 10.0, 10.0, true);
        assert_eq!(low.roof, (Indexed(240), 0));
    }

    #[test]
    fn without_heights_every_building_is_low() {
        let l = look(
            &building(120.0),
            &Colors::new(&on_black()),
            2.0,
            0.0,
            3.0,
            3.0,
            false,
        );
        assert_eq!(l.edge, None);
        assert_eq!(l.roof, (Indexed(240), 0));
    }

    #[test]
    fn tall_buildings_take_building_tall() {
        let p = ColorPalette {
            building_tall: Indexed(9),
            ..on_black()
        };
        let tall = look(
            &building(120.0),
            &Colors::new(&p),
            1.0,
            0.0,
            10.0,
            10.0,
            true,
        );
        assert_eq!(tall.wall(0.9).0, Indexed(9));
    }

    #[test]
    fn minor_roads_stay_visible_and_quieter_than_main_ones() {
        for p in [DARK, BRIGHT] {
            let c = Colors::new(&p);
            let seen = |w| contrast(c.way(w), p.background);
            let [path, street, tertiary] = [Way::Path, Way::Street, Way::Tertiary].map(seen);
            assert!(
                path < street && street < tertiary,
                "{path} {street} {tertiary}"
            );
            assert!(tertiary < seen(Way::Main).max(seen(Way::Motorway)));
            assert!(path > 0.2, "{path}");
        }
    }

    #[test]
    fn edges_fade_toward_the_background_and_stand_out_of_it() {
        for p in [DARK, BRIGHT] {
            let c = Colors::new(&p);
            for class in &c.edge {
                assert!(class.iter().all(|&e| e != p.background), "{class:?}");
            }
            let tall = look(&building(120.0), &c, 1.0, 0.0, 10.0, 10.0, true);
            let far = look(&building(120.0), &c, 3.0, 1.0, 10.0, 10.0, true);
            assert_eq!(tall.edge, Some(c.edge[2][0]));
            assert_eq!(far.edge, Some(c.edge[2][FADES - 1]));
        }
    }
}
