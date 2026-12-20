//! User-overlay primitives for the render thread.
//!
//! `UserPolyline` is the value passed from `App` to the render thread
//! via `EngineCommand::Draw { overlays, .. }`. `project_polyline_continuous`
//! projects world coordinates into the canvas's subpixel grid (canvas
//! units, not cells), matching the coordinate space `Canvas::polyline`
//! expects.
//!
//! Subpixel coords differ from `MapProjection::ll_to_cell` only in
//! their unit: a cell spans 2 subpixels horizontally and 4 vertically,
//! so subpixel coords are exactly `(cell.x * 2, cell.y * 4)` for the
//! same point. We don't reuse `MapProjection` directly because that
//! type rounds to whole cells and clips against `cols`/`rows`, while
//! the polyline path needs raw `i32` subpixel coords (Bresenham handles
//! out-of-canvas writes via `BrailleBuffer::set_pixel`'s bounds check).

use crate::theme::Color;
use serde::{Deserialize, Serialize};
use unicode_width::UnicodeWidthChar;

use crate::geo::{
    LonLat, MapProjection, ScreenTurn, base_zoom, ll2tile, shortest_modular_dx, tile_size_at_zoom,
};
use crate::map::render::frame::{MapCell, MapFrame};

/// One polyline submitted by a Lua plugin during a frame's `on_tick`
/// pass. Re-pushed every frame ("ephemeral re-submit"); the App-side
/// sink is drained into a `Vec<UserPolyline>` before each
/// `EngineCommand::Draw` send.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UserPolyline {
    /// World-space coordinates. Length-1 polylines are silently dropped
    /// at the Lua bridge before reaching this type.
    pub coords: Vec<LonLat>,
    /// xterm-256 palette index, the same colour unit `Canvas::polyline`
    /// already consumes.
    pub color: Color,
    /// Meters above the ground, one per coordinate, or empty for a line
    /// on the ground. Only the 3D view uses it.
    pub alts: Vec<f32>,
}

/// Text pinned to a world point, drawn into the frame, flat or 3D.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UserMark {
    pub at: LonLat,
    /// Meters above the ground, or above the sea with `sea`.
    pub alt: f32,
    /// `alt` is above the sea, and the 3D view draws the mark past
    /// where the near ground ends, as far as the screen reaches.
    pub sea: bool,
    pub text: String,
    pub color: Color,
    /// Cells right of the point the text starts at: 0 for a point's
    /// glyph, 1 for a label beside it.
    pub skip: u8,
}

impl UserMark {
    /// Write the text from cell `col` of `row` in `cells`, `cols` wide,
    /// on `bg`, cut at the right edge between characters; the cell a
    /// wide character hides gets a blank on `hidden_bg`.
    pub(crate) fn write(
        &self,
        cells: &mut [MapCell],
        cols: usize,
        (mut col, row): (usize, usize),
        bg: Color,
        hidden_bg: Color,
    ) {
        for ch in self.text.chars() {
            let w = ch.width().unwrap_or(0);
            if w == 0 {
                continue;
            }
            if col + w > cols {
                break;
            }
            let i = row * cols + col;
            cells[i] = MapCell {
                ch,
                fg: self.color,
                bg,
            };
            if w == 2 {
                cells[i + 1] = MapCell {
                    ch: ' ',
                    fg: Color::NONE,
                    bg: hidden_bg,
                };
            }
            col += w;
        }
    }

    /// Draw the mark over a flat frame drawn at `proj`, on `bg`.
    pub(crate) fn draw_flat(&self, frame: &mut MapFrame, proj: &MapProjection, bg: Color) {
        let Some((col, row)) = proj.ll_to_cell(self.at) else {
            return;
        };
        if col >= frame.cols || row >= frame.rows {
            return;
        }
        let at = (usize::from(col) + usize::from(self.skip), usize::from(row));
        self.write(&mut frame.cells, frame.cols.into(), at, bg, Color::NONE);
    }
}

/// Everything plugins drew during one frame's `on_tick` pass.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Overlays {
    pub lines: Vec<UserPolyline>,
    pub marks: Vec<UserMark>,
    /// A small flat map to draw beside the frame.
    #[serde(default)]
    pub inset: Option<Inset>,
}

