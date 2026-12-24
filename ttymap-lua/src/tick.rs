//! Per-frame `tick` dispatcher.
//!
//! `tick` is the only "event" whose payload (a borrowed `MapApi`)
//! can't be expressed as an [`Event`](ttymap_shared::event::Event) variant —
//! the Lua-facing `map` table has to be built inside `Lua::scope`
//! against the live ratatui buffer for that frame. That shape needs
//! `mlua` + `MapApi` from `lua/`, so the tick subscribers live in a
//! **separate** registry here (not on the [`EventBus`], which is
//! deliberately free of any `mlua` import).
//!
//! `dispatch` is called once per draw from `app::ui::compose` after
//! composing the map frame.
//!
//! # Clock
//!
//! `dt` and `ttymap.now()` read the core's clock, which only moves when
//! the loop passes it a time ([`TickRegistry::set_now`]). Nothing here
//! reads the system clock for them, so tests and a headless or fast
//! replay decide what time it is.
//!
//! `ttymap.clock()` is the world's time, unix seconds: the wall clock
//! until a plugin sets it ([`TickRegistry::set_clock`]). Set, it runs
//! on the core's clock, so it too stands still inside a callback. Under
//! `ttymap test` the wall clock itself runs on the core's clock, from a
//! fixed time ([`fix_wall_clock`]).
//!
//! # Identity, removal, reentrancy
//!
//! Each `subscribe` call returns a monotonic `u64`. The Lua surface
//! (`EventHandle`) wraps that ID so a plugin can `:remove()` itself
//! later. Dispatch is **ID snapshot + per-call lookup** — the same
//! pattern the [`EventBus`] uses — so a callback may call
//! [`Self::remove`] (or `subscribe` a new entry) from inside without
//! disturbing the in-flight dispatch.
//!
//! # Cost accounting
//!
//! Every callback runs on the main thread, so one slow plugin stalls
//! input and paint for everyone. `dispatch` times each subscriber,
//! keeps per-subscriber [`TickStat`]s (exposed to Lua as
//! `ttymap.frame.tick_stats()`), and warns — at most once per
//! [`WARN_INTERVAL`] per subscriber — when one exceeds
//! [`TICK_BUDGET`]. Nothing is killed or disabled: a runaway callback
//! can't be preempted without cooperative yield points, so this is
//! observability only.
//!
//! It also owns the [`PluginStats`] every callback kind charges, as the
//! map tick is what closes a plugin's frame.
//!
//! [`EventBus`]: ttymap_shared::event::EventBus

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use mlua::{Lua, RegistryKey};

use crate::MapApi;
use crate::api::draw;
use crate::plugin_stats::{Part, PluginId, PluginStats};

/// One frame at 60 fps. A single subscriber, or the whole tick
/// fan-out, taking longer than this drops frames.
pub const TICK_BUDGET: Duration = Duration::from_millis(16);

/// Minimum gap between two over-budget warnings for the same source,
/// so a consistently slow plugin logs a summary instead of a line
/// per frame.
const WARN_INTERVAL: Duration = Duration::from_secs(10);

/// Weight of the newest sample in [`TickStat::avg`].
const AVG_ALPHA: f64 = 0.1;

/// Running cost of one tick source (a subscriber, or the whole
/// fan-out).
#[derive(Clone, Debug, Default)]
pub struct TickStat {
    /// Duration of the most recent call.
    pub last: Duration,
    /// Exponential moving average of the call duration.
    pub avg: Duration,
    /// Longest call seen.
    pub max: Duration,
    /// Number of calls.
    pub calls: u64,
    /// Number of calls longer than [`TICK_BUDGET`].
    pub over_budget: u64,
}

impl TickStat {
    fn record(&mut self, elapsed: Duration) {
        self.avg = if self.calls == 0 {
            elapsed
        } else {
            self.avg.mul_f64(1.0 - AVG_ALPHA) + elapsed.mul_f64(AVG_ALPHA)
        };
        self.last = elapsed;
        self.max = self.max.max(elapsed);
        self.calls += 1;
        if elapsed > TICK_BUDGET {
            self.over_budget += 1;
        }
    }
}

/// Rate limiter for over-budget warnings: counts overruns between
/// warnings and reports when [`WARN_INTERVAL`] has passed.
#[derive(Default)]
struct BudgetWarner {
    last_warn: Option<Instant>,
    overruns_since_warn: u64,
}

