//! Runtime handle to the Lua subsystem.
//!
//! Bundle of Rc/Arc fields Dispatcher holds so it can reach the
//! Lua-side state it needs (drain ops, sync per-plugin view
//! mirrors, tick on draw, mirror the latest frame, set the tile
//! attribution string).
//!
//! Event publishing is not part of this surface. The [`EventBus`]
//! lives next to LuaHandle in [`crate::LuaSubsystem`] and is
//! held directly by App; Dispatcher accumulates events into a
//! buffer App drains and publishes (#334).
//!
//! [`EventBus`]: ttymap_shared::event::EventBus

use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use crate::MapApi;
use crate::host::ViewMirror;
use crate::host::{LuaHostHandles, LuaHostShared};
use crate::tick::TickRegistry;
use ttymap_engine::map::render::frame::MapFrame;
use ttymap_engine::map::render::objects::ObjectOp;
use ttymap_engine::map::render::view3d::World;
use ttymap_tui::compositor::Compositor;
use ttymap_tui::compositor::op::{Op, OpsBuffer};
use ttymap_tui::theme::UiTheme;

/// Runtime-held part of the Lua subsystem (built by
/// [`crate::build_subsystem`]).
///
/// Holds the per-frame [`TickRegistry`] (so [`Self::tick`] can fan
/// out the `tick` hook) plus the read-mostly snapshot
/// [`LuaHostShared`] that the bridge namespaces expose. App reaches
/// the typed-event bus directly via the clone stored on
/// [`crate::LuaSubsystem`].
pub struct LuaHandle {
    ticks: Rc<TickRegistry>,
    host_handles: Option<LuaHostHandles>,
    /// Shared buffer that Lua callbacks push [`Op`]s into; App
    /// drains via [`Self::drain_ops`] once per loop iteration.
    ops: OpsBuffer,
    /// Read-mostly snapshot the Lua bridge exposes via `ttymap.*`
    /// userdatas. The handle keeps a clone so App can write into
    /// shared cells (e.g. `current_frame`) through semantic methods
    /// like [`Self::set_current_frame`] without naming
    /// `LuaHostShared` directly.
    shared: Arc<LuaHostShared>,
}

/// The Lua state is never closed, so nothing a plugin holds is dropped
/// with it: stop the programs it left running.
impl Drop for LuaHandle {
    fn drop(&mut self) {
        if let Some(h) = &self.host_handles {
            h.connections.close_all();
        }
    }
}

impl LuaHandle {
    pub fn new(
        ticks: Rc<TickRegistry>,
        host_handles: Option<LuaHostHandles>,
        ops: OpsBuffer,
        shared: Arc<LuaHostShared>,
    ) -> Self {
        Self {
            ticks,
            host_handles,
            ops,
            shared,
        }
    }

    /// Take every [`Op`] enqueued by Lua callbacks since the last
    /// drain. App calls this once per loop iteration and applies
    /// each op to the compositor / dispatch path.
    pub fn drain_ops(&self) -> Vec<Op> {
        std::mem::take(&mut *self.ops.borrow_mut())
    }

    /// Move the core's clock, which `on_tick`'s `dt` and `ttymap.now()`
    /// read, to `now`.
    pub fn set_now(&self, now: std::time::Instant) {
        self.ticks.set_now(now);
    }

    /// Fire the per-frame `tick` hook against a live [`MapApi`].
    /// Called by `ui::compose` once per frame after composing the map.
    /// Kept marks draw first, under what plugins draw this frame.
    pub fn tick(&self, map: &mut MapApi<'_>) {
        if let Some(h) = &self.host_handles {
            h.objects.borrow_mut().draw_flat(map);
        }
        self.ticks.dispatch(map);
    }

    /// Fire the `tick` hook of subscribers that also run before the
    /// first map frame, against a [`MapApi::without_frame`].
    pub fn tick_before_map(&self, map: &mut MapApi<'_>) {
        self.ticks.dispatch_before_map(map);
    }

    /// When the core's clock, `ttymap.now()`, reads zero.
    pub fn epoch(&self) -> std::time::Instant {
        self.ticks.epoch()
    }

    /// The world's time, unix seconds: `ttymap.clock()`.
    pub fn clock(&self) -> f64 {
        self.ticks.clock()
    }

    /// The world's time while a plugin holds the clock.
    pub fn held_clock(&self) -> Option<f64> {
        self.ticks.held_clock()
    }

