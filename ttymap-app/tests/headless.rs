//! `ttymap --headless`: no terminal, driven by `ttymap ctl`. Its stdin
//! is not a tty. The tile in view comes from the disk cache, every other
//! tile is a 404 from a local server, and other requests go to a closed
//! proxy port. Unix only, as `listen.rs`.
#![cfg(unix)]

use std::fs;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::thread::sleep;
use std::time::{Duration, Instant};

const FIXTURE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../ttymap-engine/tests/fixtures/shinjuku-14-14549-6451.pbf"
);

fn home(test: &str) -> PathBuf {
    let home = std::env::temp_dir().join(format!("ttymap-headless-{}-{test}", std::process::id()));
    let _ = fs::remove_dir_all(&home);
    fs::create_dir_all(&home).unwrap();
    home
}

/// A server that answers every request with 404, so a tile it is asked
/// for counts as fetched and drawn empty; its port.
fn not_found_server() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let _ = stream.read(&mut [0; 4096]);
            let _ = stream.write_all(
                b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            );
        }
    });
    port
}

fn put_tile(home: &Path, port: u16) {
    let cache = if cfg!(target_os = "macos") {
        home.join("Library/Caches/ttymap")
    } else {
        home.join("CACHE/ttymap")
    };
    let source = cache.join("openfreemap");
    fs::create_dir_all(source.join("b1/14")).unwrap();
    fs::write(
        source.join("tilejson.json"),
        format!(r#"{{"tiles":["http://127.0.0.1:{port}/b1/{{z}}/{{x}}/{{y}}.pbf"]}}"#),
    )
    .unwrap();
    fs::copy(FIXTURE, source.join("b1/14/14549-6451.pbf")).unwrap();
}

fn ttymap(home: &Path) -> Command {
    let runtime = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../runtime");
    let mut command = Command::new(env!("CARGO_BIN_EXE_ttymap"));
    for var in ["CONFIG", "DATA", "CACHE", "STATE"] {
        command.env(format!("XDG_{var}_HOME"), home.join(var));
    }
    for var in ["ALL_PROXY", "HTTPS_PROXY", "HTTP_PROXY"] {
        command
            .env(var, "socks5h://127.0.0.1:1")
            .env(var.to_lowercase(), "socks5h://127.0.0.1:1");
    }
    command
        .env("NO_PROXY", "127.0.0.1")
        .env("no_proxy", "127.0.0.1")
        .env_remove("TTYMAP_LISTEN")
        .env_remove("COLORTERM")
        .env_remove("WT_SESSION")
        .env("HOME", home)
        .env("TTYMAP_RUNTIME", runtime)
        .stdin(Stdio::null());
    command
}

/// Start a headless ttymap of 20x6 cells over the fixture tile and wait
/// for its socket.
fn start(home: &Path, extra: &[&str]) -> (Child, PathBuf) {
    put_tile(home, not_found_server());
    let socket = home.join("t.sock");
    let mut child = ttymap(home)
        .args(["--headless", "--size", "20x6", "--listen"])
        .arg(&socket)
        .args(["--lat", "35.68407", "--lon", "139.69116", "--zoom", "14.5"])
        .args(extra)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(60);
    while !socket.exists() {
        if Instant::now() >= deadline {
            let _ = child.kill();
            panic!("no socket: {}", stderr(&child.wait_with_output().unwrap()));
        }
        sleep(Duration::from_millis(50));
    }
    (child, socket)
}

fn ctl(home: &Path, socket: &Path, args: &[&str]) -> Output {
    let out = ttymap(home)
        .arg("ctl")
        .arg("--socket")
        .arg(socket)
        .args(args)
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    out
}

/// Quit through the socket and wait for the app to exit.
fn quit(home: &Path, socket: &Path, child: Child) -> Output {
    ctl(home, socket, &["send", r#"{"type":"Quit"}"#]);
    child.wait_with_output().unwrap()
}

fn stdout(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn stderr(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

#[test]
fn a_headless_app_answers_ctl_at_its_size_and_writes_nothing_to_stdout() {
    let home = home("ctl");
    let (child, socket) = start(&home, &[]);

    let state: serde_json::Value =
        serde_json::from_str(&stdout(&ctl(&home, &socket, &["state"]))).unwrap();
    assert_eq!(
        (state["cols"].as_u64(), state["rows"].as_u64()),
        (Some(20), Some(6))
    );

    let text = stdout(&ctl(&home, &socket, &["screen"]));
    let lines: Vec<_> = text.lines().collect();
    assert_eq!(lines.len(), 6, "{text}");
    assert!(lines.iter().all(|l| l.chars().count() <= 20), "{text}");
    assert!(
        text.chars().any(|c| ('\u{2801}'..='\u{28ff}').contains(&c)),
        "the map is drawn: {text}"
    );

    let png = home.join("shot.png");
    ctl(
        &home,
        &socket,
        &["screen", "--png", "-o", png.to_str().unwrap()],
    );
    let decoder = png::Decoder::new(std::io::BufReader::new(fs::File::open(&png).unwrap()));
    let info = decoder.read_info().unwrap();
    assert_eq!((info.info().width, info.info().height), (160, 96));

    let out = quit(&home, &socket, child);
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(out.stdout.is_empty(), "{:?}", stdout(&out));
}

#[test]
fn a_headless_recording_replays() {
    let home = home("record");
    let rec = home.join("rec.jsonl");
    let (child, socket) = start(&home, &["--record", rec.to_str().unwrap()]);
    ctl(&home, &socket, &["turn", "30", "--duration", "0.3"]);
    let out = quit(&home, &socket, child);
    assert!(out.status.success(), "{}", stderr(&out));

    let frames = home.join("frames");
    let out = ttymap(&home)
        .args([
            "replay",
            rec.to_str().unwrap(),
            "-o",
            frames.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    assert!(fs::read_dir(&frames).unwrap().count() > 1);
}

/// Whether a headless app with `COLORTERM` as given tells its engine to
/// draw 24-bit colors, as its recording's `Init` says.
fn records_truecolor(test: &str, colorterm: Option<&str>) -> bool {
    let home = home(test);
    let rec = home.join("rec.jsonl");
    let socket = home.join("t.sock");
    let mut command = ttymap(&home);
    if let Some(value) = colorterm {
        command.env("COLORTERM", value);
    }
    let mut child = command
        .args(["--headless", "--listen"])
        .arg(&socket)
        .arg("--record")
        .arg(&rec)
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(60);
    while !socket.exists() {
        if Instant::now() >= deadline {
            let _ = child.kill();
            panic!("no socket: {}", stderr(&child.wait_with_output().unwrap()));
        }
        sleep(Duration::from_millis(50));
    }
    let out = quit(&home, &socket, child);
    assert!(out.status.success(), "{}", stderr(&out));
    let text = fs::read_to_string(&rec).unwrap();
    let init = text.lines().nth(1).unwrap();
    assert!(init.contains("\"Init\""), "{init}");
    init.contains("\"truecolor\":true")
}

#[test]
fn headless_draws_truecolor_unless_colorterm_says_otherwise() {
    assert!(records_truecolor("color-default", None));
    assert!(!records_truecolor("color-256", Some("256color")));
    assert!(records_truecolor("color-24bit", Some("24bit")));
}

#[test]
fn size_needs_headless() {
    let out = ttymap(&home("size"))
        .args(["--size", "20x6"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2), "{}", stderr(&out));
    assert!(stderr(&out).contains("--headless"), "{}", stderr(&out));
}
