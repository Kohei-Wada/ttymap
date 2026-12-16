//! [`Window`] — capability-constrained handle passed to components.
//!
//! Components receive a `&mut Window` on every hook (`handle_key`
//! and `poll`). They express intent by calling methods on it:
//!
//! ```ignore
//! fn handle_key(&mut self, ev: KeyEvent, win: &mut Window) {
//!     if ev.code == KeyCode::Esc {
//!         win.close();
//!     } else if enter_with_selection {
//!         win.emit(UserCommand::Map(MapAction::Jump(loc)));
//!         win.close();
//!     } else if ev.code == KeyCode::Char('/') {
//!         win.close();
//!         win.open(Box::new(SearchComponent::new()));
//!     }
//! }
//! ```
//!
//! Stack-mutation methods (`close`, `open`, `ignore`) queue into
//! [`WindowOps`]; the compositor drains the queue after the hook
//! returns and applies them in a deterministic order (`close` →
//! `opens`). `emit` is *not* queued — it routes the [`UserCommand`]
//! straight onto the App-level [`AppEvent`] channel, so every
//! intent (whether produced by the keymap, a Lua palette callback,
//! or a panel hook) flows through the same bus the render thread,
//! input thread, and Lua plugins push into. There's no longer a
//! second "synchronous return" path back to `App::dispatch`.
//!
//! # Why a handle instead of a return value
//!
//! Returning an `EventResult` enum with one variant per op
//! combination (`Close`, `Push`, `CloseAndPush`, …) does not scale
//! — every new compound op needs a new variant. The handle queues
//! primitive ops so compounds are expressed by composition. Plugin
//! still cannot hold `&mut Compositor` or mutate the stack directly;
//! the compositor is the sole applier of the queue, so invariants
//! (focus, dedup, clamp) remain framework-enforced.

use ratatui::Frame;
use ratatui::buffer::Buffer;
use ratatui::layout::{Margin, Rect};
use ratatui::style::{Color, Style};
use ratatui::widgets::{Clear, Scrollbar, ScrollbarOrientation, ScrollbarState, Widget};
use ttymap_engine::theme::Color as PaletteColor;

use unicode_width::UnicodeWidthStr;

use crate::compositor::op::Op;
use crate::compositor::{CardId, Component, Context};
use crate::theme::StyleKind;
use crate::theme::UiTheme;
use ttymap_shared::UserCommand;

/// Queue of [`Op`]s a [`Component`] hook recorded through [`Window`].
/// Drained and applied by the compositor after the hook returns —
/// stack mutations (`close` / `open`) hit the compositor's own
/// methods, intent emissions (`emit`) flow onto the App's
/// [`AppEvent`] bus.
///
/// Single Op-typed queue replaces the prior split (close: bool +
/// opens: Vec + did_emit: bool + direct event_tx send for emit).
/// All four behaviours land as separate variants in `ops`, preserving
/// the order the component called them.
#[derive(Default)]
pub(crate) struct WindowOps {
    /// Stack mutations + intent emissions the hook recorded, in
    /// call order. Drained by [`Compositor`](super::Compositor)
    /// after the hook returns:
    /// - [`Op::Close`] → `Compositor::close_by_id`
    /// - [`Op::Push`] → `Compositor::push_with_id`
    /// - [`Op::Command`] → relayed to the App's `AppEvent` channel
    pub ops: Vec<Op>,
    /// `true` if the hook called [`Window::ignore`]. Meaningful only
    /// when no [`Op`] was queued — in that case the compositor
    /// re-delivers the event to the base layer (unless the handler
    /// already was the base). Ignored otherwise.
    pub ignored: bool,
}

impl WindowOps {
    /// `true` iff the hook made no state-changing call. When the
    /// hook's only effect was `ignore()`, this is also true (ignore
    /// itself is a signal, not an op).
    pub(crate) fn is_ignorable_noop(&self) -> bool {
        self.ops.is_empty()
    }

    /// Test helper: did the hook queue any [`Op::Close`]?
    #[cfg(test)]
    pub(crate) fn closed(&self) -> bool {
        self.ops.iter().any(|op| matches!(op, Op::Close(_)))
    }

