use super::super::cover;
use super::super::fog::{Far, Fog};
use super::super::pack;
use super::super::record::{Edge, MOUTH, ROAD_FADE};
use super::super::terrain::{self, Ridges};
use super::*;
use crate::map::render::frame::MapCell;
use crate::theme::Indexed;

const BLANK: char = '\u{2800}';

fn layers(w: usize, h: usize) -> Layers {
    let mut l = Layers::default();
    l.reset(w, h);
    l
}

fn rect(x0: f32, y0: f32, x1: f32, y1: f32) -> Vec<Vec<(f32, f32)>> {
    vec![vec![(x0, y0), (x1, y0), (x1, y1), (x0, y1)]]
}

/// A flat plane at inverse depth `near`.
fn flat(near: f32) -> Option<[f32; 3]> {
    Some([0.0, 0.0, near])
}

fn horizontal(y: f32, near: f32, id: u32) -> Edge {
    Edge {
        a: (0.0, y, near),
        b: (39.9, y, near),
        color: Indexed(250),
        id,
    }
}

fn row(cells: &[MapCell], r: usize) -> &[MapCell] {
    &cells[r * 20..(r + 1) * 20]
}

/// 40x20 dots of flat ground under `sky` rows of sky, packed with a
/// sky of color 24 drawn in blocks or not.
fn under_sky(sky: usize, draw: impl Fn(&mut Layers), blocks: bool) -> Vec<MapCell> {
    let mut l = layers(40, 20);
    l.sky = sky;
    draw(&mut l);
    let sky = super::super::sky::Paint::with_rows(vec![Indexed(24); 5], blocks);
    pack::cells(&l.dots(), Indexed(16), Indexed(16), Some(&sky))
}

#[test]
fn the_skyline_is_a_block_in_the_grounds_color_on_the_sky() {
    let cells = under_sky(6, |_| {}, true);
    for c in row(&cells, 0) {
        assert_eq!((c.ch, c.bg), (BLANK, Indexed(24)), "sky");
    }
    // Dot rows 4 and 5 sky, 6 and 7 ground: the lower half.
    for c in row(&cells, 1) {
        assert_eq!(
            (c.ch, c.fg, c.bg),
            ('▄', Indexed(16), Indexed(24)),
            "skyline"
        );
    }
    for c in row(&cells, 2) {
        assert_eq!(c.bg, Indexed(16), "ground");
    }
}

#[test]
fn a_slope_gets_eighths_and_a_wall_quadrants() {
    let cells = under_sky(
        8,
        |l| {
            // Ground up to dot row 5 left of x 20, to row 7 right of it.
            l.fill(&rect(0.0, 5.0, 20.0, 20.0), flat(1.0), Indexed(61), 0, 1);
            l.fill(&rect(20.0, 7.0, 40.0, 20.0), flat(1.0), Indexed(61), 0, 2);
        },
        true,
    );
    let r = row(&cells, 1);
    assert_eq!(r[5].ch, '▆', "three dot rows of ground: six eighths");
    assert_eq!(r[15].ch, '▂', "one dot row of ground: two eighths");
    assert_eq!(r[9].ch, '▅', "next to the step: between");
    assert_eq!(r[10].ch, '▂');
}

#[test]
fn roads_and_models_keep_their_dots_on_the_skyline() {
    let road = under_sky(
        6,
        |l| l.ground_line((0.0, 6.5), (39.9, 6.5), Indexed(222)),
        true,
    );
    assert!(
        row(&road, 1)
            .iter()
            .all(|c| c.ch != '▄' && c.fg == Indexed(222))
    );
    let model = under_sky(
        6,
        |l| l.mark_line((0.0, 5.5), (39.9, 5.5), Indexed(14)),
        true,
    );
    assert!(
        row(&model, 1)
            .iter()
            .all(|c| c.ch != '▄' && c.fg == Indexed(14))
    );
    assert!(row(&model, 1).iter().all(|c| c.bg == Indexed(24)));
}

