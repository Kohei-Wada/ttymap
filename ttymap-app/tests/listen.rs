//! `ttymap --listen` and `ttymap ctl` as seen from a shell.

#![cfg(unix)]

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::thread;

fn home(test: &str) -> PathBuf {
    let home = std::env::temp_dir().join(format!("ttymap-listen-{}-{test}", std::process::id()));
    std::fs::create_dir_all(&home).unwrap();
    home
}

fn ttymap(home: &Path) -> Command {
    let runtime = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../runtime");
    let mut command = Command::new(env!("CARGO_BIN_EXE_ttymap"));
    for var in ["CONFIG", "DATA", "CACHE", "STATE"] {
        command.env(format!("XDG_{var}_HOME"), home.join(var));
    }
    command
        .env("HOME", home)
        .env("TTYMAP_RUNTIME", runtime)
        .env_remove("TTYMAP_LISTEN")
        .stdin(Stdio::null());
    command
}

fn stderr(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

/// Answer every request on `path` with `result`, one connection at a time.
fn fake_server(path: &Path, result: &'static str) {
    let listener = UnixListener::bind(path).unwrap();
    thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let mut line = String::new();
            if BufReader::new(&stream).read_line(&mut line).unwrap_or(0) > 0 {
                let _ = writeln!(stream, r#"{{"id":1,"result":{result}}}"#);
            }
        }
    });
}

#[test]
fn a_socket_that_cannot_be_bound_fails_the_start() {
    let home = home("bind");
    let out = ttymap(&home)
        .args(["--listen", "/nonexistent/ttymap.sock"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1), "{}", stderr(&out));
    assert!(stderr(&out).contains("--listen /nonexistent/ttymap.sock"));
}

#[test]
fn ttymap_listen_names_the_socket_but_does_not_turn_listening_on() {
    let home = home("env");
    let plain = ttymap(&home)
        .env("TTYMAP_LISTEN", "/nonexistent/ttymap.sock")
        .output()
        .unwrap();
    assert!(!stderr(&plain).contains("--listen"), "{}", stderr(&plain));

    let listen = ttymap(&home)
        .env("TTYMAP_LISTEN", "/nonexistent/ttymap.sock")
        .arg("--listen")
        .output()
        .unwrap();
    assert!(
        stderr(&listen).contains("--listen /nonexistent/ttymap.sock"),
        "{}",
        stderr(&listen)
    );
}

#[test]
fn ctl_refuses_a_timeout_that_is_not_a_positive_number() {
    let home = home("timeout");
    let socket = home.join("t.sock");
    fake_server(&socket, "{}");
    for timeout in ["-1", "nan", "0"] {
        let out = ttymap(&home)
            .arg("ctl")
            .arg("--socket")
            .arg(&socket)
            .arg(format!("--timeout={timeout}"))
            .arg("state")
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(2), "{timeout}: {}", stderr(&out));
        assert!(stderr(&out).contains("--timeout"), "{}", stderr(&out));
    }
}

#[test]
fn ctl_stops_quietly_when_its_reader_goes_away() {
    let home = home("pipe");
    let socket = home.join("t.sock");
    fake_server(&socket, r#"{"zoom":3}"#);
    let mut child = ttymap(&home)
        .arg("ctl")
        .arg("--socket")
        .arg(&socket)
        .arg("state")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    drop(child.stdout.take());
    let out = child.wait_with_output().unwrap();
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
}
