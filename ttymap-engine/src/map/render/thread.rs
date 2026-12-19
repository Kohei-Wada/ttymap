//! Render thread — runs a RenderPipeline on a background thread.
//! Does not know about tiles, caching, or drawing internals.
//!
//! The loop is **purely event-driven** since #62: it parks on a
//! `crossbeam_channel::select!` over (task channel, decoder wake
//! channel) and never times out. Tile arrivals push-notify the
//! render thread directly, so the previous 50 ms upper-bound on
//! arrival-to-frame latency is gone.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;

use crossbeam_channel as cb;

use log::{error, info, trace};

use super::frame::MapFrame;
use super::objects::ObjectOp;
use super::pipeline::{DrawMode, RenderPipeline};
use crate::map::Viewport;
use crate::map::styler::Styler;

pub enum RenderTask {
    /// Draw `viewport` for `time`, unix seconds.
    Draw {
        /// Handed back with the frame drawn for it.
        id: u64,
        time: f64,
        mode: DrawMode,
        viewport: Viewport,
        overlays: crate::map::render::overlay::Overlays,
    },
    /// Change the kept objects; the next `Draw` shows it.
    Object(ObjectOp),
    Resize {
        width: usize,
        height: usize,
    },
    SetStyler(Arc<Styler>),
    /// Toggle tile text labels on / off. The render thread flips
    /// the renderer's flag in order with other tasks, so a
    /// `SetLabelsVisible` issued *between* two Draws will only
    /// affect the second.
    SetLabelsVisible(bool),
    /// The time the 3D view's sky is drawn for, from the next Draw on.
    SetSky(crate::config::Sky),
    /// Show / hide one MVT source layer. Same ordering rules as
    /// `SetLabelsVisible`: a `SetLayerVisible` issued between two
    /// Draws only affects the second. Per-call (not per-set) so
    /// multiple layer toggles compose naturally through the
    /// drain pass.
    SetLayerVisible {
        layer: String,
        visible: bool,
    },
    Shutdown,
}

/// Cheap-to-clone client for issuing commands at the render thread.
/// Holds just the [`RenderTask`] sender — no thread or shutdown
/// state — so the App layer can hold a `RenderClient` without
/// owning the thread's lifecycle. The lifecycle owner is
/// [`RenderHandle`] (typically held by `main`).
#[derive(Clone)]
pub struct RenderClient {
    task_tx: cb::Sender<RenderTask>,
}

impl RenderClient {
    fn send(&self, task: RenderTask, label: &'static str) {
        if self.task_tx.send(task).is_err() {
            log::warn!("render thread channel closed on {}", label);
        }
    }

    pub fn request_draw(
        &self,
        id: u64,
        time: f64,
        mode: DrawMode,
        viewport: Viewport,
        overlays: crate::map::render::overlay::Overlays,
    ) {
        self.send(
            RenderTask::Draw {
                id,
                time,
                mode,
                viewport,
                overlays,
            },
            "draw",
        );
    }

    /// Change the kept objects. Caller must follow up with a
    /// `request_draw` to see the change.
    pub fn apply_object(&self, op: ObjectOp) {
        self.send(RenderTask::Object(op), "object");
    }

    pub fn request_resize(&self, width: usize, height: usize) {
        self.send(RenderTask::Resize { width, height }, "resize");
    }

    /// Hand a fresh `Styler` to the render thread. Processed in order
    /// with `Draw` / `Resize`, so an in-flight frame at the old theme
    /// never collides with one at the new theme.
    pub fn set_styler(&self, styler: Arc<Styler>) {
        self.send(RenderTask::SetStyler(styler), "set_styler");
    }

    /// Toggle tile text labels on the render thread. Caller must
    /// follow up with a `request_draw` to see the change — this
    /// command alone only flips the flag.
    pub fn set_labels_visible(&self, visible: bool) {
        self.send(RenderTask::SetLabelsVisible(visible), "set_labels_visible");
    }

    /// Set the time the 3D view's sky is drawn for. Caller must follow
    /// up with a `request_draw` to see the change.
    pub fn set_sky(&self, sky: crate::config::Sky) {
        self.send(RenderTask::SetSky(sky), "set_sky");
    }

