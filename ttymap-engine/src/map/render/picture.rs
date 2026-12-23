//! The flat map as shapes in paint order, in dot coordinates, before
//! `Canvas` packs them into braille cells.
//!
//! Every point lives in one flat buffer, every ring and label text in
//! another; shapes hold ranges into them. `clear` keeps the capacity,
//! so a frame drawn like the last one allocates nothing here.

use std::ops::Range;

use crate::theme::Color;

pub(super) enum Shape {
    /// A polyline, its dots added to those under it.
    Line { points: Range<usize>, color: Color },
    /// A plugin polyline, punched through cells a fill saturated when
    /// `halo` is set, else its dots added to those under it.
    Overlay {
        points: Range<usize>,
        color: Color,
        halo: bool,
    },
    /// An outer ring and its holes, clipped to the padded viewport.
    /// Ranges into `Picture::rings`.
    Fill {
        rings: Range<usize>,
        color: Color,
        density: u8,
    },
    /// A label written from the dot at `x`, `y`.
    Text {
        text: Range<usize>,
        x: usize,
        y: usize,
        color: Color,
    },
}

#[derive(Default)]
pub(super) struct Picture {
    pub(super) background: Option<Color>,
    pub(super) shapes: Vec<Shape>,
    pub(super) points: Vec<(i32, i32)>,
    /// Ranges into `points`, one per ring of a fill.
    pub(super) rings: Vec<Range<usize>>,
    pub(super) text: String,
}

impl Picture {
    pub(super) fn clear(&mut self) {
        self.background = None;
        self.shapes.clear();
        self.points.clear();
        self.rings.clear();
        self.text.clear();
    }

    /// Keep the points added since `start` as a line, or drop them if
    /// there are too few to draw.
    pub(super) fn line(&mut self, start: usize, color: Color) {
        if let Some(points) = self.span(start, 2) {
            self.shapes.push(Shape::Line { points, color });
        }
    }

    /// `line` for a plugin polyline.
    pub(super) fn overlay(&mut self, start: usize, color: Color, halo: bool) {
        if let Some(points) = self.span(start, 2) {
            self.shapes.push(Shape::Overlay {
                points,
                color,
                halo,
            });
        }
    }

    /// Keep the points added since `start` as a ring of the fill being
    /// built, or drop them if they don't make a ring.
    pub(super) fn ring(&mut self, start: usize) {
        if let Some(ring) = self.span(start, 3) {
            self.rings.push(ring);
        }
    }

    /// Close the rings added since `first` into a fill, if any.
    pub(super) fn fill(&mut self, first: usize, color: Color, density: u8) {
        if self.rings.len() > first {
            let rings = first..self.rings.len();
            self.shapes.push(Shape::Fill {
                rings,
                color,
                density,
            });
        }
    }

    pub(super) fn text(&mut self, text: &str, x: usize, y: usize, color: Color) {
        let start = self.text.len();
        self.text.push_str(text);
        let text = start..self.text.len();
        self.shapes.push(Shape::Text { text, x, y, color });
    }

    fn span(&mut self, start: usize, min: usize) -> Option<Range<usize>> {
        if self.points.len() - start < min {
            self.points.truncate(start);
            return None;
        }
        Some(start..self.points.len())
    }
}
