//! Place and station names at their projected spot, nearer ones first.

use std::collections::HashSet;
use std::sync::Arc;

use unicode_width::UnicodeWidthChar;

use super::camera::{Camera, NEAR, Placement};
use super::scene::{Label, Scene};
use crate::map::render::frame::MapCell;

/// Labels farther than this, in camera distances, crowd the horizon.
const LABEL_FAR: f32 = 1.6;

pub(super) struct Projected<'a> {
    label: &'a Label,
    depth: f32,
    /// Screen position in dots.
    x: f32,
    y: f32,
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
            let depth = cam.depth(y, z);
            if depth < cam.dist * NEAR || depth > cam.dist * LABEL_FAR {
                continue;
            }
            let (sx, sy) = cam.screen(x, y, z, depth);
            if sx >= 0.0 && sy >= 0.0 && sx < cam.w && sy < cam.h {
                out.push(Projected {
                    label,
                    depth,
                    x: sx,
                    y: sy,
                });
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

/// Write labels into the cells, skipping any that would overlap an
/// earlier one, run off the screen or repeat a name already shown.
pub(super) fn place(labels: &[Projected], cells: &mut [MapCell], cols: usize, rows: usize, bg: u8) {
    let mut seen = HashSet::new();
    let mut taken: Vec<(usize, usize, usize)> = Vec::new();
    for l in labels {
        let text = l.label.text.as_str();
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
        taken.push((row, col, col + width));
        seen.insert(text);
        let mut i = row * cols + col;
        for ch in text.chars() {
            let w = ch.width().unwrap_or(0);
            if w == 0 {
                continue;
            }
            cells[i] = MapCell {
                ch,
                fg: l.label.color,
                bg,
            };
            if w == 2 {
                cells[i + 1] = MapCell { ch: ' ', fg: 0, bg };
            }
            i += w;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const COLS: usize = 40;
    const ROWS: usize = 10;

    fn label(text: &str) -> Label {
        Label {
            text: text.to_string(),
            p: [0.0, 0.0],
            color: 180,
            sort: (0, 0),
            min_zoom: 0.0,
        }
    }

    /// A label centred on cell `(col, row)`.
    fn at(label: &Label, col: usize, row: usize) -> Projected<'_> {
        Projected {
            label,
            depth: 1.0,
            x: col as f32 * 2.0 + 1.0,
            y: row as f32 * 4.0 + 2.0,
        }
    }

    fn blank() -> Vec<MapCell> {
        vec![
            MapCell {
                ch: '\u{2800}',
                fg: 0,
                bg: 0,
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
    fn a_wide_label_at_the_right_edge_is_not_placed() {
        let wide = label("新宿駅");
        let mut cells = blank();
        place(&[at(&wide, COLS - 2, 5)], &mut cells, COLS, ROWS, 0);
        assert_eq!(text(&cells), "");
    }

    #[test]
    fn a_wide_label_that_fits_takes_two_cells_a_char() {
        let wide = label("新宿駅");
        let mut cells = blank();
        place(&[at(&wide, COLS - 3, 5)], &mut cells, COLS, ROWS, 0);
        let row = &cells[5 * COLS..6 * COLS];
        assert_eq!(text(row), "新 宿 駅 ");
        assert_eq!(row[COLS - 1].ch, ' ');
    }

    #[test]
    fn of_two_labels_at_one_spot_only_the_first_is_placed() {
        let (a, b) = (label("Shinjuku"), label("Yoyogi"));
        let mut cells = blank();
        place(&[at(&a, 20, 5), at(&b, 20, 5)], &mut cells, COLS, ROWS, 0);
        assert_eq!(text(&cells), "Shinjuku");
    }

    #[test]
    fn a_name_is_shown_once() {
        let (a, b) = (label("Shinjuku"), label("Shinjuku"));
        let mut cells = blank();
        place(&[at(&a, 10, 1), at(&b, 25, 8)], &mut cells, COLS, ROWS, 0);
        assert_eq!(text(&cells), "Shinjuku");
    }

    #[test]
    fn a_label_off_the_left_edge_is_not_placed() {
        let a = label("Shinjuku");
        let mut cells = blank();
        place(&[at(&a, 1, 5)], &mut cells, COLS, ROWS, 0);
        assert_eq!(text(&cells), "");
    }
}