    /// How long until the world's clock, held and running, turns its
    /// next minute; `None` too when that wait does not fit a `Duration`.
    pub fn clock_turns_in(&self) -> Option<std::time::Duration> {
        self.ticks
            .clock_turns_in()
            .and_then(|s| std::time::Duration::try_from_secs_f64(s).ok())
    }

    /// Whether an `on_tick` subscriber asked for frames at the paint
    /// rate (`{ animate = true }`).
    pub fn animating(&self) -> bool {
        self.ticks.animating()
    }

    /// The tick's cost and each plugin's, as the control socket's
    /// `stats` answers: what `ttymap.frame.tick_stats{ plugins = true }`
    /// returns.
    pub fn stats(&self) -> serde_json::Value {
        self.ticks.stats_json()
    }

    /// Mirror the latest [`MapFrame`] into the shared cells that
    /// `ttymap.frame.to_ansi()` and `ttymap.world` read from. App calls
    /// this on every `AppEvent::FrameReady`.
    pub fn set_current_frame(&self, frame: Arc<MapFrame>) {
        if let Ok(mut slot) = self.shared.world.lock() {
            *slot = Arc::new(World::new(&frame));
        }
        if let Ok(mut slot) = self.shared.current_frame.lock() {
            *slot = Some(frame);
        }
    }

    /// Set the tile provider's attribution string the
    /// `ttymap.tile.attribution()` Lua surface returns. Called by
    /// the binary once at startup, after the tile cache spins up
    /// (the engine config — which determines the active backend's
    /// attribution — comes from the Lua bootstrap, so the cell is
    /// populated post-`build_subsystem`).
    pub fn set_attribution(&self, attribution: Option<String>) {
        self.shared.set_attribution(attribution);
    }

    /// Say whether this run was started by a script, for
    /// `ttymap.scripted()`. Called by the binary once its flags are read.
    pub fn set_scripted(&self, scripted: bool) {
        self.shared.scripted.store(scripted, Ordering::Relaxed);
    }

    /// Keep `ttymap.opt.render.style` the style the map is drawn in, which
    /// `--style` and a theme change set past `init.lua`.
    pub fn set_style(&self, style: &str) {
        let render = self.lua().and_then(|lua| {
            let opt = lua
                .globals()
                .get::<mlua::Table>("ttymap")
                .ok()?
                .get::<mlua::Table>("opt")
                .ok()?;
            opt.get::<mlua::Table>("render").ok()
        });
        if let Some(render) = render {
            let _ = render.set("style", style);
        }
    }

    /// Mirror the focused window for `ttymap.window.focused()`, which the
    /// palette leaves as it was, and whether the windows are hidden.
    pub fn sync_focus(&self, compositor: &Compositor) {
        self.shared
            .windows_hidden
            .store(compositor.windows_hidden(), Ordering::Relaxed);
        if let Some(focused) = compositor.focused_window()
            && let Ok(mut slot) = self.shared.focused_window.lock()
        {
            *slot = focused;
        }
    }

    /// A control request's params as its method takes them, or why it
    /// can't be run.
    pub fn ctl_check(
        &self,
        method: &str,
        params: serde_json::Value,
    ) -> Result<serde_json::Value, String> {
        match self.host_handles.as_ref() {
            Some(h) => h.ctl.check(method, params),
            None => crate::api::ctl::CtlHandlers::default().check(method, params),
        }
    }

    /// The control socket's methods, built in or from Lua.
    pub fn ctl_methods(&self) -> serde_json::Value {
        match self.host_handles.as_ref() {
            Some(h) => h.ctl.methods(),
            None => crate::api::ctl::CtlHandlers::default().methods(),
        }
    }

    /// Hand a control request to the Lua handler named `method`.
    /// Returns the reply unused when there is none.
    pub fn ctl_call(
        &self,
        method: &str,
        params: &serde_json::Value,
        reply: std::sync::mpsc::Sender<ttymap_tui::app_event::ControlReply>,
    ) -> Result<(), std::sync::mpsc::Sender<ttymap_tui::app_event::ControlReply>> {
        match self.host_handles.as_ref() {
            Some(h) => h.ctl.call(method, params, reply),
            None => Err(reply),
        }
    }

    pub(crate) fn lua(&self) -> Option<mlua::Lua> {
        self.host_handles.as_ref()?.ctl.lua()
    }

