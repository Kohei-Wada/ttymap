//! End-to-end smoke test for the `ttymap engine-worker` IPC role.
//!
//! Spawns the actual binary as a child and drives it through the
//! Init → Ready → Draw → FrameReady → Shutdown round-trip, so both
//! directions of the codec see real payloads. Disk tile cache is disabled
//! (`CacheConfig.tiles = false`) so the test never touches `~/.cache/`
//! or the network — engine build resolves entirely in memory.

mod common;

use std::io::Read;
use std::process::Stdio;
use std::thread;
use std::time::{Duration, Instant};

use ttymap_engine::Config;
use ttymap_engine::geo::LonLat;
use ttymap_engine::ipc::{
    EngineCommand, EngineEvent, Fill, Folders, PROTOCOL_VERSION, read_message, write_message,
};
use ttymap_engine::map::render::frame::MapFrame;
use ttymap_engine::map::render::pipeline::DrawMode;
use ttymap_engine::map::render::view3d::Lens;
use ttymap_engine::map::{Engine, View3d, Viewport};
use ttymap_engine::theme::{Color, ThemeId};

/// Hard deadline for the whole handshake. Generous — engine build
/// is the slowest step and CI shared runners can be sluggish.
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(60);

fn workerless_config() -> Config {
    let mut config = Config::default();
    // Skip disk cache: no `~/.cache/` mkdir.
    // Engine still builds an in-memory tile cache + render thread.
    config.cache.tiles = false;
    config
}

#[test]
fn engine_worker_init_ready_shutdown_round_trip() {
    let mut child = common::engine_worker()
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn engine-worker");

    let mut stdin = child.stdin.take().expect("child stdin");
    let mut stdout = child.stdout.take().expect("child stdout");

    write_message(
        &mut stdin,
        &EngineCommand::Init {
            version: PROTOCOL_VERSION,
            config: workerless_config(),
            // `config.cache.tiles == false`, so no cache folder is
            // semantically correct — engine never touches disk.
            folders: Default::default(),
            width: 156,
            height: 84,
            theme: ThemeId::Dark,
        },
    )
    .expect("write Init");

    // Drain events until Ready.
    let deadline = Instant::now() + HANDSHAKE_TIMEOUT;
    let mut saw_ready = false;
    while !saw_ready && Instant::now() < deadline {
        let ev: EngineEvent = read_message(&mut stdout).expect("read EngineEvent");
        if matches!(ev, EngineEvent::Ready { .. }) {
            saw_ready = true;
        }
    }
    assert!(saw_ready, "engine never emitted Ready within timeout");

    // One Draw, so a real `MapFrame` — the only large, deeply nested
    // payload in the protocol — makes the child → parent trip. With
    // tiles disabled the frame is blank, but its shape still has to
    // survive encode / decode.
    //
    // `Init` / `Viewport` dimensions are Braille *pixels*; the frame
    // comes back in terminal cells, 2 px wide by 4 px tall each.
    write_message(
        &mut stdin,
        &EngineCommand::Draw {
            id: 1,
            time: 0.0,
            clock: None,
            mode: DrawMode::Hurry,
            viewport: Viewport {
                aspect: 1.0,
                center: LonLat {
                    lon: 13.404954,
                    lat: 52.520008,
                },
                zoom: 4.0,
                width: 156,
                height: 84,
                heading: 0.0,
                view3d: None,
                hold: None,
            },
            overlays: Default::default(),
        },
    )
    .expect("write Draw");

    let deadline = Instant::now() + HANDSHAKE_TIMEOUT;
    let mut frame = None;
    while frame.is_none() && Instant::now() < deadline {
        match read_message(&mut stdout).expect("read EngineEvent") {
            EngineEvent::FrameReady(f, _) => frame = Some(f),
            EngineEvent::Error(e) => panic!("engine reported error: {e}"),
            EngineEvent::Ready { .. } => {}
        }
    }
    let frame = frame.expect("engine never emitted FrameReady within timeout");
    assert_eq!(frame.cols, 156 / 2);
    assert_eq!(frame.rows, 84 / 4);
    assert_eq!(frame.cells.len(), (156 / 2) * (84 / 4));
    assert!((frame.zoom - 4.0).abs() < 1e-9);
    assert!((frame.center.lon - 13.404954).abs() < 1e-9);

    // Cooperative shutdown.
    write_message(&mut stdin, &EngineCommand::Shutdown).expect("write Shutdown");
    drop(stdin);

    // Drain any remaining stdout to EOF so the child's writer side
    // never blocks. Run in a thread so the main test can wait on
    // exit status with a deadline.
    let drain = thread::spawn(move || {
        let mut sink = Vec::new();
        let _ = stdout.read_to_end(&mut sink);
    });

    let deadline = Instant::now() + HANDSHAKE_TIMEOUT;
    let status = loop {
        match child.try_wait().expect("try_wait") {
            Some(s) => break s,
            None if Instant::now() >= deadline => {
                let _ = child.kill();
                panic!("engine-worker did not exit within {HANDSHAKE_TIMEOUT:?}");
            }
            None => thread::sleep(Duration::from_millis(20)),
        }
    };
    let _ = drain.join();

    assert!(status.success(), "engine-worker exited with {status:?}");
}

