//! `ttymap replay` of a recording, from a tile cache that holds the one
//! tile in view. Every request goes to a closed proxy port, so no test
//! uses the network. Unix only, as `snap_exit.rs`.
#![cfg(unix)]

mod common;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Output;
use std::thread::sleep;
use std::time::Duration;

use ratatui::layout::Rect;
use ratatui::style::{Color, Style};
use ttymap_app::record::Recorder;
use ttymap_engine::geo::LonLat;
use ttymap_engine::ipc::{EngineCommand, PROTOCOL_VERSION};
use ttymap_engine::map::Viewport;
use ttymap_engine::map::render::canvas_size;
use ttymap_engine::map::render::pipeline::DrawMode;
use ttymap_tui::grid::Grid;

use common::{home, ttymap};

const COLS: u16 = 20;
const ROWS: u16 = 6;

fn put_tile(home: &Path) {
    common::put_tile(home, "https://tiles.invalid/b1/{z}/{x}/{y}.pbf");
}

/// Record a flat map of the middle of tile 14/14549/6451, turning it
/// a little over about 0.2 s.
fn record(path: &Path) {
    record_with(path, |_, _| {});
}

/// [`record`], calling `over` with each step's number after its `Draw`,
/// as the app writes the cells it drew over the map after it sends one.
fn record_with(path: &Path, over: impl Fn(&Recorder, usize)) {
    let (width, height) = canvas_size(COLS, ROWS);
    let recorder = Recorder::create(path).unwrap();
    recorder.write(&EngineCommand::Init {
        version: PROTOCOL_VERSION,
        config: Default::default(),
        cache_dir: None,
        areas_dir: None,
        width,
        height,
        theme: Default::default(),
    });
    for (n, (id, heading)) in [(1, 0.0), (2, 4.0), (3, 8.0)].into_iter().enumerate() {
        recorder.write(&EngineCommand::Draw {
            id,
            time: 1_800_000_000.0,
            clock: None,
            mode: DrawMode::Hurry,
            viewport: Viewport {
                aspect: 1.0,
                center: LonLat {
                    lon: 139.69116,
                    lat: 35.68407,
                },
                zoom: 14.5,
                width,
                height,
                heading,
                view3d: None,
                hold: None,
            },
            overlays: Default::default(),
        });
        over(&recorder, n);
        sleep(Duration::from_millis(100));
    }
}

fn replay(home: &Path, args: &[&str]) -> Output {
    ttymap(home)
        .arg("replay")
        .args(args)
        .output()
        .expect("run ttymap")
}

fn stderr(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

/// The RGB pixels of a PNG.
fn pixels(path: &Path) -> Vec<u8> {
    let mut reader = png::Decoder::new(std::io::BufReader::new(fs::File::open(path).unwrap()))
        .read_info()
        .unwrap();
    let mut buf = vec![0; reader.output_buffer_size().unwrap()];
    let info = reader.next_frame(&mut buf).unwrap();
    buf.truncate(info.buffer_size());
    buf
}

/// The cells whose pixels differ between two frames, `(col, row)`.
fn cells_that_differ(a: &[u8], b: &[u8]) -> Vec<(usize, usize)> {
    let width = usize::from(COLS) * 16;
    let mut cells: Vec<_> = a
        .chunks(3)
        .zip(b.chunks(3))
        .enumerate()
        .filter(|(_, (a, b))| a != b)
        .map(|(i, _)| ((i % width) / 16, (i / width) / 32))
        .collect();
    cells.sort_unstable();
    cells.dedup();
    cells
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
    let tmp = home("frames");
    let home = tmp.path();
    put_tile(home);
    let rec = home.join("rec.jsonl");
    record(&rec);
    let out_dir = home.join("frames");
    let out = replay(
        home,
        &[
            rec.to_str().unwrap(),
            "-o",
            out_dir.to_str().unwrap(),
            "--fps",
            "20",
        ],
    );
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));

    let recorded = ttymap_app::record::read(&rec).unwrap().commands;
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
        (u32::from(COLS) * 16, u32::from(ROWS) * 32)
    );
}

