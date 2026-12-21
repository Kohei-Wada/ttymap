//! Which keys are held, from the press, repeat and release events of the
//! kitty keyboard protocol.
//!
//! Some terminals send a held key's repeats as a release and a press
//! (ghostty through herdr: a pair about every 41 ms, up to 22 ms apart),
//! so a release counts only once the same key has not come again within
//! [`SETTLE`]. A terminal that sends real repeat events is trusted from
//! its first one: its releases count at once. A repeat under a name no
//! key down has (`.` with Shift after `>`) is of the key pressed last, and
//! so is a press under a name that is no letter while that key is a symbol
//! (`.` once Shift is let go before `>`).

use std::time::{Duration, Instant};

use ttymap_shared::input::KeyKind;
use ttymap_shared::key::KeyCode;

/// How long a release waits for the same key to come again.
pub const SETTLE: Duration = Duration::from_millis(30);

/// The key a press and its release share: a letter typed with Shift is
/// let go as the lower-case one.
pub fn key_id(code: KeyCode) -> KeyCode {
    match code {
        KeyCode::Char(c) => {
            let mut lower = c.to_lowercase();
            match (lower.next(), lower.next()) {
                (Some(l), None) => KeyCode::Char(l),
                _ => code,
            }
        }
        other => other,
    }
}

/// Enter, Tab and Backspace report no release unless every key is sent
/// as an escape code, which ttymap does not ask for.
pub fn reports_release(code: KeyCode) -> bool {
    !matches!(
        code,
        KeyCode::Enter | KeyCode::Tab | KeyCode::BackTab | KeyCode::Backspace
    )
}

/// A symbol may have been typed with Shift: its release then names the
/// key under it (`9` for `(`), which this can't map back.
fn maybe_shifted(code: KeyCode) -> bool {
    matches!(code, KeyCode::Char(c) if !c.is_alphanumeric() && c != ' ')
}

/// A name a symbol typed with Shift may come under once Shift is let go.
fn maybe_unshifted(code: KeyCode) -> bool {
    matches!(code, KeyCode::Char(c) if !c.is_alphabetic() && c != ' ')
}

#[derive(Default)]
pub struct KeyRelease {
    down: Vec<Down>,
    /// The key pressed last, the one a terminal repeats.
    last: Option<KeyCode>,
    seen_release: bool,
    trusted: bool,
}

/// A key down, with the other names its repeats came under, and when its
/// release came if one is waiting.
struct Down {
    key: KeyCode,
    also: Vec<KeyCode>,
    waiting: Option<Instant>,
}

impl Down {
    fn is(&self, id: KeyCode) -> bool {
        self.key == id || self.also.contains(&id)
    }
}

impl KeyRelease {
    /// A press or a repeat of `code`.
    pub fn press(&mut self, code: KeyCode, kind: KeyKind) {
        if kind == KeyKind::Repeat {
            self.trusted = true;
        }
        if !reports_release(code) {
            return;
        }
        let id = key_id(code);
        let last = self.last;
        if let Some(d) = self.down.iter_mut().find(|d| d.is(id)) {
            d.waiting = None;
            self.last = Some(d.key);
        } else if let Some(d) = self.down.iter_mut().find(|d| {
            Some(d.key) == last
                && (kind == KeyKind::Repeat || maybe_shifted(d.key) && maybe_unshifted(id))
        }) {
            d.also.push(id);
            d.waiting = None;
        } else {
            self.down.push(Down {
                key: id,
                also: Vec::new(),
                waiting: None,
            });
            self.last = Some(id);
        }
    }

    /// A release of `code`. One that matches no key down lets go of the
    /// symbols down, as it is likely one of them let go under another
    /// name.
    pub fn release(&mut self, code: KeyCode, now: Instant) {
        self.seen_release = true;
        let id = key_id(code);
        if let Some(d) = self.down.iter_mut().find(|d| d.is(id)) {
            d.waiting.get_or_insert(now);
            return;
        }
        for d in &mut self.down {
            if maybe_shifted(d.key) {
                d.waiting.get_or_insert(now);
            }
        }
    }

    /// Whether the terminal has sent a release yet.
    pub fn seen_release(&self) -> bool {
        self.seen_release
    }

    fn settle(&self) -> Duration {
        if self.trusted { Duration::ZERO } else { SETTLE }
    }

    /// When the next waiting release counts.
    pub fn deadline(&self) -> Option<Instant> {
        let settle = self.settle();
        self.down
            .iter()
            .filter_map(|d| d.waiting.map(|t| t + settle))
            .min()
    }

    /// Keys let go by `now`, as [`key_id`]s under each name they came
    /// as, no longer down.
    pub fn take_released(&mut self, now: Instant) -> Vec<KeyCode> {
        let settle = self.settle();
        let mut out = Vec::new();
        self.down.retain(|d| match d.waiting {
            Some(t) if t + settle <= now => {
                out.push(d.key);
                out.extend(&d.also);
                false
            }
            _ => true,
        });
        out
    }

