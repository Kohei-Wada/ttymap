//! The braille step of the flat map: packs a `Picture` into cells.

use std::ops::Range;
use std::time::Duration;

use super::braille::BrailleBuffer;
use super::earcut_worker::{EarcutWorker, TriangulateError};
use super::frame::MapFrame;
use super::geom::{BresenhamIter, clip_line};
use super::panic_silence::silence_panics;
use super::picture::{Picture, Shape};

use super::VIEWPORT_PADDING;
use crate::theme::Color;

/// Skip polygons whose vertex count exceeds this — earcut's cost grows
/// fast on large degenerate input, and anything this big after clipping
/// likely indicates pathological geometry.
const POLYGON_VERTEX_CAP: usize = 8000;

/// Per-polygon hard timeout for earcut. Above this we abandon the
/// worker thread (zombie) and skip the polygon. Generous enough to
/// admit legitimate complex coastlines, short enough that a single
/// pathological feature doesn't ruin the frame.
const POLYGON_TRIANGULATE_TIMEOUT: Duration = Duration::from_millis(200);

/// Polygons of up to this many vertices are triangulated on the calling
/// thread: the round trip to the worker costs more than earcut on them.
const INLINE_VERTICES: usize = 64;

/// Shapes painted between two looks at the clock.
const DEADLINE_STRIDE: usize = 64;

/// The padded viewport of a `width`×`height` dot canvas that shapes are
/// clipped to.
pub(super) fn clip_bounds(width: usize, height: usize) -> (i32, i32, i32, i32) {
    (
        -VIEWPORT_PADDING,
        -VIEWPORT_PADDING,
        width as i32 + VIEWPORT_PADDING,
        height as i32 + VIEWPORT_PADDING,
    )
}

/// The order a cell's dots join a sparse fill, by `[y & 3][x & 1]`.
const BAYER: [[u8; 2]; 4] = [[0, 4], [6, 2], [1, 5], [7, 3]];

pub struct Canvas {
    width: usize,
    height: usize,
    buffer: BrailleBuffer,
    // Scratch buffers reused across polygon() / filled_triangle() calls
    // to avoid per-triangle / per-polygon heap allocations.
    scratch_edge_pixels: Vec<(i32, i32)>,
    scratch_vertices: Vec<[f64; 2]>,
    scratch_hole_indices: Vec<usize>,
    scratch_triangles: Vec<usize>,
    earcut: earcut::Earcut<f64>,
    earcut_worker: EarcutWorker,
}

impl Canvas {
    pub fn new(width: usize, height: usize) -> Self {
        Canvas {
            width,
            height,
            buffer: BrailleBuffer::new(width, height),
            scratch_edge_pixels: Vec::new(),
            scratch_vertices: Vec::new(),
            scratch_hole_indices: Vec::new(),
            scratch_triangles: Vec::new(),
            earcut: earcut::Earcut::new(),
            earcut_worker: EarcutWorker::new(),
        }
    }

    /// Paint `shapes` of `picture` over a cleared buffer, in order. Once `passed`
    /// says the frame is out of time, lines and fills left are skipped;
    /// text and plugin lines still go on, so every label the picture
    /// placed shows.
    pub(super) fn paint(
        &mut self,
        picture: &Picture,
        shapes: Range<usize>,
        passed: impl FnMut() -> bool,
    ) {
        self.buffer.clear();
        if let Some(bg) = picture.background {
            self.buffer.set_global_background(bg);
        }
        self.paint_over(picture, shapes, passed);
    }

    /// `paint` over what the buffer holds.
    pub(super) fn paint_over(
        &mut self,
        picture: &Picture,
        shapes: Range<usize>,
        mut passed: impl FnMut() -> bool,
    ) {
        let mut late = false;
        for (i, shape) in picture.shapes[shapes].iter().enumerate() {
            if !late && i % DEADLINE_STRIDE == 0 && passed() {
                log::debug!("paint: time budget exceeded");
                late = true;
            }
            match shape {
                Shape::Line { points, color } => {
                    if !late {
                        self.polyline(&picture.points[points.clone()], *color);
                    }
                }
                Shape::Fill {
                    rings,
                    color,
                    density,
                } => {
                    if !late {
                        let density = if self.buffer.shades_fills() {
                            8
                        } else {
                            *density
                        };
                        let rings = &picture.rings[rings.clone()];
                        self.polygon(&picture.points, rings, *color, density);
                    }
                }
                Shape::Text { text, x, y, color } => {
                    self.text(&picture.text[text.clone()], *x, *y, *color);
                }
                Shape::Overlay {
                    points,
                    color,
                    halo: true,
                } => {
                    self.polyline_punching(&picture.points[points.clone()], *color);
                }
                Shape::Overlay {
                    points,
                    color,
                    halo: false,
                } => {
                    self.polyline(&picture.points[points.clone()], *color);
                }
            }
        }
    }