/// A small flat map of the coast, rivers and large roads, `cols` by
/// `rows` cells, centred on `center`, turned so its top faces `heading`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Inset {
    pub center: LonLat,
    pub zoom: f64,
    pub heading: f64,
    pub cols: u16,
    pub rows: u16,
}

impl Overlays {
    pub fn is_empty(&self) -> bool {
        self.lines.is_empty() && self.marks.is_empty() && self.inset.is_none()
    }
}

/// Split a polyline at antimeridian crossings (|dlon| > 180 between
/// consecutive points). Each crossing inserts a pair of wrap points
/// at `lon = ±180` with linearly-interpolated lat, ending one sub-
/// polyline and starting the next. The result is a sequence of one
/// or more sub-polylines; each has all consecutive `|dlon| ≤ 180`,
/// which keeps the per-segment projection well-behaved.
///
/// A 2-point polyline that does not cross the antimeridian returns
/// a single sub-polyline equal to its input.
pub fn split_antimeridian(coords: &[LonLat]) -> Vec<Vec<LonLat>> {
    if coords.is_empty() {
        return Vec::new();
    }
    let mut result = Vec::new();
    let mut current: Vec<LonLat> = vec![coords[0]];
    for ll in &coords[1..] {
        let prev = *current.last().unwrap();
        let dlon = ll.lon - prev.lon;
        if dlon.abs() > 180.0 {
            // Antimeridian crossing on the shorter arc.
            //
            // Two cases:
            // - dlon < 0: prev is east of ll going the long way, so
            //   the shorter path goes east from prev, wrapping at
            //   +180 and re-entering at -180.
            // - dlon > 0: shorter path goes west from prev, wrapping
            //   at -180 and re-entering at +180.
            let (wrap_a, wrap_b, dist_to_wrap) = if dlon < 0.0 {
                (180.0_f64, -180.0_f64, 180.0 - prev.lon)
            } else {
                (-180.0_f64, 180.0_f64, prev.lon - (-180.0))
            };
            let total_short = 360.0 - dlon.abs();
            if total_short > f64::EPSILON {
                let t = dist_to_wrap / total_short;
                let lat_at_wrap = prev.lat + (ll.lat - prev.lat) * t;
                current.push(LonLat {
                    lon: wrap_a,
                    lat: lat_at_wrap,
                });
                result.push(std::mem::take(&mut current));
                current.push(LonLat {
                    lon: wrap_b,
                    lat: lat_at_wrap,
                });
            }
        }
        current.push(*ll);
    }
    if !current.is_empty() {
        result.push(current);
    }
    result
}