    /// Forget every key down, as when the terminal loses focus.
    pub fn clear(&mut self) {
        self.down.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PRESS: KeyKind = KeyKind::Press;
    const MS: Duration = Duration::from_millis(1);

    fn ch(c: char) -> KeyCode {
        KeyCode::Char(c)
    }

    #[test]
    fn a_release_counts_once_the_key_has_not_come_again() {
        let t = Instant::now();
        let mut r = KeyRelease::default();
        r.press(ch('k'), PRESS);
        r.release(ch('k'), t);
        assert_eq!(r.deadline(), Some(t + SETTLE));
        assert!(r.take_released(t + 29 * MS).is_empty());
        assert_eq!(r.take_released(t + 30 * MS), vec![ch('k')]);
        assert_eq!(r.deadline(), None);
    }

    #[test]
    fn a_repeat_sent_as_release_and_press_keeps_the_key_down() {
        let t = Instant::now();
        let mut r = KeyRelease::default();
        r.press(ch('k'), PRESS);
        for i in 0..20u32 {
            let at = t + 41 * i * MS;
            r.release(ch('k'), at);
            assert!(r.take_released(at + 21 * MS).is_empty());
            r.press(ch('k'), PRESS);
            assert_eq!(r.deadline(), None);
        }
    }

    #[test]
    fn two_keys_down_are_let_go_one_by_one() {
        let t = Instant::now();
        let mut r = KeyRelease::default();
        r.press(ch('k'), PRESS);
        r.press(ch('l'), PRESS);
        r.release(ch('l'), t);
        assert_eq!(r.take_released(t + SETTLE), vec![ch('l')]);
        r.release(ch('k'), t + 500 * MS);
        assert_eq!(r.take_released(t + 530 * MS), vec![ch('k')]);
    }

    #[test]
    fn a_terminal_that_repeats_is_trusted_at_once() {
        let t = Instant::now();
        let mut r = KeyRelease::default();
        r.press(ch('k'), PRESS);
        r.press(ch('k'), KeyKind::Repeat);
        r.release(ch('k'), t);
        assert_eq!(r.take_released(t), vec![ch('k')]);
    }

    #[test]
    fn a_shifted_letter_is_let_go_as_its_lower_case() {
        let t = Instant::now();
        let mut r = KeyRelease::default();
        r.press(ch('K'), PRESS);
        r.release(ch('k'), t);
        assert_eq!(r.take_released(t + SETTLE), vec![ch('k')]);
    }

    #[test]
    fn a_shifted_letter_outside_ascii_is_let_go_as_its_lower_case() {
        let t = Instant::now();
        let mut r = KeyRelease::default();
        r.press(ch('Ä'), PRESS);
        r.release(ch('ä'), t);
        assert_eq!(r.take_released(t + SETTLE), vec![ch('ä')]);
    }

    #[test]
    fn a_release_under_another_name_lets_go_of_the_symbols() {
        let t = Instant::now();
        let mut r = KeyRelease::default();
        r.press(ch('('), PRESS);
        r.press(ch('k'), PRESS);
        r.release(ch('9'), t);
        r.press(ch('('), PRESS);
        assert!(r.take_released(t + SETTLE).is_empty());
        r.release(ch('9'), t + 41 * MS);
        assert_eq!(r.take_released(t + 71 * MS), vec![ch('(')]);
    }

    #[test]
    fn keys_without_a_release_are_never_down() {
        let mut r = KeyRelease::default();
        r.press(KeyCode::Enter, PRESS);
        r.press(KeyCode::Tab, PRESS);
        r.press(KeyCode::Backspace, PRESS);
        r.release(ch('x'), Instant::now());
        assert_eq!(r.deadline(), None);
    }

    #[test]
    fn a_release_of_a_key_never_down_is_ignored() {
        let t = Instant::now();
        let mut r = KeyRelease::default();
        r.press(ch('k'), PRESS);
        r.release(ch('j'), t);
        assert!(r.seen_release());
        assert_eq!(r.deadline(), None);
    }

    #[test]
    fn a_repeat_under_another_name_is_let_go_with_the_key_it_repeats() {
        let t = Instant::now();
        let mut r = KeyRelease::default();
        r.press(ch('>'), PRESS);
        r.press(ch('.'), KeyKind::Repeat);
        r.release(ch('.'), t);
        assert_eq!(r.take_released(t), vec![ch('>'), ch('.')]);
        assert_eq!(r.deadline(), None);
    }

    #[test]
    fn a_symbol_pressed_again_under_its_unshifted_name_is_let_go_with_it() {
        let t = Instant::now();
        let mut r = KeyRelease::default();
        r.press(ch('>'), PRESS);
        r.press(ch('.'), PRESS);
        r.release(ch('.'), t);
        assert_eq!(r.take_released(t + SETTLE), vec![ch('>'), ch('.')]);
    }

    #[test]
    fn a_letter_pressed_while_a_symbol_is_held_is_a_key_of_its_own() {
        let t = Instant::now();
        let mut r = KeyRelease::default();
        r.press(ch('>'), PRESS);
        r.press(ch('w'), PRESS);
        r.release(ch('w'), t);
        assert_eq!(r.take_released(t + SETTLE), vec![ch('w')]);
    }

    #[test]
    fn every_name_a_key_repeated_under_is_let_go() {
        let t = Instant::now();
        let mut r = KeyRelease::default();
        r.press(ch('>'), PRESS);
        r.press(ch('.'), KeyKind::Repeat);
        r.press(ch(','), KeyKind::Repeat);
        r.release(ch(','), t);
        assert_eq!(r.take_released(t), vec![ch('>'), ch('.'), ch(',')]);
    }
}
