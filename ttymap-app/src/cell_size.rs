use std::sync::Mutex;
#[cfg(unix)]
use std::time::Duration;

use crossterm::event::Event;
#[cfg(unix)]
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

/// The cell size in pixels, width and height, the terminal last gave
/// when asked.
static ANSWERED: Mutex<Option<(f64, f64)>> = Mutex::new(None);

/// How long to wait for the terminal's answers.
#[cfg(unix)]
const WAIT: Duration = Duration::from_millis(200);

/// How many times taller than wide a braille dot is on this terminal,
/// from its cell size in pixels: as the kernel has it, else as the
/// terminal last answered [`ask`]; 1 (a cell twice as tall as wide)
/// when neither says.
pub fn dot_aspect() -> f64 {
    kernel_cell()
        .or(*ANSWERED.lock().unwrap_or_else(|e| e.into_inner()))
        .map_or(1.0, |(w, h)| h / w / 2.0)
}

fn kernel_cell() -> Option<(f64, f64)> {
    let s = crossterm::terminal::window_size().ok()?;
    per_cell((s.width, s.height), (s.columns, s.rows))
}

/// The size of a cell in pixels, of `pixels` spread over `cells`.
fn per_cell(pixels: (u16, u16), cells: (u16, u16)) -> Option<(f64, f64)> {
    if [pixels.0, pixels.1, cells.0, cells.1].contains(&0) {
        return None;
    }
    Some((
        f64::from(pixels.0) / f64::from(cells.0),
        f64::from(pixels.1) / f64::from(cells.1),
    ))
}

/// What came of [`ask`].
#[derive(Debug, Default)]
pub struct Asked {
    /// The terminal gave its cell size.
    pub answered: bool,
    /// It answered to the end, so asking again costs no wait.
    pub prompt: bool,
    /// Keys typed while ttymap waited.
    pub typed: Vec<Event>,
}

/// Ask the terminal for its cell size in pixels (`CSI 16 t`, else
/// `CSI 14 t` over the cells), when the kernel does not know it. What
/// it gives, or that it gave nothing, is what [`dot_aspect`] goes by.
/// Reads its answers from the terminal itself, up to its answer to
/// `CSI c`, which ends them, or for [`WAIT`]; whatever else comes in
/// the meantime is handed back as keys. Call it in raw mode, with no
/// one else reading the terminal.
pub fn ask() -> Asked {
    if kernel_cell().is_some() {
        return Asked::default();
    }
    #[cfg(unix)]
    {
        match unix::ask() {
            Ok(asked) => asked,
            Err(e) => {
                log::warn!("asking the terminal for its cell size: {e}");
                Asked::default()
            }
        }
    }
    #[cfg(not(unix))]
    Asked::default()
}

#[cfg(unix)]
mod unix {
    use std::fs::File;
    use std::io::{self, Write};
    use std::os::fd::AsRawFd;
    use std::time::Instant;

    use super::{ANSWERED, Asked, Heard, WAIT, per_cell};

