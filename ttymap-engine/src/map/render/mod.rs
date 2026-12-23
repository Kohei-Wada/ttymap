//! Render subsystem — transforms tile data into terminal output.

pub mod braille;
pub mod canvas;
pub mod earcut_worker;
pub mod frame;
mod geom;
pub mod label;
pub mod objects;
pub mod overlay;
pub mod panic_silence;
mod picture;
pub mod pipeline;
pub mod places;
mod polygon;
mod project;
pub mod renderer;
mod roadname;
pub mod street;
pub mod thread;
pub mod view;
pub mod view3d;

/// Padding (in pixels) around the viewport for clipping and point filtering.
pub const VIEWPORT_PADDING: i32 = 64;

/// Calculate canvas pixel dimensions for a terminal area that is all map.
/// Each terminal cell = 2 pixels wide × 4 pixels tall (Braille).
pub fn canvas_size(cols: u16, rows: u16) -> (usize, usize) {
    let width = cols as usize * 2;
    let height = rows as usize * 4;
    (width.max(4), height.max(4))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canvas_uses_entire_terminal_area() {
        assert_eq!(canvas_size(80, 24), (160, 96));
    }
}
