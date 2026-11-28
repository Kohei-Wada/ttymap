//! Render subsystem — transforms tile data into terminal output.

pub mod braille;
pub mod canvas;
pub mod earcut_worker;
pub mod frame;
mod geom;
pub mod label;
pub mod overlay;
pub mod panic_silence;
pub mod pipeline;
mod polygon;
mod project;
pub mod renderer;
pub mod thread;
pub mod view;

/// Padding (in pixels) around the viewport for clipping and point filtering.
pub const VIEWPORT_PADDING: i32 = 64;

/// Calculate canvas pixel dimensions for a terminal area that is all map.
/// Each terminal cell = 2 pixels wide × 4 pixels tall (Braille).
pub fn borderless_canvas_size(cols: u16, rows: u16) -> (usize, usize) {
    let width = cols as usize * 2;
    let height = rows as usize * 4;
    (width.max(4), height.max(4))
}

/// Calculate canvas pixel dimensions from terminal character dimensions.
/// Each terminal cell = 2 pixels wide × 4 pixels tall (Braille).
/// Accounts for map border (2 cols, 2 rows) and footer (1 row).
pub fn canvas_size(cols: u16, rows: u16) -> (usize, usize) {
    let inner_cols = cols.saturating_sub(2) as usize;
    let inner_rows = rows.saturating_sub(3) as usize; // 2 border + 1 footer
    let width = inner_cols * 2;
    let height = inner_rows * 4;
    (width.max(4), height.max(4))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn borderless_canvas_uses_entire_terminal_area() {
        assert_eq!(borderless_canvas_size(80, 24), (160, 96));
    }

    #[test]
    fn framed_canvas_reserves_border_and_footer() {
        assert_eq!(canvas_size(80, 24), (156, 84));
    }

    #[test]
    fn framed_canvas_fills_odd_inner_width() {
        assert_eq!(canvas_size(81, 24), (158, 84));
    }
}
