//! The cells drawn over the map in a frame.
//!
//! Lua draws into a [`Grid`] instead of the terminal's buffer, so what it
//! drew can be read back cell by cell and laid over any map with
//! [`Grid::draw`]. A cell holds only what was drawn: a glyph or colour
//! left `None` lets the map's show through.

use compact_str::CompactString;
use ratatui::buffer::{Buffer, Cell, CellWidth};
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ttymap_engine::theme::palette::xterm_rgb;
use unicode_segmentation::UnicodeSegmentation;

const UNDRAWN_SYMBOL: &str = "\u{FFFF}";

/// A cell no drawing has touched, in [`Grid::paint`]'s buffer; its
/// colours tell which ones a drawing set.
const UNDRAWN: Cell = {
    let mut cell = Cell::new(UNDRAWN_SYMBOL);
    cell.fg = Color::Rgb(1, 2, 3);
    cell.bg = Color::Rgb(3, 2, 1);
    cell
};

/// `*cell == UNDRAWN`, field by field: comparing whole cells is most of a
/// frame's cost of painting into a [`Grid`].
#[allow(deprecated)]
fn undrawn(cell: &Cell) -> bool {
    cell.bg == UNDRAWN.bg
        && cell.fg == UNDRAWN.fg
        && cell.underline_color == UNDRAWN.underline_color
        && cell.modifier == UNDRAWN.modifier
        && cell.diff_option == UNDRAWN.diff_option
        && cell.skip == UNDRAWN.skip
        && cell.symbol() == UNDRAWN_SYMBOL
}

/// What was drawn in one cell.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Over {
    /// The glyph; `None` keeps the one under it.
    pub symbol: Option<CompactString>,
    /// Colours and modifiers; a colour left `None` keeps the one under it.
    pub style: Style,
    /// A wide character under this cell, cut in half by text drawn to
    /// its right, loses its glyph.
    pub cut_wide: bool,
}

impl Over {
    /// A cell cleared to the terminal's defaults, as ratatui's `Cell::reset`.
    fn reset() -> Self {
        Self {
            symbol: Some(CompactString::const_new(" ")),
            style: Style::new()
                .fg(Color::Reset)
                .bg(Color::Reset)
                .remove_modifier(Modifier::all()),
            cut_wide: false,
        }
    }

    /// This cell with `next` drawn over it.
    fn then(&mut self, next: Over) {
        if next.cut_wide && self.symbol.as_deref().is_some_and(|s| s.cell_width() > 1) {
            self.symbol = Some(CompactString::const_new(" "));
        } else if next.cut_wide && self.symbol.is_none() {
            self.cut_wide = true;
        }
        if next.symbol.is_some() {
            self.symbol = next.symbol;
        }
        self.style = self.style.patch(next.style);
    }
}

/// A screen of [`Over`] cells, `None` where nothing was drawn.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Grid {
    area: Rect,
    cells: Vec<Option<Over>>,
    /// The cells drawn, by index, so that clearing and drawing the grid
    /// touch only those.
    drawn: Vec<usize>,
}

impl Grid {
    pub fn new(area: Rect) -> Self {
        Self {
            area,
            cells: vec![None; usize::from(area.width) * usize::from(area.height)],
            drawn: Vec::new(),
        }
    }

    /// Empty the grid for a frame of `area`, keeping its memory.
    pub fn clear(&mut self, area: Rect) {
        if area != self.area {
            *self = Self::new(area);
            return;
        }
        for i in self.drawn.drain(..) {
            self.cells[i] = None;
        }
    }

    pub fn area(&self) -> Rect {
        self.area
    }

    fn index(&self, x: u16, y: u16) -> Option<usize> {
        let a = self.area;
        (x >= a.x && y >= a.y && x < a.right() && y < a.bottom())
            .then(|| usize::from(y - a.y) * usize::from(a.width) + usize::from(x - a.x))
    }

    /// What was drawn at cell `x, y`.
    pub fn get(&self, x: u16, y: u16) -> Option<&Over> {
        self.cells[self.index(x, y)?].as_ref()
    }

    /// Every cell drawn, with its position.
    pub fn iter(&self) -> impl Iterator<Item = (u16, u16, &Over)> {
        let a = self.area;
        self.cells.iter().enumerate().filter_map(move |(i, c)| {
            let (row, col) = (i / usize::from(a.width), i % usize::from(a.width));
            Some((a.x + col as u16, a.y + row as u16, c.as_ref()?))
        })
    }

    /// Every cell drawn, with its position, in the order first drawn.
    pub fn drawn(&self) -> impl Iterator<Item = (u16, u16, &Over)> {
        let a = self.area;
        let width = usize::from(a.width);
        self.drawn.iter().filter_map(move |&i| {
            let over = self.cells[i].as_ref()?;
            Some((a.x + (i % width) as u16, a.y + (i / width) as u16, over))
        })
    }