    pub(super) fn ask() -> io::Result<Asked> {
        // As crossterm reads keys: stdin, or the terminal when it is not one.
        let tty = if io::IsTerminal::is_terminal(&io::stdin()) {
            None
        } else {
            Some(File::open("/dev/tty")?)
        };
        let fd = tty.as_ref().map_or(libc::STDIN_FILENO, |f| f.as_raw_fd());
        {
            let mut out = io::stdout().lock();
            out.write_all(b"\x1b[16t\x1b[14t\x1b[c")?;
            out.flush()?;
        }
        let end = Instant::now() + WAIT;
        let mut heard = Heard::default();
        let mut buf = Vec::new();
        while !heard.done {
            let left = end.saturating_duration_since(Instant::now());
            let mut poll = libc::pollfd {
                fd,
                events: libc::POLLIN,
                revents: 0,
            };
            let ms = libc::c_int::try_from(left.as_millis()).unwrap_or(libc::c_int::MAX);
            // SAFETY: one valid pollfd.
            match unsafe { libc::poll(&mut poll, 1, ms) } {
                0 => break,
                n if n < 0 => {
                    let e = io::Error::last_os_error();
                    if e.kind() == io::ErrorKind::Interrupted {
                        continue;
                    }
                    return Err(e);
                }
                _ => {}
            }
            // One byte at a time, so nothing after the end is taken.
            let mut byte = [0u8];
            // SAFETY: `fd` is open and `byte` holds one byte.
            match unsafe { libc::read(fd, byte.as_mut_ptr().cast(), 1) } {
                1 => {}
                0 => break,
                _ => {
                    let e = io::Error::last_os_error();
                    if e.kind() == io::ErrorKind::Interrupted {
                        continue;
                    }
                    return Err(e);
                }
            }
            buf.push(byte[0]);
            let used = heard.take(&buf);
            buf.drain(..used);
        }
        heard.finish(&buf);
        let cell = heard.cell.or_else(|| {
            let area = heard.area?;
            per_cell(area, crossterm::terminal::size().ok()?)
        });
        *ANSWERED.lock().unwrap_or_else(|e| e.into_inner()) = cell;
        log::info!(
            "terminal cell size: {cell:?}, answered to the end: {}",
            heard.done
        );
        Ok(Asked {
            answered: cell.is_some(),
            prompt: heard.done,
            typed: heard.typed,
        })
    }
}

/// What the terminal sent while ttymap waited for its answers.
#[cfg(unix)]
#[derive(Debug, Default)]
struct Heard {
    /// `CSI 6 ; height ; width t`, as width and height.
    cell: Option<(f64, f64)>,
    /// `CSI 4 ; height ; width t`, as width and height.
    area: Option<(u16, u16)>,
    /// `CSI ? … c` came, the last answer.
    done: bool,
    typed: Vec<Event>,
}

#[cfg(unix)]
impl Heard {
    /// Take in what whole sequences start `buf`; how many bytes they
    /// were.
    fn take(&mut self, buf: &[u8]) -> usize {
        let mut used = 0;
        while !self.done
            && let Some(n) = self.one(&buf[used..])
        {
            used += n;
        }
        used
    }

    /// The bytes left when the wait ran out: a lone ESC was the key.
    fn finish(&mut self, rest: &[u8]) {
        if rest == b"\x1b" {
            self.typed.push(key(KeyCode::Esc, KeyModifiers::NONE));
        } else if !rest.is_empty() {
            log::debug!("dropped while asking the cell size: {rest:?}");
        }
    }

    /// Take in the sequence at the start of `buf`; its length, or
    /// `None` if it is not whole yet.
    fn one(&mut self, buf: &[u8]) -> Option<usize> {
        match buf {
            [] | [0x1b] | [0x1b, b'O'] => None,
            [0x1b, b'[', rest @ ..] => {
                let end = rest.iter().position(|b| (0x40..=0x7e).contains(b))?;
                self.csi(&rest[..end], rest[end]);
                Some(end + 3)
            }
            [0x1b, b'O', _, ..] => Some(3),
            [0x1b, _, ..] => Some(2),
            [lead, ..] => {
                let len = match lead {
                    0xc0..=0xdf => 2,
                    0xe0..=0xef => 3,
                    0xf0..=0xf7 => 4,
                    _ => 1,
                };
                let bytes = buf.get(..len)?;
                if let Some(c) = std::str::from_utf8(bytes)
                    .ok()
                    .and_then(|s| s.chars().next())
                {
                    self.typed.extend(typed(c));
                }
                Some(len)
            }
        }
    }

    fn csi(&mut self, params: &[u8], last: u8) {
        if last == b'c' && params.first() == Some(&b'?') {
            self.done = true;
            return;
        }
        let nums: Option<Vec<u16>> = std::str::from_utf8(params)
            .ok()
            .and_then(|s| s.split(';').map(|n| n.parse().ok()).collect());
        match (last, nums.as_deref()) {
            (b't', Some(&[6, h, w])) if h > 0 && w > 0 => {
                self.cell = Some((f64::from(w), f64::from(h)));
            }
            (b't', Some(&[4, h, w])) => self.area = Some((w, h)),
            _ => log::debug!("dropped while asking the cell size: CSI {params:?} {last}"),
        }
    }
}