#[test]
fn a_model_behind_a_nearer_face_shows_on_no_dots() {
    let mut l = layers(40, 20);
    l.fill(&rect(0.0, 0.0, 20.0, 20.0), flat(1.0), Indexed(250), 8, 7);
    l.model_line((5.0, 10.5, 0.5), (35.0, 10.5, 0.5), Indexed(14), false);
    let shown: Vec<_> = l.model_dots().iter().map(|i| i % 40).collect();
    assert!(shown.iter().all(|&x| x >= 20), "{shown:?}");
    assert!(shown.contains(&30));
}

/// A model's face over dots 4 to 20 across and 4 to 12 down, in
/// color 30.
fn model_square(l: &mut Layers) {
    let (a, b) = ((4.0, 4.0, 0.5), (20.0, 12.0, 0.5));
    l.model_face([a, (20.0, 4.0, 0.5), b], Indexed(30));
    l.model_face([a, b, (4.0, 12.0, 0.5)], Indexed(30));
}

#[test]
fn a_models_face_hides_the_lines_behind_it() {
    let mut l = layers(40, 16);
    model_square(&mut l);
    l.model_line((0.0, 8.5, 0.25), (39.0, 8.5, 0.25), Indexed(14), true);
    assert_eq!(l.over[8 * 40 + 10], Color::NONE);
    assert_eq!(l.over[8 * 40 + 30], Indexed(14));
}

#[test]
fn with_sextants_lines_beside_faces_join_them_and_lines_apart_stay() {
    for sextants in [true, false] {
        let mut l = layers(40, 16);
        l.sextants = sextants;
        model_square(&mut l);
        // Down the face's right edge, a dot outside it, and on from
        // there to x 30.
        l.model_line((20.5, 4.5, 0.5), (20.5, 11.5, 0.5), Indexed(14), true);
        l.model_line((20.5, 6.5, 0.5), (30.5, 6.5, 0.5), Indexed(14), true);
        l.model_line((30.5, 14.5, 0.5), (38.5, 14.5, 0.5), Indexed(14), true);
        grow_shapes(&mut [&mut l]);
        let at = |x: usize, y: usize| (l.over[y * 40 + x], l.mface[y * 40 + x]);
        if sextants {
            assert_eq!(at(20, 8), (Color::NONE, Indexed(30)));
            assert_eq!(at(30, 6), (Color::NONE, Indexed(30)));
        } else {
            assert_eq!(at(20, 8), (Indexed(14), Color::NONE));
        }
        assert_eq!(at(34, 14), (Indexed(14), Color::NONE), "apart");
    }
}

#[test]
fn a_shape_grows_across_strips_as_on_one() {
    let draw = |l: &mut Layers| {
        l.sextants = true;
        model_square(l);
        l.model_line((20.5, 6.5, 0.5), (30.5, 6.5, 0.5), Indexed(14), true);
        // On from there down into the strip below.
        l.model_line((30.5, 6.5, 0.5), (30.5, 14.5, 0.5), Indexed(14), true);
    };
    let mut whole = layers(40, 16);
    draw(&mut whole);
    grow_shapes(&mut [&mut whole]);
    assert_eq!(whole.mface[12 * 40 + 30], Indexed(30));
    let mut strips = [0..8, 8..16].map(|rows| {
        let mut l = Layers::default();
        l.reset_strip(40, 16, rows);
        draw(&mut l);
        l
    });
    let [a, b] = &mut strips;
    grow_shapes(&mut [a, b]);
    for l in &strips {
        let dots = l.base..l.base + l.over.len();
        assert!(l.over == whole.over[dots.clone()], "{:?}", l.strip);
        assert!(l.mface == whole.mface[dots], "{:?}", l.strip);
    }
}

