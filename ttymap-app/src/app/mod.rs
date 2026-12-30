//! App — central state hub + loop driver.
//!
//! Holds every piece of mutable app-level state (map handle, lua
//! handle, compositor, theme, cursor, overlay, mouse
//! adapter, latest map frame) and the four event entry points that
//! mutate it: [`Self::dispatch`] (`UserCommand`), [`Self::accept_frame`]
//! (`FrameReady`), [`Self::handle_input`] (raw crossterm), and
//! [`Self::forward_external_event`] (cross-thread `Bus`).
//!
//! Two invariants govern the shape:
//! - **Single publish site.** Handlers `push` into `pending_events`
//!   instead of calling `bus.publish` directly. The drain in
//!   [`Self::publish_pending`] is the only place `bus.publish` runs —
//!   the single fan-out point for the program.
//! - **State stays here.** No sub-struct splits state by aspect; the
//!   coupling between theme / map / lua / overlay makes
//!   shared mutable access unavoidable, so we keep one owner and
//!   discipline mutation through the four entry points.
//!
//! Historically the state half was extracted into a separate
//! `Dispatcher` struct (issue #212 Phase 1) but every feature added
//! since landed back on the state side, so App was a thin router
//! over a god-struct that was App in everything but name. Merging
//! them back is the honest shape.
//!
//! `main` is the composition root: it builds the bus, the channel,
//! and the off-thread subsystems, then hands them in.

// `AppEvent` lives in `ttymap-tui` (it's drained by `App::run` here
// but produced by the input thread and consumed by the
// compositor's render path). Re-exported for existing call sites in
// this module.
pub use ttymap_tui::AppEvent;

mod control;
pub mod frame_timer;
pub(crate) mod screen;
pub mod spec;
pub mod ui;

use std::rc::Rc;
use std::sync::Arc;
use std::sync::mpsc::RecvTimeoutError;
use std::time::{Duration, Instant};

use log::{debug, info};
use ttymap_shared::input::{Input, KeyKind};
use ttymap_shared::key::{KeyCode, KeyEvent, KeyModifiers};

use ttymap_config::Config;
pub use ttymap_config::KeybindingOverrides;
use ttymap_engine::map::render::frame::MapFrame;
use ttymap_engine::map::state::MapState;
use ttymap_engine::theme::ColorOverrides;
use ttymap_lua::{HeldKeys, LuaHandle, LuaSubsystem, ViewMirror};
use ttymap_shared::UserCommand;
use ttymap_shared::event::{Event, EventBus, Level};
use ttymap_tui::compositor::op::Op;
use ttymap_tui::compositor::{BaseLayer, Compositor, Context};
use ttymap_tui::input::release;
use ttymap_tui::input::{KeyMap, MouseAdapter};
use ttymap_tui::overlay::OverlayThrottle;
use ttymap_tui::screen::Screen;
use ttymap_tui::theme::{ThemeId, UiTheme};

use crate::engine_handle::EngineHandle;
use frame_timer::PaintPacer;
use ttymap_engine::map::render::pipeline::DrawMode;

pub struct App {
    /// The sole camera. `dispatch` mutates it synchronously and
    /// ships the resulting `Viewport` to the engine inside each
    /// `EngineCommand::Draw`; the engine keeps no camera state of its
    /// own. Lua's same-tick getter (`ttymap.map.camera()`) reads
    /// it directly and never blocks on IPC.
    map_state: MapState,
    /// Pure IPC transport to the `ttymap engine-worker` subprocess.
    /// The App owns its own `MapState`; this handle just sends
    /// commands and pipes back frames.
    map: EngineHandle,
    running: bool,
    theme_id: ThemeId,
    /// The sky a plugin set for the session, sent again to a restarted
    /// engine.
    sky: Option<ttymap_engine::config::Sky>,
    /// The weather a plugin set, sent again to a restarted engine.
    weather: ttymap_engine::config::Weather,
    /// The user's own colors, kept across theme switches.
    colors: ColorOverrides,
    ui_theme: UiTheme,
    lua: LuaHandle,
    /// Which keys are down, and the plugin keys waiting for them to be let go.
    held: HeldKeys,
    compositor: Compositor,
    window_width: u16,
    cursor: Option<(u16, u16)>,
    overlay: OverlayThrottle,
    /// The screen composed last, kept from frame to frame for its memory.
    screen: Screen,
    /// What the windows paint into.
    scratch: ratatui::buffer::Buffer,
    mouse: MouseAdapter,
    /// The screen in cells, as the last resize gave it.
    size: (u16, u16),
    /// How tall a dot is against its width, read again on each resize;
    /// `None` draws square dots.
    dot_aspect: Option<fn() -> f64>,
    show_ui: bool,
    /// Latest rendered map snapshot drained from the render thread.
    /// `None` until the first frame arrives. Updated by
    /// [`Self::accept_frame`] on every `AppEvent::FrameReady`.
    map_frame: Option<Arc<MapFrame>>,
    /// Events accumulated since the last drain. Handlers `push` here
    /// rather than calling `bus.publish` directly so all fan-out
    /// happens at one place in [`Self::publish_pending`].
    pending_events: Vec<Event>,
    /// The Lua-agnostic pub/sub primitive. Only [`Self::publish_pending`]
    /// calls `publish` on it — the single fan-out site for the
    /// program.
    bus: Rc<EventBus>,
    /// Main event-loop wake interval. Derived from
    /// `ttymap.opt.runtime.poll_timeout_ms` at startup. `pub` getter
    /// because `main` reads it to align the input thread / frame
    /// timer cadences.
    poll_timeout: Duration,
    paint_pacer: PaintPacer,
    /// When the easing camera last stepped; `None` while it rests.
    stepped_at: Option<Instant>,
    /// The time the last `Draw` was sent for, unix seconds.
    drawn_for: f64,
    drawn_at: Instant,
    /// The id of the `Draw` the latest map frame answers.
    frame_draw: u64,
    /// Control requests answered later: `wait` and `screen`.
    control: control::Pending,
    /// A `Draw` is asked for and not yet sent.
    draw_due: bool,
    /// Why Restart ttymap does nothing here, if it does nothing.
    restart_refused: Option<&'static str>,
    /// The view to start again at, once Restart ttymap stopped the loop.
    restart: Option<crate::restart::View>,
    /// The view the last ttymap quit at, set before the first draw.
    restore: Option<crate::restart::View>,
}

/// Time between the frames of a still view whose weather moves.
const WEATHER_INTERVAL: Duration = Duration::from_micros(66_667);
/// Paint at most ~60 Hz, the rate a terminal emulator redraws at.
const MIN_PAINT_INTERVAL: Duration = Duration::from_micros(16_667);
/// Longest a paint waits for a requested map frame that never comes.
const MAX_FRAME_WAIT: Duration = Duration::from_millis(50);
/// Most Draws an engine started by `engine_command` may owe frames for:
/// enough for 60 frames a second through a 100 ms round trip.
const DRAWS_AHEAD: u64 = 8;
/// Longest time one camera step covers, so a stall doesn't jump the view.
const MAX_CAMERA_STEP: Duration = Duration::from_millis(100);