    /// What the buffer holds, to paint over again with `restore`.
    pub(super) fn keep(&self) -> BrailleBuffer {
        self.buffer.clone()
    }

    pub(super) fn restore(&mut self, kept: &BrailleBuffer) {
        self.buffer.clone_from(kept);
    }

    pub(super) fn shades_fills(&self) -> bool {
        self.buffer.shades_fills()
    }

    pub fn to_map_frame(&self) -> MapFrame {
        self.buffer.to_map_frame()
    }

    /// Shade fills as a cell's background instead of dots.
    pub fn set_shade_fills(&mut self, on: bool) {
        self.buffer.set_shade_fills(on);
    }

    fn text(&mut self, text: &str, x: usize, y: usize, color: Color) {
        self.buffer.write_text(text, x, y, color);
    }

    fn polyline(&mut self, points: &[(i32, i32)], color: Color) {
        if points.len() < 2 {
            return;
        }
        for i in 0..points.len() - 1 {
            let (x0, y0) = points[i];
            let (x1, y1) = points[i + 1];
            self.draw_line_clipped(x0, y0, x1, y1, color);
        }
    }

    /// Overlay variant of [`polyline`] that uses
    /// [`BrailleBuffer::set_pixel_punching`] at the leaf. Saturated
    /// cells (fully-filled tile fills) have their mask replaced with
    /// just the overlay's single bit, producing a one-cell gap in the
    /// fill. Sparse cells receive the normal OR-merge.
    fn polyline_punching(&mut self, points: &[(i32, i32)], color: Color) {
        if points.len() < 2 {
            return;
        }
        for i in 0..points.len() - 1 {
            let (x0, y0) = points[i];
            let (x1, y1) = points[i + 1];
            self.draw_line_clipped_punching(x0, y0, x1, y1, color);
        }
    }

    /// Fill an outer ring and its holes, each a range into `points`.
    fn polygon(
        &mut self,
        points: &[(i32, i32)],
        rings: &[Range<usize>],
        color: Color,
        density: u8,
    ) {
        if rings.is_empty() || rings[0].len() < 3 {
            return;
        }

        // Skip degenerate: tiny outer ring with holes
        if rings.len() > 1 && rings[0].len() < 4 {
            return;
        }

        // Vertex cap: cheap pre-filter for pathological input. Earcut's
        // cost on degenerate geometry can explode well before reaching
        // anything visually useful at this scale.
        let total_vertices: usize = rings.iter().map(|r| r.len()).sum();
        if total_vertices > POLYGON_VERTEX_CAP {
            log::warn!(
                "polygon skipped: {} vertices ({} rings) exceeds cap {}",
                total_vertices,
                rings.len(),
                POLYGON_VERTEX_CAP
            );
            return;
        }

        self.scratch_vertices.clear();
        self.scratch_hole_indices.clear();

        for &(x, y) in &points[rings[0].clone()] {
            self.scratch_vertices.push([x as f64, y as f64]);
        }

        for ring in &rings[1..] {
            if ring.len() < 3 {
                continue;
            }
            self.scratch_hole_indices.push(self.scratch_vertices.len());
            for &(x, y) in &points[ring.clone()] {
                self.scratch_vertices.push([x as f64, y as f64]);
            }
        }

        // Triangulate larger polygons on a dedicated worker thread with a
        // hard timeout. earcut can not only panic on degenerate input
        // (handled inside the worker via silence_panics) but also hang in
        // an infinite loop on pathological self-intersections that
        // survive our Sutherland–Hodgman clip — the timeout is the only
        // protection against the latter.
        let indices = if total_vertices <= INLINE_VERTICES {
            let mut out = std::mem::take(&mut self.scratch_triangles);
            out.clear();
            let (earcut, verts, holes) = (
                &mut self.earcut,
                &self.scratch_vertices,
                &self.scratch_hole_indices,
            );
            let _ = silence_panics(|| earcut.earcut(verts.iter().copied(), holes, &mut out));
            out
        } else {
            match self.earcut_worker.triangulate(
                self.scratch_vertices.clone(),
                self.scratch_hole_indices.clone(),
                POLYGON_TRIANGULATE_TIMEOUT,
            ) {
                Ok(v) => v,
                Err(TriangulateError::TimedOut) => {
                    // Capture polygon shape so a future fixture / regression
                    // test can target the same pathological input.
                    let ring_sizes: Vec<usize> = rings.iter().map(|r| r.len()).collect();
                    log::warn!(
                        "polygon dropped: earcut timed out after {:?} \
                     (rings={}, ring_sizes={:?}, total_verts={})",
                        POLYGON_TRIANGULATE_TIMEOUT,
                        rings.len(),
                        ring_sizes,
                        total_vertices,
                    );
                    return;
                }
                Err(TriangulateError::WorkerDied) => {
                    log::warn!("polygon dropped: earcut worker died");
                    return;
                }
            }
        };

        let mut i = 0;
        while i + 2 < indices.len() {
            let ia = indices[i];
            let ib = indices[i + 1];
            let ic = indices[i + 2];
            let a = [
                self.scratch_vertices[ia][0] as i32,
                self.scratch_vertices[ia][1] as i32,
            ];
            let b = [
                self.scratch_vertices[ib][0] as i32,
                self.scratch_vertices[ib][1] as i32,
            ];
            let c = [
                self.scratch_vertices[ic][0] as i32,
                self.scratch_vertices[ic][1] as i32,
            ];
            self.filled_triangle(a, b, c, color, density);
            i += 3;
        }
        self.scratch_triangles = indices;
    }

