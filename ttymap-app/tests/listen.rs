//! `ttymap --listen` and `ttymap ctl` as seen from a shell.

#![cfg(unix)]

mod common;

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixListener;
use std::path::Path;
use std::process::{Output, Stdio};
use std::thread;

use common::{home, ttymap};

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
    let tmp = home("bind");
    let home = tmp.path();
    let out = ttymap(home)
        .args(["--listen", "/nonexistent/ttymap.sock"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1), "{}", stderr(&out));
    assert!(stderr(&out).contains("--listen /nonexistent/ttymap.sock"));
}

#[test]
fn ttymap_listen_names_the_socket_but_does_not_turn_listening_on() {
    let tmp = home("env");
    let home = tmp.path();
    let plain = ttymap(home)
        .env("TTYMAP_LISTEN", "/nonexistent/ttymap.sock")
        .output()
        .unwrap();
    assert!(!stderr(&plain).contains("--listen"), "{}", stderr(&plain));

    let listen = ttymap(home)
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
    let tmp = home("timeout");
    let home = tmp.path();
    let socket = home.join("t.sock");
    fake_server(&socket, "{}");
    for timeout in ["-1", "nan", "0"] {
        let out = ttymap(home)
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
    let tmp = home("pipe");
    let home = tmp.path();
    let socket = home.join("t.sock");
    fake_server(&socket, r#"{"zoom":3}"#);
    let mut child = ttymap(home)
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
