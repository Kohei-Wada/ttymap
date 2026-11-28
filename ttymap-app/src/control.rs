//! Opt-in external control channel (#201): a Unix domain socket that
//! accepts one JSON-encoded [`UserCommand`] per line and forwards it
//! onto the App's event queue as [`AppEvent::Command`] — the same
//! path keymap and mouse commands take.
//!
//! The wire format is `UserCommand`'s serde shape
//! (`#[serde(tag = "type", content = "args")]`), e.g.
//! `{"type":"Map","args":"PanLeft"}`, `{"type":"Map","args":{"ZoomBy":1}}`,
//! `{"type":"SetTheme","args":"Bright"}`, `{"type":"Quit"}`.
//! Empty lines are ignored; malformed lines are logged and dropped.
//! `Resize` / `CursorMoved` are terminal-derived and not accepted.
//! A line over [`MAX_LINE_BYTES`] closes the connection.
//!
//! The socket is created with mode `0600` and removed when the
//! [`ControlListener`] is dropped.

use std::fs;
use std::io::{self, BufRead, BufReader, Read};
use std::os::unix::fs::{FileTypeExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};

use log::{info, warn};
use ttymap_shared::UserCommand;
use ttymap_tui::app_event::AppEvent;

const MAX_LINE_BYTES: u64 = 64 * 1024;

type Connections = Arc<Mutex<Vec<(UnixStream, JoinHandle<()>)>>>;

/// Owns the bound socket, its accept thread and every connection
/// thread. `Drop` stops them all and unlinks the socket file.
pub struct ControlListener {
    path: PathBuf,
    should_quit: Arc<AtomicBool>,
    accept: Option<JoinHandle<()>>,
    connections: Connections,
}

/// `$XDG_RUNTIME_DIR/ttymap.sock`, the path `--listen` binds when
/// given no explicit value.
pub fn default_socket_path() -> Option<PathBuf> {
    std::env::var_os("XDG_RUNTIME_DIR")
        .filter(|v| !v.is_empty())
        .map(|dir| PathBuf::from(dir).join("ttymap.sock"))
}

impl ControlListener {
    pub fn bind(path: PathBuf, event_tx: Sender<AppEvent>) -> io::Result<Self> {
        remove_stale_socket(&path)?;
        let listener = UnixListener::bind(&path)?;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
        info!("control: listening on {}", path.display());

        let should_quit = Arc::new(AtomicBool::new(false));
        let connections: Connections = Arc::default();
        let accept = {
            let should_quit = should_quit.clone();
            let connections = connections.clone();
            thread::spawn(move || accept_loop(listener, event_tx, should_quit, connections))
        };
        Ok(Self {
            path,
            should_quit,
            accept: Some(accept),
            connections,
        })
    }
}

impl Drop for ControlListener {
    fn drop(&mut self) {
        self.should_quit.store(true, Ordering::Relaxed);
        // `accept()` has no timeout; a throwaway connection unblocks it.
        let _ = UnixStream::connect(&self.path);
        if let Some(handle) = self.accept.take() {
            let _ = handle.join();
        }
        let connections =
            std::mem::take(&mut *self.connections.lock().unwrap_or_else(|e| e.into_inner()));
        for (stream, handle) in connections {
            let _ = stream.shutdown(std::net::Shutdown::Both);
            let _ = handle.join();
        }
        let _ = fs::remove_file(&self.path);
    }
}

/// Refuse to clobber a live instance or a non-socket file; unlink a
/// socket left behind by a crashed run.
fn remove_stale_socket(path: &Path) -> io::Result<()> {
    let meta = match fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    };
    if !meta.file_type().is_socket() {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            format!("{} exists and is not a socket", path.display()),
        ));
    }
    if UnixStream::connect(path).is_ok() {
        return Err(io::Error::new(
            io::ErrorKind::AddrInUse,
            format!("{} is in use by another process", path.display()),
        ));
    }
    fs::remove_file(path)
}