    /// Test helper: did the hook queue any [`Op::Push`]?
    #[cfg(test)]
    pub(crate) fn pushed(&self) -> bool {
        self.ops.iter().any(|op| matches!(op, Op::Push { .. }))
    }

    /// Test helper: every [`UserCommand`] the hook queued via
    /// [`Window::emit`], in call order.
    #[cfg(test)]
    pub(crate) fn intents(&self) -> Vec<UserCommand> {
        self.ops
            .iter()
            .filter_map(|op| match op {
                Op::Command(intent) => Some(intent.clone()),
                _ => None,
            })
            .collect()
    }
}

/// Handle components receive on every hook. Constrained by design:
/// no `&mut Compositor` is reachable through it, so components
/// cannot break focus / stack invariants even if buggy.
///
/// Read-only accessors (`ctx`) give the component what it needs for
/// decision-making without granting any capability. `emit` routes
/// onto the App-level [`AppEvent`] bus the compositor was given;
/// the component never sees the bus directly, so signature
/// stability survives changes to the channel topology.
pub struct Window<'a> {
    ops: &'a mut WindowOps,
    ctx: &'a Context,
    /// Stable id of the component this `Window` was created for.
    /// `close()` enqueues `Op::Close(my_id)`; the compositor pops
    /// the matching entry by id rather than by stack index, so
    /// hooks remain valid even when ops queued before `close`
    /// reorder the stack.
    my_id: CardId,
}

impl<'a> Window<'a> {
    pub(crate) fn new(ops: &'a mut WindowOps, ctx: &'a Context, my_id: CardId) -> Self {
        Self { ops, ctx, my_id }
    }

    /// App-level snapshot passed for this hook (map center, theme id).
    pub fn ctx(&self) -> &Context {
        self.ctx
    }

    /// Pop the calling component from the stack after the hook
    /// returns. Idempotent — a second call queues a redundant
    /// `Op::Close(my_id)` that the compositor silently ignores
    /// once this component is already off the stack.
    pub fn close(&mut self) {
        self.ops.ops.push(Op::Close(self.my_id));
    }

    /// Push `c` on top of the stack after the hook returns. Always
    /// pushes a fresh entry — no identity dedup. A plugin that
    /// wants "open or focus existing" semantics implements that
    /// inside its own `handle_key` (return `close` when already
    /// open, push otherwise).
    pub fn open(&mut self, c: Box<dyn Component>) {
        self.ops.ops.push(Op::Push {
            id: CardId::next(),
            component: c,
        });
    }

    /// Queue `msg` as an [`Op::Command`]; the compositor relays it
    /// onto the App's unified [`AppEvent`] bus when it drains this
    /// `WindowOps`. The App's main loop picks it up in the same
    /// iteration's `try_recv` pass after this hook returns, so
    /// `emit + close` still dispatches the msg (against the
    /// post-pop state).
    pub fn emit(&mut self, msg: UserCommand) {
        self.ops.ops.push(Op::Command(msg));
    }

    /// Signal "this event isn't mine". With no other op queued,
    /// the compositor falls through to the base layer (if this
    /// component isn't already it). If combined with `close` /
    /// `open` / `emit`, the flag is silently dropped — the
    /// component clearly handled the event.
    pub fn ignore(&mut self) {
        self.ops.ignored = true;
    }
}

// ── RenderWindow: draw-time handle ─────────────────────────────────

/// Render-time companion to [`Window`]. Carries the ratatui
/// [`Frame`], the layout area the component may draw into, and —
/// internally, never exposed — the active [`UiTheme`].
///
/// **Components never see `UiTheme`.** They ask for semantic styles
/// via [`StyleKind`] (`Body` / `Muted` / `Accent` / `Highlight` /
/// `Selected` / `Link` / `MutedFg`), and [`RenderWindow::style`]
/// resolves them against the current theme. Adding a new
/// theme-driven field requires one variant + resolver branch, not a
/// signature change in every component.
pub struct RenderWindow<'a, 'b> {
    frame: &'a mut Frame<'b>,
    area: Rect,
    theme: &'a UiTheme,
    /// Whether the component being rendered into this window is
    /// the focused one. Drives the panel border colour: focused
    /// ⇒ `focus`, otherwise muted. Set by the compositor
    /// per-component, not by the component itself (a component
    /// doesn't know its focus state).
    focused: bool,
}