    fn clip_bounds(&self) -> (i32, i32, i32, i32) {
        clip_bounds(self.width, self.height)
    }

    fn draw_line_clipped(&mut self, x0: i32, y0: i32, x1: i32, y1: i32, color: Color) {
        if let Some((cx0, cy0, cx1, cy1)) = clip_line(self.clip_bounds(), x0, y0, x1, y1) {
            self.line_bresenham(cx0, cy0, cx1, cy1, color);
        }
    }

    fn line_bresenham(&mut self, x0: i32, y0: i32, x1: i32, y1: i32, color: Color) {
        for (x, y) in BresenhamIter::new(x0, y0, x1, y1) {
            if x >= 0 && y >= 0 {
                self.buffer.set_pixel(x as usize, y as usize, color);
            }
        }
    }

    fn draw_line_clipped_punching(&mut self, x0: i32, y0: i32, x1: i32, y1: i32, color: Color) {
        if let Some((cx0, cy0, cx1, cy1)) = clip_line(self.clip_bounds(), x0, y0, x1, y1) {
            self.line_bresenham_punching(cx0, cy0, cx1, cy1, color);
        }
    }

    fn line_bresenham_punching(&mut self, x0: i32, y0: i32, x1: i32, y1: i32, color: Color) {
        for (x, y) in BresenhamIter::new(x0, y0, x1, y1) {
            if x >= 0 && y >= 0 {
                self.buffer
                    .set_pixel_punching(x as usize, y as usize, color);
            }
        }
    }