impl BudgetWarner {
    /// Count one overrun. Returns the number of overruns to report
    /// when a warning is due now.
    fn overrun(&mut self, now: Instant) -> Option<u64> {
        self.overruns_since_warn += 1;
        if self
            .last_warn
            .is_some_and(|t| now.duration_since(t) < WARN_INTERVAL)
        {
            return None;
        }
        self.last_warn = Some(now);
        Some(std::mem::take(&mut self.overruns_since_warn))
    }
}

/// One subscriber's entry in [`TickRegistry::stats`].
#[derive(Clone, Debug)]
pub struct SubscriberStat {
    /// Where the callback was defined, e.g. `plugin/info.lua:138`.
    pub label: String,
    pub stat: TickStat,
}

/// Snapshot returned by [`TickRegistry::stats`].
#[derive(Clone, Debug, Default)]
pub struct TickStats {
    /// The whole fan-out per dispatch.
    pub total: TickStat,
    /// Per subscriber, in registration order.
    pub subscribers: Vec<SubscriberStat>,
}

/// One subscriber to the per-frame `tick` — a Lua callback paired
/// with the Lua VM it was registered from.
struct TickSubscriber {
    id: u64,
    lua: Lua,
    callback: RegistryKey,
    label: String,
    plugin: PluginId,
    /// Also fires before the first map frame.
    before_map: bool,
    /// Asks the loop for a frame at the paint rate while subscribed.
    animate: bool,
    stat: TickStat,
    warner: BudgetWarner,
}

/// `plugin/<name>.lua:<line>` for a callback defined in a runtime
/// file; falls back to Lua's `short_src` for anything else.
fn callback_label(f: &mlua::Function) -> String {
    let info = f.info();
    let src = info
        .source
        .as_deref()
        .and_then(|s| s.strip_prefix('@'))
        .map(|path| match path.rfind("/lua/") {
            Some(i) => path[i + "/lua/".len()..].to_string(),
            None => path.to_string(),
        })
        .or(info.short_src)
        .unwrap_or_else(|| "?".to_string());
    match info.line_defined {
        Some(line) => format!("{src}:{line}"),
        None => src,
    }
}

/// The core's clock: the time the loop last passed in, never going back.
struct Clock {
    epoch: Instant,
    now: Cell<Instant>,
}

impl Default for Clock {
    fn default() -> Self {
        let now = Instant::now();
        Self {
            epoch: now,
            now: Cell::new(now),
        }
    }
}

fn wall_now() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64())
}

static FIXED_WALL: std::sync::OnceLock<f64> = std::sync::OnceLock::new();

/// For `ttymap test`: in this process the wall clock of every registry
/// reads unix seconds `at` when it is made, then moves with its core's
/// clock.
pub fn fix_wall_clock(at: f64) {
    let _ = FIXED_WALL.set(at);
}

/// What `ttymap.on_tick`'s `opts` ask of a subscriber.
#[derive(Clone, Copy, Debug, Default)]
pub struct TickOpts {
    /// Also fire before the first map frame.
    pub before_map: bool,
    /// Keep the loop painting at its full rate, map frames included,
    /// for as long as the subscriber stays.
    pub animate: bool,
}

/// Lua-only registry of per-frame `tick` callbacks.
///
/// Held by [`crate::LuaHandle`] (which calls [`Self::dispatch`]
/// once per draw) and by the `ttymap.on_tick` install
/// site (which calls [`Self::subscribe`]). The Lua-facing handle returned to plugins
/// targets [`Self::remove`].
#[derive(Default)]
pub struct TickRegistry {
    subscribers: RefCell<Vec<TickSubscriber>>,
    next_id: AtomicU64,
    total: RefCell<TickStat>,
    total_warner: RefCell<BudgetWarner>,
    clock: Clock,
    last_dispatch: Cell<Option<Instant>>,
    /// Kept apart so the first map frame still gets `dt` 0.
    last_before_map: Cell<Option<Instant>>,
    plugins: Rc<PluginStats>,
    world: Cell<Option<World>>,
}

/// The world's time a plugin set: unix seconds `at` when the core's
/// clock read `since`, running `rate` times as fast.
#[derive(Clone, Copy, Debug)]
struct World {
    at: f64,
    since: f64,
    rate: f64,
    id: u64,
}