impl<'a, 'b> RenderWindow<'a, 'b> {
    pub(crate) fn new(frame: &'a mut Frame<'b>, area: Rect, theme: &'a UiTheme) -> Self {
        Self {
            frame,
            area,
            theme,
            focused: false,
        }
    }

    /// Mark this window as rendering the focused component.
    /// Builder-style so call sites read `RenderWindow::new(…)
    /// .focused(true)` at the compositor layer without needing a
    /// second constructor.
    pub(crate) fn focused(mut self, focused: bool) -> Self {
        self.focused = focused;
        self
    }

    /// The area this component is allowed to draw into (usually
    /// the map viewport minus the border).
    pub fn area(&self) -> Rect {
        self.area
    }

    /// Clear `rect` and draw a theme-styled bordered panel with
    /// `title` inside it. Returns the inner rect (content region
    /// inside the borders) for further widgets.
    pub fn panel(&mut self, rect: Rect, title: &str) -> Rect {
        let clamped = clamp(rect, self.area);
        cover(self.frame.buffer_mut(), clamped);
        let block = self.theme.panel(title, self.focused);
        let inner = block.inner(clamped);
        self.frame.render_widget(block, clamped);
        inner
    }

    /// The underlying ratatui [`Frame`], for rendering plain ratatui
    /// widgets (`Paragraph`, `Table`, `List`, …) directly. Callers
    /// draw into rects derived from [`Self::panel`] / [`Self::area`],
    /// which are already clamped to the component's area — the
    /// semantic helpers (`panel`, `scrollbar`, `style`) stay on
    /// `RenderWindow` because they encode theme / layout policy,
    /// but 1-line widget passthroughs don't earn a wrapper.
    pub fn frame(&mut self) -> &mut Frame<'b> {
        self.frame
    }

    /// Draw a vertical scrollbar on the right edge of `rect`. Pass
    /// the panel's *outer* rect — the rail is shrunk vertically by
    /// one row on each side internally so it spans the inner
    /// content area (matching `viewport_length`). The right border
    /// column of the panel is replaced by the rail, which is the
    /// idiomatic ratatui pattern.
    ///
    /// No-op when content fits (`content_length <= viewport_length`):
    /// no reason to draw an indicator that says "you've seen
    /// everything".
    pub fn scrollbar(
        &mut self,
        rect: Rect,
        content_length: u16,
        position: u16,
        viewport_length: u16,
    ) {
        if content_length == 0 || content_length <= viewport_length {
            return;
        }
        let clamped = clamp(rect, self.area);
        // Without this margin the rail height = outer (= inner+2)
        // but `viewport_length` is inner, so the thumb size and
        // position are computed against the wrong rail length.
        // Shrinking by 1 each side aligns rail = viewport.
        let rail = clamped.inner(Margin {
            vertical: 1,
            horizontal: 0,
        });
        if rail.height == 0 {
            return;
        }
        // ratatui's Scrollbar treats `position` as
        // [0, content_length - 1] where the *max* means "the last
        // item is at the *top* of the viewport". We use position
        // for top-of-viewport, max = content - viewport (showing
        // the last viewport-sized window). Without translation,
        // even at our max position the thumb stops `viewport - 1`
        // rows above the rail bottom — the user's complaint.
        //
        // Map by lying about the content length: pass
        // `content_length' = content - viewport + 1`. Then
        // ratatui's `max_position = content' - 1` = our max
        // position, and the thumb travels to the rail bottom
        // exactly when we're showing the last window.
        let scaled_content = content_length - viewport_length + 1;
        let mut state = ScrollbarState::new(scaled_content as usize)
            .position(position as usize)
            .viewport_content_length(viewport_length as usize);
        // Disable ▲ / ▼ caps. They eat 2 rows of rail and overlap
        // the panel's border corners ugly-ly. The track itself is
        // a sufficient affordance.
        let bar = Scrollbar::default()
            .orientation(ScrollbarOrientation::VerticalRight)
            .begin_symbol(None)
            .end_symbol(None);
        self.frame.render_stateful_widget(bar, rail, &mut state);
    }

    /// Resolve a semantic [`StyleKind`] to a concrete `ratatui::Style`
    /// under the active theme.
    pub fn style(&self, kind: StyleKind) -> Style {
        kind.resolve(self.theme)
    }

    /// The color a style keyword or `ttymap.opt.colors` name stands
    /// for under the active theme.
    pub fn named_color(&self, name: &str) -> Option<PaletteColor> {
        self.theme.named_color(name)
    }

    /// `color` as text on the theme's background, beside muted text:
    /// lifted to stand out from both (see [`PaletteColor::readable_on`]).
    pub fn readable(&self, color: PaletteColor) -> Color {
        let p = &self.theme.palette;
        crate::theme::ui::color(color.readable_on(p.background, p.muted))
    }
}

