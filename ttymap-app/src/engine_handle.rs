//! `EngineHandle` — TUI-side IPC transport to the `ttymap
//! engine-worker` subprocess.
//!
//! Pure transport: spawns the same binary as a child via
//! `Command::new(current_exe).arg("engine-worker")`, or the program
//! `ttymap.opt.runtime.engine_command` names, pipes a postcard-
//! framed [`EngineCommand`] / [`EngineEvent`] stream over
//! stdin/stdout, and exposes thin `send_*` methods that the App
//! calls after mutating its own state.
//!
//! The sole [`MapState`] (the camera) lives on `App` (see
//! `ttymap-app/src/app/mod.rs`'s `map_state` field) — the App mutates
//! it synchronously in `dispatch` and ships the resulting `Viewport`
//! to the child inside `EngineCommand::Draw`. The engine holds no
//! camera state of its own, so [`EngineHandle::restart`] can recycle
//! the child without any state replay: the App's next redraw carries
//! the preserved viewport.
//!
//! `snap` drives the engine in-process (tile cache + `RenderPipeline`,
//! no render thread); only the long-lived TUI takes the subprocess path. See #348 for the
//! full multi-process design.

use std::collections::BTreeSet;
use std::io::{self, BufRead, BufReader, BufWriter, Read, Write};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use ttymap_engine::Config as EngineConfig;
use ttymap_engine::ipc::{
    EngineCommand, EngineEvent, Fill, Folders, PROTOCOL_VERSION, read_message, write_message,
};
use ttymap_engine::map::Viewport;
use ttymap_engine::map::render::objects::ObjectOp;
use ttymap_engine::map::render::overlay::Overlays;
use ttymap_engine::map::render::pipeline::DrawMode;
use ttymap_engine::theme::ThemeId;

use crate::app::AppEvent;
use crate::record::Recorder;

/// How long [`EngineHandle::teardown`] waits for a cooperative exit
/// before killing the child. A clean exit takes milliseconds.
const KILL_DEADLINE: Duration = Duration::from_secs(1);

/// How long a new engine has to answer `Init`: a host that is not
/// there must not hold the app.
const READY_DEADLINE: Duration = Duration::from_secs(if cfg!(test) { 2 } else { 10 });

/// Errors surfaced from [`EngineHandle::spawn`] / [`EngineHandle::restart`].
/// Anything that happens after a successful connect (writer / reader
/// thread failures, child exit) is logged and surfaces as a
/// dead-engine state; [`EngineHandle::restart`] is the recovery path.
#[derive(Debug)]
pub enum EngineHandleError {
    /// Couldn't resolve the parent binary path to spawn the child.
    CurrentExe(io::Error),
    /// Failed to spawn the child or set up its pipes.
    Spawn(io::Error),
    /// Wire I/O failed during the Init handshake.
    Handshake(io::Error),
    /// Child emitted an `EngineEvent::Error` before Ready.
    Subprocess(String),
    /// Child closed stdout before sending Ready, with the last lines
    /// an engine command wrote to stderr.
    UnexpectedEof(String),
    /// No Ready within the deadline; the child was killed.
    NoAnswer(Duration, String),
}

impl std::fmt::Display for EngineHandleError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::CurrentExe(e) => write!(f, "resolve current exe: {e}"),
            Self::Spawn(e) => write!(f, "spawn engine-worker: {e}"),
            Self::Handshake(e) => write!(f, "engine-worker handshake I/O: {e}"),
            Self::Subprocess(msg) => write!(
                f,
                "engine-worker reported error: {msg} (this is ttymap {})",
                env!("CARGO_PKG_VERSION")
            ),
            Self::UnexpectedEof(said) => write!(f, "engine-worker exited before Ready{said}"),
            Self::NoAnswer(deadline, said) => {
                write!(f, "engine-worker did not answer within {deadline:?}{said}")
            }
        }
    }
}

impl std::error::Error for EngineHandleError {}

/// The live half of an [`EngineHandle`] — everything tied to one
/// running child process. Produced by [`connect`] and swapped in
/// wholesale on [`EngineHandle::restart`].
struct Connection {
    command_tx: mpsc::Sender<EngineCommand>,
    attribution: Option<String>,
    child: Child,
    writer: JoinHandle<()>,
    reader: JoinHandle<()>,
    /// Set by [`EngineHandle::teardown`] to tell the reader thread its
    /// stream end is an intentional shutdown, not a crash. The reader
    /// holds a clone; on stream end it emits [`AppEvent::EngineDied`]
    /// only when this is still `false`.
    shutting_down: Arc<AtomicBool>,
}

