//! Background thread that emits [`AppEvent::Wake`] on the unified
//! event queue at a fixed cadence.
//!
//! Replaces the old `event_rx.recv_timeout(poll_timeout)` pattern in
//! the main loop: the loop now blocks on `recv()`, and this timer
//! keeps it unblocked at the same rate the timeout used to drive.
//! Per-frame work (animation `on_tick` callbacks, overlay redraw
//! rate-check) therefore still ticks predictably even with no input,
//! render, or Lua intent activity.
//!
//! Lifecycle mirrors [`ttymap_engine::map::render::thread::RenderHandle`] and
//! [`crate::input::thread::InputHandle`]: a shared `should_quit` flag
//! is checked between each sleep + send; on `Drop` (or explicit
//! [`Self::shutdown`]) the flag flips and the thread exits within
//! one tick interval.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use super::AppEvent;

/// Owns the frame-timer thread and its shutdown flag.
pub struct FrameTimer {
    should_quit: Arc<AtomicBool>,
    thread: Option<thread::JoinHandle<()>>,
}

impl FrameTimer {
    /// Spawn the timer.
    ///
    /// `event_tx` is a clone of the App-level [`AppEvent`] sender;
    /// each tick arrives wrapped as [`AppEvent::Wake`]. `interval`
    /// is the cadence — typically the same `poll_timeout_ms` value
    /// the prior `recv_timeout` block used (default 50 ms = 20 Hz),
    /// keeping animation behaviour and idle CPU equivalent.
    pub fn spawn(event_tx: mpsc::Sender<AppEvent>, interval: Duration) -> Self {
        let should_quit = Arc::new(AtomicBool::new(false));
        let should_quit_clone = should_quit.clone();
        let thread = thread::spawn(move || run_loop(event_tx, interval, should_quit_clone));
        Self {
            should_quit,
            thread: Some(thread),
        }
    }