/// Blank `rect` for something drawn over what is there. A two-column
/// character sticking into it from the left goes too: a terminal would
/// draw it over the first column.
pub fn cover(buf: &mut Buffer, rect: Rect) {
    let rect = rect.intersection(buf.area);
    Clear.render(rect, buf);
    if rect.x > buf.area.x && !rect.is_empty() {
        for y in rect.top()..rect.bottom() {
            let left = &mut buf[(rect.x - 1, y)];
            if left.symbol().width() > 1 {
                left.set_symbol(" ");
            }
        }
    }
}

/// Intersect `rect` with `bounds`, returning the portion inside
/// bounds. If they don't overlap, returns a zero-sized rect
/// (ratatui draws nothing for width or height == 0).
///
/// Uses saturating arithmetic throughout so a malicious or buggy
/// caller passing a `Rect` with huge coordinates (e.g. `Rect::new(
/// u16::MAX, u16::MAX, u16::MAX, u16::MAX)`) cannot overflow u16
/// in the right/bottom computation and wrap into a tiny valid
/// rect that would escape the bounds.
fn clamp(rect: Rect, bounds: Rect) -> Rect {
    let x = rect.x.max(bounds.x);
    let y = rect.y.max(bounds.y);
    let right = rect
        .x
        .saturating_add(rect.width)
        .min(bounds.x.saturating_add(bounds.width));
    let bottom = rect
        .y
        .saturating_add(rect.height)
        .min(bounds.y.saturating_add(bounds.height));
    Rect {
        x,
        y,
        width: right.saturating_sub(x),
        height: bottom.saturating_sub(y),
    }
}

#[cfg(test)]
mod clamp_tests {
    use super::*;

    fn r(x: u16, y: u16, w: u16, h: u16) -> Rect {
        Rect::new(x, y, w, h)
    }

    #[test]
    fn inside_bounds_returns_same() {
        let bounds = r(0, 0, 100, 100);
        assert_eq!(clamp(r(10, 10, 50, 50), bounds), r(10, 10, 50, 50));
    }

    #[test]
    fn partial_overlap_clipped() {
        let bounds = r(10, 10, 50, 50);
        // rect extends past bounds on the right/bottom
        assert_eq!(clamp(r(30, 30, 100, 100), bounds), r(30, 30, 30, 30));
    }

    #[test]
    fn fully_outside_returns_zero_size() {
        let bounds = r(0, 0, 10, 10);
        let clamped = clamp(r(100, 100, 5, 5), bounds);
        assert_eq!(clamped.width, 0);
        assert_eq!(clamped.height, 0);
    }

    #[test]
    fn huge_coords_dont_overflow_u16() {
        // The overflow-guard case: without saturating_add, this
        // would wrap `rect.x + rect.width` in u16 and produce a
        // small valid right edge, letting the rect escape bounds.
        let bounds = r(0, 0, 100, 100);
        let clamped = clamp(r(u16::MAX - 1, u16::MAX - 1, u16::MAX, u16::MAX), bounds);
        // Fully outside → zero-sized.
        assert_eq!(clamped.width, 0);
        assert_eq!(clamped.height, 0);
    }

    #[test]
    fn zero_sized_input_stays_zero() {
        let bounds = r(0, 0, 100, 100);
        assert_eq!(clamp(r(50, 50, 0, 0), bounds), r(50, 50, 0, 0));
    }

    #[test]
    fn offset_bounds_respected() {
        // bounds not at origin — negative-ish deltas must clip
        // without underflow.
        let bounds = r(20, 20, 50, 50);
        assert_eq!(clamp(r(0, 0, 200, 200), bounds), r(20, 20, 50, 50));
    }
}
