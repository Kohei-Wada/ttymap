//! Place and station names at their projected spot, nearer ones first.

use crate::theme::Color;
use std::collections::HashMap;
use std::collections::HashSet;
use std::sync::Arc;
use std::time::{Duration, Instant};

use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use super::camera::{Anchor, Camera, Placement, clip};
use super::scene::{Label, Scene};
use crate::geo;
use crate::map::render::frame::{FrameLabel, MapCell};
use crate::map::render::label::{Pieces, RoadNames, densify, follow};

/// Labels farther than this, in camera distances, crowd the horizon.
const LABEL_FAR: f32 = 1.6;
/// Street names farther than this, in camera distances, are left out.
const ROAD_NAME_FAR: f32 = 1.0;
/// Cells and rows a label keeps clear of a model. One a model kept off
/// comes back once it has been clear by HELD_GAP for HOLD, so that a
/// rocking wing does not make it blink.
const MODEL_GAP: (usize, usize) = (3, 1);
const HELD_GAP: (usize, usize) = (6, 2);
const HOLD: Duration = Duration::from_secs(3);

/// The cells models show on, which labels keep clear of.
pub(super) struct Models {
    cols: usize,
    rows: usize,
    on: Vec<bool>,
}

impl Models {
    /// The cells of `cols` by `rows` that canvas dots `dots`, `w` a row,
    /// fall in.
    pub(super) fn new(
        cols: usize,
        rows: usize,
        w: usize,
        dots: impl Iterator<Item = usize>,
    ) -> Self {
        let mut on = Vec::new();
        for i in dots {
            let (r, c) = (i / w / 4, i % w / 2);
            if r < rows && c < cols {
                on.resize(cols * rows, false);
                on[r * cols + c] = true;
            }
        }
        Self { cols, rows, on }
    }

    /// Whether a model shows within `gap` of cells `a..b` of `row`.
    fn near(&self, row: usize, a: usize, b: usize, gap: (usize, usize)) -> bool {
        if self.on.is_empty() {
            return false;
        }
        let (a, b) = (a.saturating_sub(gap.0), (b + gap.0).min(self.cols));
        let rows = row.saturating_sub(gap.1)..(row + gap.1 + 1).min(self.rows);
        rows.into_iter()
            .any(|r| self.on[r * self.cols + a..r * self.cols + b].contains(&true))
    }
}

pub(super) struct Projected<'a> {
    label: &'a Label,
    depth: f32,
    /// Meters east and north of the center.
    ground: [f32; 2],
    /// Screen position in dots.
    x: f32,
    y: f32,
    /// A street name's words along its street: column, row, text.
    pieces: Option<Pieces>,
}

/// Labels on screen, in the order they claim their place.
pub(super) fn project<'a>(
    cam: &Camera,
    scenes: &'a [(Arc<Scene>, Placement)],
    zoom: f64,
    lift: &dyn Fn(usize, [f32; 2]) -> f32,
) -> Vec<Projected<'a>> {
    let mut out = Vec::new();
    for (si, (scene, place)) in scenes.iter().enumerate() {
        for label in &scene.labels {
            if zoom < label.min_zoom {
                continue;
            }
            let [x, y] = place.ground(cam, label.p);
            let z = lift(si, label.p);
            let Some((sx, sy, depth)) = cam.project(x, y, z, cam.seen(LABEL_FAR)) else {
                continue;
            };
            if cam.on_screen(sx, sy) {
                out.push(Projected {
                    label,
                    depth,
                    ground: [
                        place.east + label.p[0] * place.scale,
                        place.north - label.p[1] * place.scale,
                    ],
                    x: sx,
                    y: sy,
                    pieces: None,
                });
            }
        }
    }
    for (si, (scene, place)) in scenes.iter().enumerate() {
        for (label, rings) in &scene.roads {
            if zoom < label.min_zoom || crate::map::render::label::road_names() == RoadNames::Old {
                continue;
            }
            if let Some(p) = road_name(cam, *place, si, label, rings, lift) {
                out.push(p);
            }
        }
    }
    out.sort_by(|a, b| {
        a.label
            .sort
            .cmp(&b.label.sort)
            .then(a.depth.total_cmp(&b.depth))
            .then(a.label.text.cmp(&b.label.text))
    });
    out
}