pub struct EngineHandle {
    /// Command stream. Cleared in [`Drop`] / [`Self::restart`] to
    /// signal the writer thread to exit (which closes child stdin →
    /// child exits).
    command_tx: Option<mpsc::Sender<EngineCommand>>,
    /// Tile-backend attribution string, captured from the Ready event.
    pub attribution: Option<String>,
    child: Option<Child>,
    writer: Option<JoinHandle<()>>,
    reader: Option<JoinHandle<()>>,
    /// Current connection's shutdown flag (see [`Connection`]). `teardown`
    /// sets it before tearing the child down so the reader stays silent
    /// on an intentional exit.
    shutting_down: Option<Arc<AtomicBool>>,
    // ── Respawn inputs ──────────────────────────────────────────────
    // Kept so `restart` can build a fresh child without the caller
    // re-supplying what doesn't change across a restart. The view
    // (width / height / theme) *does* change, so `restart` takes those.
    config: EngineConfig,
    place: EnginePlace,
    event_tx: mpsc::Sender<AppEvent>,
    /// What `set_labels_visible` and `set_layer_visible` hid, sent
    /// again to a restarted engine.
    labels_hidden: bool,
    hidden_layers: BTreeSet<String>,
    /// Where `--record` writes every command sent.
    recorder: Option<Arc<Recorder>>,
}

/// Where the engine keeps tiles: the cache root and the saved areas.
#[derive(Clone, Debug, Default)]
pub struct EngineDirs {
    pub cache: Option<std::path::PathBuf>,
    pub areas: Option<std::path::PathBuf>,
}

/// Where the engine runs.
#[derive(Clone, Debug)]
pub enum EnginePlace {
    /// This binary's `engine-worker`, keeping tiles in these folders.
    Here(EngineDirs),
    /// What `ttymap.opt.runtime.engine_command` starts, perhaps on
    /// another machine, so with that machine's folders; `cache` false
    /// keeps no tiles on disk.
    Command { words: Vec<String>, cache: bool },
}

impl Default for EnginePlace {
    fn default() -> Self {
        Self::Here(EngineDirs::default())
    }
}

impl EngineHandle {
    /// Spawn the engine-worker child, run the Init handshake, and
    /// return a handle wired to App's event channel. Blocks until
    /// the child emits Ready or exits with an error.
    pub fn spawn(
        config: &EngineConfig,
        place: EnginePlace,
        width: usize,
        height: usize,
        theme: ThemeId,
        event_tx: mpsc::Sender<AppEvent>,
        recorder: Option<Recorder>,
    ) -> Result<Self, EngineHandleError> {
        let recorder = recorder.map(Arc::new);
        let conn = connect(
            config,
            place.clone(),
            width,
            height,
            theme,
            event_tx.clone(),
            recorder.clone(),
        )?;
        Ok(Self {
            command_tx: Some(conn.command_tx),
            attribution: conn.attribution,
            child: Some(conn.child),
            writer: Some(conn.writer),
            reader: Some(conn.reader),
            shutting_down: Some(conn.shutting_down),
            config: config.clone(),
            place,
            event_tx,
            labels_hidden: false,
            hidden_layers: BTreeSet::new(),
            recorder,
        })
    }

    /// A handle with no child: every command is dropped.
    pub(crate) fn detached(event_tx: mpsc::Sender<AppEvent>) -> Self {
        Self {
            command_tx: None,
            attribution: None,
            child: None,
            writer: None,
            reader: None,
            shutting_down: None,
            config: EngineConfig::default(),
            place: EnginePlace::default(),
            event_tx,
            labels_hidden: false,
            hidden_layers: BTreeSet::new(),
            recorder: None,
        }
    }

    /// A handle with no child whose commands land in the returned receiver.
    #[cfg(test)]
    pub(crate) fn capturing(
        event_tx: mpsc::Sender<AppEvent>,
    ) -> (Self, mpsc::Receiver<EngineCommand>) {
        let (tx, rx) = mpsc::channel();
        let mut handle = Self::detached(event_tx);
        handle.command_tx = Some(tx);
        (handle, rx)
    }

