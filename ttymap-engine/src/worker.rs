//! The engine child's side of the pipe.
//!
//! `ttymap` is one binary with two roles. The default role is the TUI;
//! when invoked as `ttymap engine-worker` (argv-dispatched at the very
//! top of `main` — before clap) the same binary becomes a headless
//! engine that talks to its parent over stdin/stdout ([`crate::ipc`]).

use std::io::{self, Read, Write};
use std::path::PathBuf;
use std::sync::mpsc;

use crate::ipc::{
    EngineCommand, EngineEvent, Folders, Trim, read_frame, read_message, refuse_init, write_message,
};
use crate::map::Engine;
use crate::map::render::frame::MapFrame;
use crate::map::render::thread::RenderHandle;

/// What the worker's stdout writer thread is asked to do. `Exit` lets
/// a thread end the process only after every event queued before it
/// has reached the parent.
enum Outbound {
    Event(Box<EngineEvent>),
    Exit(i32),
}

impl From<EngineEvent> for Outbound {
    fn from(event: EngineEvent) -> Self {
        Outbound::Event(Box::new(event))
    }
}

/// The folders of the machine the worker runs on, for an `Init` that
/// asks for [`Folders::Own`]: the tile-cache root and the saved areas.
#[derive(Debug, Clone, Default)]
pub struct OwnFolders {
    pub cache: Option<PathBuf>,
    pub areas: Option<PathBuf>,
}

/// Worker-role entry point. Reads `EngineCommand`s from stdin and
/// emits `EngineEvent`s on stdout until the parent closes the pipe
/// (EOF) or sends [`EngineCommand::Shutdown`]. Never returns.
///
/// All event writes funnel through one writer thread + an mpsc
/// channel so the render thread's frame sink and the command loop don't contend on stdout.
pub fn run_as_subprocess(own: OwnFolders) -> ! {
    let stdin = io::stdin();
    let mut reader = io::BufReader::new(stdin.lock());

    let (event_tx, event_rx) = mpsc::channel::<Outbound>();

    // Writer-thread spawn failure (resource exhaustion / ulimit) is
    // unrecoverable from inside the worker — we can't send an
    // `EngineEvent::Error` back to the parent without a working
    // writer. Bail to stderr (inherited by the parent so the user
    // sees it) and exit non-zero. The parent's `EngineHandle::spawn`
    // will surface this as `UnexpectedEof` from its read loop.
    let writer_handle = match std::thread::Builder::new()
        .name("ttymap-engine-writer".into())
        .spawn(move || writer_loop(event_rx))
    {
        Ok(h) => h,
        Err(e) => {
            eprintln!("ttymap engine-worker: failed to spawn writer thread: {e}");
            std::process::exit(1);
        }
    };

    let exit_code = command_loop(&mut reader, event_tx, own);

    // Dropping the last event_tx clone closes the channel; writer drains.
    let _ = writer_handle.join();

    std::process::exit(exit_code);
}

/// Drain `EngineEvent`s to stdout. Exits when the channel closes
/// (no more senders); ends the process on [`Outbound::Exit`] or when
/// an event cannot be written.
fn writer_loop(rx: mpsc::Receiver<Outbound>) {
    let stdout = io::stdout();
    let mut writer = io::BufWriter::new(stdout.lock());
    while let Ok(out) = rx.recv() {
        let ev = match out {
            Outbound::Event(ev) => *ev,
            Outbound::Exit(code) => {
                let _ = writer.flush();
                std::process::exit(code);
            }
        };
        // Without its writer the worker would live on silently, so it
        // exits and the parent's reader sees the stream end.
        if let Err(e) = write_message(&mut writer, &ev) {
            let _ = write_message(
                &mut writer,
                &EngineEvent::Error(format!("cannot send an event: {e}")),
            );
            let _ = writer.flush();
            std::process::exit(1);
        }
        // Flush every message: events are infrequent (~30/s during
        // active rendering) and IPC latency dominates over syscall
        // cost. Frame loss from a missed flush is harder to debug
        // than the modest write amplification.
        if writer.flush().is_err() {
            std::process::exit(1);
        }
    }
    let _ = writer.flush();
}

