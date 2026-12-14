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
//!
//! A line with a `method` is a request and gets one reply line:
//! `{"id":1,"method":"state","params":{}}` →
//! `{"id":1,"result":{...}}` or `{"id":1,"error":{"message":"..."}}`.
//! The App answers it ([`AppEvent::Control`]); requests on one
//! connection are answered in order. The `lua` method is refused here
//! unless the listener was bound with it allowed (`--listen-lua`).
//! `Resize` / `CursorMoved` are terminal-derived and not accepted.
//! A line over [`MAX_LINE_BYTES`] closes the connection.
//!
//! The socket is created with mode `0600` and removed when the
//! [`ControlListener`] is dropped, unless another socket has taken its
//! path by then.

use std::fs;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use log::{info, warn};
use ttymap_shared::UserCommand;
use ttymap_tui::app_event::{AppEvent, ControlReply, ControlRequest};

const MAX_LINE_BYTES: u64 = 64 * 1024;
const ACCEPT_POLL: Duration = Duration::from_millis(50);

type Connections = Arc<Mutex<Vec<(UnixStream, JoinHandle<()>)>>>;

/// Owns the bound socket, its accept thread and every connection
/// thread. `Drop` stops them all and unlinks the socket file.
pub struct ControlListener {
    path: PathBuf,
    inode: (u64, u64),
    should_quit: Arc<AtomicBool>,
    accept: Option<JoinHandle<()>>,
    connections: Connections,
}

pub use ttymap_cli::ctl::default_socket_path;

impl ControlListener {
    /// Listen on `path`. The `lua` method, which runs any code it is
    /// sent, answers only when `lua` is true (`--listen-lua`).
    pub fn bind(path: PathBuf, event_tx: Sender<AppEvent>, lua: bool) -> io::Result<Self> {
        remove_stale_socket(&path)?;
        let listener = UnixListener::bind(&path)?;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
        listener.set_nonblocking(true)?;
        let inode = file_id(&path)?;
        info!("control: listening on {}", path.display());

        let should_quit = Arc::new(AtomicBool::new(false));
        let connections: Connections = Arc::default();
        let accept = {
            let should_quit = should_quit.clone();
            let connections = connections.clone();
            thread::spawn(move || accept_loop(listener, event_tx, should_quit, connections, lua))
        };
        Ok(Self {
            path,
            inode,
            should_quit,
            accept: Some(accept),
            connections,
        })
    }
}

impl Drop for ControlListener {
    fn drop(&mut self) {
        self.should_quit.store(true, Ordering::Relaxed);
        if let Some(handle) = self.accept.take() {
            let _ = handle.join();
        }
        let connections =
            std::mem::take(&mut *self.connections.lock().unwrap_or_else(|e| e.into_inner()));
        for (stream, handle) in connections {
            let _ = stream.shutdown(std::net::Shutdown::Both);
            let _ = handle.join();
        }
        if file_id(&self.path).is_ok_and(|id| id == self.inode) {
            let _ = fs::remove_file(&self.path);
        }
    }
}

fn file_id(path: &Path) -> io::Result<(u64, u64)> {
    let meta = fs::symlink_metadata(path)?;
    Ok((meta.dev(), meta.ino()))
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
    lua: bool,
) {
    while !should_quit.load(Ordering::Relaxed) {
        let stream = match listener.accept() {
            Ok((s, _)) => s,
            Err(e) => {
                if e.kind() != io::ErrorKind::WouldBlock {
                    warn!("control: accept failed: {e}");
                }
                connections
                    .lock()
                    .unwrap()
                    .retain(|(_, h)| !h.is_finished());
                thread::sleep(ACCEPT_POLL);
                continue;
            }
        };
        if let Err(e) = stream.set_nonblocking(false) {
            warn!("control: failed to make the connection blocking: {e}");
            continue;
        }
        let Ok(shutdown_handle) = stream.try_clone() else {
            warn!("control: failed to clone connection stream");
            continue;
        };
        let tx = event_tx.clone();
        let quit = should_quit.clone();
        let handle = thread::spawn(move || {
            read_commands(&stream, tx, &quit, lua);
            let _ = stream.shutdown(std::net::Shutdown::Both);
        });
        let mut conns = connections.lock().unwrap();
        conns.retain(|(_, h)| !h.is_finished());
        conns.push((shutdown_handle, handle));
    }
}

