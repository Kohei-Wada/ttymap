//! Terminal backend that emits only the SGR colours that changed.
//!
//! ratatui's `CrosstermBackend::draw` sends foreground and background
//! together whenever either differs from the previous cell. On a map,
//! almost every colour change is foreground-only (braille strokes on
//! one background), so most of those background codes are redundant.
//! [`SgrDiffBackend`] wraps `CrosstermBackend` and replaces only
//! `draw`; every other call is delegated unchanged. It also skips
//! unchanged cells along a row with a short relative move instead of
//! an absolute one, as long as it knows where the cursor stands.

use std::io::{self, Write};

use crossterm::queue;
use crossterm::style::{
    Attribute, Color as CtColor, Colors, Print, SetAttribute, SetBackgroundColor, SetColors,
    SetForegroundColor, SetUnderlineColor,
};
use ratatui::backend::{Backend, ClearType, CrosstermBackend, IntoCrossterm, WindowSize};
use ratatui::buffer::Cell;
use ratatui::layout::{Position, Size};
use ratatui::style::{Color, Modifier};

#[derive(Debug)]
pub struct SgrDiffBackend<W: Write> {
    inner: CrosstermBackend<W>,
}

impl<W: Write> SgrDiffBackend<W> {
    pub const fn new(writer: W) -> Self {
        Self {
            inner: CrosstermBackend::new(writer),
        }
    }
}

impl<W: Write> Backend for SgrDiffBackend<W> {
    type Error = io::Error;

