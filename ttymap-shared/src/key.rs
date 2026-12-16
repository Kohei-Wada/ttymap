//! Keys as ttymap names them, owned here so that the plugin host and
//! the compositor do not speak a terminal library's types. The
//! terminal front end converts its events at the edge.

use std::ops::{BitAnd, BitOr, Not};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum KeyCode {
    Char(char),
    Enter,
    Esc,
    Tab,
    BackTab,
    Backspace,
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
    PageUp,
    PageDown,
    Delete,
    Insert,
    F(u8),
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct KeyModifiers(u8);

impl KeyModifiers {
    pub const NONE: Self = Self(0);
    pub const SHIFT: Self = Self(1);
    pub const CONTROL: Self = Self(2);
    pub const ALT: Self = Self(4);

    pub fn contains(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }
}

impl BitAnd for KeyModifiers {
    type Output = Self;
    fn bitand(self, rhs: Self) -> Self {
        Self(self.0 & rhs.0)
    }
}

impl BitOr for KeyModifiers {
    type Output = Self;
    fn bitor(self, rhs: Self) -> Self {
        Self(self.0 | rhs.0)
    }
}

impl Not for KeyModifiers {
    type Output = Self;
    fn not(self) -> Self {
        Self(!self.0 & 7)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct KeyEvent {
    pub code: KeyCode,
    pub modifiers: KeyModifiers,
}

impl KeyEvent {
    pub fn new(code: KeyCode, modifiers: KeyModifiers) -> Self {
        Self { code, modifiers }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct KeyBinding {
    pub code: KeyCode,
    pub modifiers: KeyModifiers,
}

impl KeyBinding {
    pub fn display(&self) -> String {
        let key = key_name(self.code).unwrap_or_else(|| "?".to_string());
        if self.modifiers.contains(KeyModifiers::CONTROL) {
            format!("C-{}", key)
        } else {
            key
        }
    }

    /// The `C-x` / `x` name a key event would be bound under, or `None`
    /// for keys no binding can name (anything with Alt, unnamed keys).
    pub fn name_of(code: KeyCode, modifiers: KeyModifiers) -> Option<String> {
        if modifiers.contains(KeyModifiers::ALT) {
            return None;
        }
        let key = key_name(code)?;
        Some(if modifiers.contains(KeyModifiers::CONTROL) {
            format!("C-{key}")
        } else {
            key
        })
    }
}

fn key_name(code: KeyCode) -> Option<String> {
    Some(match code {
        KeyCode::Char(c) => c.to_string(),
        KeyCode::Left => "Left".to_string(),
        KeyCode::Right => "Right".to_string(),
        KeyCode::Up => "Up".to_string(),
        KeyCode::Down => "Down".to_string(),
        KeyCode::Enter => "Enter".to_string(),
        KeyCode::Esc => "Esc".to_string(),
        KeyCode::Tab => "Tab".to_string(),
        KeyCode::Backspace => "Backspace".to_string(),
        KeyCode::F(n @ 1..=12) => format!("F{n}"),
        _ => return None,
    })
}

pub fn parse_key_binding(s: &str) -> Option<KeyBinding> {
    if let Some(ch) = s.strip_prefix("C-") {
        let code = parse_key_code(ch)?;
        Some(KeyBinding {
            code,
            modifiers: KeyModifiers::CONTROL,
        })
    } else {
        let code = parse_key_code(s)?;
        Some(KeyBinding {
            code,
            modifiers: KeyModifiers::NONE,
        })
    }
}

fn parse_key_code(s: &str) -> Option<KeyCode> {
    match s {
        "Left" => Some(KeyCode::Left),
        "Right" => Some(KeyCode::Right),
        "Up" => Some(KeyCode::Up),
        "Down" => Some(KeyCode::Down),
        "Enter" => Some(KeyCode::Enter),
        "Esc" => Some(KeyCode::Esc),
        "Tab" => Some(KeyCode::Tab),
        "Backspace" => Some(KeyCode::Backspace),
        s if s.chars().count() == 1 => s.chars().next().map(KeyCode::Char),
        s => s
            .strip_prefix('F')
            .and_then(|n| n.parse().ok())
            .filter(|n| (1..=12).contains(n))
            .map(KeyCode::F),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_letter_of_any_script_is_a_key() {
        assert_eq!(parse_key_binding("ä").unwrap().code, KeyCode::Char('ä'));
        assert_eq!(parse_key_binding("東").unwrap().code, KeyCode::Char('東'));
        let ctrl = parse_key_binding("C-é").unwrap();
        assert_eq!(
            (ctrl.code, ctrl.modifiers),
            (KeyCode::Char('é'), KeyModifiers::CONTROL)
        );
        assert_eq!(ctrl.display(), "C-é");
        assert!(parse_key_binding("äö").is_none());
    }
}