impl TickRegistry {
    /// Register a Lua callback. Returns a monotonic ID
    /// that can be passed to [`Self::remove`].
    pub fn subscribe(&self, lua: Lua, callback: RegistryKey) -> u64 {
        self.subscribe_with(lua, callback, TickOpts::default())
    }

    /// [`Self::subscribe`] with the options `ttymap.on_tick` takes.
    pub fn subscribe_with(&self, lua: Lua, callback: RegistryKey, opts: TickOpts) -> u64 {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let f = lua.registry_value::<mlua::Function>(&callback).ok();
        let label = f.as_ref().map_or_else(|| "?".to_string(), callback_label);
        let plugin = self.plugins.caller(&lua, f.as_ref());
        self.subscribers.borrow_mut().push(TickSubscriber {
            id,
            lua,
            callback,
            label,
            plugin,
            before_map: opts.before_map,
            animate: opts.animate,
            stat: TickStat::default(),
            warner: BudgetWarner::default(),
        });
        id
    }

    /// Move the core's clock to `now`; an earlier time is ignored.
    pub fn set_now(&self, now: Instant) {
        if now > self.clock.now.get() {
            self.clock.now.set(now);
        }
    }

    /// The core's clock in seconds, as `ttymap.now()` gives it. Its zero
    /// is when the registry was made; only differences mean anything.
    pub fn now_secs(&self) -> f64 {
        self.clock
            .now
            .get()
            .duration_since(self.clock.epoch)
            .as_secs_f64()
    }

    /// The world's time in unix seconds, as `ttymap.clock()` gives it.
    pub fn clock(&self) -> f64 {
        self.held_clock().unwrap_or_else(|| match FIXED_WALL.get() {
            Some(at) => at + self.now_secs(),
            None => wall_now(),
        })
    }

    /// When the core's clock reads zero.
    pub fn epoch(&self) -> Instant {
        self.clock.epoch
    }

    /// The world's time while a plugin holds the clock.
    pub fn held_clock(&self) -> Option<f64> {
        let w = self.world.get()?;
        Some(w.at + w.rate * (self.now_secs() - w.since))
    }

    /// Hold the world's clock at `at` (where it is when `None`),
    /// running `rate` times as fast, until [`Self::release_clock`] with
    /// the id returned or another hold.
    pub fn set_clock(&self, at: Option<f64>, rate: f64) -> u64 {
        let at = at.unwrap_or_else(|| self.clock());
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        self.world.set(Some(World {
            at,
            since: self.now_secs(),
            rate,
            id,
        }));
        id
    }

    /// Give the clock back to the wall, if hold `id` still has it.
    pub fn release_clock(&self, id: u64) {
        if self.world.get().is_some_and(|w| w.id == id) {
            self.world.set(None);
        }
    }

    /// Seconds on the core's clock until the world's clock, held,
    /// turns its next minute; `None` unheld or stopped, or so far out
    /// that a minute is lost in the time's precision.
    pub fn clock_turns_in(&self) -> Option<f64> {
        let w = self.world.get().filter(|w| w.rate != 0.0)?;
        let t = self.held_clock()?;
        let next = if w.rate > 0.0 {
            ((t / 60.0).floor() + 1.0) * 60.0
        } else {
            ((t / 60.0).ceil() - 1.0) * 60.0
        };
        let wait = (next - t) / w.rate;
        (wait > 0.0).then_some(wait)
    }

    /// What each plugin cost, charged by every kind of callback.
    pub fn plugins(&self) -> &Rc<PluginStats> {
        &self.plugins
    }

    /// Snapshot of the per-subscriber and whole-fan-out tick cost.
    pub fn stats(&self) -> TickStats {
        TickStats {
            total: self.total.borrow().clone(),
            subscribers: self
                .subscribers
                .borrow()
                .iter()
                .map(|s| SubscriberStat {
                    label: s.label.clone(),
                    stat: s.stat.clone(),
                })
                .collect(),
        }
    }