    fn draw<'a, I>(&mut self, content: I) -> io::Result<()>
    where
        I: Iterator<Item = (u16, u16, &'a Cell)>,
    {
        let w = &mut self.inner;
        let mut fg = Color::Reset;
        let mut bg = Color::Reset;
        let mut underline_color = Color::Reset;
        let mut modifier = Modifier::empty();
        // Where the terminal's cursor is, if the last symbol printed is
        // one whose width is certain.
        let mut cursor: Option<Position> = None;
        for (x, y, cell) in content {
            match cursor {
                Some(p) if p.y == y && p.x == x => {}
                Some(p) if p.y == y && p.x < x => {
                    queue!(w, crossterm::cursor::MoveRight(x - p.x))?;
                }
                _ => queue!(w, crossterm::cursor::MoveTo(x, y))?,
            }
            cursor = one_column(cell.symbol())
                .then(|| x.checked_add(1).map(|x| Position { x, y }))
                .flatten();
            if cell.modifier != modifier {
                queue_modifier_diff(w, modifier, cell.modifier)?;
                modifier = cell.modifier;
            }
            if cell.fg != fg || cell.bg != bg {
                let colors = Colors {
                    foreground: (cell.fg != fg).then(|| cell.fg.into_crossterm()),
                    background: (cell.bg != bg).then(|| cell.bg.into_crossterm()),
                };
                queue!(w, SetColors(colors))?;
                fg = cell.fg;
                bg = cell.bg;
            }
            if cell.underline_color != underline_color {
                queue!(w, SetUnderlineColor(cell.underline_color.into_crossterm()))?;
                underline_color = cell.underline_color;
            }
            queue!(w, Print(cell.symbol()))?;
        }
        queue!(
            w,
            SetForegroundColor(CtColor::Reset),
            SetBackgroundColor(CtColor::Reset),
            SetUnderlineColor(CtColor::Reset),
            SetAttribute(Attribute::Reset),
        )
    }

    fn append_lines(&mut self, n: u16) -> io::Result<()> {
        self.inner.append_lines(n)
    }

    fn hide_cursor(&mut self) -> io::Result<()> {
        self.inner.hide_cursor()
    }

    fn show_cursor(&mut self) -> io::Result<()> {
        self.inner.show_cursor()
    }

    fn get_cursor_position(&mut self) -> io::Result<Position> {
        self.inner.get_cursor_position()
    }

    fn set_cursor_position<P: Into<Position>>(&mut self, position: P) -> io::Result<()> {
        self.inner.set_cursor_position(position)
    }

    fn clear(&mut self) -> io::Result<()> {
        self.inner.clear()
    }

    fn clear_region(&mut self, clear_type: ClearType) -> io::Result<()> {
        self.inner.clear_region(clear_type)
    }

    fn size(&self) -> io::Result<Size> {
        self.inner.size()
    }

    fn window_size(&mut self) -> io::Result<WindowSize> {
        self.inner.window_size()
    }

    fn flush(&mut self) -> io::Result<()> {
        Backend::flush(&mut self.inner)
    }
}

/// Same sequences as ratatui-crossterm's private `ModifierDiff`.
/// Whether `symbol` surely takes one column: printable ASCII or a
/// braille pattern, which is what a map is made of.
fn one_column(symbol: &str) -> bool {
    let mut chars = symbol.chars();
    match (chars.next(), chars.next()) {
        (Some(c), None) => {
            c.is_ascii_graphic() || c == ' ' || ('\u{2800}'..='\u{28ff}').contains(&c)
        }
        _ => false,
    }
}

fn queue_modifier_diff(w: &mut impl Write, from: Modifier, to: Modifier) -> io::Result<()> {
    let removed = from - to;
    if removed.contains(Modifier::REVERSED) {
        queue!(w, SetAttribute(Attribute::NoReverse))?;
    }
    let reset_intensity = removed.contains(Modifier::BOLD) || removed.contains(Modifier::DIM);
    if reset_intensity {
        queue!(w, SetAttribute(Attribute::NormalIntensity))?;
        if to.contains(Modifier::DIM) {
            queue!(w, SetAttribute(Attribute::Dim))?;
        }
        if to.contains(Modifier::BOLD) {
            queue!(w, SetAttribute(Attribute::Bold))?;
        }
    }
    if removed.contains(Modifier::ITALIC) {
        queue!(w, SetAttribute(Attribute::NoItalic))?;
    }
    if removed.contains(Modifier::UNDERLINED) {
        queue!(w, SetAttribute(Attribute::NoUnderline))?;
    }
    if removed.contains(Modifier::CROSSED_OUT) {
        queue!(w, SetAttribute(Attribute::NotCrossedOut))?;
    }
    if removed.contains(Modifier::HIDDEN) {
        queue!(w, SetAttribute(Attribute::NoHidden))?;
    }
    if removed.contains(Modifier::SLOW_BLINK) || removed.contains(Modifier::RAPID_BLINK) {
        queue!(w, SetAttribute(Attribute::NoBlink))?;
    }

    let added = to - from;
    if added.contains(Modifier::REVERSED) {
        queue!(w, SetAttribute(Attribute::Reverse))?;
    }
    if added.contains(Modifier::BOLD) && !reset_intensity {
        queue!(w, SetAttribute(Attribute::Bold))?;
    }
    if added.contains(Modifier::ITALIC) {
        queue!(w, SetAttribute(Attribute::Italic))?;
    }
    if added.contains(Modifier::UNDERLINED) {
        queue!(w, SetAttribute(Attribute::Underlined))?;
    }
    if added.contains(Modifier::DIM) && !reset_intensity {
        queue!(w, SetAttribute(Attribute::Dim))?;
    }
    if added.contains(Modifier::CROSSED_OUT) {
        queue!(w, SetAttribute(Attribute::CrossedOut))?;
    }
    if added.contains(Modifier::HIDDEN) {
        queue!(w, SetAttribute(Attribute::Hidden))?;
    }
    if added.contains(Modifier::SLOW_BLINK) {
        queue!(w, SetAttribute(Attribute::SlowBlink))?;
    }
    if added.contains(Modifier::RAPID_BLINK) {
        queue!(w, SetAttribute(Attribute::RapidBlink))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::buffer::Buffer;
    use ratatui::layout::Rect;
    use ratatui::style::Style;
    use std::cell::RefCell;
    use std::rc::Rc;

    #[derive(Clone, Default)]
    struct Shared(Rc<RefCell<Vec<u8>>>);

    impl Write for Shared {
        fn write(&mut self, b: &[u8]) -> io::Result<usize> {
            self.0.borrow_mut().write(b)
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    impl Shared {
        fn text(&self) -> String {
            String::from_utf8(self.0.borrow().clone()).unwrap()
        }
    }

    fn render(cells: &[(Color, Color, Modifier)]) -> (String, String) {
        let mut buf = Buffer::empty(Rect::new(0, 0, cells.len() as u16, 1));
        for (i, (fg, bg, m)) in cells.iter().enumerate() {
            buf[(i as u16, 0)]
                .set_symbol("x")
                .set_style(Style::new().fg(*fg).bg(*bg).add_modifier(*m));
        }
        let content = || {
            buf.content
                .iter()
                .enumerate()
                .map(|(i, c)| (i as u16, 0u16, c))
        };
        let (ours, stock) = (Shared::default(), Shared::default());
        SgrDiffBackend::new(ours.clone()).draw(content()).unwrap();
        CrosstermBackend::new(stock.clone())
            .draw(content())
            .unwrap();
        (ours.text(), stock.text())
    }

    fn draw_at(cells: &[(u16, u16, &str)]) -> String {
        let mut buf = Buffer::empty(Rect::new(0, 0, 20, 3));
        for (x, y, s) in cells {
            buf[(*x, *y)].set_symbol(s);
        }
        let out = Shared::default();
        SgrDiffBackend::new(out.clone())
            .draw(cells.iter().map(|(x, y, _)| (*x, *y, &buf[(*x, *y)])))
            .unwrap();
        out.text()
    }

    #[test]
    fn a_gap_along_a_row_is_a_relative_move() {
        let out = draw_at(&[(0, 0, "⣿"), (1, 0, "a"), (5, 0, "b"), (2, 1, "c")]);
        assert!(out.starts_with("\x1b[1;1H⣿a\x1b[3Cb\x1b[2;3Hc"), "{out:?}");
    }

    #[test]
    fn after_a_symbol_of_unsure_width_the_move_is_absolute() {
        let out = draw_at(&[(0, 0, "東"), (4, 0, "b")]);
        assert!(out.starts_with("\x1b[1;1H東\x1b[1;5Hb"), "{out:?}");
    }

    #[test]
    fn fg_only_change_omits_background() {
        let bg = Color::Rgb(1, 2, 3);
        let (ours, stock) = render(&[
            (Color::Red, bg, Modifier::empty()),
            (Color::Blue, bg, Modifier::empty()),
        ]);
        assert_eq!(
            ours,
            "\x1b[1;1H\x1b[38;5;1;48;2;1;2;3mx\x1b[38;5;4mx\x1b[39m\x1b[49m\x1b[59m\x1b[0m"
        );
        assert!(ours.len() < stock.len());
    }

    #[test]
    fn background_changes_are_still_emitted() {
        let (ours, _) = render(&[
            (Color::Red, Color::Reset, Modifier::empty()),
            (Color::Red, Color::Rgb(9, 9, 9), Modifier::empty()),
            (Color::Green, Color::Blue, Modifier::empty()),
            (Color::Green, Color::Reset, Modifier::empty()),
        ]);
        assert_eq!(
            ours,
            "\x1b[1;1H\x1b[38;5;1mx\x1b[48;2;9;9;9mx\x1b[38;5;2;48;5;4mx\x1b[49mx\
             \x1b[39m\x1b[49m\x1b[59m\x1b[0m"
        );
    }

    #[test]
    fn attributes_match_stock_and_reset_at_end() {
        let cells = [
            (Color::Red, Color::Blue, Modifier::REVERSED | Modifier::BOLD),
            (Color::Red, Color::Blue, Modifier::DIM),
            (Color::Red, Color::Blue, Modifier::empty()),
        ];
        let (ours, stock) = render(&cells);
        assert_eq!(ours, stock);
        assert!(ours.ends_with("\x1b[0m"));
    }

    /// Replays an SGR stream and returns, per printed cell, the fg / bg /
    /// other-attribute state the terminal would be in.
    fn replay(out: &str) -> Vec<(String, String, Vec<String>)> {
        let (mut fg, mut bg, mut attrs) = (String::new(), String::new(), Vec::<String>::new());
        let mut cells = Vec::new();
        let mut rest = out;
        while let Some(c) = rest.chars().next() {
            if let Some(seq) = rest.strip_prefix("\x1b[") {
                let end = seq.find(|c: char| c.is_ascii_alphabetic()).unwrap();
                if &seq[end..=end] == "m" {
                    let ps: Vec<&str> = seq[..end].split(';').collect();
                    let mut k = 0;
                    while k < ps.len() {
                        let n = match ps.get(k + 1) {
                            Some(&"5") => 3,
                            Some(&"2") => 5,
                            _ => 1,
                        };
                        match ps[k] {
                            "38" => fg = ps[k..k + n].join(";"),
                            "48" => bg = ps[k..k + n].join(";"),
                            "39" => fg.clear(),
                            "49" => bg.clear(),
                            "0" => {
                                fg.clear();
                                bg.clear();
                                attrs.clear();
                            }
                            a => attrs.push(a.to_string()),
                        }
                        k += if matches!(ps[k], "38" | "48") { n } else { 1 };
                    }
                }
                rest = &seq[end + 1..];
            } else {
                cells.push((fg.clone(), bg.clone(), attrs.clone()));
                rest = &rest[c.len_utf8()..];
            }
        }
        cells
    }

    #[test]
    fn mixed_colours_render_like_stock() {
        let palette = [
            Color::Reset,
            Color::Red,
            Color::Indexed(236),
            Color::Rgb(40, 40, 60),
            Color::Rgb(200, 180, 0),
        ];
        let mods = [Modifier::empty(), Modifier::BOLD, Modifier::REVERSED];
        let mut seed = 0x2545_f491_u32;
        let mut next = |n: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed as usize % n
        };
        let cells: Vec<_> = (0..400)
            .map(|_| {
                (
                    palette[next(palette.len())],
                    palette[next(palette.len())],
                    mods[next(mods.len())],
                )
            })
            .collect();
        let (ours, stock) = render(&cells);
        assert_eq!(replay(&ours).len(), cells.len());
        assert_eq!(replay(&ours), replay(&stock));
        assert!(ours.len() < stock.len());
    }
}
