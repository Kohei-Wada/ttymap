//! Map frame — structured cell data produced by the render pipeline.

use std::fmt::Write;
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::geo::LonLat;
use crate::map::View3d;
use crate::map::render::places::SharedPlaces;
use crate::map::render::street::Street;
use crate::map::render::view3d::Relief;
use crate::theme::{Color, Indexed};

/// A single terminal cell in the rendered map.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MapCell {
    pub ch: char,
    pub fg: Color,
    pub bg: Color,
}

/// A place or station name the engine wrote into a frame.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FrameLabel {
    pub text: String,
    /// The cell its first character is in.
    pub col: u16,
    pub row: u16,
    /// Where on the ground it names.
    pub ll: LonLat,
    /// What it names, in a word: `city`, `station`, `lake`, …
    pub kind: String,
    /// The color it is drawn in.
    pub color: Color,
    /// For a house number, the nearest named road in its tile: a guess
    /// at its street, as the tiles leave it out.
    pub street: Option<String>,
}

/// A complete rendered map frame (row-major grid of cells). `center`,
/// `zoom`, `heading` and `view3d` record the view the frame was rendered at so
/// overlays (wiki markers, etc.) can project points to the same
/// coordinates regardless of how stale the frame is relative to the
/// current app state.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MapFrame {
    pub cells: Vec<MapCell>,
    pub cols: u16,
    pub rows: u16,
    pub center: LonLat,
    pub zoom: f64,
    /// Degrees clockwise from north the top of the frame faces, flat or
    /// 3D.
    pub heading: f64,
    /// The 3D camera the frame was drawn from; `None` for the flat map.
    pub view3d: Option<View3d>,
    /// How many times taller than wide it took a dot to be.
    #[serde(default = "square")]
    pub aspect: f64,
    /// What a 3D frame was drawn on besides its camera, for mapping its
    /// screen to the ground and back; `None` for the flat map.
    pub relief: Option<Arc<Relief>>,
    /// Credit for data drawn in this frame besides the map tiles (the
    /// terrain's elevation), for the attribution line.
    pub credits: Option<String>,
    /// The names written into `cells`, in the order they were placed.
    pub labels: Vec<FrameLabel>,
    /// The names of the places in the tiles about its center.
    #[serde(default)]
    pub places: Vec<SharedPlaces>,
    /// The street at its center, from the finest tiles about it.
    #[serde(default)]
    pub street: Option<Street>,
    /// How many tiles (map and elevation) the frame was drawn without
    /// because they had not loaded yet.
    pub missing: u32,
    /// Milliseconds the engine took to draw it.
    #[serde(default)]
    pub render_ms: f32,
    /// The inset the overlays asked for, drawn at the frame's time.
    #[serde(default)]
    pub inset: Option<Box<MapFrame>>,
    /// Whether the weather in it moves with time, so that a still view
    /// wants drawing again soon.
    #[serde(default)]
    pub moving: bool,
}

fn square() -> f64 {
    1.0
}

impl MapFrame {
    /// A flat frame of `cells` with no view recorded: centred on 0,0 at
    /// zoom 0, north up, without 3D or credits.
    pub fn new(cells: Vec<MapCell>, cols: u16, rows: u16) -> Self {
        Self {
            cells,
            cols,
            rows,
            center: LonLat { lon: 0.0, lat: 0.0 },
            zoom: 0.0,
            heading: 0.0,
            view3d: None,
            aspect: 1.0,
            relief: None,
            credits: None,
            labels: Vec::new(),
            places: Vec::new(),
            street: None,
            missing: 0,
            render_ms: 0.0,
            inset: None,
            moving: false,
        }
    }

    /// Serialize the frame as an ANSI string.
    ///
    /// Emits `\x1b[38;5;Nm` / `\x1b[48;5;Nm`, or `38;2;R;G;B` for a
    /// 24-bit color, only when the fg/bg
    /// changes between adjacent cells, and `\x1b[0m\n` at the end of
    /// each row so copy-paste / stdout pipes produce a well-formed
    /// coloured grid. Used by the in-app `:export` path and by the
    /// `ttymap snap` subcommand.
    pub fn to_ansi(&self) -> String {
        let mut out = String::new();
        let cols = self.cols as usize;
        let rows = self.rows as usize;
        for row in 0..rows {
            let mut last_fg: Option<Color> = None;
            let mut last_bg: Option<Color> = None;
            for col in 0..cols {
                let Some(cell) = self.cells.get(row * cols + col) else {
                    continue;
                };
                if last_fg != Some(cell.fg) {
                    sgr(&mut out, 38, cell.fg);
                    last_fg = Some(cell.fg);
                }
                if last_bg != Some(cell.bg) {
                    sgr(&mut out, 48, cell.bg);
                    last_bg = Some(cell.bg);
                }
                out.push(cell.ch);
            }
            out.push_str("\x1b[0m\n");
        }
        out
    }
}

fn sgr(out: &mut String, layer: u8, color: Color) {
    let _ = match color {
        Indexed(index) => write!(out, "\x1b[{layer};5;{index}m"),
        Color::Rgb([r, g, b]) => write!(out, "\x1b[{layer};2;{r};{g};{b}m"),
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cell(ch: char, fg: u8, bg: u8) -> MapCell {
        MapCell {
            ch,
            fg: Indexed(fg),
            bg: Indexed(bg),
        }
    }

    fn frame_2x2() -> MapFrame {
        // Two rows:
        //   row 0: 'a' fg=1 bg=0, 'b' fg=1 bg=0  (same style → fg/bg
        //          written once)
        //   row 1: 'c' fg=2 bg=0, 'd' fg=2 bg=3  (bg changes mid-row)
        MapFrame::new(
            vec![
                cell('a', 1, 0),
                cell('b', 1, 0),
                cell('c', 2, 0),
                cell('d', 2, 3),
            ],
            2,
            2,
        )
    }

    #[test]
    fn to_ansi_emits_fg_bg_once_per_run() {
        let ansi = frame_2x2().to_ansi();
        // row 0: fg/bg set once, then 'a' 'b', then reset + newline.
        assert_eq!(
            ansi,
            "\x1b[38;5;1m\x1b[48;5;0mab\x1b[0m\n\
             \x1b[38;5;2m\x1b[48;5;0mc\x1b[48;5;3md\x1b[0m\n"
        );
    }

    #[test]
    fn to_ansi_writes_24_bit_colors() {
        let frame = MapFrame::new(
            vec![MapCell {
                ch: 'a',
                fg: Color::Rgb([1, 2, 3]),
                bg: Color::Rgb([250, 251, 252]),
            }],
            1,
            1,
        );
        assert_eq!(
            frame.to_ansi(),
            "\x1b[38;2;1;2;3m\x1b[48;2;250;251;252ma\x1b[0m\n"
        );
    }

    #[test]
    fn to_ansi_newline_count_matches_rows() {
        let ansi = frame_2x2().to_ansi();
        assert_eq!(ansi.matches('\n').count(), 2);
    }

    #[test]
    fn to_ansi_empty_frame() {
        assert_eq!(MapFrame::new(vec![], 0, 0).to_ansi(), "");
    }
}
