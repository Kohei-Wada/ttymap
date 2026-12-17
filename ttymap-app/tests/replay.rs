//! `ttymap replay` of a recording, from a tile cache that holds the one
//! tile in view. Every request goes to a closed proxy port, so no test
//! uses the network. Unix only, as `snap_exit.rs`.
#![cfg(unix)]

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::thread::sleep;
use std::time::Duration;

use ttymap_app::record::Recorder;
use ttymap_engine::geo::LonLat;
use ttymap_engine::ipc::{EngineCommand, PROTOCOL_VERSION};
use ttymap_engine::map::Viewport;
use ttymap_engine::map::render::canvas_size;
use ttymap_engine::map::render::pipeline::DrawMode;

const FIXTURE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../ttymap-engine/tests/fixtures/shinjuku-14-14549-6451.pbf"
);
const COLS: u16 = 20;
const ROWS: u16 = 6;

fn home(test: &str) -> PathBuf {
    let home = std::env::temp_dir().join(format!("ttymap-replay-{}-{test}", std::process::id()));
    let _ = fs::remove_dir_all(&home);
    fs::create_dir_all(&home).unwrap();
    home
}

fn cache(home: &Path) -> PathBuf {
    if cfg!(target_os = "macos") {
        home.join("Library/Caches/ttymap")
    } else {
        home.join("CACHE/ttymap")
    }
}

fn put_tile(home: &Path) {
    let source = cache(home).join("openfreemap");
    fs::create_dir_all(source.join("b1/14")).unwrap();
    fs::write(
        source.join("tilejson.json"),
        r#"{"tiles":["https://tiles.invalid/b1/{z}/{x}/{y}.pbf"]}"#,
    )
    .unwrap();
    fs::copy(FIXTURE, source.join("b1/14/14549-6451.pbf")).unwrap();
}

/// Record a flat map of the middle of tile 14/14549/6451, turning it
/// a little over about 0.2 s.
fn record(path: &Path) {
    let (width, height) = canvas_size(COLS, ROWS);
    let recorder = Recorder::create(path).unwrap();
    recorder.write(&EngineCommand::Init {
        version: PROTOCOL_VERSION,
        config: Default::default(),
        cache_dir: None,
        width,
        height,
        theme: Default::default(),
    });
    for (id, heading) in [(1, 0.0), (2, 4.0), (3, 8.0)] {
        recorder.write(&EngineCommand::Draw {
            id,
            time: 1_800_000_000.0,
            mode: DrawMode::Hurry,
            viewport: Viewport {
                center: LonLat {
                    lon: 139.69116,
                    lat: 35.68407,
                },
                zoom: 14.5,
                width,
                height,
                heading,
                view3d: None,
            },
            overlays: Default::default(),
        });
        sleep(Duration::from_millis(100));
    }
}

fn replay(home: &Path, args: &[&str]) -> Output {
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
        .env_remove("NO_PROXY")
        .env_remove("no_proxy")
        .env("HOME", home)
        .arg("replay")
        .args(args)
        .output()
        .expect("run ttymap")
}

fn stderr(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

fn frames(dir: &Path) -> Vec<PathBuf> {
    let mut frames: Vec<_> = fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    frames.sort();
    frames
}

#[test]
fn a_recording_replays_into_a_frame_for_each_step_of_its_time() {
    let home = home("frames");
    put_tile(&home);
    let rec = home.join("rec.jsonl");
    record(&rec);
    let out_dir = home.join("frames");
    let out = replay(
        &home,
        &[
            rec.to_str().unwrap(),
            "-o",
            out_dir.to_str().unwrap(),
            "--fps",
            "20",
        ],
    );
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));

    let recorded = ttymap_app::record::read(&rec).unwrap();
    let span = recorded.last().unwrap().0 - recorded[1].0;
    let frames = frames(&out_dir);
    assert_eq!(frames.len(), (span * 20.0).floor() as usize + 1);
    assert!(frames[0].ends_with("000000.png"));
    let first = fs::read(&frames[0]).unwrap();
    let last = fs::read(frames.last().unwrap()).unwrap();
    assert_ne!(first, last, "the map turned");
    let info = png::Decoder::new(std::io::Cursor::new(first))
        .read_info()
        .unwrap();
    let info = info.info();
    assert_eq!(
        (info.width, info.height),
        (u32::from(COLS) * 8, u32::from(ROWS) * 16)
    );
}

#[test]
fn a_replay_without_its_tiles_fails() {
    let home = home("missing");
    let rec = home.join("rec.jsonl");
    record(&rec);
    let out = replay(
        &home,
        &[
            rec.to_str().unwrap(),
            "-o",
            home.join("frames").to_str().unwrap(),
            "--timeout-ms",
            "2000",
        ],
    );
    assert_eq!(out.status.code(), Some(1), "{}", stderr(&out));
    assert!(
        stderr(&out).contains("frames drawn without every tile, the first frame 0"),
        "{}",
        stderr(&out)
    );
}

#[test]
fn a_recording_of_another_protocol_version_is_refused() {
    let home = home("version");
    let rec = home.join("old.jsonl");
    fs::write(
        &rec,
        format!("{{\"ttymap_recording\":{}}}\n", PROTOCOL_VERSION + 1),
    )
    .unwrap();
    let out = replay(
        &home,
        &[
            rec.to_str().unwrap(),
            "-o",
            home.join("f").to_str().unwrap(),
        ],
    );
    assert_eq!(out.status.code(), Some(1));
    assert!(
        stderr(&out).contains(&format!(
            "was recorded with engine protocol {}, and this ttymap speaks {PROTOCOL_VERSION}",
            PROTOCOL_VERSION + 1
        )),
        "{}",
        stderr(&out)
    );
}