fn read_commands(
    stream: &UnixStream,
    event_tx: Sender<AppEvent>,
    should_quit: &AtomicBool,
    lua: bool,
) {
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
        let (id, answer) = match parse_line(&line) {
            None => continue,
            Some(Line::Command(cmd)) => {
                if event_tx.send(AppEvent::Command(cmd)).is_err() {
                    return;
                }
                continue;
            }
            Some(Line::Invalid { id, message }) => (id, Err(message)),
            Some(Line::Request { id, method, params }) => {
                let answer = if method == "lua" && !lua {
                    Err("the lua method is off; start ttymap with --listen-lua to allow it".into())
                } else {
                    let (reply, answer) = mpsc::channel();
                    let sent = event_tx.send(AppEvent::Control(ControlRequest {
                        method,
                        params,
                        reply,
                    }));
                    match sent {
                        Ok(()) => wait_answer(&answer, should_quit),
                        Err(_) => Err("ttymap is shutting down".to_string()),
                    }
                };
                (id, answer)
            }
        };
        let mut out = response(id, answer).to_string();
        out.push('\n');
        if (&*stream).write_all(out.as_bytes()).is_err() {
            return;
        }
    }
}

/// Block for the App's answer, giving up when the listener shuts down
/// (a Lua handler may hold its reply for the life of the VM).
fn wait_answer(rx: &mpsc::Receiver<ControlReply>, should_quit: &AtomicBool) -> ControlReply {
    loop {
        match rx.recv_timeout(Duration::from_millis(100)) {
            Ok(answer) => return answer,
            Err(RecvTimeoutError::Disconnected) => {
                return Err("the handler dropped the request without replying".into());
            }
            Err(RecvTimeoutError::Timeout) if should_quit.load(Ordering::Relaxed) => {
                return Err("ttymap is shutting down".into());
            }
            Err(RecvTimeoutError::Timeout) => {}
        }
    }
}

fn response(id: serde_json::Value, answer: ControlReply) -> serde_json::Value {
    match answer {
        Ok(result) => serde_json::json!({ "id": id, "result": result }),
        Err(message) => serde_json::json!({ "id": id, "error": { "message": message } }),
    }
}

#[derive(Debug, PartialEq)]
enum Line {
    Command(UserCommand),
    Request {
        id: serde_json::Value,
        method: String,
        params: serde_json::Value,
    },
    /// A request whose `method` is not a string.
    Invalid {
        id: serde_json::Value,
        message: String,
    },
}