    /// [`Self::stats`] and each plugin's cost, in milliseconds, as
    /// the control socket's `stats` gives them.
    pub fn stats_json(&self) -> serde_json::Value {
        let ms = |d: Duration| d.as_secs_f64() * 1000.0;
        let stat = |s: &TickStat| {
            serde_json::json!({
                "last_ms": ms(s.last),
                "avg_ms": ms(s.avg),
                "max_ms": ms(s.max),
                "calls": s.calls,
                "over_budget": s.over_budget,
            })
        };
        let ticks = self.stats();
        let subscribers: Vec<_> = ticks
            .subscribers
            .iter()
            .map(|s| {
                let mut t = stat(&s.stat);
                t["label"] = s.label.clone().into();
                t
            })
            .collect();
        let plugins: Vec<_> = self
            .plugins
            .report()
            .into_iter()
            .map(|r| {
                let parts: serde_json::Map<_, _> = r
                    .parts
                    .iter()
                    .map(|&(part, ms, calls)| {
                        (
                            part.name().to_owned(),
                            serde_json::json!({ "ms": ms, "calls": calls }),
                        )
                    })
                    .collect();
                serde_json::json!({
                    "name": r.name,
                    "frames": r.frames,
                    "mean_ms": r.mean_ms,
                    "p95_ms": r.p95_ms,
                    "max_ms": r.max_ms,
                    "marks": r.marks,
                    "lines": r.lines,
                    "models": r.models,
                    "bytes": r.bytes,
                    "parts": parts,
                })
            })
            .collect();
        serde_json::json!({
            "budget_ms": ms(TICK_BUDGET),
            "total": stat(&ticks.total),
            "subscribers": subscribers,
            "plugins": plugins,
        })
    }

    /// Remove one subscriber by ID. Returns true if a matching entry
    /// was found and removed. Safe to call from inside a dispatched
    /// callback — the snapshot-then-lookup pattern in [`Self::dispatch`]
    /// drops its borrow before invoking the Lua function.
    pub fn remove(&self, id: u64) -> bool {
        let mut subs = self.subscribers.borrow_mut();
        let before = subs.len();
        subs.retain(|s| s.id != id);
        before != subs.len()
    }

    /// Total subscriber count.
    pub fn len(&self) -> usize {
        self.subscribers.borrow().len()
    }

    pub fn is_empty(&self) -> bool {
        self.subscribers.borrow().is_empty()
    }

    /// Whether a subscriber asked for frames at the paint rate.
    pub fn animating(&self) -> bool {
        self.subscribers.borrow().iter().any(|s| s.animate)
    }

    /// Fire every registered callback against a live `MapApi`, as
    /// `fn(map, dt)` where `dt` is the seconds the core's clock moved
    /// since the previous dispatch (0 on the first). The loop runs at 20–60 Hz, so
    /// anything that moves over time scales by `dt`, not by calls.
    ///
    /// Errors are logged + swallowed per callback so a single broken
    /// plugin can't freeze the loop. Anchored text goes on last, over
    /// every callback's marks.
    pub fn dispatch(&self, map: &mut MapApi<'_>) {
        self.dispatch_at(map, false);
    }

    /// [`Self::dispatch`] to only the subscribers that asked to fire
    /// before the first map frame, over a `map` with no frame.
    pub fn dispatch_before_map(&self, map: &mut MapApi<'_>) {
        self.dispatch_at(map, true);
    }

    fn dispatch_at(&self, map: &mut MapApi<'_>, before_map: bool) {
        let now = self.clock.now.get();
        let last = if before_map {
            &self.last_before_map
        } else {
            &self.last_dispatch
        };
        let dt = last.replace(Some(now)).map_or(0.0, |last| {
            now.saturating_duration_since(last).as_secs_f64()
        });
        if !before_map {
            self.plugins.end_frame();
        }
        let dispatch_start = Instant::now();
        let cell = RefCell::new(map);
        let ids: Vec<u64> = self
            .subscribers
            .borrow()
            .iter()
            .filter(|s| s.before_map || !before_map)
            .map(|s| s.id)
            .collect();

        // Every subscriber lives on ttymap's one VM, so one `map` table
        // serves them all.
        if let Some(lua) = ids.first().and_then(|&id| self.lua_of(id)) {
            let result: mlua::Result<()> = lua.scope(|scope| {
                let map_table = draw::make_map_table(&lua, scope, &cell)?;
                for &id in &ids {
                    self.call_subscriber(&lua, id, &map_table, &cell, dt);
                }
                Ok(())
            });
            if let Err(e) = result {
                log::warn!("lua: tick map table failed: {}", e);
            }
        }
        cell.into_inner().draw_chrome();

        let elapsed = dispatch_start.elapsed();
        self.total.borrow_mut().record(elapsed);
        log::trace!("lua: tick fan-out took {:.2} ms", ms(elapsed));
        if elapsed > TICK_BUDGET
            && let Some(n) = self.total_warner.borrow_mut().overrun(Instant::now())
        {
            log::warn!(
                "lua: tick fan-out took {:.1} ms (budget {} ms); {} over budget since last warning",
                ms(elapsed),
                TICK_BUDGET.as_millis(),
                n,
            );
        }
    }