    /// Make cell `x, y` hold `over` alone, whatever was drawn there.
    pub fn set(&mut self, x: u16, y: u16, over: Option<Over>) {
        let Some(i) = self.index(x, y) else {
            return;
        };
        if self.cells[i].is_none() && over.is_some() {
            self.drawn.push(i);
        }
        self.cells[i] = over;
        if self.drawn.len() > self.cells.len() {
            self.drawn.retain(|&i| self.cells[i].is_some());
            self.drawn.sort_unstable();
            self.drawn.dedup();
        }
    }

    /// Draw `over` at `x, y`, over what is there; nothing outside the grid.
    pub fn put(&mut self, x: u16, y: u16, over: Over) {
        let Some(i) = self.index(x, y) else {
            return;
        };
        match &mut self.cells[i] {
            Some(cell) => cell.then(over),
            empty => {
                *empty = Some(over);
                self.drawn.push(i);
            }
        }
    }

    /// Draw `ch` at `x, y` in `style`.
    pub fn set_char(&mut self, x: u16, y: u16, ch: char, style: Style) {
        let symbol = CompactString::from(&*ch.encode_utf8(&mut [0; 4]));
        self.put(
            x,
            y,
            Over {
                symbol: Some(symbol),
                style,
                cut_wide: false,
            },
        );
    }

    /// Replace the background drawn at `x, y`; `None` shows the map's.
    pub fn set_bg(&mut self, x: u16, y: u16, bg: Option<Color>) {
        if let Some(i) = self.index(x, y) {
            if self.cells[i].is_none() {
                self.drawn.push(i);
            }
            self.cells[i].get_or_insert_default().style.bg = bg;
        }
    }

    /// The background drawn at `x, y`; `None` where the map's shows.
    pub fn bg(&self, x: u16, y: u16) -> Option<Color> {
        self.get(x, y)?.style.bg
    }

    /// Write `text` from `x, y` as ratatui's `Buffer::set_stringn` does:
    /// at most `max_width` columns, cut at the grid's right edge, the
    /// cells a wide character hides cleared.
    pub fn set_stringn(&mut self, x: u16, y: u16, text: &str, max_width: usize, style: Style) {
        let max_width = u16::try_from(max_width).unwrap_or(u16::MAX);
        let mut remaining = self.area.right().saturating_sub(x).min(max_width);
        let mut x = x;
        let graphemes = text
            .graphemes(true)
            .filter(|g| !g.contains(char::is_control))
            .map(|g| (g, g.cell_width()))
            .filter(|(_, w)| *w > 0)
            .map_while(|(g, w)| {
                remaining = remaining.checked_sub(w)?;
                Some((g, w))
            });
        for (g, w) in graphemes {
            self.put(
                x,
                y,
                Over {
                    symbol: Some(g.into()),
                    style,
                    cut_wide: false,
                },
            );
            let next = x + w;
            x += 1;
            while x < next {
                self.put(x, y, Over::reset());
                x += 1;
            }
        }
    }

    /// Patch the style of every cell in `rect`.
    pub fn set_style(&mut self, rect: Rect, style: Style) {
        let rect = rect.intersection(self.area);
        for y in rect.top()..rect.bottom() {
            for x in rect.left()..rect.right() {
                self.put(
                    x,
                    y,
                    Over {
                        style,
                        ..Over::default()
                    },
                );
            }
        }
    }

    /// Clear `rect`, and blank a wide character it cuts in half on its left,
    /// as [`crate::compositor::window::cover`] does in a buffer.
    pub fn cover(&mut self, rect: Rect) {
        let rect = rect.intersection(self.area);
        for y in rect.top()..rect.bottom() {
            for x in rect.left()..rect.right() {
                self.put(x, y, Over::reset());
            }
            if rect.x > self.area.x && !rect.is_empty() {
                self.put(
                    rect.x - 1,
                    y,
                    Over {
                        cut_wide: true,
                        ..Over::default()
                    },
                );
            }
        }
    }

    /// Lay every cell of `buf` over the grid: its glyph and colours.
    pub fn put_buffer(&mut self, buf: &Buffer) {
        for (i, cell) in buf.content.iter().enumerate() {
            let (x, y) = buf.pos_of(i);
            self.put(
                x,
                y,
                Over {
                    symbol: Some(cell.symbol().into()),
                    style: Style::new().fg(cell.fg).bg(cell.bg),
                    cut_wide: false,
                },
            );
        }
    }