    /// Show / hide one MVT source layer on the render thread.
    /// Caller must follow up with a `request_draw` to see the
    /// change — this command alone only updates the hidden set.
    pub fn set_layer_visible(&self, layer: &str, visible: bool) {
        self.send(
            RenderTask::SetLayerVisible {
                layer: layer.to_string(),
                visible,
            },
            "set_layer_visible",
        );
    }
}

/// Lifecycle handle for the render thread: owns the `JoinHandle`
/// and the shutdown flag. The command sender lives on a peer
/// [`RenderClient`] which the App layer holds. `Drop` joins the
/// thread, so dropping the handle is the canonical shutdown.
pub struct RenderHandle {
    client: RenderClient,
    should_quit: Arc<AtomicBool>,
    thread: Option<thread::JoinHandle<()>>,
}

impl RenderHandle {
    /// Spawn the render thread.
    ///
    /// `wake_rx` is the push-notify channel from the decoder thread:
    /// each ping says "at least one tile arrived in the cache, drain
    /// it on the next render cycle". It replaces the polling timeout
    /// that used to bound tile-arrival → frame latency to 50 ms.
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
        pipeline: RenderPipeline,
        wake_rx: cb::Receiver<()>,
        frame_sink: impl FnMut(MapFrame, u64) -> bool + Send + 'static,
        on_panic: impl FnOnce(String) + Send + 'static,
    ) -> Self {
        let (task_tx, task_rx) = cb::unbounded();
        let should_quit = Arc::new(AtomicBool::new(false));
        let should_quit_clone = should_quit.clone();

        let thread = thread::spawn(move || {
            report_panic(
                || run_loop(task_rx, wake_rx, frame_sink, should_quit_clone, pipeline),
                on_panic,
            );
        });

        RenderHandle {
            client: RenderClient { task_tx },
            should_quit,
            thread: Some(thread),
        }
    }

    /// Cheap-clone client for issuing render commands. Hand to the
    /// App so it can request redraws / resizes / theme changes
    /// without owning the thread.
    pub fn client(&self) -> RenderClient {
        self.client.clone()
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
        let _ = self.client.task_tx.send(RenderTask::Shutdown);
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

/// What a single `RenderTask` leaves for the run loop to act on.
/// Draw is deferred to the caller because the two callers treat it
/// differently: the drain path keeps only the latest, the idle path
/// renders immediately.
enum TaskOutcome {
    Continue,
    /// Nothing to draw until the next `Draw`.
    Kept,
    Draw(Box<LatestDraw>),
    Shutdown,
}

fn apply_task(task: RenderTask, pipeline: &mut RenderPipeline) -> TaskOutcome {
    match task {
        RenderTask::Draw {
            id,
            time,
            mode,
            viewport,
            overlays,
        } => TaskOutcome::Draw(Box::new(LatestDraw {
            id,
            time,
            mode,
            viewport,
            overlays,
        })),
        // Applied in order, so a draw dropped for a later one still
        // leaves its changes; shown by the `Draw` that follows.
        RenderTask::Object(op) => {
            pipeline.apply_object(op);
            TaskOutcome::Kept
        }
        RenderTask::Resize { width, height } => {
            pipeline.resize(width, height);
            TaskOutcome::Continue
        }
        RenderTask::SetStyler(styler) => {
            pipeline.set_styler(styler);
            TaskOutcome::Continue
        }
        RenderTask::SetLabelsVisible(visible) => {
            pipeline.set_labels_visible(visible);
            TaskOutcome::Continue
        }
        RenderTask::SetSky(sky) => {
            pipeline.set_sky_time(sky);
            TaskOutcome::Continue
        }
        RenderTask::SetLayerVisible { layer, visible } => {
            pipeline.set_layer_visible(&layer, visible);
            TaskOutcome::Continue
        }
        RenderTask::Shutdown => TaskOutcome::Shutdown,
    }
}

/// Apply `first` followed by anything else already buffered on
/// `task_rx`. Returns the latest `Draw` (older ones are stale) and
/// whether a task other than an object change wants the last view drawn
/// again, or `Err(())` if a `Shutdown` was seen. A waiting `Draw` is
/// always drawn: the tasks after it stay queued.
fn drain_tasks(
    first: RenderTask,
    task_rx: &cb::Receiver<RenderTask>,
    pipeline: &mut RenderPipeline,
) -> Result<(Option<LatestDraw>, bool), ()> {
    let mut latest_draw = None;
    let mut again = false;
    for task in std::iter::once(first).chain(task_rx.try_iter()) {
        match apply_task(task, pipeline) {
            TaskOutcome::Draw(draw) => {
                let wait = draw.mode != DrawMode::Hurry;
                latest_draw = Some(*draw);
                if wait {
                    break;
                }
            }
            TaskOutcome::Continue => again = true,
            TaskOutcome::Kept => {}
            TaskOutcome::Shutdown => return Err(()),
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

struct LatestDraw {
    id: u64,
    time: f64,
    mode: DrawMode,
    viewport: Viewport,
    overlays: crate::map::render::overlay::Overlays,
}

fn run_loop(
    task_rx: cb::Receiver<RenderTask>,
    wake_rx: cb::Receiver<()>,
    mut frame_sink: impl FnMut(MapFrame, u64) -> bool,
    should_quit: Arc<AtomicBool>,
    mut pipeline: RenderPipeline,
) {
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

        // Park until something happens. Either a task (Draw / Resize
        // / SetStyler / Shutdown) arrives on `task_rx`, or the
        // decoder pings `wake_rx` because at least one tile is now
        // in the cache.
        cb::select! {
            recv(task_rx) -> task => {
                // The select! arm pops one message; `drain_tasks`
                // walks `once(first).chain(rx.try_iter())` so the
                // first message and anything else already queued
                // collapse through the same path. Redundant draws
                // collapse to the latest viewport; side-effecting
                // tasks (Resize / SetStyler) apply in order.
                let first = match task {
                    Ok(t) => t,
                    Err(_) => break, // all senders dropped
                };
                let (latest_draw, again) = match drain_tasks(first, &task_rx, &mut pipeline) {
                    Err(()) => break,
                    Ok(d) => d,
                };
                match latest_draw {
                    Some(LatestDraw { id, time, mode, viewport, overlays }) => {
                        last_draw = id;
                        last_time = time;
                        trace!("render: drawing (zoom={:.1}, overlays={})", viewport.zoom, overlays.lines.len() + overlays.marks.len());
                        let frame = match mode {
                            DrawMode::Hurry => pipeline.render(&viewport, &overlays, time),
                            DrawMode::Wait { max_ms } => {
                                let max = std::time::Duration::from_millis(max_ms.into());
                                let wait = |d| {
                                    let _ = wake_rx.recv_timeout(d);
                                };
                                pipeline.render_waiting(&viewport, &overlays, time, max, wait).0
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
                        pipeline.prefetch(&viewport);
                    }
                    None => {
                        // Side-effecting task with no new viewport —
                        // re-render the previous one if we have one
                        // (e.g. theme change should refresh the
                        // visible frame).
                        if again
                            && let Some(ref vp) = last_viewport
                            && !send_frame(&mut frame_sink, pipeline.render(vp, &last_overlays, last_time), last_draw)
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
                    && pipeline.poll_tiles()
                    && !send_frame(&mut frame_sink, pipeline.render(viewport, &last_overlays, last_time), last_draw)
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

        let (task_tx, task_rx) = cb::unbounded::<RenderTask>();
        let should_quit = Arc::new(AtomicBool::new(false));
        let should_quit_clone = Arc::clone(&should_quit);

        let thread = thread::spawn(move || {
            // Wait for the shutdown signal …
            loop {
                if should_quit_clone.load(Ordering::Relaxed) {
                    break;
                }
                match task_rx.recv_timeout(std::time::Duration::from_millis(20)) {
                    Ok(RenderTask::Shutdown) => break,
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
            client: RenderClient { task_tx },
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
        let mut pipeline = RenderPipeline::new(cache, styler, "en".into(), 20, 20);
        let draw = |id, mode| RenderTask::Draw {
            id,
            time: 0.0,
            mode,
            viewport: Viewport {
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
            drain_tasks(first, &rx, &mut pipeline)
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