#[test]
fn with_sextants_a_models_outline_is_sextants_of_its_fill() {
    let sextant = |c: &MapCell| ('\u{1FB00}'..='\u{1FB3B}').contains(&c.ch) || "▌▐█".contains(c.ch);
    for sextants in [true, false] {
        let mut l = layers(40, 16);
        l.sextants = sextants;
        l.model_face(
            [(4.0, 2.0, 0.5), (36.0, 2.0, 0.5), (4.0, 14.0, 0.5)],
            Indexed(30),
        );
        let cells = pack::cells(&l.dots(), Indexed(0), Indexed(0), None);
        let blocks = cells.iter().filter(|c| sextant(c)).count();
        let dots = cells
            .iter()
            .filter(|c| c.fg == Indexed(30) && ('\u{2801}'..='\u{28ff}').contains(&c.ch))
            .count();
        if sextants {
            assert!(blocks > 3 && dots == 0, "{blocks} {dots}");
            assert!(
                cells
                    .iter()
                    .filter(|c| sextant(c))
                    .all(|c| c.fg == Indexed(30))
            );
        } else {
            assert!(blocks == 0 && dots > 3, "{blocks} {dots}");
        }
    }
}

#[test]
fn a_models_outline_on_the_sky_keeps_the_skys_color_behind() {
    let cells = under_sky(
        20,
        |l| {
            l.sextants = true;
            l.model_face(
                [(4.0, 2.0, 0.5), (36.0, 2.0, 0.5), (4.0, 14.0, 0.5)],
                Indexed(30),
            );
        },
        true,
    );
    let outline: Vec<_> = cells
        .iter()
        .filter(|c| ('\u{1FB00}'..='\u{1FB3B}').contains(&c.ch))
        .collect();
    assert!(!outline.is_empty());
    assert!(
        outline
            .iter()
            .all(|c| c.fg == Indexed(30) && c.bg == Indexed(24))
    );
}

#[test]
fn a_roof_keeps_its_line_on_the_skyline() {
    let roof = under_sky(6, |l| l.edge(&horizontal(5.5, 1.0, 7)), true);
    for c in row(&roof, 1) {
        assert_eq!((c.fg, c.bg), (Indexed(250), Indexed(24)));
        assert!(c.ch != '▄');
    }
}

#[test]
fn without_blocks_the_skyline_keeps_its_braille_on_the_sky() {
    let cells = under_sky(6, |_| {}, false);
    for c in row(&cells, 1) {
        assert_eq!((c.ch, c.bg), (BLANK, Indexed(24)));
    }
}

#[test]
fn an_empty_cell_all_sky_is_an_upper_half_in_two_colors() {
    let mut l = layers(40, 20);
    l.sky = 6;
    l.mark_line((0.0, 1.5), (9.9, 1.5), Indexed(14));
    let sky = super::super::sky::Paint::with_halves(
        vec![Indexed(24); 5],
        vec![[Indexed(23), Indexed(25)]; 5],
    );
    let cells = pack::cells(&l.dots(), Indexed(16), Indexed(16), Some(&sky));
    for c in &row(&cells, 0)[5..] {
        assert_eq!((c.ch, c.fg, c.bg), ('▀', Indexed(23), Indexed(25)));
    }
    for c in &row(&cells, 0)[..5] {
        assert!(('\u{2801}'..='\u{28ff}').contains(&c.ch), "{c:?}");
        assert_eq!(
            (c.fg, c.bg),
            (Indexed(14), Indexed(24)),
            "a line on the sky"
        );
    }
    for c in row(&cells, 1) {
        assert_eq!(
            (c.ch, c.fg, c.bg),
            ('▄', Indexed(16), Indexed(24)),
            "skyline"
        );
    }
}

#[test]
fn a_near_face_hides_a_far_line() {
    let mut l = layers(40, 20);
    l.fill(&rect(8.0, 0.0, 24.0, 20.0), flat(1.0), Indexed(61), 0, 1);
    l.edge(&horizontal(9.5, 0.5, 2));
    let cells = pack::cells(&l.dots(), Indexed(0), Indexed(0), None);
    let r = row(&cells, 2);
    assert!(r[4..12].iter().all(|c| c.ch == BLANK), "covered span");
    assert!(r[..4].iter().all(|c| c.ch != BLANK), "left of the face");
    assert!(r[12..].iter().all(|c| c.ch != BLANK), "right of the face");
}