    /// Signal the thread to stop and join it. Idempotent: a second
    /// call (e.g. via Drop after explicit shutdown) is a no-op.
    pub fn shutdown(&mut self) {
        self.should_quit.store(true, Ordering::Relaxed);
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for FrameTimer {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn run_loop(event_tx: mpsc::Sender<AppEvent>, interval: Duration, should_quit: Arc<AtomicBool>) {
    while !should_quit.load(Ordering::Relaxed) {
        thread::sleep(interval);
        if should_quit.load(Ordering::Relaxed) {
            break;
        }
        if event_tx.send(AppEvent::Wake).is_err() {
            // App has dropped the receiver — teardown.
            return;
        }
    }
}

/// Decides when the main loop may paint (and so fire the Lua `tick`).
///
/// Without a cap the loop paints once per event, and every
/// `FrameReady` is an event: a plugin that moves the camera from
/// `on_tick` (tps's chase camera) closes the loop tick → Draw → FrameReady →
/// tick and runs it as fast as the engine renders (#343). So paints
/// are spaced by `min_interval`, and while a requested map frame is
/// on its way the paint waits for it (up to `max_frame_wait`) rather
/// than spending the budget on the stale frame.
///
/// An engine at the far end of a line takes a round trip to answer, so
/// [`Self::ahead`] paints without waiting and lets Draws run ahead of
/// their frames instead, up to a limit, so they cannot pile up on a
/// line or an engine slower than the paints.
pub struct PaintPacer {
    min_interval: Duration,
    max_frame_wait: Duration,
    /// Most Draws that may be owed a frame at once; `None` for no limit.
    max_ahead: Option<u64>,
    /// Id of the latest Draw a frame has answered.
    answered: u64,
    last_paint: Option<Instant>,
    awaiting_frame_since: Option<Instant>,
    /// Id of the Draw that started the hold; only its frame (or a later
    /// one) ends it, so a frame still on its way from an earlier Draw
    /// does not.
    awaited: u64,
    requested: u64,
}

impl PaintPacer {
    pub fn new(min_interval: Duration, max_frame_wait: Duration) -> Self {
        Self {
            min_interval,
            max_frame_wait,
            max_ahead: None,
            answered: 0,
            last_paint: None,
            awaiting_frame_since: None,
            awaited: 0,
            requested: 0,
        }
    }

    /// For a far engine: never hold the paint for a frame, and owe at
    /// most `max_ahead` Draws a frame.
    pub fn ahead(min_interval: Duration, max_ahead: u64) -> Self {
        Self {
            max_ahead: Some(max_ahead),
            ..Self::new(min_interval, Duration::ZERO)
        }
    }

    /// Whether another Draw may go out now.
    pub fn may_draw(&self) -> bool {
        self.max_ahead
            .is_none_or(|max| self.requested - self.answered < max)
    }

    /// A new engine owes nothing for the Draws the old one was sent.
    pub fn engine_restarted(&mut self) {
        self.answered = self.requested;
        self.awaiting_frame_since = None;
    }

    /// Time left until the next paint is allowed, or `None` if it may
    /// run now.
    pub fn wait(&self, now: Instant) -> Option<Duration> {
        let interval = self.last_paint.map(|t| t + self.min_interval);
        let frame = self.awaiting_frame_since.map(|t| t + self.max_frame_wait);
        interval
            .max(frame)?
            .checked_duration_since(now)
            .filter(|d| !d.is_zero())
    }

    pub fn painted(&mut self, at: Instant) {
        self.last_paint = Some(at);
    }

    /// A map Draw is going out; returns its id. Keeps the oldest
    /// outstanding request so a stream of requests can't postpone the
    /// paint indefinitely.
    pub fn frame_requested(&mut self, at: Instant) -> u64 {
        let stale = self
            .awaiting_frame_since
            .is_some_and(|t| at.duration_since(t) >= self.max_frame_wait);
        self.requested += 1;
        if self.awaiting_frame_since.is_none() || stale {
            self.awaiting_frame_since = Some(at);
            self.awaited = self.requested;
        }
        self.requested
    }

    /// A frame came, drawn for the Draw with id `answers` or later.
    pub fn frame_arrived(&mut self, answers: u64) {
        self.answered = self.answered.max(answers);
        if answers >= self.awaited {
            self.awaiting_frame_since = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIN: Duration = Duration::from_millis(16);
    const MAX_WAIT: Duration = Duration::from_millis(50);

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    #[test]
    fn first_paint_is_not_delayed() {
        let pacer = PaintPacer::new(MIN, MAX_WAIT);
        assert_eq!(pacer.wait(Instant::now()), None);
    }

    #[test]
    fn paint_right_after_a_paint_waits_out_the_interval() {
        let t0 = Instant::now();
        let mut pacer = PaintPacer::new(MIN, MAX_WAIT);
        pacer.painted(t0);
        assert_eq!(pacer.wait(t0), Some(MIN));
        assert_eq!(pacer.wait(t0 + ms(10)), Some(ms(6)));
        assert_eq!(pacer.wait(t0 + MIN), None);
    }

    #[test]
    fn requested_frame_holds_the_paint_until_it_arrives() {
        let t0 = Instant::now();
        let mut pacer = PaintPacer::new(MIN, MAX_WAIT);
        pacer.painted(t0);
        let id = pacer.frame_requested(t0 + ms(100));
        assert_eq!(pacer.wait(t0 + ms(104)), Some(ms(46)));
        pacer.frame_arrived(id);
        assert_eq!(pacer.wait(t0 + ms(104)), None);
    }

    #[test]
    fn a_frame_for_an_earlier_request_does_not_end_the_hold() {
        let t0 = Instant::now();
        let mut pacer = PaintPacer::new(MIN, MAX_WAIT);
        let first = pacer.frame_requested(t0);
        pacer.frame_arrived(first);
        let second = pacer.frame_requested(t0 + ms(20));
        pacer.frame_arrived(first);
        assert_eq!(pacer.wait(t0 + ms(24)), Some(ms(46)));
        pacer.frame_arrived(second);
        assert_eq!(pacer.wait(t0 + ms(24)), None);
    }

    #[test]
    fn requests_during_a_hold_do_not_move_what_it_waits_for() {
        let t0 = Instant::now();
        let mut pacer = PaintPacer::new(MIN, MAX_WAIT);
        let first = pacer.frame_requested(t0);
        pacer.frame_requested(t0 + ms(5));
        pacer.frame_arrived(first);
        assert_eq!(pacer.wait(t0 + ms(8)), None);
    }

    #[test]
    fn missing_frame_stops_holding_after_max_wait() {
        let t0 = Instant::now();
        let mut pacer = PaintPacer::new(MIN, MAX_WAIT);
        pacer.frame_requested(t0);
        assert_eq!(pacer.wait(t0 + MAX_WAIT), None);
    }

    #[test]
    fn repeated_requests_do_not_extend_the_hold() {
        let t0 = Instant::now();
        let mut pacer = PaintPacer::new(MIN, MAX_WAIT);
        pacer.frame_requested(t0);
        pacer.frame_requested(t0 + ms(30));
        assert_eq!(pacer.wait(t0 + ms(30)), Some(ms(20)));
    }

    #[test]
    fn a_local_pacer_never_holds_a_draw() {
        let mut pacer = PaintPacer::new(MIN, MAX_WAIT);
        for _ in 0..100 {
            pacer.frame_requested(Instant::now());
        }
        assert!(pacer.may_draw());
    }

    #[test]
    fn a_remote_pacer_paints_without_waiting_for_the_frame() {
        let t0 = Instant::now();
        let mut pacer = PaintPacer::ahead(MIN, 3);
        pacer.painted(t0);
        pacer.frame_requested(t0);
        assert_eq!(pacer.wait(t0 + ms(10)), Some(ms(6)));
        assert_eq!(pacer.wait(t0 + MIN), None);
    }

    #[test]
    fn a_remote_pacer_holds_draws_past_its_limit_until_a_frame_comes() {
        let t0 = Instant::now();
        let mut pacer = PaintPacer::ahead(MIN, 3);
        let first = pacer.frame_requested(t0);
        pacer.frame_requested(t0);
        assert!(pacer.may_draw());
        let third = pacer.frame_requested(t0);
        assert!(!pacer.may_draw());
        pacer.frame_arrived(first);
        assert!(pacer.may_draw());
        pacer.frame_requested(t0);
        assert!(!pacer.may_draw());
        pacer.frame_arrived(third);
        assert!(pacer.may_draw(), "a frame answers the draws before it too");
    }

    #[test]
    fn a_new_engine_owes_no_frames() {
        let t0 = Instant::now();
        let mut pacer = PaintPacer::ahead(MIN, 2);
        pacer.frame_requested(t0);
        pacer.frame_requested(t0);
        assert!(!pacer.may_draw());
        pacer.engine_restarted();
        assert!(pacer.may_draw());
    }

    #[test]
    fn request_after_an_unanswered_one_starts_a_new_hold() {
        let t0 = Instant::now();
        let mut pacer = PaintPacer::new(MIN, MAX_WAIT);
        pacer.frame_requested(t0);
        pacer.frame_requested(t0 + ms(200));
        assert_eq!(pacer.wait(t0 + ms(210)), Some(ms(40)));
    }
}
