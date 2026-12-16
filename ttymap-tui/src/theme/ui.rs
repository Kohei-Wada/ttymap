//! Ratatui adapter — converts palette colors to ratatui styles.
//!
//! Plugins never see this type. They get [`crate::theme::StyleKind`]
//! via `RenderWindow::style()`, which resolves here.

use ratatui::style::{Color, Style};
use ratatui::widgets::{Block, BorderType, Borders};

use super::{ColorPalette, StyleKind};
use ttymap_engine::theme::{Color as PaletteColor, ColorOverrides};

/// Computed UI theme from a [`ColorPalette`].
pub struct UiTheme {
    pub accent: Color,
    pub accent_alt: Color,
    pub focus: Color,
    pub fg: Color,
    pub muted_color: Color,
    pub bg: Color,
    /// Raw palette retained so callers (e.g. the Lua bridge's colour
    /// resolver) can access palette indices that aren't promoted to
    /// `Color` fields here.
    pub palette: ColorPalette,
}

impl UiTheme {
    pub fn from_palette(p: &ColorPalette) -> Self {
        Self {
            accent: color(p.accent),
            accent_alt: color(p.accent_alt),
            focus: color(p.focus),
            fg: color(p.fg),
            muted_color: color(p.muted),
            bg: color(p.background),
            palette: ColorPalette { ..*p },
        }
    }

    /// Build a theme-styled bordered block with `title`. Used by
    /// `RenderWindow::panel` to wrap content in a framed container.
    /// Unfocused panels get a subtle muted border; the focused one
    /// switches to `focus` so the active section pops out.
    pub fn panel(&self, title: &str, focused: bool) -> Block<'static> {
        let border = if focused {
            self.focus
        } else {
            self.muted_color
        };
        Block::new()
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(border).bg(self.bg))
            .title(format!(" {} ", title))
            .style(Style::default().bg(self.bg))
    }

    /// The one row a folded window shows.
    pub fn title_row(&self, title: &str) -> Block<'static> {
        self.panel(title, false).borders(Borders::TOP)
    }

    /// The foreground of a style keyword as drawn on the map. Accent
    /// stays the palette accent even in themes whose window text is
    /// quiet, so markers keep their colour.
    pub fn style_color(&self, kind: StyleKind) -> PaletteColor {
        match kind {
            StyleKind::Accent => palette_color(self.accent),
            StyleKind::Road => self.palette.road_motorway,
            StyleKind::Muted | StyleKind::MutedFg => palette_color(self.muted_color),
            other => other
                .resolve(self)
                .fg
                .map_or_else(|| palette_color(self.fg), palette_color),
        }
    }

    /// The color a style keyword, else a `ttymap.opt.colors` name,
    /// stands for.
    pub fn named_color(&self, name: &str) -> Option<PaletteColor> {
        match StyleKind::from_name(name) {
            Some(kind) => Some(self.style_color(kind)),
            None => ColorOverrides::get(&self.palette, name),
        }
    }
}

/// A ratatui color as a palette color; the theme only makes indexed
/// and 24-bit ones.
pub fn palette_color(color: Color) -> PaletteColor {
    match color {
        Color::Indexed(index) => PaletteColor::Indexed(index),
        Color::Rgb(r, g, b) => PaletteColor::Rgb([r, g, b]),
        _ => PaletteColor::Indexed(7),
    }
}

/// `color` as ratatui draws it.
pub fn color(color: PaletteColor) -> Color {
    match color {
        PaletteColor::Indexed(index) => Color::Indexed(index),
        PaletteColor::Rgb([r, g, b]) => Color::Rgb(r, g, b),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::{BRIGHT, DARK};
    use ratatui::buffer::Buffer;
    use ratatui::layout::Rect;
    use ratatui::widgets::Widget;

    fn border(p: &ColorPalette, focused: bool) -> (String, Color) {
        let area = Rect::new(0, 0, 6, 3);
        let mut buf = Buffer::empty(area);
        UiTheme::from_palette(p)
            .panel("", focused)
            .render(area, &mut buf);
        (buf[(0, 0)].symbol().to_string(), buf[(0, 0)].fg)
    }

    #[test]
    fn borders_are_gray_and_the_focused_one_stands_out() {
        for (palette, focused, unfocused) in [(&DARK, 81, 242), (&BRIGHT, 25, 245)] {
            assert_eq!(border(palette, true), ("╭".into(), Color::Indexed(focused)));
            assert_eq!(
                border(palette, false),
                ("╭".into(), Color::Indexed(unfocused))
            );
        }
    }
}
