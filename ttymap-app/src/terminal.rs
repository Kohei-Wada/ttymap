use std::io::{self, Stdout, Write};

use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;

/// Begin / end synchronized update (DEC private mode 2026). Terminals
/// that don't know the mode ignore it.
const BEGIN_SYNC: &[u8] = b"\x1b[?2026h";
const END_SYNC: &[u8] = b"\x1b[?2026l";

pub type AppTerminal = Terminal<CrosstermBackend<FrameWriter<Stdout>>>;

/// Holds everything written until `flush`, then hands it to `inner` as
/// one `write_all` wrapped in a synchronized update, so a paint reaches
/// the terminal in a single write instead of one per 1 KiB.
pub struct FrameWriter<W: Write> {
    inner: W,
    buf: Vec<u8>,
}

impl<W: Write> FrameWriter<W> {
    pub fn new(inner: W) -> Self {
        let mut buf = Vec::with_capacity(256 * 1024);
        buf.extend_from_slice(BEGIN_SYNC);
        Self { inner, buf }
    }
}

impl<W: Write> Write for FrameWriter<W> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.buf.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        if self.buf.len() > BEGIN_SYNC.len() {
            self.buf.extend_from_slice(END_SYNC);
            let result = self.inner.write_all(&self.buf);
            self.buf.truncate(BEGIN_SYNC.len());
            result?;
        }
        self.inner.flush()
    }
}

/// `ratatui::init` with stdout behind a [`FrameWriter`].
pub fn init() -> io::Result<AppTerminal> {
    let hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        ratatui::restore();
        hook(info);
    }));
    let terminal = crossterm::terminal::enable_raw_mode()
        .and_then(|()| crossterm::execute!(io::stdout(), crossterm::terminal::EnterAlternateScreen))
        .and_then(|()| Terminal::new(CrosstermBackend::new(FrameWriter::new(io::stdout()))));
    if terminal.is_err() {
        ratatui::restore();
    }
    terminal
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::widgets::Paragraph;
    use std::cell::RefCell;
    use std::rc::Rc;

    #[derive(Clone, Default)]
    struct Recorder(Rc<RefCell<Vec<Vec<u8>>>>);

    impl Recorder {
        fn writes(&self) -> Vec<Vec<u8>> {
            self.0.borrow().clone()
        }
    }

    impl Write for Recorder {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.0.borrow_mut().push(bytes.to_vec());
            Ok(bytes.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    fn sync(body: &[u8]) -> Vec<u8> {
        [BEGIN_SYNC, body, END_SYNC].concat()
    }

    #[test]
    fn writes_nothing_until_flush_then_once() {
        let rec = Recorder::default();
        let mut w = FrameWriter::new(rec.clone());
        w.write_all(b"ab").unwrap();
        w.write_all(&[b'c'; 4096]).unwrap();
        assert!(rec.writes().is_empty());
        w.flush().unwrap();
        w.flush().unwrap();
        w.write_all(b"ef").unwrap();
        w.flush().unwrap();
        let big = [b"ab".as_slice(), &[b'c'; 4096]].concat();
        assert_eq!(rec.writes(), vec![sync(&big), sync(b"ef")]);
    }

    #[test]
    fn one_draw_is_one_write() {
        let rec = Recorder::default();
        let mut terminal = Terminal::with_options(
            CrosstermBackend::new(FrameWriter::new(rec.clone())),
            ratatui::TerminalOptions {
                viewport: ratatui::Viewport::Fixed(ratatui::layout::Rect::new(0, 0, 200, 60)),
            },
        )
        .unwrap();
        let text = "x".repeat(200 * 60);
        terminal
            .draw(|f| {
                f.render_widget(
                    Paragraph::new(text.as_str()).wrap(Default::default()),
                    f.area(),
                )
            })
            .unwrap();

        let writes = rec.writes();
        assert_eq!(writes.len(), 1);
        let out = &writes[0];
        assert!(out.starts_with(BEGIN_SYNC) && out.ends_with(END_SYNC));
        assert_eq!(out.iter().filter(|&&b| b == b'x').count(), 200 * 60);
    }
}