/// Where a street's name goes: on screen where its line runs level for
/// the name's width, as near the camera as there is such a stretch.
fn road_name<'a>(
    cam: &Camera,
    place: Placement,
    si: usize,
    label: &'a Label,
    rings: &[Vec<[f32; 2]>],
    lift: &dyn Fn(usize, [f32; 2]) -> f32,
) -> Option<Projected<'a>> {
    let far = cam.dist * cam.seen(ROAD_NAME_FAR);
    let mut best: Option<(f64, [f64; 4], Pieces)> = None;
    for ring in rings {
        let mut pts: Vec<[f64; 4]> = Vec::new();
        for pair in ring.windows(2) {
            let ends = [pair[0], pair[1]].map(|p| {
                let [x, y] = place.ground(cam, p);
                [x, y, lift(si, p)]
            });
            if cam
                .depth(ends[0][1], ends[0][2])
                .min(cam.depth(ends[1][1], ends[1][2]))
                > far
            {
                if pts.len() > 1 {
                    break;
                }
                pts.clear();
                continue;
            }
            let Some((a, b)) = clip(cam, ends[0], ends[1]) else {
                continue;
            };
            let g = |p: [f32; 2]| [p[0] as f64, p[1] as f64];
            let (ga, gb) = (g(pair[0]), g(pair[1]));
            if pts.is_empty() {
                pts.push([a.0 as f64, a.1 as f64, ga[0], ga[1]]);
            }
            pts.push([b.0 as f64, b.1 as f64, gb[0], gb[1]]);
        }
        if pts.len() < 2 {
            continue;
        }
        let (dx, dy) = (
            pts[pts.len() - 1][0] - pts[0][0],
            pts[pts.len() - 1][1] - pts[0][1],
        );
        if (dx.abs() >= dy.abs() && dx < 0.0) || (dx.abs() < dy.abs() && dy < 0.0) {
            pts.reverse();
        }
        let d = densify(&pts);
        let (cols, rows) = (cam.w as usize / 2, cam.h as usize / 4);
        for i in (0..d.len()).step_by(3) {
            let [x, y, ..] = d[i];
            if !cam.on_screen(x as f32, y as f32) || best.as_ref().is_some_and(|b| b.0 >= y) {
                continue;
            }
            if let Some(p) = follow(&d, i, &label.text, cols, rows) {
                best = Some((y, d[i], p));
            }
        }
    }
    let (_, [x, y, px, py], pieces) = best?;
    Some(Projected {
        label,
        depth: -(y as f32),
        ground: [
            place.east + px as f32 * place.scale,
            place.north - py as f32 * place.scale,
        ],
        x: x as f32,
        y: y as f32,
        pieces: Some(pieces),
    })
}