    /// Recycle the engine subprocess: tear down the current child and
    /// its IPC threads, then spawn a fresh one at the supplied canvas
    /// size (`width` / `height` are Braille pixels, `theme` the active
    /// theme), with the labels and layers hidden as before. The App owns
    /// the camera `MapState`, so the caller follows up with a redraw to
    /// repaint the preserved view. On
    /// error the handle is left with no live child — `send` degrades
    /// to a logged no-op until the next successful (re)connect.
    pub fn restart(
        &mut self,
        width: usize,
        height: usize,
        theme: ThemeId,
    ) -> Result<(), EngineHandleError> {
        self.teardown();
        let conn = connect(
            &self.config,
            self.place.clone(),
            width,
            height,
            theme,
            self.event_tx.clone(),
            self.recorder.clone(),
        )?;
        self.command_tx = Some(conn.command_tx);
        self.attribution = conn.attribution;
        self.child = Some(conn.child);
        self.writer = Some(conn.writer);
        self.reader = Some(conn.reader);
        self.shutting_down = Some(conn.shutting_down);
        self.hide_again();
        Ok(())
    }

    /// Where `--record` writes, if it does.
    pub fn recorder(&self) -> Option<&Recorder> {
        self.recorder.as_deref()
    }

    /// Hide again what was hidden, for a new engine, which shows all.
    fn hide_again(&self) {
        if self.labels_hidden {
            self.send(EngineCommand::SetLabelsVisible(false));
        }
        for layer in &self.hidden_layers {
            self.send(EngineCommand::SetLayerVisible {
                layer: layer.clone(),
                visible: false,
            });
        }
    }

    /// Teardown of the live connection, bounded by [`KILL_DEADLINE`]:
    /// send Shutdown, give the child until the deadline to exit and kill
    /// it otherwise, and only then join the IPC threads — they return
    /// once the child's pipes close. Joining them first would tie the
    /// teardown to the child's cooperation. Idempotent — every field is
    /// an `Option` taken on the way out, so a second call is a no-op.
    /// Shared by `Drop` and `restart`.
    fn teardown(&mut self) {
        // Mark this an intentional exit *before* the child can close
        // its stream, so the reader thread stays silent instead of
        // reporting `EngineDied`.
        if let Some(flag) = self.shutting_down.take() {
            flag.store(true, Ordering::Relaxed);
        }
        if let Some(tx) = self.command_tx.take() {
            let _ = tx.send(EngineCommand::Shutdown);
        }
        if let Some(mut child) = self.child.take() {
            reap_within(&mut child, KILL_DEADLINE);
        }
        if let Some(w) = self.writer.take() {
            let _ = w.join();
        }
        if let Some(r) = self.reader.take() {
            let _ = r.join();
        }
    }

    // ── Wire-format senders ─────────────────────────────────────────────
    //
    // Each method is a thin shim around `send`. The App owns the
    // camera and passes the `Viewport` explicitly in
    // `request_redraw`; the rest only change engine-side render
    // settings.

    pub fn send_resize(&self, width: usize, height: usize) {
        self.send(EngineCommand::Resize { width, height });
    }

    pub fn set_theme(&self, theme: ThemeId) {
        self.send(EngineCommand::SetTheme(theme));
    }

    pub fn set_labels_visible(&mut self, visible: bool) {
        self.labels_hidden = !visible;
        self.send(EngineCommand::SetLabelsVisible(visible));
    }

    pub fn set_sky(&self, sky: ttymap_engine::config::Sky) {
        self.send(EngineCommand::SetSky(sky));
    }

    pub fn set_weather(&self, weather: ttymap_engine::config::Weather) {
        self.send(EngineCommand::SetWeather(weather));
    }

    pub fn set_layer_visible(&mut self, layer: &str, visible: bool) {
        if visible {
            self.hidden_layers.remove(layer);
        } else {
            self.hidden_layers.insert(layer.to_string());
        }
        self.send(EngineCommand::SetLayerVisible {
            layer: layer.to_string(),
            visible,
        });
    }