impl App {
    /// Build the App.
    ///
    /// Composition root (`main`) builds every subsystem upstream and
    /// hands them in: the map subsystem as [`EngineHandle`] (running
    /// in a sibling subprocess — see #348), the Lua plugin subsystem
    /// as [`LuaSubsystem`] (already with the palette installed). App
    /// just consumes them — its only own work is wiring the compositor
    /// base layer and assembling its own fields.
    pub fn new(
        config: Config,
        keymap: KeyMap,
        theme_id: ThemeId,
        map_state: MapState,
        map: EngineHandle,
        builtin_activations: Vec<ttymap_tui::compositor::Activation>,
        lua: LuaSubsystem,
    ) -> Self {
        let LuaSubsystem {
            handle: lua,
            bus,
            ticks: _,
            registry,
        } = lua;

        // Compositor bootstraps with the BaseLayer (keymap +
        // activation dispatch) at index 0. Every subsequent modal is
        // pushed on top. BaseLayer takes an `ActivationIndex` trait
        // object — today backed by the Lua-side registry through
        // `LuaActivationIndex`, but the compositor itself stays
        // unaware that Lua is the source. Plugin
        // `RegistryRemoveHandle:remove()` updates are visible on the next
        // keypress because the wrapper holds a clone of the same
        // `LuaRegistryHandle`. Built-in activations (today: just `:`
        // for the palette) are kept in their own Vec so plugins
        // can't accidentally shadow host shortcuts.
        let activation_index: std::rc::Rc<dyn ttymap_tui::compositor::ActivationIndex> =
            std::rc::Rc::new(ttymap_lua::LuaActivationIndex::new(registry.clone()));
        let mut compositor = Compositor::new();
        compositor.push(Box::new(BaseLayer::new(
            keymap,
            builtin_activations,
            activation_index,
        )));

        lua.set_style(theme_id.name());
        let colors = config.engine.render.colors;
        let ui_theme = UiTheme::from_palette(&colors.palette(theme_id));
        let viewport = map_state.viewport();
        let size = (viewport.width as u16 / 2, viewport.height as u16 / 4);
        App {
            map_state,
            map,
            running: true,
            theme_id,
            sky: None,
            weather: Default::default(),
            drawn_at: Instant::now(),
            colors,
            ui_theme,
            lua,
            held: HeldKeys::new(registry),
            compositor,
            window_width: config.runtime.window_width,
            cursor: None,
            overlay: OverlayThrottle::new(Duration::from_millis(config.runtime.overlay_redraw_ms)),
            screen: Screen::new(Default::default()),
            scratch: ratatui::buffer::Buffer::empty(Default::default()),
            mouse: MouseAdapter::default(),
            size,
            dot_aspect: None,
            show_ui: config.runtime.show_ui,
            map_frame: None,
            pending_events: Vec::new(),
            bus,
            poll_timeout: Duration::from_millis(config.runtime.poll_timeout_ms),
            paint_pacer: if config.runtime.engine_command.is_some() {
                PaintPacer::ahead(MIN_PAINT_INTERVAL, DRAWS_AHEAD)
            } else {
                PaintPacer::new(MIN_PAINT_INTERVAL, MAX_FRAME_WAIT)
            },
            stepped_at: None,
            drawn_for: 0.0,
            frame_draw: 0,
            control: control::Pending::default(),
            draw_due: false,
            restart_refused: Some("Restart ttymap needs a terminal"),
            restart: None,
            restore: None,
        }
    }

    /// Let Restart ttymap quit, or say why it does not.
    pub fn allow_restart(&mut self, refused: Option<&'static str>) {
        self.restart_refused = refused;
    }

    /// Start at `view`, over the start position and `-c`'s moves.
    pub fn restore(&mut self, view: crate::restart::View) {
        self.restore = Some(view);
    }

    /// The view Restart ttymap quit at, once the loop stopped for it.
    pub fn take_restart(&mut self) -> Option<crate::restart::View> {
        self.restart.take()
    }

    /// The configured idle wake-up interval — `main` reads this when
    /// spinning up the input thread / frame timer so they share the
    /// same cadence.
    pub fn poll_timeout(&self) -> Duration {
        self.poll_timeout
    }

    /// Drive the per-iteration event loop until [`UserCommand::Quit`]
    /// flips `running` off.
    ///
    /// Shape: drain queue → poll components → apply Lua ops →
    /// publish pending → render → throttle overlay redraw. `main`
    /// stays the composition root: it builds the bus, the channel,
    /// and the off-thread subsystems, then hands them in here as
    /// borrows.
    pub fn run<B: ratatui::backend::Backend>(
        &mut self,
        terminal: &mut ratatui::Terminal<B>,
        event_rx: &std::sync::mpsc::Receiver<AppEvent>,
        event_tx: &std::sync::mpsc::Sender<AppEvent>,
    ) -> Result<(), B::Error> {
        // Map moves queued while Lua started come first, so the initial
        // view is never fetched in vain.
        // Kick off the very first render task so the terminal isn't
        // blank waiting for input. Goes direct to the render path
        // rather than through `dispatch` — the engine has no state
        // change to apply, just needs a frame.
        self.lua.set_now(Instant::now());
        self.apply_lua_ops();
        if let Some(view) = self.restore.take() {
            for action in view.actions() {
                self.map_state.process_action(&action);
            }
            self.report_camera_ends();
        }
        self.request_map_redraw();
        self.publish_pending();

        while self.running {
            // Park on the unified queue until any source produces an
            // event; drain any further buffered events non-blockingly
            // so a burst doesn't push the paint behind. An easing
            // camera, or a plugin animating, needs no event; the pacer
            // sets its pace.
            if !self.map_state.easing() && !self.lua.animating() {
                // A held move ends after a rest, and a fast world clock
                // turns its minute, with no event to wake it.
                let wait = self
                    .map_state
                    .hold_due()
                    .map(|t| t.saturating_duration_since(Instant::now()));
                let turn = self
                    .map_state
                    .mode_3d()
                    .then(|| self.lua.clock_turns_in())
                    .flatten();
                match wait.into_iter().chain(turn).chain(self.weather_due()).min() {
                    Some(wait) => match event_rx.recv_timeout(wait) {
                        Ok(event) => self.handle_event(event, event_tx),
                        Err(RecvTimeoutError::Timeout) => {}
                        Err(RecvTimeoutError::Disconnected) => break,
                    },
                    None => match event_rx.recv() {
                        Ok(event) => self.handle_event(event, event_tx),
                        Err(_) => break,
                    },
                }
            }
            while let Ok(event) = event_rx.try_recv() {
                self.handle_event(event, event_tx);
            }
            self.settle_keys();
            self.step_camera();
            if self.map_state.step_hold(Instant::now()) {
                self.request_map_redraw();
                self.report_camera_ends();
            }
            self.answer_waits();

            // Hold the paint until the pacer allows it, still handling
            // events meanwhile so input reaches the engine without
            // waiting for the paint.
            while self.running
                && let Some(wait) = self.paint_pacer.wait(Instant::now())
            {
                match event_rx.recv_timeout(wait) {
                    Ok(event) => self.handle_event(event, event_tx),
                    Err(RecvTimeoutError::Timeout) => break,
                    Err(RecvTimeoutError::Disconnected) => return Ok(()),
                }
            }
            if !self.running {
                break;
            }

            self.paint(terminal)?;
        }

        Ok(())
    }

    /// Apply what event handling queued, then paint one frame.
    fn paint<B: ratatui::backend::Backend>(
        &mut self,
        terminal: &mut ratatui::Terminal<B>,
    ) -> Result<(), B::Error> {
        self.paint_at(Instant::now(), terminal)
    }

    /// [`Self::paint`] at `started`, the time `ttymap.now()` reads.
    fn paint_at<B: ratatui::backend::Backend>(
        &mut self,
        started: Instant,
        terminal: &mut ratatui::Terminal<B>,
    ) -> Result<(), B::Error> {
        // Component poll: any handler-returned `Op`s apply through
        // the accumulator; any `Op::Publish` lands in
        // `pending_events` and ships out at the next drain.
        // Paints are spaced from start to start, so a paint's own time
        // does not lower the frame rate.
        self.lua.set_now(started);
        self.settle_keys();
        self.poll_compositor();

        // Drain Lua-enqueued ops *before* render so that ops
        // emitted by handler / palette / keybind callbacks during
        // event handling apply this frame.
        self.apply_lua_ops();

        // Single bus-publish site for the entire program. Every
        // `pending_events` push (dispatch arms, accept_frame,
        // forward_external_event, Op::Publish in apply_ops) ships
        // out here.
        self.publish_pending();

        // Render a frame. Inside `ui::compose`, the per-frame Lua
        // `tick` event fires against the live MapApi.
        self.render_into(terminal)?;
        self.paint_pacer.painted(started);

        // on_tick-emitted ops fired during the render. Apply them
        // before the next input is handled: a camera move computed
        // from the view at the tick would otherwise land after a
        // keypress and undo it.
        self.apply_lua_ops();

        // If plugin `on_tick` callbacks pushed polylines or moved
        // objects, throttle the redraw request to the configured
        // interval.
        if self
            .overlay
            .should_redraw(self.lua.objects_unsent(), self.lua.animating())
            || self.sky_minute_turned(self.lua.clock())
            || self.weather_due() == Some(Duration::ZERO)
        {
            self.request_map_redraw();
        }
        self.flush_draw();
        Ok(())
    }

    /// Ease or fly the camera by the time since its last step and redraw.
    fn step_camera(&mut self) {
        if !self.map_state.easing() {
            self.stepped_at = None;
            return;
        }
        let now = Instant::now();
        let dt = self
            .stepped_at
            .map_or(MIN_PAINT_INTERVAL, |t| now.duration_since(t))
            .min(MAX_CAMERA_STEP);
        self.advance_camera(dt.as_secs_f64());
        // A rest must not count toward the first step of the next ease.
        self.stepped_at = self.map_state.easing().then_some(now);
    }

