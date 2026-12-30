//! `ttymap --headless`: no terminal, driven by `ttymap ctl`. Its stdin
//! is not a tty. The tile in view comes from the disk cache, and every
//! other tile and request goes to a closed port and fails. Unix only, as
//! `listen.rs`.
#![cfg(unix)]

mod common;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::thread::sleep;
use std::time::{Duration, Instant};

use common::home;

fn put_tile(home: &Path) {
    common::put_tile(home, "http://127.0.0.1:1/b1/{z}/{x}/{y}.pbf");
}

fn ttymap(home: &Path) -> Command {
    let mut command = common::ttymap(home);
    command
        .env("NO_PROXY", "127.0.0.1")
        .env("no_proxy", "127.0.0.1")
        .env_remove("COLORTERM")
        .env_remove("WT_SESSION");
    command
}

/// Start a headless ttymap of 20x6 cells over the fixture tile and wait
/// for its socket.
fn start(home: &Path, extra: &[&str]) -> (Child, PathBuf) {
    put_tile(home);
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
    let tmp = home("ctl");
    let home = tmp.path();
    let (child, socket) = start(home, &[]);

    let state: serde_json::Value =
        serde_json::from_str(&stdout(&ctl(home, &socket, &["state"]))).unwrap();
    assert_eq!(
        (state["cols"].as_u64(), state["rows"].as_u64()),
        (Some(20), Some(6))
    );

    // A first start opens the Plugins window, which stays over the map
    // when the fetches fail. Hide it once it is there.
    let deadline = Instant::now() + Duration::from_secs(30);
    while !stdout(&ctl(home, &socket, &["screen"])).contains("plugins") {
        assert!(Instant::now() < deadline, "no Plugins window");
        sleep(Duration::from_millis(100));
    }
    ctl(home, &socket, &["send", r#"{"type":"ToggleWindows"}"#]);

    let asked = Instant::now();
    let text = stdout(&ctl(home, &socket, &["screen"]));
    assert!(
        asked.elapsed() < Duration::from_secs(15),
        "the tiles prefetched around the view fail, and screen does not wait for them: {:?}",
        asked.elapsed()
    );
    let lines: Vec<_> = text.lines().collect();
    assert_eq!(lines.len(), 6, "{text}");
    assert!(lines.iter().all(|l| l.chars().count() <= 20), "{text}");
    assert!(
        text.chars().any(|c| ('\u{2801}'..='\u{28ff}').contains(&c)),
        "the map is drawn: {text}"
    );

    let png = home.join("shot.png");
    ctl(
        home,
        &socket,
        &["screen", "--png", "-o", png.to_str().unwrap()],
    );
    let decoder = png::Decoder::new(std::io::BufReader::new(fs::File::open(&png).unwrap()));
    let info = decoder.read_info().unwrap();
    assert_eq!((info.info().width, info.info().height), (320, 192));

    let out = quit(home, &socket, child);
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(out.stdout.is_empty(), "{:?}", stdout(&out));
}

#[test]
fn a_headless_recording_replays() {
    let tmp = home("record");
    let home = tmp.path();
    let rec = home.join("rec.jsonl");
    let (child, socket) = start(home, &["--record", rec.to_str().unwrap()]);
    ctl(home, &socket, &["turn", "30", "--duration", "0.3"]);
    let out = quit(home, &socket, child);
    assert!(out.status.success(), "{}", stderr(&out));

    let frames = home.join("frames");
    let out = ttymap(home)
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
    let tmp = home(test);
    let home = tmp.path();
    let rec = home.join("rec.jsonl");
    let socket = home.join("t.sock");
    let mut command = ttymap(home);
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
    let out = quit(home, &socket, child);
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
    let out = ttymap(home("size").path())
        .args(["--size", "20x6"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2), "{}", stderr(&out));
    assert!(stderr(&out).contains("--headless"), "{}", stderr(&out));
}

#[test]
fn a_restarted_engine_gets_the_weather_again() {
    let tmp = home("weather");
    let home = tmp.path();
    let recording = home.join("r.jsonl");
    let (child, socket) = start(
        home,
        &["--listen-lua", "--record", recording.to_str().unwrap()],
    );
    let lua = "weather = ttymap.map.set_weather{ rain = 2.5, thunder = true }";
    ctl(home, &socket, &["lua", lua]);
    ctl(home, &socket, &["send", r#"{"type":"RestartEngine"}"#]);
    quit(home, &socket, child);

    let commands: Vec<serde_json::Value> = fs::read_to_string(&recording)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str::<serde_json::Value>(l).unwrap()["command"].take())
        .collect();
    let second = commands
        .iter()
        .rposition(|c| c.get("Init").is_some())
        .unwrap();
    let weathers = |of: &[serde_json::Value]| -> Vec<serde_json::Value> {
        let set = of.iter().filter_map(|c| c.get("SetWeather"));
        set.cloned().collect()
    };
    let (before, after) = (weathers(&commands[..second]), weathers(&commands[second..]));
    assert_eq!(before.len(), 1, "set in the first engine");
    assert_eq!(before[0]["rain"], 2.5);
    assert_eq!(after, before);
}

#[test]
fn a_headless_app_does_not_restart() {
    let tmp = home("restart");
    let home = tmp.path();
    let (child, socket) = start(home, &["--listen-lua"]);
    ctl(home, &socket, &["lua", "kept = 7"]);
    ctl(home, &socket, &["send", r#"{"type":"RestartTtymap"}"#]);
    let kept = stdout(&ctl(home, &socket, &["lua", "return kept"]));
    assert_eq!(kept.trim(), "7");
    let out = quit(home, &socket, child);
    assert!(out.status.success(), "{}", stderr(&out));
}