#[test]
fn a_line_nearer_than_the_face_shows() {
    let mut l = layers(40, 20);
    l.fill(&rect(8.0, 0.0, 24.0, 20.0), flat(1.0), Indexed(61), 0, 1);
    l.edge(&horizontal(9.5, 2.0, 2));
    let cells = pack::cells(&l.dots(), Indexed(0), Indexed(0), None);
    assert!(
        row(&cells, 2)
            .iter()
            .all(|c| c.ch != BLANK && c.fg == Indexed(250))
    );
}

#[test]
fn a_face_shows_its_own_edges() {
    let mut l = layers(40, 20);
    l.fill(&rect(8.0, 0.0, 24.0, 20.0), flat(1.0), Indexed(61), 0, 7);
    l.edge(&horizontal(9.5, 0.5, 7));
    let cells = pack::cells(&l.dots(), Indexed(0), Indexed(0), None);
    assert!(row(&cells, 2)[4..12].iter().all(|c| c.ch != BLANK));
}

#[test]
fn density_eight_sets_every_dot_and_zero_none() {
    let mut l = layers(40, 20);
    l.fill(&rect(0.0, 0.0, 20.0, 20.0), flat(1.0), Indexed(61), 8, 1);
    l.fill(&rect(20.0, 0.0, 40.0, 20.0), flat(1.0), Indexed(67), 0, 2);
    let cells = pack::cells(&l.dots(), Indexed(0), Indexed(0), None);
    for r in 0..5 {
        for c in row(&cells, r)[..10].iter() {
            assert_eq!((c.ch, c.fg, c.bg), ('\u{28ff}', Indexed(61), Indexed(0)));
        }
        assert!(row(&cells, r)[10..].iter().all(|c| c.ch == BLANK));
    }
}

#[test]
fn cells_cover_the_canvas_in_braille() {
    let cells = pack::cells(&layers(40, 20).dots(), Indexed(0), Indexed(0), None);
    assert_eq!(cells.len(), 20 * 5);
    assert!(
        cells
            .iter()
            .all(|c| ('\u{2800}'..='\u{28ff}').contains(&c.ch) && c.bg == Indexed(0))
    );
}

#[test]
fn rings_off_the_canvas_do_not_panic() {
    let mut l = layers(40, 20);
    let ring = vec![vec![
        (-30.0, -10.0),
        (90.0, 5.0),
        (50.0, 70.0),
        (-5.0, 25.0),
    ]];
    l.fill(&ring, flat(1.0), Indexed(61), 4, 1);
    l.fill(&ring, None, Indexed(31), 2, 0);
    l.edge(&Edge {
        a: (-50.0, -50.0, 1.0),
        b: (100.0, 80.0, 1.0),
        color: Indexed(250),
        id: 3,
    });
    l.ground_line((-10.0, 30.0), (60.0, -4.0), Indexed(215));
    assert_eq!(
        pack::cells(&l.dots(), Indexed(0), Indexed(0), None).len(),
        100
    );
}

/// Far ground over 40x40 dots: inverse depth by row, 0 for sky.
fn far_ground(g: impl Fn(usize) -> f32) -> Layers {
    let mut l = layers(40, 40);
    for r in 0..40 {
        for x in 0..40 {
            l.ground[r * 40 + x] = g(r);
        }
    }
    l
}

const FAR: Far = Far {
    seam: 1e-3,
    horizon: 1e-6,
};

const RIDGE: Ridges = Ridges {
    jump: 0.06,
    min_len: 1,
    relief: 0.0,
};

fn outline(l: &mut Layers, color: Color, near: Option<Ridges>, far: Option<(Far, Ridges)>) {
    let o = Outlines {
        near,
        far,
        ball: false,
    };
    l.outline(&o);
    silhouettes(&mut [l], color, &o);
}