/// Main command-dispatch loop. Returns the exit code when the engine
/// fails to start; once it is running, exits the process itself.
fn command_loop<R: Read>(reader: &mut R, event_tx: mpsc::Sender<Outbound>, own: OwnFolders) -> i32 {
    // Init handshake. First message must be Init (or Shutdown for a
    // bare-bones spawn-and-exit smoke test).
    let frame = match read_frame(reader) {
        Ok(f) => f,
        Err(_) => return 0, // EOF before any command — clean exit
    };
    if let Some(msg) = refuse_init(&frame) {
        let _ = event_tx.send(Outbound::from(EngineEvent::Error(msg)));
        return 1;
    }
    let cmd: EngineCommand = match postcard::from_bytes(&frame) {
        Ok(c) => c,
        Err(e) => {
            let _ = event_tx.send(Outbound::from(EngineEvent::Error(format!(
                "cannot read the first command: {e}"
            ))));
            return 1;
        }
    };
    let (config, folders, width, height, theme) = match cmd {
        EngineCommand::Init {
            version: _,
            config,
            folders,
            width,
            height,
            theme,
        } => (config, folders, width, height, theme),
        EngineCommand::Shutdown => return 0,
        _ => {
            let _ = event_tx.send(Outbound::from(EngineEvent::Error(
                "first command must be Init or Shutdown".into(),
            )));
            return 1;
        }
    };

    // Build the engine. The frame sink routes frames into the event channel.
    let frame_tx = event_tx.clone();
    let mut trim = Trim::default();
    let frame_sink = move |mut frame: MapFrame, draw| {
        trim.frame(&mut frame);
        frame_tx
            .send(Outbound::from(EngineEvent::FrameReady(
                Box::new(frame),
                draw,
            )))
            .is_ok()
    };
    // A panicked render thread produces no more frames. Report it and
    // exit, so the parent shows the error and its reader's EOF raises
    // `EngineDied`, whose recovery is `RestartEngine` (#446).
    let panic_tx = event_tx.clone();
    let on_panic = move |msg: String| {
        let _ = panic_tx.send(Outbound::from(EngineEvent::Error(format!(
            "render thread panicked: {msg}"
        ))));
        let _ = panic_tx.send(Outbound::Exit(101));
    };
    let (cache_dir, areas_dir) = match folders {
        Folders::Given { cache, areas } => (cache, areas),
        Folders::Own { cache } => (own.cache.filter(|_| cache), own.areas),
    };
    log::info!("canvas size: {}x{}", width, height);
    let engine = match Engine::new(
        &config,
        cache_dir.as_deref(),
        areas_dir.as_deref(),
        width,
        height,
        theme,
    ) {
        Ok(engine) => engine,
        Err(e) => {
            let _ = event_tx.send(Outbound::from(EngineEvent::Error(format!(
                "engine build failed: {e}"
            ))));
            return 1;
        }
    };
    let attribution = engine.attribution().map(str::to_string);
    let render = RenderHandle::spawn(engine, frame_sink, on_panic);

    if event_tx
        .send(Outbound::from(EngineEvent::Ready { attribution }))
        .is_err()
    {
        return 1;
    }

    while let Ok(cmd) = read_message::<EngineCommand, _>(reader) {
        match cmd {
            // Re-init mid-session is out of scope; ignore.
            EngineCommand::Init { .. } => {}
            EngineCommand::Shutdown => break,
            cmd => render.send(cmd),
        }
    }
    // Exit without dropping `render`: its `Drop` joins the
    // render thread, which only sees the shutdown between frames, so a
    // slow frame would hold the parent's teardown hostage (#445).
    std::process::exit(0)
}