/// The key a terminal sends `c` for, as crossterm reads it.
#[cfg(unix)]
fn typed(c: char) -> Option<Event> {
    let none = KeyModifiers::NONE;
    Some(match c {
        '\r' => key(KeyCode::Enter, none),
        '\t' => key(KeyCode::Tab, none),
        '\x7f' | '\x08' => key(KeyCode::Backspace, none),
        '\0' => key(KeyCode::Char(' '), KeyModifiers::CONTROL),
        '\x01'..='\x1a' => key(
            KeyCode::Char(char::from(c as u8 - 1 + b'a')),
            KeyModifiers::CONTROL,
        ),
        c if c.is_control() => return None,
        c if c.is_uppercase() => key(KeyCode::Char(c), KeyModifiers::SHIFT),
        c => key(KeyCode::Char(c), none),
    })
}

#[cfg(unix)]
fn key(code: KeyCode, modifiers: KeyModifiers) -> Event {
    Event::Key(KeyEvent::new(code, modifiers))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    fn heard(bytes: &[u8]) -> (Heard, usize) {
        let mut h = Heard::default();
        let used = h.take(bytes);
        (h, used)
    }

    #[test]
    fn a_dot_is_as_tall_as_its_cell_is_past_one_to_two() {
        let aspect = |px, cells| per_cell(px, cells).map_or(1.0, |(w, h)| h / w / 2.0);
        assert_eq!(aspect((1000, 1000), (100, 50)), 1.0);
        assert!((aspect((1000, 1100), (100, 50)) - 1.1).abs() < 1e-12);
        assert_eq!(aspect((0, 0), (100, 50)), 1.0, "no pixels reported");
    }

    #[cfg(unix)]
    #[test]
    fn the_answers_give_the_cell_and_end_at_the_device_attributes() {
        let answers = b"\x1b[6;18;8t\x1b[4;720;640t\x1b[?62;22c";
        let (h, used) = heard(&[&answers[..], b"q"].concat());
        assert_eq!(h.cell, Some((8.0, 18.0)));
        assert_eq!(h.area, Some((640, 720)));
        assert!(h.done);
        assert_eq!(
            used,
            answers.len(),
            "what follows the last answer is left alone"
        );
        assert!(h.typed.is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn keys_typed_among_the_answers_are_kept() {
        let (h, used) = heard("j\x1b[6;18;8tÄ\x03\r\x1b[?1c".as_bytes());
        assert_eq!(h.cell, Some((8.0, 18.0)));
        assert!(h.done);
        assert_eq!(used, "j\x1b[6;18;8tÄ\x03\r\x1b[?1c".len());
        assert_eq!(
            h.typed,
            [
                key(KeyCode::Char('j'), KeyModifiers::NONE),
                key(KeyCode::Char('Ä'), KeyModifiers::SHIFT),
                key(KeyCode::Char('c'), KeyModifiers::CONTROL),
                key(KeyCode::Enter, KeyModifiers::NONE),
            ]
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_sequence_cut_short_waits_for_the_rest() {
        let (h, used) = heard(b"\x1b[6;18");
        assert_eq!((h.cell, used), (None, 0));
        let (h, used) = heard("x\u{e9}".as_bytes().split_last().unwrap().1);
        assert_eq!(used, 1);
        assert_eq!(h.typed.len(), 1);
        let mut h = Heard::default();
        assert_eq!(h.take(b"\x1b"), 0);
        h.finish(b"\x1b");
        assert_eq!(h.typed, [key(KeyCode::Esc, KeyModifiers::NONE)]);
    }

    #[cfg(unix)]
    #[test]
    fn a_cell_of_no_pixels_is_no_answer() {
        let (h, _) = heard(b"\x1b[6;0;0t\x1b[1;5A\x1b[?6c");
        assert_eq!(h.cell, None);
        assert!(h.done);
        assert!(h.typed.is_empty(), "keys past letters are dropped");
    }
}
