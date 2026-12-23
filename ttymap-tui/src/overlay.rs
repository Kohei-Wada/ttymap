//! Per-frame overlay sink + redraw throttle.
//!
//! Lua plugins push polylines (and, over a 3D frame, points and
//! labels) into the sink during their `on_tick`
//! callbacks; the App copies the sink into the next
//! `EngineCommand::Draw`. A plugin that pushes overlays every tick would
//! otherwise trigger a full tile re-render at every paint, up to
//! ~60 Hz — wasted work since tile data does not change between
//! frames. Throttling to `ttymap.opt.runtime.overlay_redraw_ms`
//! (100 ms, 10 Hz, by default) cuts render-thread CPU while keeping
//! animation smooth enough. User-event-driven redraws
//! (pan, zoom, resize, theme change) bypass the throttle and go
//! through `App::request_map_redraw`, at once unless a plugin animates.
//!
//! When a plugin stops pushing overlays (e.g. user toggles
//! `terminator` off), the sink goes empty but the previously-
//! rendered MapFrame still has the lines baked in — the render
//! thread won't repaint until something invalidates the frame. The
//! throttle remembers what it last sent: an empty sink after a
//! non-empty send triggers one final "clearing" redraw so the stale
//! ghosts disappear (the [#259] symptom), and a sink equal to what
//! was sent (a plugin redrawing still markers) triggers nothing.
//! The sink holds one frame's pushes: [`OverlayThrottle::frame_sink`]
//! empties it before the plugins draw, and every redraw until then
//! sends them, whether the throttle or a camera move asked for it.

use std::time::{Duration, Instant};

use ttymap_engine::map::render::overlay::Overlays;

pub struct OverlayThrottle {
    sink: Overlays,
    /// What the last redraw sent to the engine.
    sent: Overlays,
    last_redraw: Instant,
    interval: Duration,
}

impl OverlayThrottle {
    pub fn new(interval: Duration) -> Self {
        Self {
            sink: Overlays::default(),
            sent: Overlays::default(),
            last_redraw: Instant::now(),
            interval,
        }
    }

    /// The per-frame overlay sink, emptied for a new frame. `ui::compose`
    /// passes it through to the per-frame `MapApi` so plugin `on_tick`
    /// callbacks can push.
    pub fn frame_sink(&mut self) -> &mut Overlays {
        self.sink = Overlays::default();
        &mut self.sink
    }

    /// The sink's overlays to send to the engine, remembered as the
    /// last sent. The sink keeps them until the next frame, so every
    /// redraw before then draws them.
    pub fn mark_sent(&mut self) -> Overlays {
        self.sent.clone_from(&self.sink);
        self.sink.clone()
    }

    /// Returns `true` when the sink differs from what was last sent,
    /// or `objects_changed` (the kept 3D objects have unsent changes),
    /// and either:
    ///   * the throttle interval has elapsed since the last
    ///     overlay-driven redraw — the normal animation path; OR
    ///   * the sink is empty and differs — the one-shot "clearing"
    ///     redraw that wipes stale ghosts left by a plugin that
    ///     stopped pushing.
    ///
    /// With `animating`, any difference redraws at once: a plugin
    /// asked for frames at the paint rate.
    pub fn should_redraw(&mut self, objects_changed: bool, animating: bool) -> bool {
        let changed = self.sink != self.sent;
        if !changed && !objects_changed {
            return false;
        }
        if animating || (changed && self.sink.is_empty()) {
            return true;
        }
        let now = Instant::now();
        if now.duration_since(self.last_redraw) >= self.interval {
            self.last_redraw = now;
            return true;
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ttymap_engine::map::render::overlay::UserPolyline;
    use ttymap_engine::theme::Indexed;

    fn poly() -> UserPolyline {
        poly_colored(0)
    }

    fn poly_colored(color: u8) -> UserPolyline {
        UserPolyline {
            coords: vec![],
            color: Indexed(color),
            alts: vec![],
            halo: true,
        }
    }

    #[test]
    fn empty_sink_no_history_returns_false() {
        let mut throttle = OverlayThrottle::new(Duration::ZERO);
        assert!(!throttle.should_redraw(false, false));
    }

    #[test]
    fn non_empty_sink_with_zero_interval_redraws() {
        let mut throttle = OverlayThrottle::new(Duration::ZERO);
        throttle.frame_sink().lines.push(poly());
        assert!(throttle.should_redraw(false, false));
    }

    #[test]
    fn animating_redraws_a_change_inside_the_interval() {
        let mut throttle = OverlayThrottle::new(Duration::from_secs(3600));
        throttle.frame_sink().lines.push(poly_colored(1));
        assert!(!throttle.should_redraw(false, false), "throttled");
        assert!(throttle.should_redraw(false, true));
        throttle.mark_sent();
        throttle.frame_sink().lines.push(poly_colored(1));
        assert!(
            !throttle.should_redraw(false, true),
            "nothing changed, nothing to redraw"
        );
    }

    #[test]
    fn empty_sink_after_non_empty_fires_one_clearing_redraw() {
        // Reproduces #259: a plugin pushes an overlay, then stops.
        // The empty tick immediately after must trigger a redraw so
        // the render thread clears the stale overlay layer.
        let mut throttle = OverlayThrottle::new(Duration::ZERO);
        throttle.frame_sink().lines.push(poly());
        assert!(
            throttle.should_redraw(false, false),
            "non-empty + interval elapsed"
        );
        throttle.mark_sent();

        // Empty sink (plugin stopped pushing) — still need one
        // redraw to clear what we just sent.
        throttle.frame_sink();
        assert!(
            throttle.should_redraw(false, false),
            "first empty tick after overlays"
        );
        throttle.mark_sent();

        // Subsequent empty ticks must NOT keep firing — that's a
        // wasteful idle-redraw loop.
        for _ in 0..2 {
            throttle.frame_sink();
            assert!(
                !throttle.should_redraw(false, false),
                "later empty ticks must not redraw"
            );
        }
    }

    #[test]
    fn overlays_already_sent_do_not_redraw() {
        let mut throttle = OverlayThrottle::new(Duration::ZERO);
        throttle.frame_sink().lines.push(poly());
        assert!(throttle.should_redraw(false, false));
        throttle.mark_sent();
        for _ in 0..3 {
            throttle.frame_sink().lines.push(poly());
            assert!(
                !throttle.should_redraw(false, false),
                "the frame already shows them"
            );
        }
        throttle.frame_sink().lines.push(poly_colored(1));
        assert!(throttle.should_redraw(false, false), "a change redraws");
    }

    #[test]
    fn changed_objects_redraw_at_the_throttle_rate() {
        let mut throttle = OverlayThrottle::new(Duration::ZERO);
        throttle.frame_sink();
        assert!(!throttle.should_redraw(false, false));
        assert!(throttle.should_redraw(true, false), "objects changed");
        throttle.interval = Duration::from_secs(60);
        assert!(!throttle.should_redraw(true, false), "within the interval");
    }

    #[test]
    fn interval_throttles_back_to_back_pushes() {
        // Zero interval lets the first push fire, then we extend
        // the throttle so the second push has to wait. Models the
        // steady-state animation case.
        let mut throttle = OverlayThrottle::new(Duration::ZERO);
        throttle.frame_sink().lines.push(poly());
        assert!(
            throttle.should_redraw(false, false),
            "first push always wins"
        );
        throttle.mark_sent();

        // Pretend we just installed a long interval.
        throttle.interval = Duration::from_secs(60);

        throttle.frame_sink().lines.push(poly_colored(1));
        assert!(
            !throttle.should_redraw(false, false),
            "second push within interval"
        );
    }
}