const BACKGROUND: Color = Color::Rgb([0x12, 0x34, 0x56]);

/// The user's colors reach the map, 24-bit ones too, and outlive a
/// theme switch.
#[test]
fn engine_worker_draws_in_the_users_colors() {
    let mut child = common::engine_worker()
        .spawn()
        .expect("spawn engine-worker");
    let mut stdin = child.stdin.take().expect("child stdin");
    let mut stdout = child.stdout.take().expect("child stdout");

    let mut config = workerless_config();
    config.render.colors.set("background", BACKGROUND);
    let init = EngineCommand::Init {
        version: PROTOCOL_VERSION,
        config,
        folders: Default::default(),
        width: 156,
        height: 84,
        theme: ThemeId::Dark,
    };
    write_message(&mut stdin, &init).expect("write Init");

    for theme in [ThemeId::Dark, ThemeId::Bright] {
        if theme != ThemeId::Dark {
            write_message(&mut stdin, &EngineCommand::SetTheme(theme)).expect("write SetTheme");
        }
        let viewport = Viewport {
            aspect: 1.0,
            center: LonLat { lon: 0.0, lat: 0.0 },
            zoom: 4.0,
            width: 156,
            height: 84,
            heading: 0.0,
            view3d: None,
            hold: None,
        };
        let draw = EngineCommand::Draw {
            id: 1,
            time: 0.0,
            clock: None,
            mode: DrawMode::Hurry,
            viewport,
            overlays: Default::default(),
        };
        write_message(&mut stdin, &draw).expect("write Draw");
        let frame = loop {
            match read_message(&mut stdout).expect("read EngineEvent") {
                EngineEvent::FrameReady(f, _) => break f,
                EngineEvent::Error(e) => panic!("engine reported error: {e}"),
                EngineEvent::Ready { .. } => {}
            }
        };
        assert!(frame.cells.iter().all(|c| c.bg == BACKGROUND), "{theme:?}");
    }

    write_message(&mut stdin, &EngineCommand::Shutdown).expect("write Shutdown");
    drop(stdin);
    drop(stdout);
    let _ = child.wait();
}

/// An app of another protocol version gets an error naming the
/// mismatch, and the engine exits instead of guessing.
#[test]
fn engine_worker_refuses_another_protocol_version() {
    let mut child = common::engine_worker()
        .spawn()
        .expect("spawn engine-worker");
    let mut stdin = child.stdin.take().expect("child stdin");
    let mut stdout = child.stdout.take().expect("child stdout");

    let init = EngineCommand::Init {
        version: PROTOCOL_VERSION + 1,
        config: workerless_config(),
        folders: Default::default(),
        width: 156,
        height: 84,
        theme: ThemeId::Dark,
    };
    write_message(&mut stdin, &init).expect("write Init");

    match read_message(&mut stdout).expect("read EngineEvent") {
        EngineEvent::Error(e) => assert!(e.contains("protocol mismatch"), "{e}"),
        other => panic!("expected Error, got {other:?}"),
    }
    let status = child.wait().expect("wait");
    assert_eq!(status.code(), Some(1));
}