/// Write labels into the cells, skipping any that would overlap an
/// earlier one or a model, run off the screen or repeat a name already
/// shown. `held` has the labels a model kept off and when one was last
/// near them, at `now`; with no model in sight they all come back.
/// Returns the ones written.
#[allow(clippy::too_many_arguments)]
pub(super) fn place(
    labels: &[Projected],
    at: &Anchor,
    cells: &mut [MapCell],
    cols: usize,
    rows: usize,
    bg: Color,
    face: Color,
    models: &Models,
    held: &mut HashMap<String, Instant>,
    now: Instant,
) -> Vec<FrameLabel> {
    if models.on.is_empty() {
        held.clear();
    }
    held.retain(|_, t| now.duration_since(*t) < HOLD);
    let mut placed = Vec::new();
    let mut seen = HashSet::new();
    let mut taken: Vec<(usize, usize, usize)> = Vec::new();
    for l in labels {
        let text = l.label.text.as_str();
        if let Some(pieces) = &l.pieces {
            if seen.contains(text) {
                continue;
            }
            let clash = pieces.iter().any(|(col, row, t)| {
                let width = t.width();
                let (a, b) = (col.saturating_sub(1), col + width + 1);
                taken
                    .iter()
                    .any(|&(r, x0, x1)| r == *row && a < x1 && x0 < b)
                    || models.near(*row, *col, col + width, MODEL_GAP)
            });
            // A street behind a building keeps its name off the face.
            let hidden = pieces.iter().any(|(col, row, t)| {
                let i = row * cols + col;
                (i..(i + t.width()).min(cells.len())).any(|i| cells[i].bg == face)
            });
            if clash || hidden {
                continue;
            }
            for (col, row, t) in pieces {
                taken.push((*row, *col, col + t.width()));
                let mut i = row * cols + col;
                for ch in t.chars() {
                    let w = ch.width().unwrap_or(0);
                    if w == 0 || i + w > cells.len() {
                        continue;
                    }
                    let bg = if cells[i].bg == face { face } else { bg };
                    cells[i] = MapCell {
                        ch,
                        fg: l.label.color,
                        bg,
                    };
                    if w == 2 {
                        cells[i + 1] = MapCell {
                            ch: ' ',
                            fg: Color::NONE,
                            bg,
                        };
                    }
                    i += w;
                }
            }
            seen.insert(text);
            let (x, y) = at.tile(l.ground[0], l.ground[1]);
            let grid = f64::from(geo::tile_grid_size(at.z));
            let ll = geo::normalize(geo::tile2ll(x.rem_euclid(grid), y, at.z));
            for (col, row, t) in pieces {
                placed.push(FrameLabel {
                    text: t.clone(),
                    col: *col as u16,
                    row: *row as u16,
                    ll,
                    kind: l.label.kind.clone(),
                    color: l.label.color,
                });
            }
            continue;
        }
        let width: usize = text.chars().map(|c| c.width().unwrap_or(0)).sum();
        let row = (l.y / 4.0) as usize;
        let Some(col) = ((l.x / 2.0) as usize).checked_sub(width / 2) else {
            continue;
        };
        if width == 0 || row >= rows || col + width > cols || seen.contains(text) {
            continue;
        }
        // Keep a gap of 3 cells and one row around each label.
        let (a, b) = (col.saturating_sub(3), col + width + 3);
        if taken
            .iter()
            .any(|&(r, x0, x1)| r.abs_diff(row) <= 1 && a < x1 && x0 < b)
        {
            continue;
        }
        let gap = if held.contains_key(text) {
            HELD_GAP
        } else {
            MODEL_GAP
        };
        if models.near(row, col, col + width, gap) {
            held.insert(text.to_string(), now);
            continue;
        }
        if held.contains_key(text) {
            continue;
        }
        taken.push((row, col, col + width));
        seen.insert(text);
        let mut i = row * cols + col;
        for ch in text.chars() {
            let w = ch.width().unwrap_or(0);
            if w == 0 {
                continue;
            }
            // On a building's face, the face stays behind the text.
            let bg = if cells[i].bg == face { face } else { bg };
            cells[i] = MapCell {
                ch,
                fg: l.label.color,
                bg,
            };
            if w == 2 {
                cells[i + 1] = MapCell {
                    ch: ' ',
                    fg: Color::NONE,
                    bg,
                };
            }
            i += w;
        }
        let (x, y) = at.tile(l.ground[0], l.ground[1]);
        let grid = f64::from(geo::tile_grid_size(at.z));
        placed.push(FrameLabel {
            text: text.to_string(),
            col: col as u16,
            row: row as u16,
            ll: geo::normalize(geo::tile2ll(x.rem_euclid(grid), y, at.z)),
            kind: l.label.kind.clone(),
            color: l.label.color,
        });
    }
    placed
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::Indexed;

    const COLS: usize = 40;
    const ROWS: usize = 10;

    fn label(text: &str) -> Label {
        Label {
            text: text.to_string(),
            p: [0.0, 0.0],
            color: Indexed(180),
            kind: "city".to_string(),
            sort: (0, 0),
            min_zoom: 0.0,
        }
    }

    /// A label centred on cell `(col, row)`.
    fn at(label: &Label, col: usize, row: usize) -> Projected<'_> {
        Projected {
            label,
            depth: 1.0,
            ground: [0.0, 0.0],
            x: col as f32 * 2.0 + 1.0,
            y: row as f32 * 4.0 + 2.0,
            pieces: None,
        }
    }

    /// Tokyo Station at z14, a tile 1600 m across.
    fn tokyo() -> Anchor {
        let t = geo::ll2tile(139.7671, 35.6812, 14);
        Anchor {
            cx: t.x,
            cy: t.y,
            z: 14,
            tile_m: 1600.0,
        }
    }

    fn blank() -> Vec<MapCell> {
        vec![
            MapCell {
                ch: '\u{2800}',
                fg: Indexed(0),
                bg: Indexed(0),
            };
            COLS * ROWS
        ]
    }

    fn text(cells: &[MapCell]) -> String {
        cells
            .iter()
            .map(|c| c.ch)
            .filter(|&c| c != '\u{2800}')
            .collect()
    }

    #[test]
    fn a_label_on_a_face_keeps_the_face_behind_it() {
        let (ground, face) = (Indexed(231), Indexed(254));
        let mut cells = blank();
        for (i, c) in cells.iter_mut().enumerate() {
            c.bg = if i % COLS < 10 { face } else { ground };
        }
        place(
            &[at(&label("Shinjuku"), 10, 5)],
            &tokyo(),
            &mut cells,
            COLS,
            ROWS,
            ground,
            face,
            &Models::new(COLS, ROWS, COLS * 2, std::iter::empty()),
            &mut HashMap::new(),
            Instant::now(),
        );
        let row = &cells[5 * COLS..6 * COLS];
        let on: Vec<_> = (0..COLS).filter(|&x| row[x].ch != '\u{2800}').collect();
        assert!(
            on.iter().any(|&x| x < 10) && on.iter().any(|&x| x >= 10),
            "{on:?}"
        );
        for x in on {
            assert_eq!(row[x].bg, if x < 10 { face } else { ground }, "{x}");
        }
    }

    #[test]
    fn a_wide_label_at_the_right_edge_is_not_placed() {
        let wide = label("新宿駅");
        let mut cells = blank();
        place(
            &[at(&wide, COLS - 2, 5)],
            &tokyo(),
            &mut cells,
            COLS,
            ROWS,
            Indexed(0),
            Indexed(0),
            &Models::new(COLS, ROWS, COLS * 2, std::iter::empty()),
            &mut HashMap::new(),
            Instant::now(),
        );
        assert_eq!(text(&cells), "");
    }

    #[test]
    fn a_wide_label_that_fits_takes_two_cells_a_char() {
        let wide = label("新宿駅");
        let mut cells = blank();
        place(
            &[at(&wide, COLS - 3, 5)],
            &tokyo(),
            &mut cells,
            COLS,
            ROWS,
            Indexed(0),
            Indexed(0),
            &Models::new(COLS, ROWS, COLS * 2, std::iter::empty()),
            &mut HashMap::new(),
            Instant::now(),
        );
        let row = &cells[5 * COLS..6 * COLS];
        assert_eq!(text(row), "新 宿 駅 ");
        assert_eq!(row[COLS - 1].ch, ' ');
    }

    #[test]
    fn of_two_labels_at_one_spot_only_the_first_is_placed() {
        let (a, b) = (label("Shinjuku"), label("Yoyogi"));
        let mut cells = blank();
        place(
            &[at(&a, 20, 5), at(&b, 20, 5)],
            &tokyo(),
            &mut cells,
            COLS,
            ROWS,
            Indexed(0),
            Indexed(0),
            &Models::new(COLS, ROWS, COLS * 2, std::iter::empty()),
            &mut HashMap::new(),
            Instant::now(),
        );
        assert_eq!(text(&cells), "Shinjuku");
    }

    #[test]
    fn a_name_is_shown_once() {
        let (a, b) = (label("Shinjuku"), label("Shinjuku"));
        let mut cells = blank();
        place(
            &[at(&a, 10, 1), at(&b, 25, 8)],
            &tokyo(),
            &mut cells,
            COLS,
            ROWS,
            Indexed(0),
            Indexed(0),
            &Models::new(COLS, ROWS, COLS * 2, std::iter::empty()),
            &mut HashMap::new(),
            Instant::now(),
        );
        assert_eq!(text(&cells), "Shinjuku");
    }

    #[test]
    fn a_label_off_the_left_edge_is_not_placed() {
        let a = label("Shinjuku");
        let mut cells = blank();
        place(
            &[at(&a, 1, 5)],
            &tokyo(),
            &mut cells,
            COLS,
            ROWS,
            Indexed(0),
            Indexed(0),
            &Models::new(COLS, ROWS, COLS * 2, std::iter::empty()),
            &mut HashMap::new(),
            Instant::now(),
        );
        assert_eq!(text(&cells), "");
    }

    #[test]
    fn the_placed_labels_carry_their_cell_and_ground() {
        let (a, b) = (label("Tokyo"), label("Kanda"));
        let mut north = at(&b, 20, 2);
        north.ground = [0.0, 1600.0];
        let mut cells = blank();
        let placed = place(
            &[at(&a, 20, 6), north],
            &tokyo(),
            &mut cells,
            COLS,
            ROWS,
            Indexed(0),
            Indexed(0),
            &Models::new(COLS, ROWS, COLS * 2, std::iter::empty()),
            &mut HashMap::new(),
            Instant::now(),
        );
        let got: Vec<_> = placed
            .iter()
            .map(|l| (l.text.as_str(), l.col, l.row))
            .collect();
        assert_eq!(got, [("Tokyo", 18, 6), ("Kanda", 18, 2)]);
        assert!((placed[0].ll.lon - 139.7671).abs() < 1e-9);
        assert!((placed[0].ll.lat - 35.6812).abs() < 1e-9);
        let tile_lat = 360.0 / 2f64.powi(14);
        assert!(placed[1].ll.lat > 35.6812 && placed[1].ll.lat < 35.6812 + tile_lat);
        assert!((placed[1].ll.lon - 139.7671).abs() < 1e-9);
        assert_eq!(
            (placed[0].kind.as_str(), placed[0].color),
            ("city", Indexed(180))
        );
    }

    /// A model on the cells of `row` from `col` to `end`.
    fn wing(row: usize, col: usize, end: usize) -> Models {
        let w = COLS * 2;
        Models::new(
            COLS,
            ROWS,
            w,
            (col * 2..end * 2).map(|x| (row * 4 + 1) * w + x),
        )
    }

    /// The text placed of `labels` around `models`.
    fn around(
        labels: &[Projected],
        models: &Models,
        held: &mut HashMap<String, Instant>,
        now: Instant,
    ) -> String {
        let mut cells = blank();
        let at = tokyo();
        place(
            labels,
            &at,
            &mut cells,
            COLS,
            ROWS,
            Indexed(0),
            Indexed(0),
            models,
            held,
            now,
        );
        text(&cells)
    }

    #[test]
    fn a_label_keeps_clear_of_a_model_by_a_gap() {
        let a = label("Ueno");
        let now = Instant::now();
        let near = |m: &Models| around(&[at(&a, 20, 5)], m, &mut HashMap::new(), now);
        assert_eq!(near(&wing(5, 19, 21)), "");
        assert_eq!(near(&wing(6, 24, 30)), "", "within 3 cells and a row");
        assert_eq!(near(&wing(7, 0, COLS)), "Ueno");
        assert_eq!(near(&wing(5, 26, 30)), "Ueno");
    }

    #[test]
    fn a_label_a_model_kept_off_comes_back_once_clear_for_a_while() {
        let a = label("Ueno");
        let l = [at(&a, 20, 5)];
        let mut held = HashMap::new();
        let now = Instant::now();
        assert_eq!(around(&l, &wing(5, 18, 22), &mut held, now), "");
        let soon = now + HOLD / 2;
        let clear = wing(8, 0, COLS);
        assert_eq!(
            around(&l, &clear, &mut held, soon),
            "",
            "a rocking wing may be back"
        );
        assert_eq!(
            around(&l, &wing(7, 0, COLS), &mut held, soon),
            "",
            "near while held"
        );
        assert_eq!(around(&l, &clear, &mut held, soon + HOLD / 2), "");
        assert_eq!(around(&l, &clear, &mut held, soon + HOLD), "Ueno");
        assert_eq!(around(&l, &wing(5, 18, 22), &mut held, now), "");
        let none = Models::new(COLS, ROWS, COLS * 2, std::iter::empty());
        assert_eq!(
            around(&l, &none, &mut held, now),
            "Ueno",
            "no model in sight"
        );
    }

    #[test]
    fn a_label_a_model_keeps_off_leaves_its_place_to_others() {
        let (a, b) = (label("Shinjuku"), label("Yoyogi"));
        let l = [at(&a, 20, 5), at(&b, 21, 6)];
        let now = Instant::now();
        let none = Models::new(COLS, ROWS, COLS * 2, std::iter::empty());
        assert_eq!(around(&l, &none, &mut HashMap::new(), now), "Shinjuku");
        assert_eq!(
            around(&l, &wing(4, 18, 24), &mut HashMap::new(), now),
            "Yoyogi"
        );
    }
}