fn outlined(l: &Layers) -> usize {
    l.line.iter().filter(|&&c| c != Indexed(0)).count()
}

#[test]
fn a_plain_near_the_horizon_gets_no_outline() {
    // A plane: inverse depth falls linearly up the screen, fast
    // against itself near the horizon (row 0).
    let mut l = far_ground(|r| 2e-6 * (r as f32 + 1.0));
    outline(&mut l, Indexed(9), Some(RIDGE), Some((FAR, RIDGE)));
    assert_eq!(outlined(&l), 0);
}

#[test]
fn a_far_ridge_over_farther_ground_is_outlined() {
    // A ridge at rows 20 and below hides ground twice as far.
    let mut l = far_ground(|r| if r >= 20 { 2e-5 } else { 1e-5 });
    outline(&mut l, Indexed(9), None, Some((FAR, RIDGE)));
    assert!(outlined(&l) >= 38, "{}", outlined(&l));
    // Unless the outline spans too little elevation.
    let mut l = far_ground(|r| if r >= 20 { 2e-5 } else { 1e-5 });
    let flat = Ridges {
        relief: 200.0,
        ..RIDGE
    };
    outline(&mut l, Indexed(9), None, Some((FAR, flat)));
    assert_eq!(outlined(&l), 0);
    for (i, e) in l.elev.iter_mut().enumerate() {
        *e = (i % 40 * 20) as u16;
    }
    outline(&mut l, Indexed(9), None, Some((FAR, flat)));
    assert!(outlined(&l) >= 38, "a range rising 800 m along it");
    // Without far terrain, only the near rule counts: none here.
    let mut l = far_ground(|r| if r >= 20 { 2e-5 } else { 1e-5 });
    outline(&mut l, Indexed(9), None, None);
    assert_eq!(outlined(&l), 0);
}

const HAZE: Haze = Haze {
    water: Indexed(69),
    land: Indexed(65),
    sky: Indexed(60),
};

/// Far ground over 40x40 dots from row 8 down, water on the left
/// half and land on the right, nearer down the screen.
fn far_plain() -> Layers {
    let mut l = far_ground(|r| if r < 8 { 0.0 } else { 1e-5 * (r - 7) as f32 });
    for i in 0..l.cover.len() {
        l.cover[i] = if i % 40 < 20 { cover::WATER } else { 0 };
    }
    l
}

/// Clear at the bottom row (3125 m), thickest at the top (100 km).
const FOG: Fog = Fog {
    start: 4e3,
    end: 1e5,
};

#[test]
fn far_ground_gets_water_and_land_dots_thinning_with_the_fog() {
    let mut l = far_plain();
    l.far_ground(FAR.seam, FOG, &HAZE);
    let dots = |rows: std::ops::Range<usize>, cols: std::ops::Range<usize>| {
        rows.flat_map(|r| cols.clone().map(move |x| r * 40 + x))
            .filter(|&i| l.dens[i] > 0)
            .count()
    };
    // Far (top) rows keep fewer dots than near ones, land fewer than water.
    assert!(dots(8..16, 0..20) < dots(32..40, 0..20));
    assert!(dots(32..40, 20..40) < dots(32..40, 0..20));
    assert!(dots(32..40, 20..40) > 0);
    // Water stays water colored, the farthest tinted toward the sky.
    let near: Vec<Color> = (0..20)
        .map(|x| l.face[39 * 40 + x])
        .filter(|&c| c != Indexed(0))
        .collect();
    assert!(near.iter().all(|&c| c == HAZE.water), "{near:?}");
    let far: Vec<Color> = (0..20)
        .map(|x| l.face[8 * 40 + x])
        .filter(|&c| c != Indexed(0))
        .collect();
    assert!(far.iter().all(|&c| c != HAZE.water), "{far:?}");
    assert!(
        l.face[..8 * 40].iter().all(|&c| c == Indexed(0)),
        "no ground in the sky"
    );
}