    fn filled_triangle(
        &mut self,
        a: [i32; 2],
        b: [i32; 2],
        c: [i32; 2],
        color: Color,
        density: u8,
    ) {
        self.scratch_edge_pixels.clear();

        let bounds = self.clip_bounds();
        for pair in [(&a, &b), (&b, &c), (&c, &a)] {
            if let Some((cx0, cy0, cx1, cy1)) =
                clip_line(bounds, pair.0[0], pair.0[1], pair.1[0], pair.1[1])
            {
                self.scratch_edge_pixels
                    .extend(BresenhamIter::new(cx0, cy0, cx1, cy1));
            }
        }

        if self.scratch_edge_pixels.is_empty() {
            return;
        }

        let h = self.height as i32;
        let w = self.width as i32;
        self.scratch_edge_pixels.retain(|p| p.1 >= 0 && p.1 < h);
        self.scratch_edge_pixels
            .sort_by(|p1, p2| p1.1.cmp(&p2.1).then(p1.0.cmp(&p2.0)));

        // scratch_edge_pixels is sorted by (y asc, x asc) above, so within each
        // same-y run the first and last entries are already the min/max x.
        let mut i = 0;
        while i < self.scratch_edge_pixels.len() {
            let y = self.scratch_edge_pixels[i].1;
            let start = i;
            while i < self.scratch_edge_pixels.len() && self.scratch_edge_pixels[i].1 == y {
                i += 1;
            }
            let min_x = self.scratch_edge_pixels[start].0.max(0);
            let max_x = self.scratch_edge_pixels[i - 1].0.min(w - 1);
            for x in min_x..=max_x {
                if density <= BAYER[(y & 3) as usize][(x & 1) as usize] {
                    continue;
                }
                self.buffer.set_fill_pixel(x as usize, y as usize, color);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::map::render::geom::sutherland_hodgman_into;
    use crate::theme::Indexed;

    fn line(picture: &mut Picture, points: &[(i32, i32)]) {
        let start = picture.points.len();
        picture.points.extend_from_slice(points);
        picture.line(start, Indexed(7));
    }

    /// Add `rings` as one fill, unclipped.
    fn fill(picture: &mut Picture, rings: &[Vec<(i32, i32)>]) {
        let first = picture.rings.len();
        for ring in rings {
            let start = picture.points.len();
            picture.points.extend_from_slice(ring);
            picture.ring(start);
        }
        picture.fill(first, Indexed(7), 8);
    }

    /// Add each of `rings` as its own fill, clipped to a `w`×`h` canvas.
    fn clipped_fills(picture: &mut Picture, rings: &[Vec<(i32, i32)>], w: usize, h: usize) {
        let (mut a, mut b) = (Vec::new(), Vec::new());
        for ring in rings {
            let first = picture.rings.len();
            let start = picture.points.len();
            sutherland_hodgman_into(ring, clip_bounds(w, h), &mut a, &mut b, &mut picture.points);
            picture.ring(start);
            picture.fill(first, Indexed(7), 8);
        }
    }

    fn painted(w: usize, h: usize, picture: &Picture) -> MapFrame {
        let mut canvas = Canvas::new(w, h);
        canvas.paint(picture, 0..picture.shapes.len(), || false);
        canvas.to_map_frame()
    }

    fn has_braille(frame: &MapFrame) -> bool {
        frame
            .cells
            .iter()
            .any(|c| c.ch > '\u{2800}' && c.ch <= '\u{28FF}')
    }

    #[test]
    fn test_new_canvas() {
        let canvas = Canvas::new(80, 40);
        assert_eq!(canvas.width, 80);
        assert_eq!(canvas.height, 40);
    }

    #[test]
    fn an_empty_picture_paints_a_blank_frame() {
        let frame = painted(80, 40, &Picture::default());
        assert!(!frame.cells.is_empty());
        assert!(!has_braille(&frame));
    }

    #[test]
    fn test_polyline_draws_pixels() {
        let mut picture = Picture::default();
        line(&mut picture, &[(0, 0), (10, 10)]);
        assert!(
            has_braille(&painted(80, 40, &picture)),
            "polyline should draw pixels visible as braille chars"
        );
    }

    #[test]
    fn test_polygon_draws_pixels() {
        let mut picture = Picture::default();
        fill(&mut picture, &[vec![(5, 5), (20, 5), (12, 20)]]);
        assert!(
            has_braille(&painted(80, 40, &picture)),
            "polygon should draw pixels visible as braille chars"
        );
    }

    #[test]
    fn a_sparse_fill_draws_its_share_of_each_cell_unless_shaded() {
        let mut picture = Picture::default();
        let first = picture.rings.len();
        let start = picture.points.len();
        picture
            .points
            .extend_from_slice(&[(-4, -4), (84, -4), (84, 44), (-4, 44)]);
        picture.ring(start);
        picture.fill(first, Indexed(7), 2);

        let frame = painted(80, 40, &picture);
        assert!(
            frame
                .cells
                .iter()
                .all(|c| (c.ch as u32 - 0x2800).count_ones() == 2)
        );

        let mut canvas = Canvas::new(80, 40);
        canvas.set_shade_fills(true);
        canvas.paint(&picture, 0..picture.shapes.len(), || false);
        let shaded = canvas.to_map_frame();
        assert!(
            shaded
                .cells
                .iter()
                .all(|c| c.ch == '\u{2800}' && c.bg != Color::NONE)
        );
    }

    #[test]
    fn test_text_appears_in_frame() {
        let mut picture = Picture::default();
        picture.text("Hi", 0, 0, Indexed(7));
        let frame = painted(80, 40, &picture);
        assert!(
            frame.cells.iter().any(|c| c.ch == 'H'),
            "frame should contain 'H'"
        );
    }

    /// Out of time, the lines and fills left are skipped, but labels
    /// and plugin lines still paint.
    #[test]
    fn a_late_paint_skips_lines_and_fills_but_keeps_text_and_overlays() {
        let mut picture = Picture::default();
        line(&mut picture, &[(0, 0), (10, 10)]);
        fill(&mut picture, &[vec![(5, 5), (20, 5), (12, 20)]]);
        picture.text("Hi", 40, 20, Indexed(7));
        let start = picture.points.len();
        picture.points.extend_from_slice(&[(0, 36), (79, 36)]);
        picture.overlay(start, Indexed(9), true);

        let mut canvas = Canvas::new(80, 40);
        canvas.paint(&picture, 0..picture.shapes.len(), || true);
        let frame = canvas.to_map_frame();
        let row = |r: usize| &frame.cells[r * 40..(r + 1) * 40];
        assert!(frame.cells.iter().any(|c| c.ch == 'H'));
        assert!(row(9).iter().all(|c| c.fg == Indexed(9)));
        assert!(row(0).iter().all(|c| c.ch == '\u{2800}'));
    }

    #[test]
    fn test_huge_offscreen_line_no_hang() {
        let mut picture = Picture::default();
        line(&mut picture, &[(50, 50), (1000000, 1000000)]);
        painted(100, 100, &picture);
    }

    #[test]
    fn a_fill_past_the_padding_is_clipped_to_one_ring() {
        let mut picture = Picture::default();
        // Polygon that extends beyond viewport + padding
        let ring = vec![(-200, -200), (200, -200), (200, 200), (-200, 200)];
        clipped_fills(&mut picture, &[ring], 100, 100);
        assert_eq!(picture.rings.len(), 1);
        assert!(picture.rings[0].len() >= 3);
    }

    #[test]
    fn test_large_polygon_no_hang() {
        // 10000-vertex polygon far off-screen — previously caused earcut hang
        let ring: Vec<(i32, i32)> = (0..10000)
            .map(|i| {
                let angle = (i as f64) * std::f64::consts::TAU / 10000.0;
                let r = 50000.0;
                ((r * angle.cos()) as i32, (r * angle.sin()) as i32)
            })
            .collect();
        // Clip first, then polygon — should be fast
        let mut picture = Picture::default();
        clipped_fills(&mut picture, &[ring], 200, 200);
        painted(200, 200, &picture);
    }

    // ── Degenerate polygon tests ─────────────────────────────────────────

    #[test]
    fn test_polygon_collinear_no_hang() {
        let mut picture = Picture::default();
        fill(&mut picture, &[vec![(10, 10), (50, 10), (90, 10)]]);
        painted(100, 100, &picture);
    }

    #[test]
    fn test_polygon_degenerate_outer_with_holes_skipped() {
        // Outer ring with only 3 vertices + a hole — degenerate
        let outer = vec![(10, 10), (50, 10), (30, 30)];
        let hole = vec![(20, 15), (30, 15), (25, 20)];
        // Should not hang (outer_len < 4 with holes → skip)
        let mut picture = Picture::default();
        fill(&mut picture, &[outer, hole]);
        assert!(!has_braille(&painted(100, 100, &picture)));
    }

    #[test]
    fn test_polygon_many_holes_no_hang() {
        // Outer ring + 20 tiny holes
        let outer = vec![(0, 0), (100, 0), (100, 100), (0, 100)];
        let mut rings = vec![outer];
        for i in 0..20 {
            let x = (i % 5) * 15 + 10;
            let y = (i / 5) * 15 + 10;
            rings.push(vec![(x, y), (x + 5, y), (x + 5, y + 5), (x, y + 5)]);
        }
        let mut picture = Picture::default();
        clipped_fills(&mut picture, &rings, 200, 200);
        painted(200, 200, &picture);
    }
}