    /// Run a Lua chunk from the control socket.
    pub fn ctl_eval(&self, code: &str) -> ttymap_tui::app_event::ControlReply {
        self.host_handles
            .as_ref()
            .ok_or("lua: no Lua runtime")?
            .ctl
            .eval(code)
    }

    /// Run the callbacks of the flights and followers that ended. Call
    /// it after [`Self::sync_view`], so they see where the camera is.
    pub fn camera_ended(&self, ended: &[(u64, ttymap_engine::map::Ended)]) {
        if let Some(handles) = &self.host_handles {
            handles.drivers.ended(ended);
        }
    }

    /// Hand `mouse` to the follower `id` if it takes the mouse. Returns
    /// whether it did.
    pub fn follower_mouse(&self, id: u64, mouse: ttymap_engine::map::FollowMouse) -> bool {
        self.host_handles
            .as_ref()
            .is_some_and(|h| h.drivers.mouse(id, mouse))
    }

    /// Whether objects changed since the last [`Self::take_object_ops`].
    pub fn objects_unsent(&self) -> bool {
        self.host_handles
            .as_ref()
            .is_some_and(|h| h.objects.borrow().has_unsent())
    }

    /// What changed in the objects since the last call, for the next
    /// draw, colors resolved in `theme`.
    pub fn take_object_ops(&self, theme: &UiTheme) -> Vec<ObjectOp> {
        self.host_handles
            .iter()
            .flat_map(|h| h.objects.borrow_mut().take_ops(theme))
            .collect()
    }

    /// Send every object again with the next draw: the engine restarted
    /// or the theme changed.
    pub fn resend_objects(&self) {
        if let Some(h) = &self.host_handles {
            h.objects.borrow_mut().resend();
        }
    }

    /// Refresh the view mirror `ttymap.map.camera()` reads from.
    /// Called by `App::request_map_redraw` on every redraw request.
    pub fn sync_view(&self, view: ViewMirror) {
        if let Some(handles) = &self.host_handles
            && let Ok(mut cell) = handles.view.lock()
        {
            *cell = view;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ttymap_shared::key::KeyEvent;
    use ttymap_tui::compositor::{
        Component, Placement,
        window::{RenderWindow, Window},
    };

    struct Fake(&'static str, Placement);

    impl Component for Fake {
        fn handle_key(&mut self, _: KeyEvent, _: &mut Window) {}
        fn render(&self, _: &mut RenderWindow) {}
        fn keys(&self) -> Vec<(String, String)> {
            vec![("q".into(), "close".into())]
        }
        fn name(&self) -> &'static str {
            self.0
        }
        fn placement(&self) -> Placement {
            self.1
        }
    }

    /// What `ttymap.window.focused()` gives after each step.
    struct Focus(LuaHandle, mlua::Lua);

    impl Focus {
        fn new() -> Self {
            let vm = crate::test_support::Vm::install(crate::new_lua(), None);
            Self(vm.handle(), vm.lua)
        }

        fn focused(&self, compositor: &Compositor) -> String {
            self.0.sync_focus(compositor);
            self.1
                .load(
                    r#"
                    local f = ttymap.window.focused()
                    local out = f.name
                    for _, k in ipairs(f.keys) do out = out .. "|" .. k.key .. "=" .. k.label end
                    return out
                    "#,
                )
                .eval()
                .expect("focused")
        }
    }

    fn with_card() -> Compositor {
        let mut c = Compositor::new();
        c.push(Box::new(Fake("base", Placement::Floating)));
        c.push(Box::new(Fake("wiki", Placement::Window)));
        c
    }

    #[test]
    fn focused_reports_the_card() {
        assert_eq!(Focus::new().focused(&with_card()), "wiki|q=close");
    }

    #[test]
    fn focused_is_empty_on_the_map() {
        let focus = Focus::new();
        let mut c = with_card();
        focus.focused(&c);
        c.cycle(true);
        assert!(c.is_base_focused());
        assert_eq!(focus.focused(&c), "");
    }

    #[test]
    fn focused_keeps_its_value_under_the_palette() {
        let focus = Focus::new();
        let mut c = with_card();
        focus.focused(&c);
        c.push(Box::new(Fake("palette", Placement::Floating)));
        assert_eq!(focus.focused(&c), "wiki|q=close");
    }
}