/// Near terrain over 40x40 dots at `metres`, every dot lit `shade`.
fn lit_ground(metres: u16, shade: u8) -> Layers {
    let mut l = far_ground(|_| 1.0);
    l.elev.fill(metres);
    l.shade.fill(shade);
    l.shade_dots(&terrain::Colors::new(&crate::theme::DARK), 1.0, None);
    l
}

fn dotted(l: &Layers) -> usize {
    l.dens.iter().filter(|&&d| d > 0).count()
}

#[test]
fn lit_snow_keeps_fewer_dots_the_more_it_faces_the_light() {
    let all = lit_ground(4000, 0)
        .ground
        .iter()
        .filter(|&&g| g != 0.0)
        .count();
    assert_eq!(
        dotted(&lit_ground(4000, 166)),
        all,
        "as lit as dotted ground"
    );
    let flat = dotted(&lit_ground(4000, terrain::FLAT));
    assert!(
        (all * 2 / 5..all * 3 / 4).contains(&flat),
        "{flat} of {all}"
    );
    assert!(dotted(&lit_ground(4000, 190)) < flat);
    assert_eq!(dotted(&lit_ground(4000, 230)), 0, "facing the light");
    assert_eq!(dotted(&lit_ground(2000, 170)), 0, "bare lit ground");
    let shaded = lit_ground(4000, 100);
    assert_eq!(dotted(&shaded), all);
    assert!(shaded.dens.iter().all(|&d| d == 2), "shaded snow as before");
}

#[test]
fn far_ground_without_its_water_yet_stays_blank() {
    let mut l = far_plain();
    l.cover.fill(cover::UNKNOWN);
    l.far_ground(FAR.seam, FOG, &HAZE);
    assert!(l.dens.iter().all(|&d| d == 0));
}

#[test]
fn the_horizon_is_drawn_with_haze_above_it() {
    let mut l = far_plain();
    let tops = ground_tops(&[&mut l]);
    l.horizon(&tops, 1.0, FOG, &HAZE);
    // Row 8 is the top of the ground; water left, land right.
    for x in 0..40 {
        assert_ne!(l.line[8 * 40 + x], Indexed(0), "{x}");
    }
    assert!(
        l.line[9 * 40..].iter().all(|&c| c == Indexed(0)),
        "only the top"
    );
    let sky = (4..8)
        .flat_map(|r| (0..40).map(move |x| r * 40 + x))
        .filter(|&i| l.face[i] == HAZE.sky && l.dens[i] > 0)
        .count();
    assert!(sky > 0 && sky < 4 * 40, "{sky}");
    assert!(l.dens[..4 * 40].iter().all(|&d| d == 0), "haze stays low");
    // A top nearer than `from` is not the horizon.
    let mut l = far_plain();
    let tops = ground_tops(&[&mut l]);
    l.horizon(&tops, 1e6, FOG, &HAZE);
    assert!(l.line.iter().all(|&c| c == Indexed(0)));
}

/// A far road across each row of `far_plain`, `cut` its fog limit.
fn far_road(l: &mut Layers, r: usize, cut: f32) {
    let g = l.ground[r * 40];
    let y = r as f32 + 0.5;
    l.far_roads(
        &[((0.0, y, g), (40.0, y, g), Indexed(214), cut)],
        FOG,
        HAZE.sky,
        ROAD_FADE,
    );
}

fn drawn(l: &Layers, r: usize) -> Vec<Color> {
    l.line[r * 40..(r + 1) * 40]
        .iter()
        .copied()
        .filter(|&c| c != Indexed(0))
        .collect()
}

