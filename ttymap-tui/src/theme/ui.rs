//! Ratatui adapter — converts palette `u8` values to ratatui styles.
//!
//! Plugins never see this type. They get [`crate::theme::StyleKind`]
//! via `RenderWindow::style()`, which resolves here.

use ratatui::style::{Color, Style};
use ratatui::widgets::{Block, BorderType, Borders};

use super::ColorPalette;

/// Computed UI theme from a [`ColorPalette`]. The `Color` fields
/// are `Color::Indexed(u8)` — xterm-256 palette entries.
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
            accent: Color::Indexed(p.accent),
            accent_alt: Color::Indexed(p.accent_alt),
            focus: Color::Indexed(p.focus),
            fg: Color::Indexed(p.fg),
            muted_color: Color::Indexed(p.muted),
            bg: Color::Indexed(p.background),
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