    /// Draw with ratatui over the grid: `draw` paints into `scratch`, the
    /// grid's size with every cell undrawn, and each cell it drew replaces
    /// what is under it. A wide character just left of a drawn cell loses
    /// its glyph, as a terminal cuts it.
    pub fn paint(&mut self, scratch: &mut Buffer, draw: impl FnOnce(&mut Buffer)) {
        if scratch.area != self.area {
            *scratch = Buffer::filled(self.area, UNDRAWN);
        }
        draw(scratch);
        let a = self.area;
        let width = usize::from(a.width);
        let mut after_drawn = true;
        for (i, cell) in scratch.content.iter_mut().enumerate() {
            let (x, y) = (a.x + (i % width) as u16, a.y + (i / width) as u16);
            if x == a.x {
                after_drawn = true;
            }
            if undrawn(cell) {
                after_drawn = false;
                continue;
            }
            let over = if cell.symbol() == UNDRAWN_SYMBOL {
                // Only restyled: what it did not set shows through.
                let mut style = Style::new().add_modifier(cell.modifier);
                style.fg = (cell.fg != UNDRAWN.fg).then_some(cell.fg);
                style.bg = (cell.bg != UNDRAWN.bg).then_some(cell.bg);
                Over {
                    style,
                    ..Over::default()
                }
            } else {
                Over {
                    symbol: Some(cell.symbol().into()),
                    style: Style::new()
                        .fg(cell.fg)
                        .bg(cell.bg)
                        .add_modifier(cell.modifier)
                        .remove_modifier(Modifier::all() - cell.modifier),
                    cut_wide: false,
                }
            };
            *cell = UNDRAWN;
            if over.symbol.is_none() {
                self.put(x, y, over);
                continue;
            }
            if !after_drawn {
                self.put(
                    x - 1,
                    y,
                    Over {
                        cut_wide: true,
                        ..Over::default()
                    },
                );
            }
            after_drawn = true;
            self.put(x, y, over);
        }
    }

    /// Draw the grid over `buf`.
    pub fn draw(&self, buf: &mut Buffer) {
        let width = usize::from(self.area.width);
        for &i in &self.drawn {
            let Some(over) = &self.cells[i] else {
                continue;
            };
            let x = self.area.x + (i % width) as u16;
            let y = self.area.y + (i / width) as u16;
            if !buf.area.contains((x, y).into()) {
                continue;
            }
            let cell = &mut buf[(x, y)];
            if over.cut_wide && cell.symbol().cell_width() > 1 {
                cell.set_symbol(" ");
            }
            if let Some(symbol) = &over.symbol {
                cell.set_symbol(symbol);
            }
            cell.set_style(over.style);
            if over.symbol.is_some() && over.style.bg.is_none() {
                cell.bg = readable_under(cell.fg, cell.bg);
            }
        }
    }
}