    fn lua_of(&self, id: u64) -> Option<Lua> {
        let subs = self.subscribers.borrow();
        subs.iter().find(|s| s.id == id).map(|s| s.lua.clone())
    }

    /// Call one subscriber with `map`, timing it. Resolved under a short
    /// borrow that drops before the Lua callback runs, so the callback
    /// can call `:remove()` (or `:subscribe()` a new entry) on the
    /// registry without panicking on a re-borrow.
    fn call_subscriber(
        &self,
        lua: &Lua,
        id: u64,
        map: &mlua::Table,
        api: &RefCell<&mut MapApi<'_>>,
        dt: f64,
    ) {
        let (callback, plugin) = {
            let subs = self.subscribers.borrow();
            let Some(s) = subs.iter().find(|s| s.id == id) else {
                return;
            };
            match s.lua.registry_value::<mlua::Function>(&s.callback) {
                Ok(f) => (f, s.plugin),
                Err(e) => {
                    log::warn!("lua: tick subscriber registry lookup failed: {}", e);
                    return;
                }
            }
        };
        let at = api.borrow().drawing();
        let start = Instant::now();
        let result = self
            .plugins
            .time(plugin, Part::Tick, || callback.call::<()>((map, dt)));
        self.record_subscriber(id, start.elapsed());
        self.plugins.drew(plugin, api.borrow().drawn_since(at));
        if let Err(e) = result {
            crate::fault::report(lua, &callback, "tick subscriber", &e);
        }
    }

    /// Fold one call's duration into the subscriber's stats. A
    /// subscriber that removed itself during the call is skipped.
    fn record_subscriber(&self, id: u64, elapsed: Duration) {
        let mut subs = self.subscribers.borrow_mut();
        let Some(s) = subs.iter_mut().find(|s| s.id == id) else {
            return;
        };
        s.stat.record(elapsed);
        if elapsed > TICK_BUDGET
            && let Some(n) = s.warner.overrun(Instant::now())
        {
            log::warn!(
                "lua: tick subscriber {} took {:.1} ms (budget {} ms); {} over budget since last warning",
                s.label,
                ms(elapsed),
                TICK_BUDGET.as_millis(),
                n,
            );
        }
    }
}

fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1000.0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::fixture;
    use ttymap_engine::map::render::overlay::Overlays;

    fn lua_with_counter(global: &str) -> (mlua::Lua, mlua::RegistryKey) {
        let lua = mlua::Lua::new();
        let key = counter(&lua, global);
        (lua, key)
    }

    fn counter(lua: &mlua::Lua, global: &str) -> mlua::RegistryKey {
        lua.load(format!(
            r#"
            {global} = 0
            function tick_{global}(_map)
                {global} = {global} + 1
            end
            "#
        ))
        .exec()
        .expect("lua exec");
        let f: mlua::Function = lua.globals().get(format!("tick_{global}")).expect("get fn");
        lua.create_registry_value(f).expect("registry")
    }

    #[test]
    fn each_subscriber_fires_once_per_dispatch() {
        let (lua, key_a) = lua_with_counter("a");
        let key_b = counter(&lua, "b");

        let ticks = TickRegistry::default();
        ticks.subscribe(lua.clone(), key_a);
        ticks.subscribe(lua.clone(), key_b);

        let (mut buf, area, frame, theme) = fixture(20, 5);
        let mut sink = Overlays::default();
        let mut api = MapApi::new(&mut buf.grid, area, &frame, &theme, None, &mut sink);
        ticks.dispatch(&mut api);

        let a: i64 = lua.globals().get("a").expect("read a");
        let b: i64 = lua.globals().get("b").expect("read b");
        assert_eq!(a, 1);
        assert_eq!(b, 1);
    }

    #[test]
    fn callbacks_get_the_seconds_since_the_previous_dispatch() {
        let lua = mlua::Lua::new();
        lua.load("dts = {}; function f(_map, dt) dts[#dts + 1] = dt end")
            .exec()
            .unwrap();
        let f: mlua::Function = lua.globals().get("f").unwrap();
        let ticks = TickRegistry::default();
        ticks.subscribe(lua.clone(), lua.create_registry_value(f).unwrap());

        let (mut buf, area, frame, theme) = fixture(20, 5);
        let mut sink = Overlays::default();
        let mut api = MapApi::new(&mut buf.grid, area, &frame, &theme, None, &mut sink);
        let t0 = Instant::now();
        for ms in [0, 50, 75, 1075] {
            ticks.set_now(t0 + Duration::from_millis(ms));
            ticks.dispatch(&mut api);
        }
        let dts: Vec<f64> = lua.load("return dts").eval().unwrap();
        assert_eq!(dts, vec![0.0, 0.05, 0.025, 1.0]);
    }

    #[test]
    fn dt_is_zero_while_the_clock_stands_still() {
        let lua = mlua::Lua::new();
        lua.load("dts = {}; function f(_map, dt) dts[#dts + 1] = dt end")
            .exec()
            .unwrap();
        let f: mlua::Function = lua.globals().get("f").unwrap();
        let ticks = TickRegistry::default();
        ticks.subscribe(lua.clone(), lua.create_registry_value(f).unwrap());

        let (mut buf, area, frame, theme) = fixture(20, 5);
        let mut sink = Overlays::default();
        let mut api = MapApi::new(&mut buf.grid, area, &frame, &theme, None, &mut sink);
        let t0 = Instant::now() + Duration::from_secs(1);
        ticks.set_now(t0);
        ticks.dispatch(&mut api);
        std::thread::sleep(Duration::from_millis(20));
        ticks.dispatch(&mut api);
        ticks.set_now(t0 - Duration::from_millis(10));
        ticks.dispatch(&mut api);
        let dts: Vec<f64> = lua.load("return dts").eval().unwrap();
        assert_eq!(dts, vec![0.0, 0.0, 0.0]);
    }

    #[test]
    fn one_failing_subscriber_does_not_stop_the_others() {
        let (lua, good_key) = lua_with_counter("good");
        lua.load(r#"function bang(_map) error("boom") end"#)
            .exec()
            .unwrap();
        let bad_fn: mlua::Function = lua.globals().get("bang").unwrap();
        let bad_key = lua.create_registry_value(bad_fn).unwrap();

        let ticks = TickRegistry::default();
        ticks.subscribe(lua.clone(), bad_key);
        ticks.subscribe(lua.clone(), good_key);

        let (mut buf, area, frame, theme) = fixture(20, 5);
        let mut sink = Overlays::default();
        let mut api = MapApi::new(&mut buf.grid, area, &frame, &theme, None, &mut sink);
        ticks.dispatch(&mut api);

        let good: i64 = lua.globals().get("good").unwrap();
        assert_eq!(good, 1);
    }

    #[test]
    fn only_before_map_subscribers_fire_before_the_first_frame() {
        let (lua, key_map) = lua_with_counter("on_map");
        let key_early = counter(&lua, "early");
        let ticks = TickRegistry::default();
        ticks.subscribe(lua.clone(), key_map);
        ticks.subscribe_with(
            lua.clone(),
            key_early,
            TickOpts {
                before_map: true,
                ..TickOpts::default()
            },
        );

        let (mut buf, area, _, theme) = fixture(20, 5);
        let mut sink = Overlays::default();
        let mut api = MapApi::without_frame(&mut buf.grid, area, &theme, &mut sink, true);
        ticks.dispatch_before_map(&mut api);

        let on_map: i64 = lua.globals().get("on_map").unwrap();
        let early: i64 = lua.globals().get("early").unwrap();
        assert_eq!((on_map, early), (0, 1));
    }

    #[test]
    fn the_first_map_frame_gets_dt_zero_after_ticks_before_it() {
        let lua = mlua::Lua::new();
        lua.load("dts = {}; function f(_map, dt) dts[#dts + 1] = dt end")
            .exec()
            .unwrap();
        let f: mlua::Function = lua.globals().get("f").unwrap();
        let ticks = TickRegistry::default();
        ticks.subscribe(lua.clone(), lua.create_registry_value(f).unwrap());

        let (mut buf, area, frame, theme) = fixture(20, 5);
        let mut sink = Overlays::default();
        let t0 = Instant::now();
        {
            let mut api = MapApi::without_frame(&mut buf.grid, area, &theme, &mut sink, true);
            ticks.set_now(t0);
            ticks.dispatch_before_map(&mut api);
        }
        let mut api = MapApi::new(&mut buf.grid, area, &frame, &theme, None, &mut sink);
        ticks.set_now(t0 + Duration::from_millis(500));
        ticks.dispatch(&mut api);
        let dts: Vec<f64> = lua.load("return dts").eval().unwrap();
        assert_eq!(dts, vec![0.0]);
    }

    #[test]
    fn remove_drops_the_subscriber() {
        let (lua, key) = lua_with_counter("c");
        let ticks = TickRegistry::default();
        let id = ticks.subscribe(lua.clone(), key);

        let (mut buf, area, frame, theme) = fixture(20, 5);
        let mut sink = Overlays::default();
        let mut api = MapApi::new(&mut buf.grid, area, &frame, &theme, None, &mut sink);
        ticks.dispatch(&mut api);

        assert!(ticks.remove(id));
        ticks.dispatch(&mut api);

        let c: i64 = lua.globals().get("c").expect("read c");
        assert_eq!(c, 1, "removed subscriber must not fire on next dispatch");
        assert!(!ticks.remove(id), "second remove returns false");
    }

    #[test]
    fn dispatch_records_per_subscriber_cost_and_overruns() {
        let lua = mlua::Lua::new();
        let sleep = lua
            .create_function(|_, ms: u64| {
                std::thread::sleep(Duration::from_millis(ms));
                Ok(())
            })
            .unwrap();
        lua.globals().set("sleep_ms", sleep).unwrap();
        lua.load(
            r#"
            function fast(_map) end
            function slow(_map) sleep_ms(20) end
            "#,
        )
        .set_name("@/x/runtime/lua/plugin/demo.lua")
        .exec()
        .unwrap();
        let ticks = TickRegistry::default();
        for name in ["fast", "slow"] {
            let f: mlua::Function = lua.globals().get(name).unwrap();
            ticks.subscribe(lua.clone(), lua.create_registry_value(f).unwrap());
        }

        let (mut buf, area, frame, theme) = fixture(20, 5);
        let mut sink = Overlays::default();
        let mut api = MapApi::new(&mut buf.grid, area, &frame, &theme, None, &mut sink);
        ticks.dispatch(&mut api);
        ticks.dispatch(&mut api);

        let stats = ticks.stats();
        let labels: Vec<&str> = stats.subscribers.iter().map(|s| s.label.as_str()).collect();
        assert_eq!(labels, vec!["plugin/demo.lua:2", "plugin/demo.lua:3"]);
        let (fast, slow) = (&stats.subscribers[0].stat, &stats.subscribers[1].stat);
        // Not `fast.over_budget`: a loaded machine can stall even an empty call.
        assert_eq!(fast.calls, 2);
        assert_eq!((slow.calls, slow.over_budget), (2, 2));
        assert!(slow.last > TICK_BUDGET && slow.max >= slow.last);
        assert_eq!(stats.total.calls, 2);
        assert_eq!(stats.total.over_budget, 2);
    }

    #[test]
    fn budget_warner_reports_once_per_interval_with_count() {
        let mut w = BudgetWarner::default();
        let t0 = Instant::now();
        assert_eq!(w.overrun(t0), Some(1));
        assert_eq!(w.overrun(t0 + Duration::from_secs(1)), None);
        assert_eq!(w.overrun(t0 + Duration::from_secs(2)), None);
        assert_eq!(w.overrun(t0 + WARN_INTERVAL), Some(3));
    }

    #[test]
    fn removed_subscriber_drops_out_of_stats() {
        let (lua, key) = lua_with_counter("d");
        let ticks = TickRegistry::default();
        let id = ticks.subscribe(lua, key);
        assert_eq!(ticks.stats().subscribers.len(), 1);
        ticks.remove(id);
        assert!(ticks.stats().subscribers.is_empty());
    }
}