    pub fn request_redraw(
        &self,
        id: u64,
        (time, clock): (f64, Option<f64>),
        mode: DrawMode,
        viewport: Viewport,
        overlays: Overlays,
    ) {
        self.send(EngineCommand::Draw {
            id,
            time,
            clock,
            mode,
            viewport,
            overlays,
        });
    }

    /// Place, move or take away an object; the next draw shows it.
    pub fn send_object(&self, op: ObjectOp) {
        self.send(match op {
            ObjectOp::Put { id, object } => EngineCommand::Put { id, object },
            ObjectOp::Move { id, pose } => EngineCommand::Move { id, pose },
            ObjectOp::Remove { id } => EngineCommand::Remove { id },
        });
    }

    fn send(&self, cmd: EngineCommand) {
        if let Some(tx) = &self.command_tx
            && tx.send(cmd).is_err()
        {
            // Writer thread is gone — engine has died. We don't
            // auto-respawn; just log and let the App keep running
            // without redraws (frames stop arriving but the UI doesn't
            // crash). The user can recover with `RestartEngine`.
            log::warn!("engine-worker writer is gone; command dropped");
        }
    }
}

impl Drop for EngineHandle {
    fn drop(&mut self) {
        self.teardown();
    }
}

/// Spawn an engine-worker child, run the Init → Ready handshake
/// synchronously (so the returned `attribution` is populated), and
/// start the writer / reader IPC threads. Shared by
/// [`EngineHandle::spawn`] and [`EngineHandle::restart`].
fn connect(
    config: &EngineConfig,
    place: EnginePlace,
    width: usize,
    height: usize,
    theme: ThemeId,
    event_tx: mpsc::Sender<AppEvent>,
    recorder: Option<Arc<Recorder>>,
) -> Result<Connection, EngineHandleError> {
    let (mut command, folders) = match place {
        EnginePlace::Here(dirs) => {
            let exe = std::env::current_exe().map_err(EngineHandleError::CurrentExe)?;
            let mut command = Command::new(exe);
            command
                .args(crate::logging::worker_args(log::max_level()))
                // child stderr → parent stderr so engine-side panics or
                // log messages are visible in the user's terminal session.
                .stderr(Stdio::inherit());
            let folders = Folders::Given {
                cache: dirs.cache,
                areas: dirs.areas,
            };
            (command, folders)
        }
        EnginePlace::Command { words, cache } => {
            let (program, args) = words.split_first().ok_or_else(|| {
                EngineHandleError::Spawn(io::Error::other("the engine command is empty"))
            })?;
            let mut command = Command::new(program);
            command.args(args).stderr(Stdio::piped());
            without_terminal(&mut command);
            (command, Folders::Own { cache })
        }
    };
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|e| {
            let program = command.get_program().to_string_lossy();
            EngineHandleError::Spawn(io::Error::new(e.kind(), format!("{program}: {e}")))
        })?;
    let said = child
        .stderr
        .take()
        .map(|stderr| Said::watch(stderr, event_tx.clone()));

    let mut child_stdin = BufWriter::new(
        child
            .stdin
            .take()
            .ok_or_else(|| EngineHandleError::Spawn(io::Error::other("missing stdin")))?,
    );
    let mut child_stdout = BufReader::new(
        child
            .stdout
            .take()
            .ok_or_else(|| EngineHandleError::Spawn(io::Error::other("missing stdout")))?,
    );

    // Init handshake. Send Init, then wait (on the reader thread, up
    // to `READY_DEADLINE`) for Ready.
    let init = EngineCommand::Init {
        version: PROTOCOL_VERSION,
        config: config.clone(),
        folders,
        width,
        height,
        theme,
    };
    if let Some(recorder) = &recorder {
        recorder.write(&init);
    }
    match write_message(&mut child_stdin, &init).and_then(|()| child_stdin.flush()) {
        // Gone already: the end of its stdout, below, comes with the reason.
        Err(e) if e.kind() == io::ErrorKind::BrokenPipe => {}
        sent => sent.map_err(EngineHandleError::Handshake)?,
    }

    let shutting_down = Arc::new(AtomicBool::new(false));
    let reader_flag = shutting_down.clone();
    let (ready_tx, ready_rx) = mpsc::channel();
    let reader = thread::Builder::new()
        .name("ttymap-engine-reader".into())
        .spawn(move || {
            let ready = await_ready(&mut child_stdout);
            let started = ready.is_ok();
            if ready_tx.send(ready).is_ok() && started {
                reader_loop(child_stdout, event_tx, reader_flag);
            }
        })
        .map_err(|e| EngineHandleError::Spawn(io::Error::other(e.to_string())))?;
    let ready = ready_rx
        .recv_timeout(READY_DEADLINE)
        .unwrap_or(Err(EngineHandleError::NoAnswer(
            READY_DEADLINE,
            String::new(),
        )));
    let attribution = match ready {
        Ok(attribution) => attribution,
        Err(e) => {
            // A stuck child may never close its stdout, so the reader is
            // left to end with it rather than joined.
            let deadline = match e {
                EngineHandleError::NoAnswer(..) => Duration::ZERO,
                _ => KILL_DEADLINE,
            };
            reap_within(&mut child, deadline);
            let said = said.map(Said::after_exit).unwrap_or_default();
            return Err(match e {
                EngineHandleError::UnexpectedEof(_) => EngineHandleError::UnexpectedEof(said),
                EngineHandleError::NoAnswer(d, _) => EngineHandleError::NoAnswer(d, said),
                e => e,
            });
        }
    };
    if let Some(said) = said {
        said.ready();
    }

    let (command_tx, command_rx) = mpsc::channel::<EngineCommand>();
    let writer = thread::Builder::new()
        .name("ttymap-engine-writer".into())
        .spawn(move || writer_loop(child_stdin, command_rx, recorder))
        .map_err(|e| EngineHandleError::Spawn(io::Error::other(e.to_string())))?;

    Ok(Connection {
        command_tx,
        attribution,
        child,
        writer,
        reader,
        shutting_down,
    })
}

