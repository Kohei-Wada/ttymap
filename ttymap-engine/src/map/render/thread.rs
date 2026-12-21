//! Render thread — runs an [`Engine`] on a background thread.
//! Does not know about tiles, caching, or drawing internals.
//!
//! The loop is **purely event-driven** since #62: it parks on a
//! `crossbeam_channel::select!` over (command channel, decoder wake
//! channel) and never times out. Tile arrivals push-notify the
//! render thread directly, so the previous 50 ms upper-bound on
//! arrival-to-frame latency is gone.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::Duration;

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
                || run_loop(command_rx, frame_sink, should_quit_clone, engine),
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
) {
    let wake_rx = engine.wake_rx.clone();
    let mut last_viewport: Option<Viewport> = None;
    let mut last_draw = 0;
    let mut last_time = 0.0;
    // Redraws without a new `Draw` (tile arrival, theme change) keep
    // the plugin overlays, so marks don't blink while tiles stream in.
    let mut last_overlays = crate::map::render::overlay::Overlays::default();
    info!("render thread started");

    loop {
        if should_quit.load(Ordering::Relaxed) {
            break;
        }

        // Park until something happens. Either a command (Draw / Resize
        // / SetTheme / Shutdown) arrives on `command_rx`, or the
        // decoder pings `wake_rx` because at least one tile is now
        // in the cache.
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
                    Some(Draw { id, time, mode, viewport, overlays }) => {
                        last_draw = id;
                        last_time = time;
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
                        if again
                            && let Some(ref vp) = last_viewport
                            && !send_frame(&mut frame_sink, engine.pipeline.render(vp, &last_overlays, last_time), last_draw)
                        {
                            return;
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
                    && !send_frame(&mut frame_sink, engine.pipeline.render(viewport, &last_overlays, last_time), last_draw)
                {
                    return;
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

    #[test]
    fn a_waiting_draw_is_not_replaced_by_a_later_one() {
        use crate::map::render::pipeline::RenderPipeline;
        use crate::map::styler::{Schema, Styler};
        use crate::map::tile::TileCache;
        use crate::map::tile::fetch::queue::PriorityFn;
        use crate::map::tile::fetch::{TileFetchLane, TilePriority};
        use crate::theme::ThemeId;

        struct NoLane;
        impl TileFetchLane for NoLane {
            fn enqueue(&self, _: &crate::map::tile::TileKey, _: TilePriority) {}
            fn update_view(&self, _: &dyn PriorityFn<crate::map::tile::TileKey, TilePriority>) {}
            fn attribution(&self) -> &str {
                ""
            }
            fn is_idle(&self) -> bool {
                true
            }
        }
        let (_tx, rx) = std::sync::mpsc::channel();
        let cache = TileCache::new(Box::new(NoLane), rx, 8, usize::MAX, None);
        let styler = Arc::new(Styler::new(ThemeId::Dark, Schema::OpenMapTiles));
        let mut engine = Engine {
            pipeline: RenderPipeline::new(cache, styler, "en".into(), 20, 20),
            wake_rx: cb::never(),
            schema: Schema::OpenMapTiles,
            colors: Default::default(),
            attribution: None,
        };
        let draw = |id, mode| EngineCommand::Draw {
            id,
            time: 0.0,
            mode,
            viewport: Viewport {
                aspect: 1.0,
                center: crate::geo::LonLat { lon: 0.0, lat: 0.0 },
                zoom: 3.0,
                width: 20,
                height: 20,
                heading: 0.0,
                view3d: None,
            },
            overlays: Default::default(),
        };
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
}
