//! Restart ttymap in a terminal: a pty stands in for it, and `ttymap
//! ctl` drives the app. Unix only, as `exec` is.
#![cfg(unix)]

mod common;

use std::fs::File;
use std::io::{Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread::sleep;
use std::time::{Duration, Instant};

use common::home;

const ENTER_ALT: &[u8] = b"\x1b[?1049h";
const LEAVE_ALT: &[u8] = b"\x1b[?1049l";

struct Pty {
    master: File,
    slave: OwnedFd,
    output: Arc<Mutex<Vec<u8>>>,
}

impl Pty {
    fn open() -> Pty {
        let (mut master, mut slave) = (0, 0);
        let size = libc::winsize {
            ws_row: 24,
            ws_col: 80,
            ws_xpixel: 0,
            ws_ypixel: 0,
        };
        // SAFETY: both out-pointers are valid; name and termios may be null.
        let rc = unsafe {
            libc::openpty(
                &mut master,
                &mut slave,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                &size as *const _ as *mut _,
            )
        };
        assert_eq!(rc, 0, "openpty: {}", std::io::Error::last_os_error());
        // SAFETY: openpty handed us both descriptors.
        let (master, slave) = unsafe { (File::from_raw_fd(master), OwnedFd::from_raw_fd(slave)) };
        let output = Arc::new(Mutex::new(Vec::new()));
        let mut reader = master.try_clone().unwrap();
        let sink = output.clone();
        std::thread::spawn(move || {
            let mut buf = [0u8; 65536];
            while let Ok(n) = reader.read(&mut buf) {
                if n == 0 {
                    break;
                }
                sink.lock().unwrap().extend_from_slice(&buf[..n]);
            }
        });
        Pty {
            master,
            slave,
            output,
        }
    }

    /// Whether the terminal is raw: no line editing, no echo.
    fn raw(&self) -> bool {
        // SAFETY: termios is plain data, filled by tcgetattr.
        let mut t: libc::termios = unsafe { std::mem::zeroed() };
        // macOS refuses tcgetattr on this slave after a restart; the master reads the same modes.
        let rc = unsafe { libc::tcgetattr(self.master.as_raw_fd(), &mut t) };
        assert_eq!(rc, 0, "tcgetattr: {}", std::io::Error::last_os_error());
        t.c_lflag & (libc::ICANON | libc::ECHO) == 0
    }

    fn count(&self, needle: &[u8]) -> usize {
        self.output
            .lock()
            .unwrap()
            .windows(needle.len())
            .filter(|w| *w == needle)
            .count()
    }

    /// Start `command` on the pty as its controlling terminal.
    fn spawn(&self, command: &mut Command) -> Child {
        use std::os::unix::process::CommandExt;
        let stdio = || Stdio::from(self.slave.try_clone().unwrap());
        command.stdin(stdio()).stdout(stdio()).stderr(stdio());
        // SAFETY: ioctl is async-signal-safe; it runs after the session
        // of its own that `common::ttymap` starts.
        unsafe {
            command.pre_exec(|| {
                if libc::ioctl(0, libc::TIOCSCTTY as _, 0) == -1 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        command.spawn().unwrap()
    }
}

fn ctl(home: &Path, socket: &Path, args: &[&str]) -> Option<String> {
    let out = common::ttymap(home)
        .arg("ctl")
        .arg("--socket")
        .arg(socket)
        .args(args)
        .output()
        .unwrap();
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

fn until<T>(what: &str, mut f: impl FnMut() -> Option<T>) -> T {
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        if let Some(v) = f() {
            return v;
        }
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        sleep(Duration::from_millis(100));
    }
}

/// The engine workers `pid` started.
fn engines(pid: u32) -> Vec<u32> {
    let out = Command::new("pgrep")
        .args(["-P", &pid.to_string(), "-f", "engine-worker"])
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stdout)
        .split_whitespace()
        .map(|p| p.parse().unwrap())
        .collect()
}

fn alive(pid: u32) -> bool {
    // SAFETY: signal 0 only checks that the process exists.
    unsafe { libc::kill(pid as libc::pid_t, 0) == 0 }
}

fn camera(home: &Path, socket: &Path) -> Option<serde_json::Value> {
    let state: serde_json::Value = serde_json::from_str(&ctl(home, socket, &["state"])?).ok()?;
    Some(serde_json::json!([
        state["lon"],
        state["lat"],
        state["zoom"],
        state["heading"],
        state["pitch"],
        state["mode"]
    ]))
}

fn start(home: &Path, pty: &Pty, extra: &[&str]) -> (Child, PathBuf) {
    let socket = home.join("t.sock");
    let child = pty.spawn(
        common::ttymap(home)
            .arg("--listen")
            .arg(&socket)
            .args(["--lat", "35.68", "--lon", "139.76", "--zoom", "12"])
            .args(extra),
    );
    until("the socket", || ctl(home, &socket, &["state"]));
    (child, socket)
}

/// Press `q` until ttymap exits: keys in its first seconds can go to
/// the answers it waits for from a terminal, which a pty never gives.
fn quit(pty: &Pty, child: &mut Child) -> std::process::ExitStatus {
    let mut master = pty.master.try_clone().unwrap();
    let mut pressed = Instant::now() - Duration::from_secs(1);
    until("ttymap to exit", || {
        if pressed.elapsed() >= Duration::from_secs(1) {
            master.write_all(b"q").unwrap();
            pressed = Instant::now();
        }
        child.try_wait().unwrap()
    })
}

/// Kills the child if a test fails before it exits.
struct Reap(Child);

impl Drop for Reap {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn restart_comes_back_in_the_same_process_at_the_same_view() {
    let tmp = home("same");
    let home = tmp.path();
    let pty = Pty::open();
    let (child, socket) = start(home, &pty, &[]);
    let mut child = Reap(child);
    let pid = child.0.id();
    ctl(
        home,
        &socket,
        &[
            "call",
            "camera",
            r#"{"lon":2.2945,"lat":48.8584,"zoom":16,"heading":300,"pitch":40,"mode":"3d","duration":0}"#,
        ],
    )
    .unwrap();
    let before = until("3D", || {
        camera(home, &socket).filter(|c| c[5] == "3d" && c[4] == 40.0)
    });
    let old = engines(pid);
    assert_eq!(old.len(), 1, "{old:?}");

    for round in 1..=2 {
        let engine = engines(pid)[0];
        ctl(home, &socket, &["send", r#"{"type":"RestartTtymap"}"#]).unwrap();
        until("the old engine to go", || (!alive(engine)).then_some(()));
        let after = until("the restarted app", || {
            camera(home, &socket).filter(|_| !engines(pid).is_empty())
        });
        assert_eq!(after, before, "round {round}");
        assert!(child.0.try_wait().unwrap().is_none(), "round {round}");
        assert_eq!(engines(pid).len(), 1, "round {round}");
        assert!(pty.raw(), "round {round}");
        assert_eq!(pty.count(ENTER_ALT), round + 1, "round {round}");
        assert_eq!(pty.count(LEAVE_ALT), round, "round {round}");
    }

    let engine = engines(pid)[0];
    assert!(quit(&pty, &mut child.0).success());
    assert!(!pty.raw());
    assert_eq!(pty.count(LEAVE_ALT), 3);
    assert!(!alive(engine));
    assert!(!socket.exists());
}

#[test]
fn restart_is_refused_while_recording() {
    let tmp = home("record");
    let home = tmp.path();
    let record = home.join("first.rec");
    let pty = Pty::open();
    let (child, socket) = start(home, &pty, &["--record", record.to_str().unwrap()]);
    let mut child = Reap(child);
    let pid = child.0.id();
    let engine = engines(pid);
    ctl(home, &socket, &["send", r#"{"type":"RestartTtymap"}"#]).unwrap();
    ctl(home, &socket, &["state"]).unwrap();
    assert_eq!(engines(pid), engine);
    assert_eq!(pty.count(ENTER_ALT), 1);
    assert!(quit(&pty, &mut child.0).success());
    assert!(record.metadata().unwrap().len() > 0);
}
