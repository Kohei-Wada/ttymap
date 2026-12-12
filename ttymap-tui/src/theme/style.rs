//! Semantic style tags — the bridge between "what a plugin asks for"
//! (Body / Muted / Accent / …) and the concrete `ratatui::Style` the
//! host paints with under the current theme.
//!
//! Lives next to [`UiTheme`] because resolving a tag is a property of
//! the theme, not of any plugin or widget vocabulary. Plugins (Lua)
//! pass keyword strings ("body", "muted", …) which map to a
//! [`StyleKind`] in the bridge; the bridge then resolves through the
//! active [`UiTheme`].

use ratatui::style::{Color, Modifier, Style};

use super::UiTheme;

/// Semantic style tags plugins ask for. [`Self::resolve`] maps to a
/// concrete `ratatui::Style` under the active theme. Adding a new tag
/// requires updating both enum + resolve, no plugin signature change.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StyleKind {
    Body,
    Muted,
    Accent,
    AccentAlt,
    Highlight,
    Selected,
    Link,
    MutedFg,
    Road,
    North,
}

impl StyleKind {
    /// The keyword plugins use for each tag, in both window lines and
    /// map drawing. `None` for a name that is not a tag.
    pub fn from_name(name: &str) -> Option<Self> {
        Some(match name {
            "body" => StyleKind::Body,
            "muted" => StyleKind::Muted,
            "accent" => StyleKind::Accent,
            "accent_alt" => StyleKind::AccentAlt,
            "highlight" => StyleKind::Highlight,
            "selected" => StyleKind::Selected,
            "link" => StyleKind::Link,
            "muted_fg" => StyleKind::MutedFg,
            "road" => StyleKind::Road,
            "north" => StyleKind::North,
            _ => return None,
        })
    }

    /// Map a semantic tag to a concrete `ratatui::Style` under the
    /// active theme.
    pub fn resolve(self, theme: &UiTheme) -> Style {
        let base = Style::default();
        let quiet = theme.palette.quiet_text;
        match self {
            StyleKind::Body => base.fg(theme.fg).bg(theme.bg),
            StyleKind::Muted => base.fg(theme.muted_color).bg(theme.bg),
            StyleKind::Accent if quiet => base.fg(theme.fg).add_modifier(Modifier::BOLD),
            StyleKind::Accent => base.fg(theme.accent),
            StyleKind::AccentAlt => base.fg(theme.accent_alt),
            StyleKind::Highlight if quiet => base.fg(theme.focus),
            StyleKind::Highlight => base.fg(theme.accent_alt),
            StyleKind::Selected => base.fg(theme.focus).add_modifier(Modifier::BOLD),
            StyleKind::Link => base
                .fg(if quiet { theme.fg } else { theme.accent_alt })
                .bg(theme.bg)
                .add_modifier(Modifier::UNDERLINED),
            StyleKind::MutedFg => base.fg(theme.muted_color),
            StyleKind::Road => base.fg(Color::Indexed(theme.palette.road_motorway)),
            StyleKind::North => base.fg(Color::Indexed(theme.palette.north)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_keyword_names_a_tag() {
        for name in [
            "body",
            "muted",
            "accent",
            "accent_alt",
            "highlight",
            "selected",
            "link",
            "muted_fg",
            "road",
            "north",
        ] {
            assert!(StyleKind::from_name(name).is_some(), "{name}");
        }
        assert_eq!(StyleKind::from_name("accent-alt"), None);
    }

    #[test]
    fn body_uses_theme_fg_bg() {
        let p = &crate::theme::DARK;
        let theme = UiTheme::from_palette(p);
        let s = StyleKind::Body.resolve(&theme);
        assert_eq!(s.fg, Some(Color::Indexed(p.fg)));
        assert_eq!(s.bg, Some(Color::Indexed(p.background)));
    }

    #[test]
    fn dark_text_is_white_and_only_what_is_selected_is_blue() {
        let theme = UiTheme::from_palette(&crate::theme::DARK);
        let white = Style::default().fg(Color::Indexed(231));
        let blue = Style::default().fg(Color::Indexed(81));
        assert_eq!(
            StyleKind::Accent.resolve(&theme),
            white.add_modifier(Modifier::BOLD)
        );
        assert_eq!(StyleKind::Highlight.resolve(&theme), blue);
        assert_eq!(
            StyleKind::Selected.resolve(&theme),
            blue.add_modifier(Modifier::BOLD)
        );
        assert_eq!(
            StyleKind::Link.resolve(&theme),
            white
                .bg(Color::Indexed(16))
                .add_modifier(Modifier::UNDERLINED)
        );
    }

    #[test]
    fn bright_styles_are_unchanged() {
        let theme = UiTheme::from_palette(&crate::theme::BRIGHT);
        let fg = |i| Style::default().fg(Color::Indexed(i));
        let bg = Color::Indexed(231);
        for (kind, expected) in [
            (StyleKind::Body, fg(16).bg(bg)),
            (StyleKind::Muted, fg(245).bg(bg)),
            (StyleKind::Accent, fg(25)),
            (StyleKind::Highlight, fg(160)),
            (StyleKind::Selected, fg(25).add_modifier(Modifier::BOLD)),
            (
                StyleKind::Link,
                fg(160).bg(bg).add_modifier(Modifier::UNDERLINED),
            ),
            (StyleKind::MutedFg, fg(245)),
        ] {
            assert_eq!(kind.resolve(&theme), expected, "{kind:?}");
        }
    }
}
