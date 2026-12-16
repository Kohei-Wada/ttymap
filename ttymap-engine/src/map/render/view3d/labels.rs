//! Place and station names at their projected spot, nearer ones first.

use crate::theme::Color;
use std::collections::HashSet;
use std::sync::Arc;

use unicode_width::UnicodeWidthChar;

use super::camera::{Anchor, Camera, Placement};
use super::scene::{Label, Scene};
use crate::geo;
use crate::map::render::frame::{FrameLabel, MapCell};

/// Labels farther than this, in camera distances, crowd the horizon.
const LABEL_FAR: f32 = 1.6;

pub(super) struct Projected<'a> {
    label: &'a Label,
    depth: f32,
    /// Meters east and north of the center.
    ground: [f32; 2],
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
/// Returns the ones written.
pub(super) fn place(
    labels: &[Projected],
    at: &Anchor,
    cells: &mut [MapCell],
    cols: usize,
    rows: usize,
    bg: Color,
    face: Color,
) -> Vec<FrameLabel> {
    let mut placed = Vec::new();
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
}
