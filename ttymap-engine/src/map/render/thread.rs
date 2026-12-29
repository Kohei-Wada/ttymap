//! Render thread — runs an [`Engine`] on a background thread.
//! Does not know about tiles, caching, or drawing internals.
//!
//! The loop is **purely event-driven** since #62: it parks on a
//! `crossbeam_channel::select!` over (command channel, tile wake
//! channel). Tile arrivals push-notify the render thread directly;
//! only tiles held for the next `Draw` (`HOLD`) and a frame that had no
//! time to build all it needs set a timer.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use crossbeam_channel as cb;

use log::{error, info, trace};

use super::frame::MapFrame;
use super::pipeline::DrawMode;
use crate::ipc::EngineCommand;
use crate::map::Viewport;
use crate::map::engine::{Applied, Draw, Engine};

/// The render thread: the sender of its commands, the `JoinHandle`
/// and the shutdown flag. `Drop` joins the thread, so dropping the
/// handle is the canonical shutdown.
pub struct RenderHandle {
    command_tx: cb::Sender<EngineCommand>,
    should_quit: Arc<AtomicBool>,
    thread: Option<thread::JoinHandle<()>>,
}

impl RenderHandle {
    /// Spawn the render thread around `engine`.
    ///
    /// `frame_sink` is a callback that receives every completed
    /// [`MapFrame`], with the id of the latest `Draw` drawn so far. The binary wraps it into its own bus protocol
    /// (e.g. `AppEvent::FrameReady`); the engine itself stays
    /// oblivious. Returning `false` from the closure signals the
    /// consumer is gone and the thread should exit.
    ///
    /// `on_panic` receives the panic message if the render loop
    /// panics. The thread is gone afterwards, so no more frames come.
    pub fn spawn(
        engine: Engine,
        frame_sink: impl FnMut(MapFrame, u64) -> bool + Send + 'static,
        on_panic: impl FnOnce(String) + Send + 'static,
    ) -> Self {
        let (command_tx, command_rx) = cb::unbounded();
        let should_quit = Arc::new(AtomicBool::new(false));
        let should_quit_clone = should_quit.clone();

        let thread = thread::spawn(move || {
            report_panic(
                || run_loop(command_rx, frame_sink, should_quit_clone, engine, HOLD),
                on_panic,
            );
        });

        RenderHandle {
            command_tx,
            should_quit,
            thread: Some(thread),
        }
    }

    /// Queue `command` for the render thread, which applies commands in
    /// the order sent. A setting sent between two `Draw`s only affects
    /// the second, and an in-flight frame at the old theme never
    /// collides with one at the new.
    pub fn send(&self, command: EngineCommand) {
        if self.command_tx.send(command).is_err() {
            log::warn!("render thread channel closed");
        }
    }
}