/// Project a polyline into canvas-subpixel space with continuity,
/// appending the points to `out`:
/// the first coord uses the centre-aware shortest-modular projection;
/// each subsequent coord is projected relative to the previous
/// coord's subpixel x, picking the
/// representative within `±grid_subpixels/2` of `prev_x`. This keeps
/// adjacent polyline points "next to each other" in subpixel space
/// even when the modular wrap would otherwise place one on the far
/// left and the other on the far right of the canvas.
///
/// Y is unaffected by the wrap math; we just compute it once per
/// point as `canvas_h/2 + (pt.y - centre.y) * tile_size`.
///
/// Use after [`split_antimeridian`] so each sub-polyline has well-
/// behaved `|dlon| ≤ 180` segments going in. A `turn` turns the points
/// about the canvas center.
pub fn project_polyline_continuous(
    out: &mut Vec<(i32, i32)>,
    coords: &[LonLat],
    center: LonLat,
    zoom: f64,
    canvas_w: usize,
    canvas_h: usize,
    turn: Option<&ScreenTurn>,
) {
    if coords.is_empty() {
        return;
    }
    let z = base_zoom(zoom);
    let tile_size = tile_size_at_zoom(zoom);
    let grid_tiles = (1u64 << z) as f64;
    let grid_pixels = grid_tiles * tile_size;
    let center_t = ll2tile(center.lon, center.lat, z);
    let canvas_w_half = canvas_w as f64 / 2.0;
    let canvas_h_half = canvas_h as f64 / 2.0;

    out.reserve(coords.len());
    let at = |x: f64, y: f64| {
        let (x, y) = ScreenTurn::apply_or_keep(turn, x, y);
        (x as i32, y as i32)
    };

    // First point: classic centre-aware shortest path.
    let first = coords[0];
    let pt0 = ll2tile(first.lon, first.lat, z);
    let dx0 = shortest_modular_dx(pt0.x - center_t.x, grid_tiles);
    let mut prev_dx_pixels = dx0 * tile_size;
    let py0 = canvas_h_half + (pt0.y - center_t.y) * tile_size;
    out.push(at(canvas_w_half + prev_dx_pixels, py0));

    for ll in &coords[1..] {
        let pt = ll2tile(ll.lon, ll.lat, z);
        let raw_dx_pixels = (pt.x - center_t.x) * tile_size;
        // Adjust by integer multiples of grid_pixels so we land
        // within ±grid_pixels/2 of prev_dx_pixels.
        let mut adjusted = raw_dx_pixels;
        if grid_pixels > 0.0 {
            while adjusted - prev_dx_pixels > grid_pixels / 2.0 {
                adjusted -= grid_pixels;
            }
            while adjusted - prev_dx_pixels < -grid_pixels / 2.0 {
                adjusted += grid_pixels;
            }
        }
        let py = canvas_h_half + (pt.y - center_t.y) * tile_size;
        out.push(at(canvas_w_half + adjusted, py));
        prev_dx_pixels = adjusted;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::Indexed;

    /// Over the flat map a point is its glyph at the projected cell and
    /// a label starts a cell right of it, on the background; a wide
    /// character blanks the cell it hides, and text stops at the right
    /// edge between characters.
    #[test]
    fn flat_marks_go_where_the_projection_puts_them() {
        let center = LonLat {
            lon: 139.7,
            lat: 35.69,
        };
        let (cols, rows) = (12u16, 3u16);
        let proj = MapProjection::new(center, 14.0, cols, rows);
        let (col, row) = proj.ll_to_cell(center).expect("on screen");
        let blank = MapCell {
            ch: '.',
            fg: Indexed(1),
            bg: Indexed(2),
        };
        let mut frame = MapFrame::new(vec![blank; usize::from(cols * rows)], cols, rows);
        let mark = |text: &str, skip| UserMark {
            at: center,
            alt: 500.0,
            sea: false,
            text: text.into(),
            color: Indexed(9),
            skip,
        };
        mark("+", 0).draw_flat(&mut frame, &proj, Indexed(17));
        mark("新宿abcdef", 1).draw_flat(&mut frame, &proj, Indexed(17));
        let line: String = frame.cells[usize::from(row * cols)..][..usize::from(cols)]
            .iter()
            .map(|c| c.ch)
            .collect();
        assert_eq!((col, line.as_str()), (6, "......+新 宿 a"));
        let at = |c: u16| &frame.cells[usize::from(row * cols + c)];
        assert_eq!((at(6).fg, at(6).bg), (Indexed(9), Indexed(17)));
        assert_eq!((at(8).fg, at(8).bg), (Color::NONE, Color::NONE));
        assert_eq!((at(5).ch, at(5).fg), ('.', Indexed(1)));
    }

    fn ll_to_subpixel(
        ll: LonLat,
        center: LonLat,
        zoom: f64,
        canvas_w: usize,
        canvas_h: usize,
    ) -> (i32, i32) {
        let mut out = Vec::new();
        project_polyline_continuous(&mut out, &[ll], center, zoom, canvas_w, canvas_h, None);
        out[0]
    }

    #[test]
    fn centre_projects_to_canvas_centre() {
        let center = LonLat {
            lon: 13.42,
            lat: 52.51,
        };
        let (x, y) = ll_to_subpixel(center, center, 10.0, 200, 80);
        // (canvas_w / 2, canvas_h / 2) — exact centre.
        assert_eq!(x, 100);
        assert_eq!(y, 40);
    }

    #[test]
    fn doubling_zoom_doubles_offset() {
        let center = LonLat { lon: 0.0, lat: 0.0 };
        let east = LonLat { lon: 1.0, lat: 0.0 };
        let (x_low, _) = ll_to_subpixel(east, center, 5.0, 1000, 1000);
        let (x_high, _) = ll_to_subpixel(east, center, 6.0, 1000, 1000);
        let off_low = x_low - 500;
        let off_high = x_high - 500;
        // tile_size doubles when the integer zoom advances by 1.
        // Allow ±1 slack for as-i32 truncation.
        assert!(
            (off_high - 2 * off_low).abs() <= 1,
            "expected ~doubled offset, got {off_low} → {off_high}"
        );
    }

    #[test]
    fn antimeridian_wrap_keeps_point_near_centre() {
        // Centre near +180, point near -180 (wrap-side).
        let center = LonLat {
            lon: 179.9,
            lat: 0.0,
        };
        let near = LonLat {
            lon: -179.9,
            lat: 0.0,
        };
        let canvas_w = 800;
        let (x, _) = ll_to_subpixel(near, center, 5.0, canvas_w, 200);
        // Should land within ~5% of the canvas width from the centre,
        // not way off-screen.
        let off = (x - canvas_w as i32 / 2).abs();
        assert!(
            off < canvas_w as i32 / 20,
            "expected near centre, got x={x}"
        );
    }

    #[test]
    fn split_antimeridian_two_point_no_cross() {
        let coords = vec![
            LonLat {
                lon: 10.0,
                lat: 0.0,
            },
            LonLat {
                lon: 50.0,
                lat: 0.0,
            },
        ];
        let split = split_antimeridian(&coords);
        assert_eq!(split.len(), 1, "no crossing → single sub-polyline");
        assert_eq!(split[0].len(), 2);
    }

    #[test]
    fn split_antimeridian_tokyo_to_ny_splits_at_pacific() {
        let coords = vec![
            LonLat {
                lon: 139.76,
                lat: 35.68,
            }, // Tokyo
            LonLat {
                lon: -74.01,
                lat: 40.71,
            }, // NY
        ];
        let split = split_antimeridian(&coords);
        assert_eq!(split.len(), 2, "Tokyo→NY shorter arc crosses antimeridian");
        assert_eq!(split[0].len(), 2, "first sub-polyline has src + wrap_a");
        assert_eq!(split[1].len(), 2, "second sub-polyline has wrap_b + dst");
        // First sub-poly ends at +180 (going east from Tokyo).
        assert!((split[0][1].lon - 180.0).abs() < 1e-9);
        // Second sub-poly starts at -180.
        assert!((split[1][0].lon - (-180.0)).abs() < 1e-9);
        // Both wrap points share the same lat (linearly interpolated).
        assert!((split[0][1].lat - split[1][0].lat).abs() < 1e-9);
        // Lat at wrap is between Tokyo and NY's lats.
        let lat = split[0][1].lat;
        assert!(lat > 35.68 && lat < 40.71);
    }

    #[test]
    fn split_antimeridian_west_to_east_wraps_at_minus_180() {
        let coords = vec![
            LonLat {
                lon: -150.0,
                lat: 0.0,
            },
            LonLat {
                lon: 150.0,
                lat: 0.0,
            },
        ];
        let split = split_antimeridian(&coords);
        assert_eq!(split.len(), 2);
        // dlon = +300, shorter goes west via -180.
        assert!((split[0][1].lon - (-180.0)).abs() < 1e-9);
        assert!((split[1][0].lon - 180.0).abs() < 1e-9);
    }

    #[test]
    fn project_continuous_keeps_adjacent_points_close() {
        // Antimeridian-centred view (lon=180). Tokyo on the wrap-east
        // side, a point just past -180 lon on the wrap-west side. With
        // a per-point projection, both project independently to the
        // shortest mod path; with `project_polyline_continuous`, the
        // second point is anchored to the first.
        let center = LonLat {
            lon: 180.0,
            lat: 0.0,
        };
        // Pick z=2 so grid_tiles = 4 and tile_size_at_zoom(2.0) = 256.
        let coords = vec![
            LonLat {
                lon: 170.0,
                lat: 0.0,
            },
            LonLat {
                lon: -170.0,
                lat: 0.0,
            }, // 20° apart on the shorter arc
        ];
        let mut pts = Vec::new();
        project_polyline_continuous(&mut pts, coords.as_slice(), center, 2.0, 800, 200, None);
        assert_eq!(pts.len(), 2);
        let (x0, _) = pts[0];
        let (x1, _) = pts[1];
        // Points are ~20° apart in lon → small subpixel separation.
        assert!(
            (x1 - x0).abs() < 200,
            "anchored projection keeps adjacent points within a few cells \
             of each other; got x0={x0}, x1={x1}"
        );
    }
}
