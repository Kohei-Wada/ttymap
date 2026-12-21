use std::io::{self, Stdout, Write};
use std::sync::mpsc;
use std::thread::JoinHandle;

use ratatui::Terminal;
use ratatui::backend::TestBackend;

use crate::backend::SgrDiffBackend;

/// Begin / end synchronized update (DEC private mode 2026). Terminals
/// that don't know the mode ignore it.
const BEGIN_SYNC: &[u8] = b"\x1b[?2026h";
const END_SYNC: &[u8] = b"\x1b[?2026l";

pub type AppTerminal = Terminal<SgrDiffBackend<FrameWriter<Stdout>>>;

/// How many times taller than wide a braille dot is on this terminal,
/// from its cell size in pixels; 1 (a cell twice as tall as wide) when
/// the terminal does not say.
pub fn dot_aspect() -> f64 {
    crossterm::terminal::window_size()
        .map_or(1.0, |s| dot_aspect_of(s.columns, s.rows, s.width, s.height))
}

fn dot_aspect_of(cols: u16, rows: u16, width: u16, height: u16) -> f64 {
    if [cols, rows, width, height].contains(&0) {
        return 1.0;
    }
    let cell_w = f64::from(width) / f64::from(cols);
    let cell_h = f64::from(height) / f64::from(rows);
    cell_h / cell_w / 2.0
}

/// Holds everything written until `flush`, then hands it to a thread
/// that writes it to `inner` as one `write_all` wrapped in a
/// synchronized update, so a paint reaches the terminal in a single
/// write instead of one per 1 KiB, and the app goes on with the next
/// frame while a slow terminal takes it in. One frame at most is on its
/// way: `flush` first waits for the one before, so nothing queues up.
pub struct FrameWriter<W: Write + Send + 'static> {
    buf: Vec<u8>,
    /// The last frame's buffer, back from the thread, for the next one.
    spare: Option<Vec<u8>>,
    to_thread: Option<mpsc::SyncSender<Vec<u8>>>,
    /// The buffer of the frame written, back with how the write went.
    from_thread: mpsc::Receiver<(Vec<u8>, io::Result<()>)>,
    writing: bool,
    thread: Option<JoinHandle<W>>,
}

impl<W: Write + Send + 'static> FrameWriter<W> {
    pub fn new(mut inner: W) -> Self {
        let mut buf = Vec::with_capacity(256 * 1024);
        buf.extend_from_slice(BEGIN_SYNC);
        let (to_thread, rx) = mpsc::sync_channel::<Vec<u8>>(0);
        let (tx, from_thread) = mpsc::channel();
        let thread = std::thread::Builder::new()
            .name("terminal-write".into())
            .spawn(move || {
                for frame in rx {
                    let result = inner.write_all(&frame).and_then(|()| inner.flush());
                    if tx.send((frame, result)).is_err() {
                        break;
                    }
                }
                inner
            })
            .ok();
        Self {
            buf,
            spare: None,
            to_thread: Some(to_thread),
            from_thread,
            writing: false,
            thread,
        }
    }

    /// Wait until the frame on its way, if any, is written.
    pub fn wait(&mut self) -> io::Result<()> {
        if !std::mem::take(&mut self.writing) {
            return Ok(());
        }
        let (spare, result) = self
            .from_thread
            .recv()
            .map_err(|_| io::Error::other("terminal writer thread is gone"))?;
        self.spare = Some(spare);
        result
    }
}

impl<W: Write + Send + 'static> Write for FrameWriter<W> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.buf.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        if self.buf.len() <= BEGIN_SYNC.len() {
            return Ok(());
        }
        self.wait()?;
        self.buf.extend_from_slice(END_SYNC);
        let mut frame = self.spare.take().unwrap_or_default();
        frame.clear();
        frame.extend_from_slice(BEGIN_SYNC);
        std::mem::swap(&mut frame, &mut self.buf);
        let to_thread = self
            .to_thread
            .as_ref()
            .ok_or_else(|| io::Error::other("terminal writer thread is gone"))?;
        to_thread
            .send(frame)
            .map_err(|_| io::Error::other("terminal writer thread is gone"))?;
        self.writing = true;
        Ok(())
    }
}