#[test]
fn far_roads_pale_with_the_fog_then_thin_out_and_stop() {
    let mut l = far_plain();
    for r in 8..40 {
        far_road(&mut l, r, 0.6);
    }
    let fog = |r: usize| FOG.at(1.0 / l.ground[r * 40]);
    // Clear of the fog at the bottom, in its own color.
    assert!(fog(39) < 0.01);
    assert_eq!(drawn(&l, 39), vec![Indexed(214); 40]);
    // Paler farther up, whole until the fog nears the road's end.
    let pale = (8..40).find(|&r| fog(r) < 0.6 * (1.0 - ROAD_FADE)).unwrap();
    assert_eq!(drawn(&l, pale).len(), 40);
    assert!(drawn(&l, pale).iter().all(|&c| c != Indexed(214)));
    // Thinner past that, none past its end.
    let thin = (8..40)
        .filter(|&r| (0.6 * (1.0 - ROAD_FADE)..0.6).contains(&fog(r)))
        .map(|r| drawn(&l, r).len())
        .collect::<Vec<_>>();
    assert!(thin.iter().any(|&n| n > 0 && n < 40), "{thin:?}");
    for r in (8..40).filter(|&r| fog(r) >= 0.6) {
        assert!(drawn(&l, r).is_empty(), "row {r}");
    }
    // A smaller road stops sooner.
    let mut l = far_plain();
    let r = (8..40).find(|&r| (0.31..0.5).contains(&fog(r))).unwrap();
    far_road(&mut l, r, 0.3);
    assert!(drawn(&l, r).is_empty());
}

#[test]
fn far_roads_hide_behind_nearer_terrain_and_stay_out_of_the_sky() {
    let mut l = far_plain();
    let g = l.ground[39 * 40];
    // Farther than the ground at the bottom row: behind it.
    l.far_roads(
        &[(
            (0.0, 39.5, g * 0.5),
            (40.0, 39.5, g * 0.5),
            Indexed(214),
            1.0,
        )],
        FOG,
        HAZE.sky,
        ROAD_FADE,
    );
    assert!(drawn(&l, 39).is_empty());
    l.far_roads(
        &[((0.0, 2.5, g), (40.0, 2.5, g), Indexed(214), 1.0)],
        FOG,
        HAZE.sky,
        ROAD_FADE,
    );
    assert!(drawn(&l, 2).is_empty());
}

#[test]
fn ceil_and_floor_match_the_float_ones() {
    let edge = [
        0.0,
        -0.0,
        0.5,
        -0.5,
        1.0,
        -1.0,
        1.5,
        -1.5,
        199.5,
        8_388_607.5,
        3e9,
        -3e9,
        1e30,
        -1e30,
    ];
    let odd = [f32::INFINITY, f32::NEG_INFINITY, f32::NAN];
    let steps = (-4000..4000).map(|i| i as f32 * 0.1 + 0.05);
    for v in edge.into_iter().chain(odd).chain(steps) {
        assert_eq!(ceil(v), v.ceil() as isize, "{v}");
        assert_eq!(floor(v), v.floor() as isize, "{v}");
    }
}

#[test]
fn an_empty_canvas_does_not_panic() {
    let mut l = layers(0, 0);
    l.fill(&rect(-1.0, -1.0, 3.0, 3.0), flat(1.0), Indexed(61), 4, 1);
    l.edge(&horizontal(1.0, 1.0, 2));
    l.ground_line((0.0, 0.0), (5.0, 5.0), Indexed(215));
    l.far_roads(
        &[((0.0, 0.0, 1.0), (5.0, 5.0, 1.0), Indexed(214), 1.0)],
        FOG,
        Indexed(60),
        ROAD_FADE,
    );
    assert!(pack::cells(&l.dots(), Indexed(0), Indexed(0), None).is_empty());
}

#[test]
fn raised_roads_stand_over_the_sky_and_hide_behind_what_is_nearer() {
    let mut l = far_plain();
    l.near.copy_from_slice(&l.ground);
    let g = l.ground[39 * 40];
    let raised = |l: &mut Layers, y: f32, inv: f32| {
        let road = ((0.0, y, inv), (40.0, y, inv), Indexed(214), 1.0);
        l.raised_road(&road, FOG, ROAD_FADE, &mut Tints::new(HAZE.sky));
    };
    raised(&mut l, 39.5, g * 0.5);
    assert!(drawn(&l, 39).is_empty(), "behind the ground");
    raised(&mut l, 38.5, g * 2.0);
    assert_eq!(drawn(&l, 38).len(), 40, "before the ground");
    raised(&mut l, 2.5, g);
    assert_eq!(drawn(&l, 2).len(), 40, "over the sky");
}