    fn advance_camera(&mut self, dt: f64) {
        self.map_state.step(dt);
        self.request_map_redraw();
        self.report_camera_ends();
    }

    /// Tell Lua which flights and followers let go of the camera.
    fn report_camera_ends(&mut self) {
        let ended = self.map_state.take_ended();
        if !ended.is_empty() {
            self.lua.camera_ended(&ended);
        }
    }

    /// Route one [`AppEvent`] into the right entry point. Each arm is
    /// a one-line forward; the actual state mutation lives in the
    /// invoked method.
    fn handle_event(&mut self, event: AppEvent, event_tx: &std::sync::mpsc::Sender<AppEvent>) {
        self.lua.set_now(Instant::now());
        match event {
            AppEvent::Command(msg) => self.dispatch(msg),
            AppEvent::FrameReady(frame, draw) => self.accept_frame(frame, draw),
            AppEvent::Input(input) => self.handle_input(input, event_tx),
            // `Wake` exists purely to unblock `event_rx.recv()`. The
            // per-iteration draw + overlay-redraw rate-check below
            // already does whatever per-frame work is needed; no
            // extra handler logic belongs here. Distinct from the
            // Lua-side `"tick"` event which fires from inside draw.
            AppEvent::Wake => {}
            // Cross-thread producers route through here so their
            // publish lands in the same accumulator dispatch-produced
            // events do — preserving the single-publish-site invariant.
            AppEvent::Bus(bus_event) => self.forward_external_event(bus_event),
            // The engine subprocess died unexpectedly (panic / OOM /
            // broken pipe). Frames have stopped; surface it so the user
            // isn't staring at a silently frozen map. Recovery is the
            // `RestartEngine` command.
            AppEvent::EngineDied => self.pending_events.push(Event::Notify {
                message: "Engine died — run \"Restart engine\" to recover".into(),
                level: Level::Error,
            }),
            // The engine reported a runtime error but is still alive.
            // Surface it so the user gets feedback instead of a silent
            // log line (#253).
            AppEvent::EngineError(msg) => self.pending_events.push(engine_error_notify(msg)),
            AppEvent::Control(req) => self.handle_control(req),
        }
    }

    /// Drain every [`Event`] accumulated since the last drain and
    /// publish each onto the bus. The single fan-out point.
    fn publish_pending(&mut self) {
        for ev in std::mem::take(&mut self.pending_events) {
            self.bus.publish(ev);
        }
    }

    /// Mirror the latest [`MapFrame`] into the Lua-readable cell and
    /// update the App-visible cache used by `render_into`.
    fn accept_frame(&mut self, frame: MapFrame, draw: u64) {
        self.paint_pacer.frame_arrived(draw);
        self.frame_draw = draw;
        self.control.frame_arrived(frame.render_ms);
        ttymap_engine::map::area::save::view_loading(frame.missing > 0);
        let frame = Arc::new(frame);
        self.map_state.drawn(frame.clone());
        self.lua.set_current_frame(frame.clone());
        self.map_frame = Some(frame);
    }

    /// Forward a bus event published by an off-thread producer. The
    /// cross-thread `AppEvent::Bus` branch routes through here so the
    /// publish lands in the same accumulator dispatch-produced
    /// events do.
    fn forward_external_event(&mut self, event: Event) {
        self.pending_events.push(event);
    }

    /// Route one [`Input`]. Keys go through the focus stack
    /// ([`Self::handle_key_event`]); resize / mouse become
    /// [`UserCommand`]s pushed back on the App-level queue so the
    /// same handler path applies whether the trigger was the terminal
    /// or a Lua palette command. Ctrl-C is the single hard-coded
    /// host shortcut; everything else is keymap-defined.
    fn handle_input(&mut self, input: Input, event_tx: &std::sync::mpsc::Sender<AppEvent>) {
        match input {
            Input::Key(key, KeyKind::Release) => {
                self.held.release(key.code);
                self.settle_keys();
            }
            Input::ReportsReleases => self.held.saw_release(),
            Input::FocusLost => self.held.release_all(),
            Input::Key(key_event, KeyKind::Press | KeyKind::Repeat) => {
                if key_event.modifiers.contains(KeyModifiers::CONTROL)
                    && key_event.code == KeyCode::Char('c')
                {
                    info!("Ctrl-C received, quitting");
                    let _ = event_tx.send(AppEvent::Command(UserCommand::Quit));
                } else {
                    debug!("key event: {:?}", key_event.code);
                    self.handle_key_event(key_event);
                }
            }
            Input::Resize { cols, rows } => {
                info!("resize: {}x{}", cols, rows);
                let _ = event_tx.send(AppEvent::Command(UserCommand::Resize(cols, rows)));
            }
            Input::Mouse(mouse) => {
                for msg in self.mouse.translate(mouse, self.size) {
                    let _ = event_tx.send(AppEvent::Command(msg));
                }
            }
        }
    }

    /// Deliver a key event to the compositor and apply any resulting
    /// ops. Called from [`Self::handle_input`] for non-Ctrl-C keys.
    fn handle_key_event(&mut self, key: KeyEvent) {
        self.lua.sync_focus(&self.compositor);
        let ctx = self.context();
        let id = release::key_id(key.code);
        let ops = self
            .held
            .pressing(id, || self.compositor.handle_key(key, &ctx));
        self.apply_ops(ops);
        if !release::reports_release(key.code) {
            self.held.release(id);
        }
    }

    /// Tell plugin keys of those held on plugin keys since removed.
    fn settle_keys(&mut self) {
        self.held.release_removed();
    }

    /// Drive a single `compositor.poll` pass. Called once per loop
    /// iteration.
    fn poll_compositor(&mut self) {
        let ctx = self.context();
        let ops = self.compositor.poll(&ctx);
        self.apply_ops(ops);
    }

    /// Drain queued Lua-side ops and apply them. App calls this once
    /// per loop iteration after event handling, before render.
    fn apply_lua_ops(&mut self) {
        let ops = self.lua.drain_ops();
        self.apply_ops(ops);
    }

    /// Apply a batch of [`Op`]s from any source (Lua callbacks,
    /// component handlers, component polls). All converge on this
    /// single applier.
    fn apply_ops(&mut self, ops: Vec<Op>) {
        for op in ops {
            match op {
                Op::Push { id, component } => {
                    self.compositor.push_with_id(id, component);
                }
                Op::Close(id) => self.compositor.close_by_id(id),
                Op::Show(id) => self.compositor.show(id),
                Op::Command(cmd) => self.dispatch(cmd),
                Op::Publish(event) => self.pending_events.push(event),
            }
        }
    }

    /// Execute a [`UserCommand`]. Each arm mutates the state it
    /// owns. `handle_resize` stays a private helper because three
    /// call sites share it.
    fn dispatch(&mut self, msg: UserCommand) {
        self.apply_command(msg);
        // Input is not held for the paint, even while a plugin animates.
        self.flush_draw();
    }

    fn apply_command(&mut self, msg: UserCommand) {
        match msg {
            UserCommand::Map(action) => {
                if let Some((id, mouse)) = self.map_state.follower_mouse(&action)
                    && self.lua.follower_mouse(id, mouse)
                {
                    return;
                }
                if self.map_state.process_action(&action) {
                    self.request_map_redraw();
                }
                self.report_camera_ends();
            }
            UserCommand::Quit => {
                debug!("UserCommand::Quit — stopping event loop");
                self.running = false;
            }
            UserCommand::SetTheme(new_id) => {
                self.theme_id = new_id;
                self.lua.set_style(new_id.name());
                self.ui_theme = UiTheme::from_palette(&self.colors.palette(new_id));
                self.lua.resend_objects();
                self.map.set_theme(new_id);
                self.request_map_redraw();
            }
            UserCommand::CursorMoved(col, row) => {
                self.cursor = Some((col, row));
            }
            UserCommand::CycleFocus(forward) => {
                self.compositor.cycle(forward);
            }
            UserCommand::Resize(cols, rows) => self.handle_resize(cols, rows),
            UserCommand::ToggleWindows => self.compositor.toggle_windows(),
            UserCommand::SetLabelsVisible(visible) => {
                self.map.set_labels_visible(visible);
                self.request_map_redraw();
            }
            UserCommand::SetLayerVisible { layer, visible } => {
                self.map.set_layer_visible(&layer, visible);
                self.request_map_redraw();
            }
            UserCommand::SetSky(sky) => {
                self.sky = Some(sky);
                self.map.set_sky(sky);
                self.request_map_redraw();
            }
            UserCommand::SetWeather(weather) => {
                self.weather = weather;
                self.map.set_weather(weather);
                self.request_map_redraw();
            }
            UserCommand::RestartEngine => self.restart_engine(),
            UserCommand::RestartTtymap => match self.restart_refused {
                Some(why) => self.pending_events.push(Event::Notify {
                    message: why.into(),
                    level: Level::Warn,
                }),
                None => {
                    self.restart = Some(crate::restart::View::of(&self.map_state));
                    self.running = false;
                }
            },
        }
    }