/// The ground `bg` under text in `fg`, darkened where the two are too
/// near in lightness to read, as text on a white face in the 3D view.
fn readable_under(fg: Color, bg: Color) -> Color {
    let rgb = |c: Color| match c {
        Color::Rgb(r, g, b) => Some([r, g, b].map(i32::from)),
        Color::Indexed(i) => Some(xterm_rgb(i)),
        _ => None,
    };
    let (Some(f), Some(b)) = (rgb(fg), rgb(bg)) else {
        return bg;
    };
    // WCAG relative luminance, and below 1.4 to 1 of contrast the text is lost.
    let lum = |c: [i32; 3]| {
        let lin = |v: i32| {
            let v = v as f32 / 255.0;
            if v <= 0.04045 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * lin(c[0]) + 0.7152 * lin(c[1]) + 0.0722 * lin(c[2])
    };
    let (hi, lo) = (lum(f).max(lum(b)), lum(f).min(lum(b)));
    if (hi + 0.05) / (lo + 0.05) >= 1.4 {
        return bg;
    }
    match bg {
        Color::Rgb(r, g, b) => Color::Rgb(r / 3, g / 3, b / 3),
        _ => Color::Indexed(16),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compositor::window::cover;

    /// A row of `text` in a buffer `width` wide, every cell given `bg`.
    fn under(text: &str, width: u16, bg: Color) -> Buffer {
        let mut buf = Buffer::empty(Rect::new(0, 0, width, 1));
        buf.set_style(buf.area, Style::new().bg(bg).fg(Color::Indexed(3)));
        buf.set_string(0, 0, text, Style::new());
        buf
    }

    type Step<'a> = dyn Fn(&mut Buffer, &mut Grid) + 'a;

    /// Drawing into a grid and then over a buffer gives the buffer that
    /// drawing into it directly gives.
    #[test]
    fn a_grid_draws_what_the_buffer_would() {
        let style = Style::new().fg(Color::Indexed(9));
        let ground = Color::Indexed(60);
        let steps: [&Step<'_>; 6] = [
            &|b, g| {
                b.set_stringn(1, 0, "a東b", 4, style);
                g.set_stringn(1, 0, "a東b", 4, style);
            },
            &|b, g| {
                b.set_stringn(5, 0, "東京", 9, style);
                g.set_stringn(5, 0, "東京", 9, style);
            },
            &|b, g| {
                let r = Rect::new(3, 0, 4, 1);
                b.set_style(r, Style::new().add_modifier(Modifier::REVERSED));
                g.set_style(r, Style::new().add_modifier(Modifier::REVERSED));
            },
            &|b, g| {
                let r = Rect::new(7, 0, 2, 1);
                cover(b, r);
                g.cover(r);
            },
            &|b, g| {
                b.set_stringn(7, 0, "xy", 2, Style::new().fg(Color::Indexed(1)));
                g.set_stringn(7, 0, "xy", 2, Style::new().fg(Color::Indexed(1)));
            },
            &|b, g| {
                b[(8, 0)].set_bg(ground);
                g.set_bg(8, 0, Some(ground));
            },
        ];
        for map in ["", "..東西......", "日本語の地名です"] {
            let mut direct = under(map, 12, ground);
            let mut grid = Grid::new(direct.area);
            for step in &steps {
                step(&mut direct, &mut grid);
            }
            let mut laid = under(map, 12, ground);
            grid.draw(&mut laid);
            assert_eq!(laid, direct, "over {map:?}");
        }
    }

    /// Text on a ground as light as itself, as a white face in the 3D
    /// view, darkens that ground so it can be read; on a dark ground it
    /// stays as it is.
    #[test]
    fn text_on_a_ground_as_light_as_itself_darkens_the_ground() {
        let white = Color::Rgb(255, 255, 255);
        for (fg, ground, readable) in [
            (Color::Rgb(230, 230, 230), white, false),
            (Color::Indexed(255), white, false),
            (Color::Indexed(255), Color::Rgb(20, 30, 60), true),
        ] {
            let text = Style::new().fg(fg);
            let mut grid = Grid::new(Rect::new(0, 0, 4, 1));
            grid.set_stringn(0, 0, "km", 4, text);
            let mut laid = under("", 4, ground);
            grid.draw(&mut laid);
            let bg = laid[(0, 0)].bg;
            if readable {
                assert_eq!(bg, ground);
            } else {
                assert!(matches!(bg, Color::Rgb(r, _, _) if r < 128), "{bg:?}");
            }
            assert_eq!(laid[(2, 0)].bg, ground, "the ground beside the text stays");
        }
    }

    /// Windows painted through a grid land as they do painted straight
    /// onto the screen, a wide character they half cover included.
    #[test]
    fn painting_into_a_grid_draws_what_the_buffer_would() {
        let paint = |b: &mut Buffer| {
            cover(b, Rect::new(3, 0, 4, 1));
            b.set_stringn(3, 0, "[ok]", 4, Style::new().fg(Color::Indexed(2)));
            b[(9, 0)].set_style(Style::new().add_modifier(Modifier::BOLD));
        };
        for map in ["", "..東西......", "日本語の地名です"] {
            let mut direct = under(map, 12, Color::Indexed(60));
            direct.set_stringn(0, 0, "あ", 2, Style::new());
            let mut grid = Grid::new(direct.area);
            grid.set_stringn(0, 0, "あ", 2, Style::new());
            paint(&mut direct);
            let mut scratch = Buffer::empty(Rect::default());
            grid.paint(&mut scratch, paint);
            let mut laid = under(map, 12, Color::Indexed(60));
            grid.draw(&mut laid);
            assert_eq!(laid, direct, "over {map:?}");
            assert!(
                scratch.content.iter().all(|c| *c == UNDRAWN),
                "left undrawn"
            );
        }
    }

    #[test]
    fn text_cutting_a_wide_character_blanks_it() {
        for map in ["東京", "ab"] {
            let mut direct = under(map, 4, Color::Reset);
            cover(&mut direct, Rect::new(1, 0, 2, 1));
            let mut grid = Grid::new(direct.area);
            grid.cover(Rect::new(1, 0, 2, 1));
            let mut laid = under(map, 4, Color::Reset);
            grid.draw(&mut laid);
            assert_eq!(laid, direct, "{map}");
        }
    }

    #[test]
    fn cells_left_undrawn_show_the_map() {
        let mut grid = Grid::new(Rect::new(2, 1, 5, 2));
        grid.set_stringn(3, 2, "hi", 9, Style::new().fg(Color::Indexed(4)));
        grid.put(0, 0, Over::reset());
        let drawn: Vec<_> = grid
            .iter()
            .map(|(x, y, o)| (x, y, o.symbol.as_deref().unwrap_or("")))
            .collect();
        assert_eq!(drawn, [(3, 2, "h"), (4, 2, "i")]);
        assert_eq!(grid.get(3, 2).unwrap().style.bg, None, "the map's ground");
        let area = grid.area();
        grid.clear(area);
        assert_eq!(grid, Grid::new(area));
    }
}