impl Drop for RenderHandle {
    /// Cooperative shutdown is the *only* way to wind a
    /// `RenderHandle` down — no public `shutdown()` exists to call
    /// manually. docs/design.md says "Cleanup via Drop, not
    /// manual"; making it the sole path enforces that at
    /// the type level.
    fn drop(&mut self) {
        self.should_quit.store(true, Ordering::Relaxed);
        let _ = self.command_tx.send(EngineCommand::Shutdown);
        // `Option::take` alone only **drops** the JoinHandle — that's
        // detach, not join. Wait for the thread to actually finish so
        // anything sequenced after shutdown sees it gone (issue #107).
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

// ── Internal ──────────────────────────────────────────────────────────────────

/// How long after a `Draw`'s frame a tile that came waits for the next
/// `Draw` rather than being drawn at the old camera. While the camera
/// moves the app sends a `Draw` each paint (60 Hz); two paints cover
/// the next one but for a slow paint now and then.
const HOLD: Duration = Duration::from_micros(33_333);

fn report_panic(body: impl FnOnce(), on_panic: impl FnOnce(String)) {
    let Err(e) = std::panic::catch_unwind(std::panic::AssertUnwindSafe(body)) else {
        return;
    };
    let msg = if let Some(s) = e.downcast_ref::<String>() {
        s.clone()
    } else if let Some(s) = e.downcast_ref::<&str>() {
        s.to_string()
    } else {
        "unknown panic".to_string()
    };
    error!("RENDER THREAD PANICKED: {}", msg);
    on_panic(msg);
}

/// Apply `first` followed by anything else already buffered on
/// `command_rx`. Returns the latest `Draw` (older ones are stale) and
/// whether a command other than an object change wants the last view
/// drawn again, or `Err(())` if a `Shutdown` was seen. A waiting `Draw`
/// is always drawn: the commands after it stay queued.
fn drain_commands(
    first: EngineCommand,
    command_rx: &cb::Receiver<EngineCommand>,
    engine: &mut Engine,
) -> Result<(Option<Draw>, bool), ()> {
    let mut latest_draw = None;
    let mut again = false;
    for command in std::iter::once(first).chain(command_rx.try_iter()) {
        match engine.apply(command) {
            Applied::Draw(draw) => {
                let wait = draw.mode != DrawMode::Hurry;
                latest_draw = Some(*draw);
                if wait {
                    break;
                }
            }
            Applied::Changed => again = true,
            // Applied in order, so a draw dropped for a later one still
            // leaves its changes; shown by the `Draw` that follows.
            Applied::Kept => {}
            Applied::Shutdown => return Err(()),
        }
    }
    Ok((latest_draw, again))
}

/// Hand a completed `MapFrame` to the frame-sink callback the
/// binary supplied. Returns `false` only when the consumer has gone
/// (closure returned `false`) — the run loop exits.
fn send_frame(
    sink: &mut impl FnMut(MapFrame, u64) -> bool,
    frame: Option<MapFrame>,
    draw: u64,
) -> bool {
    if let Some(frame) = frame
        && !sink(frame, draw)
    {
        return false;
    }
    true
}

fn run_loop(
    command_rx: cb::Receiver<EngineCommand>,
    mut frame_sink: impl FnMut(MapFrame, u64) -> bool,
    should_quit: Arc<AtomicBool>,
    mut engine: Engine,
    hold: Duration,
) {
    let wake_rx = engine.wake_rx.clone();
    let mut last_viewport: Option<Viewport> = None;
    let mut last_draw = 0;
    let mut last_time = 0.0;
    // Redraws without a new `Draw` (tile arrival, theme change) keep
    // the plugin overlays, so marks don't blink while tiles stream in.
    let mut last_overlays = crate::map::render::overlay::Overlays::default();
    // Tiles came since the last frame and wait for the next `Draw`
    // until `held_until`, then are drawn at the last view.
    let mut held = false;
    let mut held_until = Instant::now();
    info!("render thread started");

    loop {
        if should_quit.load(Ordering::Relaxed) {
            break;
        }

        // Park until something happens. Either a command (Draw / Resize
        // / SetTheme / Shutdown) arrives on `command_rx`, or the
        // store pings `wake_rx` because at least one tile is now
        // in it. Or tiles held for a `Draw` that did not come.
        let held_timer = if held {
            cb::at(held_until)
        } else {
            cb::never()
        };
        cb::select! {
            recv(command_rx) -> command => {
                // The select! arm pops one message; `drain_commands`
                // walks `once(first).chain(rx.try_iter())` so the
                // first message and anything else already queued
                // collapse through the same path. Redundant draws
                // collapse to the latest viewport; side-effecting
                // commands (Resize / SetTheme) apply in order.
                let first = match command {
                    Ok(t) => t,
                    Err(_) => break, // all senders dropped
                };
                let (latest_draw, again) = match drain_commands(first, &command_rx, &mut engine) {
                    Err(()) => break,
                    Ok(d) => d,
                };
                match latest_draw {
                    Some(Draw { id, time, clock, mode, viewport, overlays }) => {
                        last_draw = id;
                        last_time = time;
                        engine.pipeline.set_clock(clock);
                        trace!("render: drawing (zoom={:.1}, overlays={})", viewport.zoom, overlays.lines.len() + overlays.marks.len());
                        let frame = match mode {
                            DrawMode::Hurry => engine.pipeline.render(&viewport, &overlays, time),
                            DrawMode::Wait { max_ms } => {
                                let max = Duration::from_millis(max_ms.into());
                                engine.render_waiting(&viewport, &overlays, time, max).0
                            }
                        };
                        if !send_frame(&mut frame_sink, frame, last_draw) {
                            return;
                        }
                        held = engine.pipeline.unfinished();
                        held_until = Instant::now() + hold;
                        last_viewport = Some(viewport);
                        last_overlays = overlays;
                        // Prefetch on viewport changes only —
                        // anchored to user input, not idle ticks, so
                        // we don't trigger a feedback loop where
                        // prefetch arrivals wake the loop and queue
                        // more prefetch.
                        engine.pipeline.prefetch(&viewport);
                    }
                    None => {
                        // Side-effecting command with no new viewport —
                        // re-render the previous one if we have one
                        // (e.g. theme change should refresh the
                        // visible frame).
                        if again && let Some(ref vp) = last_viewport {
                            if !send_frame(&mut frame_sink, engine.pipeline.render(vp, &last_overlays, last_time), last_draw) {
                                return;
                            }
                            held = engine.pipeline.unfinished();
                        }
                    }
                }
            }
            recv(wake_rx) -> _ => {
                // Coalesce a burst of pings — the cache drain below
                // picks up everything regardless of count.
                while wake_rx.try_recv().is_ok() {}
                if let Some(ref viewport) = last_viewport
                    && engine.pipeline.poll_tiles()
                {
                    held = Instant::now() < held_until;
                    if !held {
                        if !send_frame(&mut frame_sink, engine.pipeline.render(viewport, &last_overlays, last_time), last_draw) {
                            return;
                        }
                        held = engine.pipeline.unfinished();
                    }
                }
            }
            recv(held_timer) -> _ => {
                held = false;
                if let Some(ref viewport) = last_viewport {
                    if !send_frame(&mut frame_sink, engine.pipeline.render(viewport, &last_overlays, last_time), last_draw) {
                        return;
                    }
                    held = engine.pipeline.unfinished();
                }
            }
        }
    }

    info!("render thread exited");
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;

    /// Regression for issue #107. The cleanup code previously did
    /// `self.thread.take()` which only **drops** the `JoinHandle` —
    /// `Drop for JoinHandle` is detach, not join. So control returned
    /// to the caller while the render thread was still running,
    /// although its Drop impl is meant to shut the thread down
    /// (docs/design.md, "Cleanup via Drop, not manual").
    ///
    /// Probe: a thread that does a brief wind-down sleep before
    /// flipping a flag. After the handle drops, the flag must be set
    /// — otherwise the join didn't actually wait.
    #[test]
    fn dropping_handle_joins_the_render_thread() {
        let exited = Arc::new(Mutex::new(false));
        let exited_clone = Arc::clone(&exited);

        let (command_tx, command_rx) = cb::unbounded::<EngineCommand>();
        let should_quit = Arc::new(AtomicBool::new(false));
        let should_quit_clone = Arc::clone(&should_quit);

        let thread = thread::spawn(move || {
            // Wait for the shutdown signal …
            loop {
                if should_quit_clone.load(Ordering::Relaxed) {
                    break;
                }
                match command_rx.recv_timeout(std::time::Duration::from_millis(20)) {
                    Ok(EngineCommand::Shutdown) => break,
                    Ok(_) => {}
                    Err(cb::RecvTimeoutError::Disconnected) => break,
                    Err(cb::RecvTimeoutError::Timeout) => {}
                }
            }
            // … then do measurable wind-down work before exit.
            thread::sleep(std::time::Duration::from_millis(80));
            *exited_clone.lock().unwrap() = true;
        });

        let handle = RenderHandle {
            command_tx,
            should_quit,
            thread: Some(thread),
        };

        drop(handle);

        assert!(
            *exited.lock().unwrap(),
            "Drop must wait for the render thread to finish (join), \
             not detach (drop the JoinHandle)"
        );
    }

    #[test]
    fn render_panic_is_reported_with_its_message() {
        let mut reported = None;
        report_panic(|| panic!("boom at z14"), |msg| reported = Some(msg));
        assert_eq!(reported.as_deref(), Some("boom at z14"));
    }

    #[test]
    fn clean_exit_reports_nothing() {
        let mut reported = false;
        report_panic(|| {}, |_| reported = true);
        assert!(!reported);
    }

    struct NoLane;
    impl crate::map::tile::fetch::TileFetchLane for NoLane {
        fn enqueue(&self, _: &crate::map::tile::TileKey, _: crate::map::tile::fetch::TilePriority) {
        }
        fn update_view(
            &self,
            _: &dyn crate::map::tile::fetch::queue::PriorityFn<
                crate::map::tile::TileKey,
                crate::map::tile::fetch::TilePriority,
            >,
        ) {
        }
        fn attribution(&self) -> &str {
            ""
        }
        fn is_idle(&self) -> bool {
            true
        }
    }

    type TileTx =
        std::sync::mpsc::Sender<(crate::map::tile::TileKey, crate::map::tile::store::Weighed)>;

    /// An engine with no fetches: tiles come only through the returned sender.
    fn test_engine(wake_rx: cb::Receiver<()>) -> (Engine, TileTx) {
        use crate::map::render::pipeline::RenderPipeline;
        use crate::map::styler::{Schema, Styler};
        use crate::map::tile::MapStore;
        use crate::theme::ThemeId;

        let (tx, rx) = std::sync::mpsc::channel();
        let cache = MapStore::new(Box::new(NoLane), rx, 8, usize::MAX, None);
        let styler = Arc::new(Styler::new(ThemeId::Dark, Schema::OpenMapTiles));
        let engine = Engine {
            pipeline: RenderPipeline::new(cache, styler, "en".into(), 20, 20),
            wake_rx,
            schema: Schema::OpenMapTiles,
            colors: Default::default(),
            attribution: None,
        };
        (engine, tx)
    }

    fn draw(id: u64, mode: DrawMode) -> EngineCommand {
        EngineCommand::Draw {
            id,
            time: 0.0,
            clock: None,
            mode,
            viewport: Viewport {
                aspect: 1.0,
                center: crate::geo::LonLat { lon: 0.0, lat: 0.0 },
                zoom: 3.0,
                width: 20,
                height: 20,
                heading: 0.0,
                view3d: None,
                hold: None,
            },
            overlays: Default::default(),
        }
    }

    #[test]
    fn a_waiting_draw_is_not_replaced_by_a_later_one() {
        let (mut engine, _tiles) = test_engine(cb::never());
        let wait = DrawMode::Wait { max_ms: 10 };
        let (tx, rx) = cb::unbounded();
        for (id, mode) in [(2, wait), (3, DrawMode::Hurry), (4, DrawMode::Hurry)] {
            tx.send(draw(id, mode)).unwrap();
        }
        let mut drawn = |first| {
            drain_commands(first, &rx, &mut engine)
                .unwrap()
                .0
                .map(|d| (d.id, d.mode))
        };
        assert_eq!(drawn(draw(1, DrawMode::Hurry)), Some((2, wait)));
        let next = rx.try_recv().unwrap();
        assert_eq!(
            drawn(next),
            Some((4, DrawMode::Hurry)),
            "hurried draws collapse"
        );
    }

    #[test]
    fn a_tile_waits_for_the_next_draw_while_draws_keep_coming() {
        // Long enough that a slow CI machine stays inside it.
        const TEST_HOLD: Duration = Duration::from_millis(500);
        let (wake_tx, wake_rx) = cb::unbounded();
        let (engine, tiles) = test_engine(wake_rx);
        let (command_tx, command_rx) = cb::unbounded();
        let (frame_tx, frames) = cb::unbounded();
        let looping = thread::spawn(move || {
            run_loop(
                command_rx,
                move |_, draw| frame_tx.send(draw).is_ok(),
                Arc::new(AtomicBool::new(false)),
                engine,
                TEST_HOLD,
            )
        });
        let tile_arrives = |x| {
            tiles
                .send((
                    crate::map::tile::TileKey::new(3, x, 0),
                    crate::map::tile::store::Weighed::default(),
                ))
                .unwrap();
            wake_tx.send(()).unwrap();
        };
        let next = || frames.recv_timeout(Duration::from_secs(5)).unwrap();

        let mut drawn = Vec::new();
        command_tx.send(draw(1, DrawMode::Hurry)).unwrap();
        drawn.push(next());
        for id in 2..=20 {
            tile_arrives(id as i32 % 8);
            command_tx.send(draw(id, DrawMode::Hurry)).unwrap();
            drawn.push(next());
        }
        thread::sleep(TEST_HOLD / 5);
        drawn.extend(frames.try_iter());
        assert_eq!(
            drawn,
            (1..=20).collect::<Vec<_>>(),
            "one frame a draw while moving"
        );

        tile_arrives(7);
        assert_eq!(next(), 20, "a tile after the last draw is drawn");
        thread::sleep(TEST_HOLD * 2);
        frames.try_iter().for_each(drop);

        tile_arrives(6);
        assert_eq!(next(), 20, "a tile long after the last draw is drawn");
        thread::sleep(TEST_HOLD / 5);
        assert_eq!(frames.try_iter().count(), 0, "and drawn once");

        command_tx.send(EngineCommand::Shutdown).unwrap();
        looping.join().unwrap();
    }
}