    /// Recycle the engine subprocess. The App keeps the camera
    /// (`map_state`), so the view is preserved: after the child is
    /// respawned at the current size/theme we resize the mirror to
    /// match the fresh canvas and redraw, which ships the preserved
    /// viewport. The handle hides the labels and layers hidden before.
    fn restart_engine(&mut self) {
        let (width, height) = ttymap_engine::map::render::canvas_size(self.size.0, self.size.1);
        match self.map.restart(width, height, self.theme_id) {
            Ok(()) => {
                self.paint_pacer.engine_restarted();
                self.lua.resend_objects();
                if let Some(sky) = self.sky {
                    self.map.set_sky(sky);
                }
                self.map.set_weather(self.weather);
                self.request_map_redraw();
                self.pending_events.push(Event::Notify {
                    message: "Engine restarted".into(),
                    level: Level::Info,
                });
            }
            Err(e) => {
                log::error!("engine restart failed: {e}");
                self.pending_events.push(Event::Notify {
                    message: format!("Engine restart failed: {e}"),
                    level: Level::Error,
                });
            }
        }
    }

    /// Draw for dots `aspect` times taller than wide, whatever the
    /// terminal says.
    pub fn set_dot_aspect(&mut self, aspect: f64) {
        self.dot_aspect = None;
        self.map_state.set_aspect(aspect);
    }

    /// Draw for the dot aspect `read` gives, now and after each resize.
    pub fn read_dot_aspect(&mut self, read: fn() -> f64) {
        self.dot_aspect = Some(read);
        self.map_state.set_aspect(read());
    }

    fn handle_resize(&mut self, cols: u16, rows: u16) {
        self.size = (cols, rows);
        if let Some(read) = self.dot_aspect {
            self.map_state.set_aspect(read());
        }
        let (width, height) = ttymap_engine::map::render::canvas_size(cols, rows);
        self.map_state.resize_canvas(width, height);
        self.map.send_resize(width, height);
        self.request_map_redraw();
    }

    /// Ask for a `Draw` of the view as it is now. It goes at once, unless
    /// a plugin animates: then the camera's steps and the tick's changes
    /// go together in one `Draw` at the paint's end, and a command sends
    /// its own at once; or unless a far engine owes too many frames: then
    /// the paint after a frame comes sends it.
    fn request_map_redraw(&mut self) {
        if self.lua.animating() || !self.paint_pacer.may_draw() {
            self.draw_due = true;
            self.sync_view();
        } else {
            self.send_draw(DrawMode::Hurry);
        }
    }

    fn flush_draw(&mut self) {
        if self.draw_due && self.paint_pacer.may_draw() {
            self.send_draw(DrawMode::Hurry);
        }
    }

    /// Refresh the view mirror `ttymap.map.camera()` reads, so Lua
    /// sees the view about to be drawn.
    fn sync_view(&self) {
        self.lua.sync_view(ViewMirror {
            viewport: self.map_state.viewport(),
            mode_3d: self.map_state.mode_3d(),
            driver: self.map_state.driver(),
        });
    }

    /// Send the camera's view to the engine; the id of the `Draw`.
    fn send_draw(&mut self, mode: DrawMode) -> u64 {
        self.draw_due = false;
        self.sync_view();
        let viewport = self.map_state.viewport();
        let overlays = self.overlay.mark_sent();
        for op in self.lua.take_object_ops(&self.ui_theme) {
            self.map.send_object(op);
        }
        let id = self.paint_pacer.frame_requested(Instant::now());
        let (now, held) = (unix_now(), self.lua.held_clock());
        self.drawn_for = held.unwrap_or(now);
        self.drawn_at = Instant::now();
        self.map
            .request_redraw(id, (now, held), mode, viewport, overlays);
        id
    }

    /// Whether a 3D view's sky, drawn to the minute, is a minute behind
    /// the world's clock at `now`.
    fn sky_minute_turned(&self, now: f64) -> bool {
        self.map_state.mode_3d() && (now / 60.0).floor() != (self.drawn_for / 60.0).floor()
    }

    /// How long until a still 3D view whose weather moves wants its next
    /// frame; `None` while nothing in it moves.
    fn weather_due(&self) -> Option<Duration> {
        let moving = self.map_frame.as_ref().is_some_and(|f| f.moving);
        (moving && self.map_state.mode_3d())
            .then(|| WEATHER_INTERVAL.saturating_sub(self.drawn_at.elapsed()))
    }

    /// Build the [`Context`] snapshot read by component hooks.
    fn context(&self) -> Context {
        Context {
            theme_id: self.theme_id,
            cursor: self.cursor,
        }
    }

    /// Single per-iteration draw: compose the screen, then present it.
    /// The `tick` bus event fires from inside `ui::compose` against the
    /// live `MapApi`.
    fn render_into<B: ratatui::backend::Backend>(
        &mut self,
        terminal: &mut ratatui::Terminal<B>,
    ) -> Result<(), B::Error> {
        self.lua.sync_focus(&self.compositor);
        let ctx = self.context();
        // The terminal's area, not `self.size`: before the first resize they can differ.
        terminal.autoresize()?;
        let area = terminal.get_frame().area();
        let inputs = ui::DrawInputs {
            map_frame: self.map_frame.as_ref(),
            drawn: self.frame_draw,
            area,
            compositor: &self.compositor,
            lua: &self.lua,
            theme: &self.ui_theme,
            ctx: &ctx,
            overlay_sink: self.overlay.frame_sink(),
            scratch: &mut self.scratch,
            window_width: self.window_width,
            show_ui: self.show_ui,
        };
        ui::compose(&mut self.screen, inputs);
        if let Some(recorder) = self.map.recorder() {
            recorder.write_over(&self.screen.over);
        }
        terminal.draw(|f| self.screen.present(f.buffer_mut()))?;
        self.control.answer_screens(&self.screen);
        Ok(())
    }
}

fn unix_now() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64())
}