fn accept_loop(
    listener: UnixListener,
    event_tx: Sender<AppEvent>,
    should_quit: Arc<AtomicBool>,
    connections: Connections,
) {
    for stream in listener.incoming() {
        if should_quit.load(Ordering::Relaxed) {
            return;
        }
        let stream = match stream {
            Ok(s) => s,
            Err(e) => {
                warn!("control: accept failed: {e}");
                continue;
            }
        };
        let Ok(shutdown_handle) = stream.try_clone() else {
            warn!("control: failed to clone connection stream");
            continue;
        };
        let tx = event_tx.clone();
        let handle = thread::spawn(move || {
            read_commands(&stream, tx);
            let _ = stream.shutdown(std::net::Shutdown::Both);
        });
        let mut conns = connections.lock().unwrap();
        conns.retain(|(_, h)| !h.is_finished());
        conns.push((shutdown_handle, handle));
    }
}

fn read_commands(stream: &UnixStream, event_tx: Sender<AppEvent>) {
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    loop {
        line.clear();
        match (&mut reader).take(MAX_LINE_BYTES + 1).read_line(&mut line) {
            Ok(0) => return,
            Ok(n) if n as u64 > MAX_LINE_BYTES => {
                warn!("control: line exceeds {MAX_LINE_BYTES} bytes, closing connection");
                return;
            }
            Ok(_) => {}
            Err(e) => {
                warn!("control: read failed: {e}");
                return;
            }
        }
        let Some(cmd) = parse_line(&line) else {
            continue;
        };
        if event_tx.send(AppEvent::Command(cmd)).is_err() {
            return;
        }
    }
}

fn parse_line(line: &str) -> Option<UserCommand> {
    let line = line.trim();
    if line.is_empty() {
        return None;
    }
    match serde_json::from_str(line) {
        Ok(cmd) => Some(cmd),
        Err(e) => {
            warn!("control: dropping malformed line {line:?}: {e}");
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::sync::mpsc;
    use std::time::Duration;
    use ttymap_engine::map::MapAction;
    use ttymap_engine::theme::ThemeId;

    #[test]
    fn parses_wire_shapes() {
        assert_eq!(
            parse_line(r#"{"type":"Map","args":"PanLeft"}"#),
            Some(UserCommand::Map(MapAction::PanLeft))
        );
        assert_eq!(
            parse_line(r#"{"type":"Map","args":{"ZoomBy":-1}}"#),
            Some(UserCommand::Map(MapAction::ZoomBy(-1)))
        );
        assert_eq!(
            parse_line(r#"{"type":"SetTheme","args":"Bright"}"#),
            Some(UserCommand::SetTheme(ThemeId::Bright))
        );
        assert_eq!(parse_line(r#"{"type":"Quit"}"#), Some(UserCommand::Quit));
        assert_eq!(parse_line("   "), None);
        assert_eq!(parse_line("not json"), None);
        assert_eq!(parse_line(r#"{"type":"Nope"}"#), None);
        assert_eq!(parse_line(r#"{"type":"Resize","args":[0,0]}"#), None);
        assert_eq!(parse_line(r#"{"type":"CursorMoved","args":[1,1]}"#), None);
    }

    #[test]
    fn forwards_commands_and_cleans_up() {
        let dir = std::env::temp_dir().join(format!("ttymap-control-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("t.sock");
        let (tx, rx) = mpsc::channel();
        let listener = ControlListener::bind(path.clone(), tx).unwrap();

        let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        assert!(ControlListener::bind(path.clone(), mpsc::channel().0).is_err());

        let mut client = UnixStream::connect(&path).unwrap();
        writeln!(client, "garbage\n\n{{\"type\":\"Map\",\"args\":\"PanUp\"}}").unwrap();
        match rx.recv_timeout(Duration::from_secs(5)).unwrap() {
            AppEvent::Command(cmd) => assert_eq!(cmd, UserCommand::Map(MapAction::PanUp)),
            other => panic!("unexpected event {other:?}"),
        }

        let mut big = UnixStream::connect(&path).unwrap();
        big.write_all(&vec![b'x'; MAX_LINE_BYTES as usize + 1])
            .unwrap();
        let mut sink = [0u8; 1];
        big.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        assert_eq!(big.read(&mut sink).unwrap(), 0);

        drop(listener);
        assert!(!path.exists());
        drop(client);
        let _ = fs::remove_dir(&dir);
    }
}