/// An engine started on another machine keeps its tiles in that
/// machine's cache, not under a path the parent sent.
#[test]
#[cfg(unix)] // Windows finds its folders by API, not by `HOME` or XDG variables.
fn engine_worker_asked_for_its_own_folders_caches_tiles_in_its_own() {
    let tmp = common::home("own_folders");
    let home = tmp.path();
    let mut child = common::ttymap(home)
        .arg("engine-worker")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("spawn engine-worker");
    let mut stdin = child.stdin.take().expect("child stdin");
    let mut stdout = child.stdout.take().expect("child stdout");
    let init = EngineCommand::Init {
        version: PROTOCOL_VERSION,
        config: Config::default(),
        folders: Folders::Own { cache: true },
        width: 156,
        height: 84,
        theme: ThemeId::Dark,
    };
    write_message(&mut stdin, &init).expect("write Init");
    match read_message(&mut stdout).expect("read EngineEvent") {
        EngineEvent::Ready { .. } => {}
        other => panic!("expected Ready, got {other:?}"),
    }
    write_message(&mut stdin, &EngineCommand::Shutdown).expect("write Shutdown");
    assert!(child.wait().expect("wait").success());
    assert!(common::cache(home).is_dir(), "no cache under {home:?}");
}

/// EOF on stdin before any command is a clean exit (parent gone /
/// supervised teardown). The child must not panic or write to stderr.
#[test]
fn engine_worker_exits_cleanly_on_stdin_eof_before_init() {
    let mut child = common::engine_worker()
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn engine-worker");

    // Drop stdin immediately — child sees EOF before any message.
    drop(child.stdin.take());

    let deadline = Instant::now() + Duration::from_secs(60);
    let status = loop {
        match child.try_wait().expect("try_wait") {
            Some(s) => break s,
            None if Instant::now() >= deadline => {
                let _ = child.kill();
                panic!("engine-worker did not exit on stdin EOF");
            }
            None => thread::sleep(Duration::from_millis(20)),
        }
    };
    assert!(status.success(), "engine-worker exited with {status:?}");
}

/// A frame too large to send ends the worker with an error instead of
/// leaving it alive and silent, so the parent sees the engine stop.
#[test]
fn engine_worker_exits_when_a_frame_is_too_large_to_send() {
    // About 8 bytes a cell: 3000x1500 cells is well over 16 MiB.
    let (width, height) = (6000, 6000);
    let mut child = common::engine_worker()
        .spawn()
        .expect("spawn engine-worker");
    let mut stdin = child.stdin.take().expect("child stdin");
    let mut stdout = child.stdout.take().expect("child stdout");

    let init = EngineCommand::Init {
        version: PROTOCOL_VERSION,
        config: workerless_config(),
        folders: Default::default(),
        width,
        height,
        theme: ThemeId::Dark,
    };
    write_message(&mut stdin, &init).expect("write Init");
    let draw = EngineCommand::Draw {
        id: 1,
        time: 0.0,
        clock: None,
        mode: DrawMode::Hurry,
        viewport: Viewport {
            aspect: 1.0,
            center: LonLat { lon: 0.0, lat: 0.0 },
            zoom: 4.0,
            width,
            height,
            heading: 0.0,
            view3d: None,
            hold: None,
        },
        overlays: Default::default(),
    };
    write_message(&mut stdin, &draw).expect("write Draw");

    let (tx, rx) = std::sync::mpsc::channel();
    thread::spawn(move || {
        let mut errors = Vec::new();
        while let Ok(ev) = read_message::<EngineEvent, _>(&mut stdout) {
            if let EngineEvent::Error(e) = ev {
                errors.push(e);
            }
        }
        let _ = tx.send(errors);
    });
    let errors = rx.recv_timeout(Duration::from_secs(120));
    let _ = child.kill();
    let status = child.wait().expect("wait");
    drop(stdin);
    let errors = errors.expect("engine-worker is still running");
    assert_eq!(
        errors,
        ["cannot send an event: message exceeds MAX_MESSAGE_BYTES"]
    );
    assert_eq!(status.code(), Some(1));
}