/// Build the error notify surfaced when the engine reports a runtime
/// error (`EngineEvent::Error`) while the loop is running (#253). Pure
/// so it is unit-testable without standing up an `App`.
fn engine_error_notify(msg: String) -> Event {
    Event::Notify {
        message: format!("Engine error: {msg}"),
        level: Level::Error,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ttymap_engine::ipc::EngineCommand;
    use ttymap_engine::map::render::objects::Object;
    use ttymap_engine::theme::Indexed;

    pub(super) fn app_with(plugin: &str, engine: EngineHandle) -> App {
        super::ui::tests::use_test_runtime();
        let (lua, config, keymap) =
            ttymap_lua::build_subsystem(Config::default(), Some(plugin)).expect("build");
        let map_state = MapState::new(
            ttymap_engine::map::state::MapStateOptions {
                initial_lon: 0.0,
                initial_lat: 0.0,
                initial_zoom: Some(3.0),
                zoom_step: 1.0,
                max_zoom: 18.0,
            },
            160,
            96,
        );
        let mut app = App::new(
            config,
            keymap,
            ThemeId::Dark,
            map_state,
            engine,
            Vec::new(),
            lua,
        );
        let cells = vec![
            ttymap_engine::map::render::frame::MapCell {
                ch: '.',
                fg: Indexed(7),
                bg: Indexed(0)
            };
            80 * 24
        ];
        app.map_frame = Some(Arc::new(MapFrame {
            center: app.map_state.center(),
            zoom: 3.0,
            ..MapFrame::new(cells, 80, 24)
        }));
        app
    }

    /// An App running `code` that can require the bundled libraries and
    /// the plugins `ttymap.pack` fetches.
    pub(super) fn app_with_libs(code: &str, engine: EngineHandle) -> App {
        let root = concat!(env!("CARGO_MANIFEST_DIR"), "/..");
        app_with(
            &format!(
                r#"package.path = [==[{root}/runtime/lua/?.lua;{root}/plugins/lua/?.lua;]==] .. package.path
                {code}"#
            ),
            engine,
        )
    }

    pub(super) fn terminal() -> ratatui::Terminal<ratatui::backend::TestBackend> {
        ratatui::Terminal::new(ratatui::backend::TestBackend::new(80, 24)).unwrap()
    }

    /// The plugins of the checkouts under `$TTYMAP_ORG_PLUGINS` (CI's
    /// `org-plugins` job clones them at the commits in
    /// `.github/org-plugins.txt`): each is declared to `ttymap.pack` by its
    /// repository alone, found, set up, draws, and runs each palette
    /// command it registers, with no error.
    #[test]
    #[ignore = "needs TTYMAP_ORG_PLUGINS, set by CI's org-plugins job"]
    fn org_plugins_load_and_run_without_errors() {
        let root = std::env::var("TTYMAP_ORG_PLUGINS").expect("TTYMAP_ORG_PLUGINS");
        let mut checked = Vec::new();
        for repo in std::fs::read_dir(&root).expect("read TTYMAP_ORG_PLUGINS") {
            let repo = repo.unwrap().path();
            let name = repo.file_name().unwrap().to_string_lossy().into_owned();
            let dir = repo.to_string_lossy();
            let code = format!(
                r#"notes, invokes = {{}}, {{}}
                ttymap.on_event("notify", function(e)
                    if e.level == "error" then notes[#notes + 1] = e.message end
                end)
                local register = ttymap.register_palette_command
                ttymap.register_palette_command = function(spec)
                    invokes[#invokes + 1] = spec.invoke
                    return register(spec)
                end
                local pack = require "ttymap.pack"
                pack.setup({{ {{ "ttymap/{name}", dir = [==[{dir}]==] }} }})
                ttymap.register_palette_command = register
                local p = pack.list().packages[1]
                found = p.state .. " " .. (p.plugins[1] and (p.plugins[1].name .. "=" .. p.plugins[1].state) or "none")"#
            );
            let (tx, _rx) = std::sync::mpsc::channel();
            let mut app = app_with_libs(&code, EngineHandle::detached(tx));
            let mut terminal = terminal();
            for _ in 0..3 {
                app.paint(&mut terminal).unwrap();
            }
            app.lua
                .ctl_eval("for _, invoke in ipairs(invokes) do invoke() end")
                .unwrap_or_else(|e| panic!("{name}: {e}"));
            for _ in 0..3 {
                app.apply_lua_ops();
                app.paint(&mut terminal).unwrap();
            }
            let notes = app
                .lua
                .ctl_eval("return table.concat(notes, '\\n')")
                .unwrap();
            assert_eq!(notes, "", "{name}");
            let found = app.lua.ctl_eval("return found").unwrap();
            let found = found.as_str().unwrap_or_default().to_string();
            assert!(
                found.starts_with("ok ") && found.ends_with("=loaded"),
                "{name}: {found}"
            );
            checked.push(format!("{name}: {found}"));
        }
        assert!(!checked.is_empty(), "no plugins under {root}");
        eprintln!("checked: {}", checked.join(", "));
    }

    /// Before the first resize the terminal can differ from the size the
    /// App starts with (0x0 under `script` with no tty); a paint fits it.
    #[test]
    fn a_paint_fits_the_terminal_before_any_resize() {
        let (tx, _rx) = std::sync::mpsc::channel();
        let mut app = app_with("", EngineHandle::detached(tx));
        for (cols, rows) in [(0, 0), (40, 10)] {
            let mut terminal =
                ratatui::Terminal::new(ratatui::backend::TestBackend::new(cols, rows)).unwrap();
            app.paint(&mut terminal).unwrap();
            assert_eq!(
                app.screen.area(),
                ratatui::layout::Rect::new(0, 0, cols, rows)
            );
        }
    }

    #[test]
    fn a_key_after_a_paint_is_not_undone_by_a_tick_camera_move() {
        let drift = r#"ttymap.on_tick(function()
            local cam = ttymap.map.camera()
            ttymap.map.set_camera{ lon = cam.lon + 1, lat = cam.lat }
        end)"#;
        let (tx, _rx) = std::sync::mpsc::channel();
        let mut app = app_with(drift, EngineHandle::detached(tx));
        let mut terminal = terminal();

        app.paint(&mut terminal).unwrap();
        let painted = app.map_state.center().lon;
        app.dispatch(UserCommand::Map(ttymap_engine::map::MapAction::PanLeft));
        let panned = app.map_state.center().lon;
        assert!(panned < painted);
        app.paint(&mut terminal).unwrap();
        assert!(
            (app.map_state.center().lon - (panned + 1.0)).abs() < 1e-9,
            "pan from {painted} to {panned} was lost: {}",
            app.map_state.center().lon
        );
    }

    #[test]
    fn a_tick_camera_move_keeps_the_overlays_drawn_in_that_tick() {
        let drift = r#"ttymap.on_tick(function(map)
            map:polyline({ { 0, 0 }, { 10, 10 } }, "muted")
            local cam = ttymap.map.camera()
            ttymap.map.set_camera{ lon = cam.lon + 1, lat = cam.lat }
        end)"#;
        let (tx, _rx) = std::sync::mpsc::channel();
        let (engine, commands) = EngineHandle::capturing(tx);
        let mut app = app_with(drift, engine);
        let mut terminal = terminal();

        for paint in 0..3 {
            app.paint(&mut terminal).unwrap();
            let draws: Vec<_> = commands
                .try_iter()
                .filter_map(|c| match c {
                    EngineCommand::Draw { overlays, .. } => Some(overlays.lines.len()),
                    _ => None,
                })
                .collect();
            assert_eq!(draws, [1], "paint {paint}: lines in each Draw");
        }
        app.dispatch(UserCommand::Map(ttymap_engine::map::MapAction::PanLeft));
        let draws: Vec<_> = commands
            .try_iter()
            .filter_map(|c| match c {
                EngineCommand::Draw { overlays, .. } => Some(overlays.lines.len()),
                _ => None,
            })
            .collect();
        assert_eq!(draws, [1], "a pan between paints keeps the lines");
    }

    #[test]
    fn a_tick_that_moves_an_object_and_the_camera_sends_the_move_before_the_draw() {
        let follow = r#"local plane
        ttymap.on_tick(function()
            local cam = ttymap.map.camera()
            local lon = cam.lon + 1
            if plane then
                plane:set{ lon = lon }
            else
                plane = ttymap.map.add_model{
                    lon = lon, lat = 0, segments = { { 0, 0, 0, 1, 0, 0 } },
                }
            end
            ttymap.map.set_camera{ lon = lon, lat = cam.lat }
        end)"#;
        let (tx, _rx) = std::sync::mpsc::channel();
        let (engine, commands) = EngineHandle::capturing(tx);
        let mut app = app_with(follow, engine);
        let mut terminal = terminal();
        // Each Draw's camera, with the object commands sent before it.
        let draws = |commands: &std::sync::mpsc::Receiver<EngineCommand>| {
            let mut out = Vec::new();
            let mut ops = Vec::new();
            for c in commands.try_iter() {
                match c {
                    EngineCommand::Draw { viewport, .. } => {
                        out.push((viewport.center.lon, std::mem::take(&mut ops)));
                    }
                    EngineCommand::Put { .. }
                    | EngineCommand::Move { .. }
                    | EngineCommand::Remove { .. } => ops.push(c),
                    _ => {}
                }
            }
            assert!(ops.is_empty(), "objects sent without a draw: {ops:?}");
            out
        };

        app.paint(&mut terminal).unwrap();
        let first = draws(&commands);
        let [(lon, ops)] = &first[..] else {
            panic!("{first:?}");
        };
        assert!(
            matches!(&ops[..], [EngineCommand::Put { object: Object::Model(model), .. }] if model.pose.at.lon == *lon),
            "{ops:?}"
        );
        for paint in 1..4 {
            app.paint(&mut terminal).unwrap();
            let got = draws(&commands);
            let [(lon, ops)] = &got[..] else {
                panic!("paint {paint}: {got:?}");
            };
            assert!(
                matches!(&ops[..], [EngineCommand::Move { pose, .. }] if pose.at.lon == *lon),
                "paint {paint}: the camera's draw follows the move set with it: {ops:?}"
            );
        }

        app.dispatch(UserCommand::SetTheme(ThemeId::Bright));
        let got = draws(&commands);
        assert!(
            matches!(&got[..], [(_, ops)] if matches!(&ops[..], [EngineCommand::Put { .. }])),
            "a theme change sends every object again: {got:?}"
        );
    }

    /// Each Draw's camera longitude and its overlay lines' first point.
    fn draws_of(commands: &std::sync::mpsc::Receiver<EngineCommand>) -> Vec<(f64, Vec<f64>)> {
        commands
            .try_iter()
            .filter_map(|c| match c {
                EngineCommand::Draw {
                    viewport, overlays, ..
                } => Some((
                    viewport.center.lon,
                    overlays.lines.iter().map(|l| l.coords[0].lon).collect(),
                )),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn a_remote_engine_has_a_few_draws_in_flight_at_most() {
        let drift = r#"ttymap.opt.runtime.engine_command = { "ssh", "far", "ttymap", "engine-worker" }
        ttymap.on_tick(function()
            local cam = ttymap.map.camera()
            ttymap.map.set_camera{ lon = cam.lon + 1, lat = cam.lat }
        end)"#;
        let (tx, _rx) = std::sync::mpsc::channel();
        let (engine, commands) = EngineHandle::capturing(tx);
        let mut app = app_with(drift, engine);
        let mut terminal = terminal();
        let mut sent = Vec::new();
        for _ in 0..DRAWS_AHEAD + 5 {
            app.paint(&mut terminal).unwrap();
            sent.extend(commands.try_iter().filter_map(|c| match c {
                EngineCommand::Draw { id, .. } => Some(id),
                _ => None,
            }));
        }
        assert_eq!(sent.len() as u64, DRAWS_AHEAD, "{sent:?}");

        let frame = app.map_frame.as_deref().unwrap().clone();
        app.accept_frame(frame, sent[0]);
        app.paint(&mut terminal).unwrap();
        let next: Vec<_> = draws_of(&commands)
            .into_iter()
            .map(|(lon, _)| lon)
            .collect();
        assert_eq!(
            next,
            [app.map_state.center().lon],
            "a frame lets the latest view go"
        );
    }

    #[test]
    fn a_local_engine_gets_a_draw_every_paint() {
        let drift = r#"ttymap.on_tick(function()
            local cam = ttymap.map.camera()
            ttymap.map.set_camera{ lon = cam.lon + 1, lat = cam.lat }
        end)"#;
        let (tx, _rx) = std::sync::mpsc::channel();
        let (engine, commands) = EngineHandle::capturing(tx);
        let mut app = app_with(drift, engine);
        let mut terminal = terminal();
        for _ in 0..DRAWS_AHEAD + 5 {
            app.paint(&mut terminal).unwrap();
        }
        assert_eq!(draws_of(&commands).len() as u64, DRAWS_AHEAD + 5);
    }

    #[test]
    fn a_moving_camera_and_an_animating_tick_send_one_draw_a_paint() {
        let code = r#"local n = 0
        ttymap.map.fly({ lon = 50, lat = 0 }, { duration = 10 })
        ttymap.on_tick(function(map)
            n = n + 1
            map:polyline({ { n, 0 }, { n, 1 } }, "muted")
        end, { animate = true })"#;
        let (tx, _rx) = std::sync::mpsc::channel();
        let (engine, commands) = EngineHandle::capturing(tx);
        let mut app = app_with_libs(code, engine);
        let mut terminal = terminal();
        app.apply_lua_ops();
        app.paint(&mut terminal).unwrap();
        draws_of(&commands);

        for tick in 2..6 {
            app.advance_camera(0.1);
            assert!(app.map_state.easing());
            let lon = app.map_state.center().lon;
            app.paint(&mut terminal).unwrap();
            assert_eq!(
                draws_of(&commands),
                [(lon, vec![tick as f64])],
                "the stepped camera with the tick's line"
            );
        }

        app.advance_camera(20.0);
        assert!(!app.map_state.easing());
        let lon = app.map_state.center().lon;
        app.paint(&mut terminal).unwrap();
        assert_eq!(draws_of(&commands), [(lon, vec![6.0])], "the last step");
    }

    #[test]
    fn a_key_sends_its_draw_before_the_paint_also_while_a_plugin_animates() {
        for animate in [false, true] {
            let code = format!(
                r#"ttymap.on_tick(function(map)
                    map:polyline({{ {{ 1, 0 }}, {{ 1, 1 }} }}, "muted")
                end, {{ animate = {animate} }})"#
            );
            let (tx, _rx) = std::sync::mpsc::channel();
            let (engine, commands) = EngineHandle::capturing(tx);
            let mut app = app_with(&code, engine);
            let mut terminal = terminal();
            app.paint(&mut terminal).unwrap();
            draws_of(&commands);

            app.dispatch(UserCommand::Map(ttymap_engine::map::MapAction::PanLeft));
            let lon = app.map_state.center().lon;
            assert_eq!(
                draws_of(&commands),
                [(lon, vec![1.0])],
                "animate {animate}: before the paint"
            );
            app.paint(&mut terminal).unwrap();
            let after = draws_of(&commands);
            assert!(
                after.is_empty(),
                "animate {animate}: nothing changed: {after:?}"
            );
        }
    }

    #[test]
    fn a_tick_change_after_a_keys_draw_goes_out_after_the_paint() {
        let code = r#"local n = 0
        ttymap.on_tick(function(map)
            n = n + 1
            map:polyline({ { n, 0 }, { n, 1 } }, "muted")
        end, { animate = true })"#;
        let (tx, _rx) = std::sync::mpsc::channel();
        let (engine, commands) = EngineHandle::capturing(tx);
        let mut app = app_with(code, engine);
        let mut terminal = terminal();
        app.paint(&mut terminal).unwrap();
        draws_of(&commands);

        app.dispatch(UserCommand::Map(ttymap_engine::map::MapAction::PanLeft));
        let lon = app.map_state.center().lon;
        app.paint(&mut terminal).unwrap();
        assert_eq!(
            draws_of(&commands),
            [(lon, vec![1.0]), (lon, vec![2.0])],
            "the key's Draw with the last tick's line, then the new tick's"
        );
    }

    #[test]
    fn a_3d_view_is_drawn_again_when_the_clocks_minute_turns() {
        for (mode, again) in [("2d", 0), ("3d", 1)] {
            let plugin = format!(r#"ttymap.map.set_camera{{ mode = "{mode}" }}"#);
            let (tx, _rx) = std::sync::mpsc::channel();
            let (engine, commands) = EngineHandle::capturing(tx);
            let mut app = app_with(&plugin, engine);
            let mut terminal = terminal();
            let draws = |commands: &std::sync::mpsc::Receiver<EngineCommand>| {
                commands
                    .try_iter()
                    .filter_map(|c| match c {
                        EngineCommand::Draw { time, .. } => Some(time),
                        _ => None,
                    })
                    .collect::<Vec<_>>()
            };
            app.paint(&mut terminal).unwrap();
            draws(&commands);
            app.paint(&mut terminal).unwrap();
            assert!(draws(&commands).is_empty(), "{mode}: nothing changed");

            app.drawn_for -= 60.0;
            app.paint(&mut terminal).unwrap();
            let got = draws(&commands);
            assert_eq!(got.len(), again, "{mode}: {got:?}");
            assert!(got.iter().all(|&t| t == app.drawn_for));
        }
    }

    #[test]
    fn a_still_3d_view_is_drawn_again_only_while_its_weather_moves() {
        let plugin = r#"ttymap.map.set_camera{ mode = "3d" }"#;
        let (tx, _rx) = std::sync::mpsc::channel();
        let (engine, commands) = EngineHandle::capturing(tx);
        let mut app = app_with(plugin, engine);
        let mut terminal = terminal();
        let draws = || {
            let draw = |c: &EngineCommand| matches!(c, EngineCommand::Draw { .. });
            commands.try_iter().filter(draw).count()
        };
        app.paint(&mut terminal).unwrap();
        draws();
        let frame = |moving| {
            let mut f = MapFrame::new(Vec::new(), 0, 0);
            f.moving = moving;
            Some(Arc::new(f))
        };
        for (moving, again) in [(false, 0), (true, 1)] {
            app.map_frame = frame(moving);
            app.drawn_at -= Duration::from_secs(1);
            app.paint(&mut terminal).unwrap();
            assert_eq!(draws(), again, "moving: {moving}");
        }
        let due = app.weather_due().expect("the next frame");
        assert!(due > Duration::ZERO && due <= WEATHER_INTERVAL, "{due:?}");
        app.map_frame = frame(false);
        assert_eq!(app.weather_due(), None);
    }

    #[test]
    fn the_engine_gets_a_plugins_weather_until_its_handle_goes() {
        let plugin = r#"held = ttymap.map.set_weather{ cloud = 0.5, visibility = 800 }"#;
        let (tx, _rx) = std::sync::mpsc::channel();
        let (engine, commands) = EngineHandle::capturing(tx);
        let mut app = app_with(plugin, engine);
        let sent = || {
            commands
                .try_iter()
                .filter_map(|c| match c {
                    EngineCommand::SetWeather(w) => Some(w),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        let set = ttymap_engine::config::Weather {
            cloud: 0.5,
            visibility: Some(800.0),
            ..Default::default()
        };
        app.apply_lua_ops();
        assert_eq!(sent(), [set]);
        assert_eq!(app.weather, set);
        app.lua.ctl_eval("held:remove()").unwrap();
        app.apply_lua_ops();
        assert_eq!(sent(), [Default::default()]);
        assert_eq!(app.weather, Default::default());
    }

    #[test]
    fn a_3d_view_is_drawn_for_the_clock_a_plugin_holds() {
        let plugin = r#"ttymap.map.set_camera{ mode = "3d" }
        held = ttymap.set_clock{ at = 1797822000, rate = 0 }"#;
        let (tx, _rx) = std::sync::mpsc::channel();
        let (engine, commands) = EngineHandle::capturing(tx);
        let mut app = app_with(plugin, engine);
        let mut terminal = terminal();
        let draws = |commands: &std::sync::mpsc::Receiver<EngineCommand>| {
            commands
                .try_iter()
                .filter_map(|c| match c {
                    EngineCommand::Draw { time, clock, .. } => Some((time, clock)),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        app.paint(&mut terminal).unwrap();
        let got = draws(&commands);
        assert!(!got.is_empty());
        assert!(
            got.iter()
                .all(|&(t, c)| c == Some(1_797_822_000.0) && t > 1_797_822_000.0),
            "{got:?}"
        );
        app.drawn_for -= 3600.0;
        app.paint(&mut terminal).unwrap();
        assert_eq!(draws(&commands).len(), 1, "the minute turned");
        for _ in 0..3 {
            app.paint(&mut terminal).unwrap();
        }
        assert!(draws(&commands).is_empty(), "a stopped clock draws nothing");

        app.lua
            .ctl_eval("ttymap.set_clock{ at = 1797822000 + 120, rate = 0 }; return true")
            .unwrap();
        app.paint(&mut terminal).unwrap();
        let got = draws(&commands);
        assert_eq!(got.len(), 1, "{got:?}");
        assert_eq!(got[0].1, Some(1_797_822_120.0));
        assert_eq!(app.lua.clock_turns_in(), None, "stopped");
        app.lua.ctl_eval("held:remove()").unwrap();
        assert!(app.lua.held_clock().is_some(), "an older hold");
    }

    #[test]
    fn a_clock_too_slow_or_too_far_for_a_wait_wakes_nothing_and_draws() {
        for spec in [
            "at = 1797822001, rate = 1e-20",
            "at = 1797822001, rate = -1e-300",
            "at = 1e300, rate = 1e300",
            "at = -1e300, rate = -1e300",
            "at = 1.7e308, rate = 1e308",
        ] {
            let plugin = format!(
                r#"ttymap.map.set_camera{{ mode = "3d" }}
                held = ttymap.set_clock{{ {spec} }}"#
            );
            let (tx, _rx) = std::sync::mpsc::channel();
            let (engine, _commands) = EngineHandle::capturing(tx);
            let mut app = app_with(&plugin, engine);
            let mut terminal = terminal();
            assert_eq!(app.lua.clock_turns_in(), None, "{spec}");
            app.paint(&mut terminal).unwrap();
            app.lua.set_now(Instant::now() + Duration::from_secs(2));
            app.paint(&mut terminal).unwrap();
            assert_eq!(app.lua.clock_turns_in(), None, "{spec}");
        }
    }

    #[test]
    fn kept_marks_cross_to_the_engine_once_per_change() {
        let plugin = r#"local set
        local frames = 0
        ttymap.on_tick(function()
            frames = frames + 1
            if not set then
                set = ttymap.map.add_marks{ { lon = 1, lat = 2, glyph = "x" } }
            elseif frames == 3 then
                set:set{ { lon = 3, lat = 4, glyph = "y" }, { lon = 5, lat = 6, glyph = "z" } }
            end
        end)"#;
        let (tx, _rx) = std::sync::mpsc::channel();
        let (engine, commands) = EngineHandle::capturing(tx);
        let mut app = app_with(plugin, engine);
        app.overlay = OverlayThrottle::new(std::time::Duration::ZERO);
        let mut terminal = terminal();
        let mut sent = Vec::new();
        for _ in 0..6 {
            app.paint(&mut terminal).unwrap();
            for c in commands.try_iter() {
                match c {
                    EngineCommand::Put {
                        object: Object::Marks(marks),
                        ..
                    } => sent.push(marks.len()),
                    EngineCommand::Draw { .. } => {}
                    c => panic!("{c:?}"),
                }
            }
        }
        assert_eq!(sent, [1, 2], "the set, then its replacement, once each");
    }

    #[test]
    fn engine_error_notify_formats_with_error_level() {
        let Event::Notify { message, level } = engine_error_notify("tile fetch failed".into());
        assert_eq!(message, "Engine error: tile fetch failed");
        assert_eq!(level, Level::Error);
    }

    #[test]
    fn two_set_cameras_in_one_tick_keep_both_axes() {
        let (tx, _rx) = std::sync::mpsc::channel();
        let mut app = app_with(
            "ttymap.map.set_camera{ lon = 10 } ttymap.map.set_camera{ lat = 20 }",
            EngineHandle::detached(tx),
        );
        app.apply_lua_ops();
        let center = app.map_state.center();
        assert_eq!((center.lon, center.lat), (10.0, 20.0));
    }

    #[test]
    fn a_flight_after_follow_cancels_the_follower_before_its_first_set() {
        use ttymap_engine::map::Driver;
        let code = r#"
            log = {}
            f = ttymap.map.follow({ on_cancel = function() log[#log + 1] = "follower" end })
            ttymap.map.fly({ lon = 50, lat = 10 }, {
                on_cancel = function() log[#log + 1] = "flight" end,
            })"#;
        let (tx, _rx) = std::sync::mpsc::channel();
        let mut app = app_with_libs(code, EngineHandle::detached(tx));
        app.apply_lua_ops();
        app.lua.ctl_eval("f:set({ zoom = 8 })").unwrap();
        app.apply_lua_ops();
        app.advance_camera(0.1);
        assert_eq!(app.map_state.driver(), Driver::Flight);
        assert_eq!(
            app.lua.ctl_eval("return log").unwrap(),
            serde_json::json!(["follower"])
        );
    }

    #[test]
    fn a_follower_release_comes_before_the_move_that_ends_it() {
        use ttymap_engine::map::{Driver, MapAction};
        let code = r#"
            function start()
                f = ttymap.map.follow({ release = { zoom = 16 } })
                f:set({ heading = 10, zoom = 17 })
            end"#;
        let (tx, _rx) = std::sync::mpsc::channel();
        let mut app = app_with_libs(code, EngineHandle::detached(tx));
        let follow = |app: &mut App| {
            app.lua.ctl_eval("start()").unwrap();
            app.apply_lua_ops();
            assert_eq!(app.map_state.driver(), Driver::Follow);
            assert_eq!(app.map_state.zoom(), 17.0);
        };

        follow(&mut app);
        app.dispatch(UserCommand::Map(MapAction::FaceNorth));
        assert_eq!(app.map_state.zoom(), 16.0, "a move without a zoom");

        follow(&mut app);
        app.dispatch(UserCommand::Map(MapAction::ResetPosition));
        assert_eq!(app.map_state.zoom(), 3.0, "a move with its own zoom");

        follow(&mut app);
        app.lua
            .ctl_eval(
                r#"local _ = ttymap.map.fly({ lon = 5, lat = 5, zoom = 6 }, { duration = 1 })"#,
            )
            .unwrap();
        app.apply_lua_ops();
        app.advance_camera(2.0);
        assert_eq!(app.map_state.zoom(), 6.0, "a flight");
    }

    #[test]
    fn a_key_cancels_a_flight_from_lua() {
        use ttymap_engine::map::{Driver, MapAction};
        let fly = r#"
            log = {}
            ttymap.map.fly({ lon = 50, lat = 10 }, {
                duration = 1,
                on_done = function() log[#log + 1] = "done" end,
                on_cancel = function()
                    log[#log + 1] = "cancel at " .. math.floor(ttymap.map.camera().lon)
                end,
            })"#;
        let (tx, _rx) = std::sync::mpsc::channel();
        let mut app = app_with_libs(fly, EngineHandle::detached(tx));
        app.apply_lua_ops();
        assert_eq!(app.map_state.driver(), Driver::Flight);
        app.advance_camera(0.5);
        let lon = app.map_state.center().lon;
        assert!(lon > 0.0 && lon < 50.0, "{lon}");
        app.dispatch(UserCommand::Map(MapAction::PanRight));
        assert_eq!(app.map_state.driver(), Driver::User);
        assert!(!app.map_state.easing());
        app.advance_camera(1.0);
        assert_eq!(
            app.lua.ctl_eval("return log").unwrap(),
            serde_json::json!([format!("cancel at {}", app.map_state.center().lon.floor())])
        );
    }

    #[test]
    fn a_follower_keeps_the_center_through_a_zoom_and_yields_to_a_pan() {
        use ttymap_engine::map::{Driver, MapAction};
        let follower = r#"
            function start()
                local f = ttymap.map.follow({
                    on_cancel = function() ttymap.notify("yielded") end,
                })
                handle = ttymap.on_tick(function(_map, dt)
                    local cam = ttymap.map.camera()
                    f:set({ lon = cam.lon + 9 * dt, lat = cam.lat })
                end)
                ttymap.notify("following")
            end"#;
        let (tx, _rx) = std::sync::mpsc::channel();
        let mut app = app_with_libs(follower, EngineHandle::detached(tx));
        let mut terminal = terminal();
        // The first tick's dt is 0.
        app.paint(&mut terminal).unwrap();
        app.lua.ctl_eval("start()").unwrap();
        let notes = |app: &mut App| -> Vec<String> {
            app.apply_lua_ops();
            std::mem::take(&mut app.pending_events)
                .into_iter()
                .map(|Event::Notify { message, .. }| message)
                .collect()
        };
        assert_eq!(notes(&mut app), ["following"]);
        let lon = app.map_state.center().lon;
        std::thread::sleep(Duration::from_millis(20));
        app.paint(&mut terminal).unwrap();
        assert_eq!(app.map_state.driver(), Driver::Follow);
        assert!(app.map_state.center().lon > lon);

        app.dispatch(UserCommand::Map(MapAction::ZoomBy(1)));
        app.dispatch(UserCommand::Map(MapAction::Rotate(1)));
        let lon = app.map_state.center().lon;
        std::thread::sleep(Duration::from_millis(20));
        app.paint(&mut terminal).unwrap();
        assert!(
            app.map_state.center().lon > lon,
            "stopped by a zoom or turn"
        );

        app.dispatch(UserCommand::Map(MapAction::PanUp));
        assert_eq!(app.map_state.driver(), Driver::User);
        assert_eq!(notes(&mut app), ["yielded"]);
        let here = app.map_state.center();
        std::thread::sleep(Duration::from_millis(20));
        app.paint(&mut terminal).unwrap();
        assert_eq!(app.map_state.center(), here);
    }

    #[test]
    fn a_follower_that_takes_the_mouse_keeps_the_camera_through_it() {
        use ttymap_engine::map::{Driver, MapAction};
        let follower = r#"
            log = {}
            function start(take)
                f = ttymap.map.follow({
                    on_cancel = function() log[#log + 1] = "yielded" end,
                    on_mouse = take and function(m)
                        log[#log + 1] = m.wheel or string.format("%.1f %.1f", m.turn, m.tilt)
                    end or nil,
                })
                f:set({ lon = 10, zoom = 12 })
            end"#;
        let (tx, _rx) = std::sync::mpsc::channel();
        let mut app = app_with_libs(follower, EngineHandle::detached(tx));
        app.lua.ctl_eval("start(true)").unwrap();
        app.apply_lua_ops();
        let at = (app.map_state.center(), app.map_state.zoom());
        let wheel = |dir| {
            UserCommand::Map(MapAction::ZoomAt {
                anchor_dx: 5.0,
                anchor_dy: 2.0,
                dir,
            })
        };
        let drag = |secondary| {
            UserCommand::Map(MapAction::Drag {
                dx: 2,
                dy: -1,
                secondary,
            })
        };
        for msg in [wheel(1), wheel(-1), drag(false), drag(true)] {
            app.dispatch(msg);
        }
        app.dispatch(UserCommand::CursorMoved(3, 4));
        assert_eq!(app.map_state.driver(), Driver::Follow);
        assert_eq!((app.map_state.center(), app.map_state.zoom()), at);
        assert_eq!(app.cursor, Some((3, 4)));
        let (cols, rows) = (
            app.map_state.width() as f64 / 2.0,
            app.map_state.height() as f64 / 4.0,
        );
        let step = format!("{:.1} {:.1}", -2.0 * 360.0 / cols, 90.0 / rows);
        assert_eq!(
            app.lua.ctl_eval("return log").unwrap(),
            serde_json::json!([1, -1, step, step])
        );

        app.lua.ctl_eval("f:stop() log = {} start(false)").unwrap();
        app.apply_lua_ops();
        app.dispatch(wheel(1));
        assert_eq!(app.map_state.driver(), Driver::User);
        app.report_camera_ends();
        assert_eq!(
            app.lua.ctl_eval("return log").unwrap(),
            serde_json::json!(["yielded"])
        );
    }

    #[test]
    fn the_wheel_zooms_at_the_cursor_on_the_screen_of_the_last_resize() {
        use ttymap_shared::input::{MouseEvent, MouseKind};
        let (tx, rx) = std::sync::mpsc::channel();
        let mut app = app_with("", EngineHandle::detached(tx.clone()));
        app.dispatch(UserCommand::Resize(100, 30));
        let at = app.map_state.center();
        let wheel = Input::Mouse(MouseEvent {
            kind: MouseKind::ScrollUp,
            column: 50,
            row: 15,
            modifiers: KeyModifiers::NONE,
        });
        app.handle_input(wheel, &tx);
        while let Ok(event) = rx.try_recv() {
            app.handle_event(event, &tx);
        }
        assert_eq!(app.cursor, Some((50, 15)));
        assert_eq!(app.map_state.center(), at, "the middle of 100x30 stays put");
        assert_eq!(app.size, (100, 30));
    }

    #[test]
    fn the_dot_aspect_is_read_at_start_and_on_each_resize() {
        use std::sync::atomic::{AtomicU64, Ordering};
        static ASPECT: AtomicU64 = AtomicU64::new(0);
        fn read() -> f64 {
            f64::from_bits(ASPECT.load(Ordering::Relaxed))
        }
        let (tx, _rx) = std::sync::mpsc::channel();
        let mut app = app_with("", EngineHandle::detached(tx));
        assert_eq!(app.map_state.viewport().aspect, 1.0);
        ASPECT.store(1.1_f64.to_bits(), Ordering::Relaxed);
        app.read_dot_aspect(read);
        assert_eq!(app.map_state.viewport().aspect, 1.1);
        ASPECT.store(1.2_f64.to_bits(), Ordering::Relaxed);
        app.dispatch(UserCommand::Resize(100, 30));
        assert_eq!(app.map_state.viewport().aspect, 1.2);
    }

    #[test]
    fn opt_render_style_says_the_style_the_map_is_drawn_in() {
        super::ui::tests::use_test_runtime();
        let style = |app: &App| app.lua.ctl_eval("return ttymap.opt.render.style").unwrap();
        // As `--style bright` starts it: init.lua left the option at "dark".
        let (lua, config, keymap) =
            ttymap_lua::build_subsystem(Config::default(), Some("")).expect("build");
        let map_state = MapState::new(
            ttymap_engine::map::state::MapStateOptions {
                initial_lon: 0.0,
                initial_lat: 0.0,
                initial_zoom: Some(3.0),
                zoom_step: 1.0,
                max_zoom: 18.0,
            },
            160,
            96,
        );
        let (tx, _rx) = std::sync::mpsc::channel();
        let mut app = App::new(
            config,
            keymap,
            ThemeId::Bright,
            map_state,
            EngineHandle::detached(tx),
            Vec::new(),
            lua,
        );
        assert_eq!(style(&app), "bright");
        app.dispatch(UserCommand::SetTheme(ThemeId::Dark));
        assert_eq!(style(&app), "dark");
    }
}