impl<W: Write + Send + 'static> Drop for FrameWriter<W> {
    /// Writes what is on its way before the terminal is given back.
    fn drop(&mut self) {
        let _ = self.wait();
        self.to_thread = None;
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// `ratatui::init` with stdout behind a [`FrameWriter`].
pub fn init() -> io::Result<AppTerminal> {
    let hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        reset_input(&mut io::stdout());
        ratatui::restore();
        hook(info);
    }));
    let terminal = crossterm::terminal::enable_raw_mode()
        .and_then(|()| crossterm::execute!(io::stdout(), crossterm::terminal::EnterAlternateScreen))
        .and_then(|()| Terminal::new(SgrDiffBackend::new(FrameWriter::new(io::stdout()))));
    if terminal.is_err() {
        ratatui::restore();
    }
    terminal
}

/// A terminal of `cols` x `rows` that nothing presents, for `--headless`.
pub fn headless(cols: u16, rows: u16) -> Terminal<TestBackend> {
    match Terminal::new(TestBackend::new(cols, rows)) {
        Ok(terminal) => terminal,
    }
}

/// Turns off what `main` turns on after `init`: the kitty keyboard
/// flags, pushed on the alternate screen, focus reports and mouse
/// reporting. Each on its own, as the legacy Windows console refuses the
/// first.
fn reset_input(out: &mut impl Write) {
    let _ = crossterm::execute!(out, crossterm::event::PopKeyboardEnhancementFlags);
    let _ = crossterm::execute!(out, crossterm::event::DisableFocusChange);
    let _ = crossterm::execute!(out, crossterm::event::DisableMouseCapture);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_dot_is_as_tall_as_its_cell_is_past_one_to_two() {
        assert_eq!(dot_aspect_of(100, 50, 1000, 1000), 1.0);
        assert!((dot_aspect_of(100, 50, 1000, 1100) - 1.1).abs() < 1e-12);
        assert_eq!(dot_aspect_of(100, 50, 0, 0), 1.0, "no pixels reported");
    }
    use ratatui::widgets::Paragraph;
    use std::sync::{Arc, Mutex};

    #[derive(Clone, Default)]
    struct Recorder(Arc<Mutex<Vec<Vec<u8>>>>);

    impl Recorder {
        fn writes(&self) -> Vec<Vec<u8>> {
            self.0.lock().unwrap().clone()
        }
    }

    impl Write for Recorder {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.0.lock().unwrap().push(bytes.to_vec());
            Ok(bytes.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    struct Broken;

    impl Write for Broken {
        fn write(&mut self, _: &[u8]) -> io::Result<usize> {
            Err(io::Error::other("gone"))
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn a_failed_write_is_reported_by_the_next_flush() {
        let mut w = FrameWriter::new(Broken);
        w.write_all(b"a").unwrap();
        w.flush().unwrap();
        w.write_all(b"b").unwrap();
        assert!(w.flush().is_err());
    }

    #[cfg(unix)]
    #[test]
    fn reset_input_turns_off_kitty_flags_focus_and_mouse_reporting() {
        let mut out = Vec::new();
        reset_input(&mut out);
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "\x1b[<1u\x1b[?1004l\x1b[?1006l\x1b[?1015l\x1b[?1003l\x1b[?1002l\x1b[?1000l"
        );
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
        w.wait().unwrap();
        let big = [b"ab".as_slice(), &[b'c'; 4096]].concat();
        assert_eq!(rec.writes(), vec![sync(&big), sync(b"ef")]);
    }

    #[test]
    fn one_draw_is_one_write() {
        let rec = Recorder::default();
        let mut terminal = Terminal::with_options(
            SgrDiffBackend::new(FrameWriter::new(rec.clone())),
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
        // Dropping it also writes the cursor shown again.
        drop(terminal);

        let writes = rec.writes();
        assert_eq!(writes.iter().filter(|w| w.contains(&b'x')).count(), 1);
        let out = &writes[0];
        assert!(out.starts_with(BEGIN_SYNC) && out.ends_with(END_SYNC));
        assert_eq!(out.iter().filter(|&&b| b == b'x').count(), 200 * 60);
    }
}