/// A 3D frame's relief crosses the pipe whole: a `Lens` built from it
/// on the app's side reads the screen as the engine's own does, for
/// the frame that carries a tile's buildings and for the next, which
/// leaves them for the app to keep (#897).
#[test]
fn engine_worker_sends_a_3d_frames_relief() {
    if common::rerun_offline("engine_worker_sends_a_3d_frames_relief") {
        return;
    }
    let tmp = common::home("relief");
    let home = tmp.path();
    common::put_tile(home, "http://127.0.0.1:1/b1/{z}/{x}/{y}.pbf");
    let cache = common::cache(home);
    let mut config = Config::default();
    config.render.terrain = false;
    let (width, height) = (200, 120);
    let viewport = Viewport {
        aspect: 1.0,
        hold: None,
        center: LonLat {
            lon: 139.6915,
            lat: 35.6895,
        },
        zoom: 15.0,
        width,
        height,
        heading: 0.0,
        view3d: Some(View3d {
            heading: 30.0,
            pitch: 40.0,
            ..View3d::default()
        }),
    };
    let tower = LonLat {
        lon: 139.69164,
        lat: 35.68978,
    };
    let read = |frame: &MapFrame| {
        let relief = frame.relief.clone().expect("a 3D frame has its relief");
        let lens = Lens::new(frame.center, frame.zoom, frame.view3d.unwrap(), relief);
        let ground: Vec<_> = (0..frame.rows)
            .flat_map(|row| (0..frame.cols).map(move |col| (col, row)))
            .map(|(col, row)| lens.ground(f32::from(col) * 2.0 + 1.0, f32::from(row) * 4.0 + 2.0))
            .collect();
        let middle = ground
            [usize::from(frame.rows / 2) * usize::from(frame.cols) + usize::from(frame.cols / 2)];
        (middle, ground, lens.world().roof(tower))
    };

    let mut engine =
        Engine::new(&config, Some(&cache), None, width, height, ThemeId::Dark).expect("engine");
    let (frame, _) =
        engine.render_waiting(&viewport, &Default::default(), 0.0, Duration::from_secs(30));
    let want = read(&frame.expect("the engine draws the view"));
    assert!(want.0.is_some(), "the middle cell sees the ground");
    assert!(want.2.flatten().is_some(), "the tower has a roof");

    let mut child = common::ttymap(home)
        .arg("engine-worker")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("spawn engine-worker");
    let mut stdin = child.stdin.take().expect("child stdin");
    let mut stdout = child.stdout.take().expect("child stdout");
    let init = EngineCommand::Init {
        version: PROTOCOL_VERSION,
        config,
        folders: Folders::Given {
            cache: Some(cache),
            areas: None,
        },
        width,
        height,
        theme: ThemeId::Dark,
    };
    write_message(&mut stdin, &init).expect("write Init");
    let mut fill = Fill::default();
    for draw in 1..=2 {
        let command = EngineCommand::Draw {
            id: draw,
            time: 0.0,
            clock: None,
            mode: DrawMode::Wait { max_ms: 30_000 },
            viewport,
            overlays: Default::default(),
        };
        write_message(&mut stdin, &command).expect("write Draw");
        let event = loop {
            match read_message(&mut stdout).expect("read EngineEvent") {
                EngineEvent::Ready { .. } => {}
                event => break event,
            }
        };
        let EngineEvent::FrameReady(frame, _) = &event else {
            panic!("engine reported {event:?}");
        };
        assert_eq!(
            read(frame).2 == want.2,
            draw == 1,
            "draw {draw} sends the roofs once"
        );
        let EngineEvent::FrameReady(frame, _) = fill.event(event) else {
            unreachable!()
        };
        assert!(read(&frame) == want, "draw {draw}");
    }

    write_message(&mut stdin, &EngineCommand::Shutdown).expect("write Shutdown");
    drop(stdin);
    drop(stdout);
    let _ = child.wait();
}