#[test]
fn an_opened_mouth_shows_what_stands_in_its_bore_and_the_bores_lines_only_in_it() {
    let mut l = layers(40, 20);
    // The hill's face on dots 24 to 40, a mouth's face on 8 to 24, both in front.
    l.fill(&rect(24.0, 0.0, 40.0, 20.0), flat(1.0), Indexed(61), 8, 3);
    l.fill(
        &rect(8.0, 0.0, 24.0, 20.0),
        flat(1.0),
        Indexed(16),
        8,
        MOUTH | 2,
    );
    l.open_mouths();
    l.model_line((0.0, 10.5, 0.5), (39.9, 10.5, 0.5), Indexed(14), false);
    let shown: Vec<_> = l.model_dots().iter().map(|i| i % 40).collect();
    assert!(shown.contains(&4) && shown.contains(&16), "{shown:?}");
    assert!(
        shown.iter().all(|&x| x < 24),
        "hidden by the hill: {shown:?}"
    );
    // A car in the mouth, in front of the bore's lines.
    l.model_face(
        [(12.0, 4.0, 0.5), (16.0, 4.0, 0.5), (16.0, 7.0, 0.5)],
        Indexed(30),
    );
    l.model_face(
        [(12.0, 4.0, 0.5), (16.0, 7.0, 0.5), (12.0, 7.0, 0.5)],
        Indexed(30),
    );
    l.bore = Bore::Outside;
    l.mark_line((0.0, 5.5), (39.9, 5.5), Indexed(222));
    let lit: Vec<_> = (0..40)
        .filter(|&x| l.over[5 * 40 + x] == Indexed(222))
        .collect();
    assert_eq!(lit, (8..12).chain(16..24).collect::<Vec<_>>());
    // From inside, everywhere but behind the car.
    l.bore = Bore::Inside;
    l.mark_line((0.0, 6.5), (39.9, 6.5), Indexed(222));
    let lit: Vec<_> = (0..40)
        .filter(|&x| l.over[6 * 40 + x] == Indexed(222))
        .collect();
    assert_eq!(lit, (0..12).chain(16..40).collect::<Vec<_>>());
}

#[test]
fn a_bores_floor_fills_only_opened_mouths_while_it_is_seen_from_outside() {
    let mut l = layers(40, 20);
    l.fill(&rect(24.0, 0.0, 40.0, 20.0), flat(1.0), Indexed(61), 8, 3);
    l.fill(
        &rect(8.0, 0.0, 24.0, 20.0),
        flat(1.0),
        Indexed(16),
        8,
        MOUTH | 2,
    );
    // A mouth's face behind the terrain is not opened.
    l.fill(
        &rect(0.0, 0.0, 8.0, 20.0),
        flat(0.5),
        Indexed(16),
        8,
        MOUTH | 4,
    );
    l.ground[..].fill(0.8);
    l.open_mouths();
    l.bore = Bore::Outside;
    l.fill_floor(
        &rect(0.0, 0.0, 40.0, 20.0),
        [0.0, 0.0, 0.6],
        Indexed(250),
        8,
    );
    let floor: Vec<_> = (0..40)
        .filter(|&x| l.face[10 * 40 + x] == Indexed(250))
        .collect();
    assert_eq!(floor, (8..24).collect::<Vec<_>>());
    l.mark_line((0.0, 5.5), (39.9, 5.5), Indexed(222));
    let lit: Vec<_> = (0..40)
        .filter(|&x| l.over[5 * 40 + x] == Indexed(222))
        .collect();
    assert_eq!(lit, (8..24).collect::<Vec<_>>(), "over the floor too");
}