/// Read events until Ready, the attribution it carries. Anything
/// before Ready is unexpected (the worker only emits Ready / Error /
/// FrameReady — and FrameReady can't fire before render thread
/// starts, which is after Ready).
fn await_ready(stdout: &mut impl Read) -> Result<Option<String>, EngineHandleError> {
    loop {
        let ev: EngineEvent = read_message(stdout).map_err(|e| match e.kind() {
            io::ErrorKind::UnexpectedEof => EngineHandleError::UnexpectedEof(String::new()),
            _ => EngineHandleError::Handshake(e),
        })?;
        match ev {
            EngineEvent::Ready { attribution } => return Ok(attribution),
            EngineEvent::Error(msg) => return Err(EngineHandleError::Subprocess(msg)),
            _ => {
                // Tolerate spurious events; loop back.
            }
        }
    }
}

/// Keep an engine command from reading the terminal: ssh asking for a
/// password would draw over the map and take the keys.
fn without_terminal(command: &mut Command) {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // SAFETY: `setsid` is async-signal-safe and touches no memory.
        unsafe {
            command.pre_exec(|| {
                libc::setsid();
                Ok(())
            });
        }
    }
    #[cfg(not(unix))]
    let _ = command;
}

/// What an engine command writes to stderr: kept until Ready, to
/// explain a failed start, and shown as engine errors after.
struct Said {
    lines: Arc<Mutex<Vec<String>>>,
    ready: Arc<AtomicBool>,
    thread: JoinHandle<()>,
}

impl Said {
    fn watch(stderr: impl Read + Send + 'static, event_tx: mpsc::Sender<AppEvent>) -> Self {
        let lines = Arc::new(Mutex::new(Vec::new()));
        let ready = Arc::new(AtomicBool::new(false));
        let (kept, shown) = (lines.clone(), ready.clone());
        let thread = thread::spawn(move || {
            for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                log::warn!("engine-worker: {line}");
                if shown.load(Ordering::Relaxed) {
                    if event_tx.send(AppEvent::EngineError(line)).is_err() {
                        return;
                    }
                } else if let Ok(mut kept) = kept.lock() {
                    kept.push(line);
                }
            }
        });
        Self {
            lines,
            ready,
            thread,
        }
    }

    fn ready(self) {
        self.ready.store(true, Ordering::Relaxed);
    }

    /// The last lines written, once the child has exited (or a moment
    /// after, if something else holds its stderr), as `": a; b"`.
    fn after_exit(self) -> String {
        let deadline = Instant::now() + KILL_DEADLINE;
        while !self.thread.is_finished() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(10));
        }
        let lines = self.lines.lock().map(|l| l.clone()).unwrap_or_default();
        let last = &lines[lines.len().saturating_sub(3)..];
        if last.is_empty() {
            String::new()
        } else {
            format!(": {}", last.join("; "))
        }
    }
}