fn parse_line(line: &str) -> Option<Line> {
    let line = line.trim();
    if line.is_empty() {
        return None;
    }
    let parsed = serde_json::from_str::<serde_json::Value>(line).and_then(|mut v| {
        let Some(method) = v.get("method") else {
            return serde_json::from_value(v).map(Line::Command);
        };
        let method = method.as_str().map(str::to_owned);
        let mut take = |key| {
            v.get_mut(key)
                .map(serde_json::Value::take)
                .unwrap_or_default()
        };
        Ok(match method {
            Some(method) => Line::Request {
                id: take("id"),
                method,
                params: take("params"),
            },
            None => Line::Invalid {
                id: take("id"),
                message: "method must be a string".into(),
            },
        })
    });
    match parsed {
        Ok(line) => Some(line),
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
        let cmd = |s| match parse_line(s) {
            Some(Line::Command(c)) => Some(c),
            _ => None,
        };
        assert_eq!(
            cmd(r#"{"type":"Map","args":"PanLeft"}"#),
            Some(UserCommand::Map(MapAction::PanLeft))
        );
        assert_eq!(
            cmd(r#"{"type":"Map","args":{"ZoomBy":-1}}"#),
            Some(UserCommand::Map(MapAction::ZoomBy(-1)))
        );
        assert_eq!(
            cmd(r#"{"type":"SetTheme","args":"Bright"}"#),
            Some(UserCommand::SetTheme(ThemeId::Bright))
        );
        assert_eq!(cmd(r#"{"type":"Quit"}"#), Some(UserCommand::Quit));
        assert_eq!(
            parse_line(r#"{"id":7,"method":"state"}"#),
            Some(Line::Request {
                id: serde_json::json!(7),
                method: "state".into(),
                params: serde_json::Value::Null,
            })
        );
        assert_eq!(
            parse_line(r#"{"id":3,"method":5}"#),
            Some(Line::Invalid {
                id: serde_json::json!(3),
                message: "method must be a string".into(),
            })
        );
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
        let listener = ControlListener::bind(path.clone(), tx, false).unwrap();

        let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        assert!(ControlListener::bind(path.clone(), mpsc::channel().0, false).is_err());

        let mut client = UnixStream::connect(&path).unwrap();
        writeln!(client, "garbage\n\n{{\"type\":\"Map\",\"args\":\"PanUp\"}}").unwrap();
        match rx.recv_timeout(Duration::from_secs(5)).unwrap() {
            AppEvent::Command(cmd) => assert_eq!(cmd, UserCommand::Map(MapAction::PanUp)),
            other => panic!("unexpected event {other:?}"),
        }

        writeln!(client, r#"{{"id":"a","method":"echo","params":[1]}}"#).unwrap();
        match rx.recv_timeout(Duration::from_secs(5)).unwrap() {
            AppEvent::Control(req) => {
                assert_eq!(req.method, "echo");
                req.reply.send(Ok(req.params)).unwrap();
            }
            other => panic!("unexpected event {other:?}"),
        }
        let mut answer = String::new();
        BufReader::new(&client).read_line(&mut answer).unwrap();
        assert_eq!(answer, "{\"id\":\"a\",\"result\":[1]}\n");

        writeln!(client, r#"{{"id":2,"method":"nope"}}"#).unwrap();
        match rx.recv_timeout(Duration::from_secs(5)).unwrap() {
            AppEvent::Control(req) => req.reply.send(Err("no such method".into())).unwrap(),
            other => panic!("unexpected event {other:?}"),
        }
        let mut answer = String::new();
        BufReader::new(&client).read_line(&mut answer).unwrap();
        assert_eq!(
            answer,
            "{\"error\":{\"message\":\"no such method\"},\"id\":2}\n"
        );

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

    fn ask(path: &Path, line: &str) -> String {
        let mut client = UnixStream::connect(path).unwrap();
        writeln!(client, "{line}").unwrap();
        let mut answer = String::new();
        BufReader::new(&client).read_line(&mut answer).unwrap();
        answer
    }

    #[test]
    fn the_lua_method_is_off_unless_allowed() {
        let dir = std::env::temp_dir().join(format!("ttymap-control-lua-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("t.sock");
        let lua = r#"{"id":1,"method":"lua","params":{"code":"return 1"}}"#;

        let (tx, rx) = mpsc::channel();
        let off = ControlListener::bind(path.clone(), tx, false).unwrap();
        let answer = ask(&path, lua);
        assert!(
            answer.contains("start ttymap with --listen-lua"),
            "{answer}"
        );
        assert!(rx.try_recv().is_err(), "the request reached the app");
        drop(off);

        let (tx, rx) = mpsc::channel();
        let on = ControlListener::bind(path.clone(), tx, true).unwrap();
        let answering = thread::spawn(move || match rx.recv_timeout(Duration::from_secs(5)) {
            Ok(AppEvent::Control(req)) => req.reply.send(Ok(serde_json::json!(1))).unwrap(),
            other => panic!("unexpected event {other:?}"),
        });
        assert_eq!(ask(&path, lua), "{\"id\":1,\"result\":1}\n");
        answering.join().unwrap();
        drop(on);
        let _ = fs::remove_dir(&dir);
    }

    fn drops_within(listener: ControlListener, secs: u64) -> bool {
        let (done, dropped) = mpsc::channel();
        thread::spawn(move || {
            drop(listener);
            let _ = done.send(());
        });
        dropped.recv_timeout(Duration::from_secs(secs)).is_ok()
    }

    #[test]
    fn a_request_with_a_bad_method_gets_an_error() {
        let dir = std::env::temp_dir().join(format!("ttymap-control-bad-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("t.sock");
        let (tx, rx) = mpsc::channel();
        let listener = ControlListener::bind(path.clone(), tx, false).unwrap();
        assert_eq!(
            ask(&path, r#"{"id":9,"method":["state"]}"#),
            "{\"error\":{\"message\":\"method must be a string\"},\"id\":9}\n"
        );
        assert!(rx.try_recv().is_err(), "the request reached the app");
        drop(listener);
        let _ = fs::remove_dir(&dir);
    }

    #[test]
    fn it_shuts_down_when_its_socket_file_is_gone() {
        let dir = std::env::temp_dir().join(format!("ttymap-control-gone-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("t.sock");
        let listener = ControlListener::bind(path.clone(), mpsc::channel().0, false).unwrap();
        fs::remove_file(&path).unwrap();
        assert!(drops_within(listener, 5), "drop hung");
        let _ = fs::remove_dir(&dir);
    }

    #[test]
    fn it_leaves_a_socket_that_took_its_path() {
        let dir = std::env::temp_dir().join(format!("ttymap-control-took-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("t.sock");
        let old = ControlListener::bind(path.clone(), mpsc::channel().0, false).unwrap();
        fs::remove_file(&path).unwrap();
        let new = ControlListener::bind(path.clone(), mpsc::channel().0, false).unwrap();
        assert!(drops_within(old, 5), "drop hung");
        assert!(UnixStream::connect(&path).is_ok(), "the new socket is gone");
        drop(new);
        assert!(!path.exists());
        let _ = fs::remove_dir(&dir);
    }
}