#[test]
fn a_replay_without_its_tiles_fails() {
    let tmp = home("missing");
    let home = tmp.path();
    let rec = home.join("rec.jsonl");
    record(&rec);
    let out = replay(
        home,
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
    let tmp = home("version");
    let home = tmp.path();
    let rec = home.join("old.jsonl");
    fs::write(
        &rec,
        format!("{{\"ttymap_recording\":{}}}\n", PROTOCOL_VERSION + 1),
    )
    .unwrap();
    let out = replay(
        home,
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

/// The cells the app drew over the map come back on the replayed frames,
/// at their place and time, and the map around them stays as it was; a
/// recording made before they were recorded replays the map alone.
#[test]
fn the_cells_drawn_over_the_map_are_laid_over_the_replayed_map() {
    let tmp = home("over");
    let home = tmp.path();
    put_tile(home);
    let rec = home.join("rec.jsonl");
    record_with(&rec, |recorder, n| {
        let mut grid = Grid::new(Rect::new(0, 0, COLS, ROWS));
        let style = Style::new()
            .fg(Color::Rgb(255, 255, 0))
            .bg(Color::Rgb(200, 0, 0));
        if n < 2 {
            grid.set_stringn(2, 1, &format!("ALT {n}"), 9, style);
        }
        recorder.write_over(&grid);
    });
    let text = fs::read_to_string(&rec).unwrap();
    let old = home.join("old.jsonl");
    let map_alone: Vec<_> = text
        .lines()
        .skip(1)
        .filter(|l| !l.contains("\"over\""))
        .collect();
    fs::write(
        &old,
        format!(
            "{{\"ttymap_recording\":{PROTOCOL_VERSION}}}\n{}\n",
            map_alone.join("\n")
        ),
    )
    .unwrap();

    let run = |file: &Path, dir: &str| {
        let out_dir = home.join(dir);
        let out = replay(
            home,
            &[
                file.to_str().unwrap(),
                "-o",
                out_dir.to_str().unwrap(),
                "--fps",
                "20",
            ],
        );
        assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
        (frames(&out_dir), stderr(&out))
    };
    let (with, said) = run(&rec, "with");
    assert!(!said.contains("map alone"), "{said}");
    let (without, said) = run(&old, "without");
    assert!(said.contains("replaying the map alone"), "{said}");

    let recording = ttymap_app::record::read(&rec).unwrap();
    let start = recording.commands[1].0;
    let last_draw = recording.commands.last().unwrap().0;
    let over_times: Vec<f64> = recording.over.iter().map(|(t, _)| *t).collect();
    assert_eq!(over_times.len(), 3);
    let frames_until = |end: f64| ((end - start) * 20.0).floor() as usize + 1;
    // The last cells are written after the last `Draw`, so `with` can end a
    // frame later than `without`, and that frame has nothing to compare to.
    assert_eq!(without.len(), frames_until(last_draw));
    assert_eq!(with.len(), frames_until(last_draw.max(over_times[2])));
    let text_cells: Vec<_> = (2..7).map(|c| (c, 1)).collect();
    let mut seen = [0; 3];
    for (k, (with, without)) in with.iter().zip(&without).enumerate() {
        let at = start + k as f64 / 20.0;
        let differ = cells_that_differ(&pixels(with), &pixels(without));
        match over_times.iter().rposition(|t| *t <= at) {
            Some(n @ 0..2) => {
                seen[n] += 1;
                assert_eq!(differ, text_cells, "frame {k}: ALT {n}");
            }
            n => {
                seen[n.unwrap_or(2)] += 1;
                assert_eq!(differ, [], "frame {k}: the map alone");
            }
        }
    }
    assert!(seen[0] > 0 && seen[1] > 0, "{seen:?}");
}