/// Wait up to `timeout` for `child` to exit, then kill and reap it.
fn reap_within(child: &mut Child, timeout: Duration) {
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(_)) | Err(_) => return,
            Ok(None) if Instant::now() >= deadline => {
                log::warn!("engine-worker did not exit within {timeout:?}; killing");
                let _ = child.kill();
                let _ = child.wait();
                return;
            }
            Ok(None) => thread::sleep(Duration::from_millis(20)),
        }
    }
}

fn writer_loop(
    mut stdin: BufWriter<impl Write>,
    rx: mpsc::Receiver<EngineCommand>,
    recorder: Option<Arc<Recorder>>,
) {
    while let Ok(cmd) = rx.recv() {
        if let Some(recorder) = &recorder {
            recorder.write(&cmd);
        }
        if write_message(&mut stdin, &cmd).is_err() {
            return;
        }
        if stdin.flush().is_err() {
            return;
        }
    }
    let _ = stdin.flush();
}

fn reader_loop(
    mut stdout: BufReader<impl Read>,
    event_tx: mpsc::Sender<AppEvent>,
    shutting_down: Arc<AtomicBool>,
) {
    let mut fill = Fill::default();
    while let Ok(ev) = read_message::<EngineEvent, _>(&mut stdout) {
        match fill.event(ev) {
            EngineEvent::FrameReady(frame, draw) => {
                if event_tx.send(AppEvent::FrameReady(*frame, draw)).is_err() {
                    return; // App is gone
                }
            }
            EngineEvent::Ready { .. } => {
                // Spurious — already consumed during handshake.
            }
            EngineEvent::Error(msg) => {
                log::error!("engine-worker error: {msg}");
                if event_tx.send(AppEvent::EngineError(msg)).is_err() {
                    return; // App is gone
                }
            }
        }
    }
    // Stream ended: child stdout closed (child exited) or a read
    // error. If we didn't initiate the teardown, the child died
    // unexpectedly — surface it once so the App can notify the user.
    if !shutting_down.load(Ordering::Relaxed) {
        log::error!("engine-worker stream ended unexpectedly; engine died");
        let _ = event_tx.send(AppEvent::EngineDied);
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    /// A child that never reads stdin nor closes stdout stands in for
    /// a worker stuck in a long frame (#445).
    fn handle_with_stuck_child(event_tx: mpsc::Sender<AppEvent>) -> EngineHandle {
        let mut child = Command::new("sleep")
            .arg("30")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .expect("spawn sleep");
        let stdin = BufWriter::new(child.stdin.take().unwrap());
        let stdout = BufReader::new(child.stdout.take().unwrap());
        let (command_tx, command_rx) = mpsc::channel();
        let shutting_down = Arc::new(AtomicBool::new(false));
        let reader_flag = shutting_down.clone();
        let reader_tx = event_tx.clone();
        EngineHandle {
            command_tx: Some(command_tx),
            attribution: None,
            child: Some(child),
            writer: Some(thread::spawn(move || writer_loop(stdin, command_rx, None))),
            reader: Some(thread::spawn(move || {
                reader_loop(stdout, reader_tx, reader_flag)
            })),
            shutting_down: Some(shutting_down),
            config: EngineConfig::default(),
            place: EnginePlace::default(),
            event_tx,
            labels_hidden: false,
            hidden_layers: BTreeSet::new(),
            recorder: None,
        }
    }

    /// Start an engine with the command `words`.
    fn start(words: &[&str]) -> Result<EngineHandle, EngineHandleError> {
        let (tx, _rx) = mpsc::channel();
        EngineHandle::spawn(
            &EngineConfig::default(),
            EnginePlace::Command {
                words: words.iter().map(|w| w.to_string()).collect(),
                cache: false,
            },
            8,
            8,
            ThemeId::default(),
            tx,
            None,
        )
    }

    fn start_error(words: &[&str]) -> EngineHandleError {
        match start(words) {
            Ok(_) => panic!("{words:?} started an engine"),
            Err(e) => e,
        }
    }

    #[test]
    fn an_engine_command_that_is_not_there_is_named() {
        let e = start_error(&["ttymap-no-such-command", "engine-worker"]).to_string();
        assert!(e.contains("ttymap-no-such-command"), "{e}");
    }

    #[test]
    fn an_engine_command_that_fails_says_why() {
        let e = start_error(&[
            "sh",
            "-c",
            "echo 'far: Permission denied (publickey).' >&2; exit 255",
        ])
        .to_string();
        assert!(e.contains("far: Permission denied (publickey)."), "{e}");
    }

    #[test]
    fn an_engine_command_that_never_answers_is_given_up_on() {
        let started = Instant::now();
        let e = start_error(&["sleep", "30"]);
        assert!(matches!(e, EngineHandleError::NoAnswer(..)), "{e}");
        assert!(started.elapsed() < READY_DEADLINE + KILL_DEADLINE, "{e}");
    }

    #[test]
    fn an_engine_command_cannot_read_the_terminal() {
        let e = start_error(&[
            "sh",
            "-c",
            "if (: </dev/tty) 2>/dev/null; then echo has a terminal >&2; else echo no terminal >&2; fi; exit 1",
        ])
        .to_string();
        assert!(e.contains("no terminal"), "{e}");
    }

    #[test]
    fn a_restarted_engine_is_told_again_what_was_hidden() {
        let (tx, _rx) = mpsc::channel();
        let (mut handle, commands) = EngineHandle::capturing(tx);
        handle.hide_again();
        assert_eq!(commands.try_iter().count(), 0, "nothing hidden");

        handle.set_labels_visible(false);
        handle.set_layer_visible("water", false);
        handle.set_layer_visible("road", false);
        handle.set_layer_visible("road", true);
        commands.try_iter().for_each(drop);
        handle.hide_again();
        let sent: Vec<_> = commands
            .try_iter()
            .map(|c| match c {
                EngineCommand::SetLabelsVisible(v) => format!("labels {v}"),
                EngineCommand::SetLayerVisible { layer, visible } => format!("{layer} {visible}"),
                other => format!("{other:?}"),
            })
            .collect();
        assert_eq!(sent, ["labels false", "water false"]);

        handle.set_labels_visible(true);
        handle.set_layer_visible("water", true);
        commands.try_iter().for_each(drop);
        handle.hide_again();
        assert_eq!(commands.try_iter().count(), 0, "all shown again");
    }

    #[test]
    fn every_command_written_is_recorded_in_order() {
        let path = std::env::temp_dir().join(format!("ttymap-writer-{}", std::process::id()));
        let recorder = Arc::new(Recorder::create(&path).unwrap());
        let (tx, rx) = mpsc::channel();
        let sent = [
            EngineCommand::SetLabelsVisible(false),
            EngineCommand::Remove { id: 3 },
            EngineCommand::Resize {
                width: 8,
                height: 12,
            },
        ];
        for cmd in &sent {
            tx.send(cmd.clone()).unwrap();
        }
        drop(tx);
        let mut wire = Vec::new();
        writer_loop(BufWriter::new(&mut wire), rx, Some(recorder));

        let recorded = crate::record::read(&path).unwrap().commands;
        let _ = std::fs::remove_file(&path);
        assert_eq!(
            format!("{:?}", recorded.iter().map(|(_, c)| c).collect::<Vec<_>>()),
            format!("{:?}", sent.iter().collect::<Vec<_>>())
        );
        assert!(recorded.windows(2).all(|w| w[0].0 <= w[1].0));
        let mut wire = io::Cursor::new(wire);
        for cmd in &sent {
            let got: EngineCommand = read_message(&mut wire).unwrap();
            assert_eq!(format!("{got:?}"), format!("{cmd:?}"));
        }
    }

    #[test]
    fn teardown_is_bounded_by_the_kill_deadline() {
        let (event_tx, event_rx) = mpsc::channel();
        let handle = handle_with_stuck_child(event_tx);

        let started = Instant::now();
        drop(handle);
        let elapsed = started.elapsed();

        assert!(
            elapsed < KILL_DEADLINE + Duration::from_secs(2),
            "teardown took {elapsed:?}"
        );
        assert!(
            !matches!(event_rx.try_recv(), Ok(AppEvent::EngineDied)),
            "an intentional teardown must not report EngineDied"
        );
    }
}
