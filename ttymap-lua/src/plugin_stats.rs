//! Lua time and drawing charged to the plugin that caused them.
//!
//! Every callback a plugin hands the host (`on_tick`, `on_event`, keys
//! and palette commands, windows and palettes, control-socket handlers,
//! a flight's or follower's end) is charged to one plugin, picked when
//! it is registered: the
//! innermost `lua/plugin/<name>` file on the Lua stack, else the
//! innermost Lua file (`ttymap.notify`, `init.lua`). A callback that
//! runs another plugin's callback (a `ttymap.notify` call publishing to
//! the notify lib) is charged only its own time.
//!
//! Frames are the time between two map `tick`s. Each plugin keeps its
//! last [`FRAMES`] frames — Lua time, marks and lines drawn, models
//! placed or moved, and the bytes of those it handed the engine — for
//! a mean and a p95, plus running totals per kind of callback.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;
use std::time::{Duration, Instant};

use mlua::Lua;

/// Frames each plugin remembers.
pub const FRAMES: usize = 300;

/// What kind of callback the time went to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    Tick,
    Window,
    Palette,
    Key,
    Event,
    Ctl,
    Camera,
}

impl Part {
    pub const ALL: [Part; 7] = [
        Part::Tick,
        Part::Window,
        Part::Palette,
        Part::Key,
        Part::Event,
        Part::Ctl,
        Part::Camera,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Part::Tick => "tick",
            Part::Window => "window",
            Part::Palette => "palette",
            Part::Key => "key",
            Part::Event => "event",
            Part::Ctl => "ctl",
            Part::Camera => "camera",
        }
    }
}

pub type PluginId = usize;

/// What a plugin handed the engine.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Drawn {
    /// Points and labels.
    pub marks: u32,
    pub lines: u32,
    /// Models placed or moved.
    pub models: u32,
    /// Encoded size of the marks, lines and models sent to the engine.
    pub bytes: u32,
}

impl Drawn {
    fn add(&mut self, other: Drawn) {
        self.marks += other.marks;
        self.lines += other.lines;
        self.models += other.models;
        self.bytes += other.bytes;
    }
}

#[derive(Clone, Copy, Debug, Default)]
struct Frame {
    time: Duration,
    drawn: Drawn,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct PartTotal {
    pub time: Duration,
    pub calls: u64,
}

struct Plugin {
    name: String,
    frame: Frame,
    recent: VecDeque<Frame>,
    parts: [PartTotal; Part::ALL.len()],
}

/// One plugin's cost over its recent frames.
#[derive(Clone, Debug, PartialEq)]
pub struct PluginReport {
    pub name: String,
    pub frames: usize,
    pub mean_ms: f64,
    pub p95_ms: f64,
    pub max_ms: f64,
    /// Means per frame.
    pub marks: f64,
    pub lines: f64,
    pub models: f64,
    pub bytes: f64,
    /// Every call since start, by kind; only kinds with calls.
    pub parts: Vec<(Part, f64, u64)>,
}

/// A callback's plugin and kind, to time its calls with.
#[derive(Clone)]
pub struct Charge {
    stats: Rc<PluginStats>,
    plugin: PluginId,
    part: Part,
}

impl Charge {
    pub fn run<R>(&self, f: impl FnOnce() -> R) -> R {
        self.stats.time(self.plugin, self.part, f)
    }
}

#[derive(Default)]
pub struct PluginStats {
    plugins: RefCell<Vec<Plugin>>,
    /// The calls in progress, innermost last, with the time their
    /// nested calls took.
    running: RefCell<Vec<(PluginId, Duration)>>,
}

impl PluginStats {
    /// The plugin registering a callback now from `lua`; `f`'s own
    /// file names it when no Lua is on the stack.
    pub fn caller(&self, lua: &Lua, f: Option<&mlua::Function>) -> PluginId {
        let mut sources = Vec::new();
        let mut level = 0;
        while let Some(source) = lua.inspect_stack(level, |d| {
            d.source()
                .source
                .map(|s| s.into_owned())
                .unwrap_or_default()
        }) {
            sources.push(source);
            level += 1;
        }
        if let Some(f) = f
            && let Some(source) = f.info().source
        {
            sources.push(source);
        }
        self.id(&plugin_name(&sources))
    }

    /// [`Self::caller`]'s plugin, with the kind its calls count as.
    pub fn charge(self: &Rc<Self>, lua: &Lua, part: Part) -> Charge {
        Charge {
            stats: Rc::clone(self),
            plugin: self.caller(lua, None),
            part,
        }
    }

    pub fn charge_for(self: &Rc<Self>, plugin: PluginId, part: Part) -> Charge {
        Charge {
            stats: Rc::clone(self),
            plugin,
            part,
        }
    }

    pub fn id(&self, name: &str) -> PluginId {
        let mut plugins = self.plugins.borrow_mut();
        if let Some(i) = plugins.iter().position(|p| p.name == name) {
            return i;
        }
        plugins.push(Plugin {
            name: name.to_owned(),
            frame: Frame::default(),
            recent: VecDeque::with_capacity(FRAMES),
            parts: Default::default(),
        });
        plugins.len() - 1
    }

    /// Run `f`, charging `plugin` the time it took less the time of
    /// the calls nested in it.
    pub fn time<R>(&self, plugin: PluginId, part: Part, f: impl FnOnce() -> R) -> R {
        self.running.borrow_mut().push((plugin, Duration::ZERO));
        let start = Instant::now();
        let out = f();
        let took = start.elapsed();
        let nested = {
            let mut running = self.running.borrow_mut();
            let (_, nested) = running.pop().unwrap_or_default();
            if let Some((_, outer)) = running.last_mut() {
                *outer += took;
            }
            nested
        };
        let own = took.saturating_sub(nested);
        let mut plugins = self.plugins.borrow_mut();
        if let Some(p) = plugins.get_mut(plugin) {
            p.frame.time += own;
            let total = &mut p.parts[part as usize];
            total.time += own;
            total.calls += 1;
        }
        out
    }

    /// The plugin whose callback is running now.
    pub fn current(&self) -> Option<PluginId> {
        self.running.borrow().last().map(|&(id, _)| id)
    }

    pub fn drew(&self, plugin: PluginId, drawn: Drawn) {
        if let Some(p) = self.plugins.borrow_mut().get_mut(plugin) {
            p.frame.drawn.add(drawn);
        }
    }

    /// Close the frame every plugin is counting.
    pub fn end_frame(&self) {
        for p in self.plugins.borrow_mut().iter_mut() {
            if p.recent.len() == FRAMES {
                p.recent.pop_front();
            }
            p.recent.push_back(std::mem::take(&mut p.frame));
        }
    }

    /// Every plugin, the costliest first.
    pub fn report(&self) -> Vec<PluginReport> {
        let ms = |d: Duration| d.as_secs_f64() * 1000.0;
        let mut out: Vec<PluginReport> = self
            .plugins
            .borrow()
            .iter()
            .map(|p| {
                let n = p.recent.len();
                let mean = |f: &dyn Fn(&Frame) -> f64| {
                    if n == 0 {
                        0.0
                    } else {
                        p.recent.iter().map(f).sum::<f64>() / n as f64
                    }
                };
                let mut times: Vec<f64> = p.recent.iter().map(|f| ms(f.time)).collect();
                let max = times.iter().copied().fold(0.0, f64::max);
                let p95 = if n == 0 {
                    0.0
                } else {
                    *times
                        .select_nth_unstable_by((n * 95 / 100).min(n - 1), f64::total_cmp)
                        .1
                };
                PluginReport {
                    name: p.name.clone(),
                    frames: n,
                    mean_ms: mean(&|f| ms(f.time)),
                    p95_ms: p95,
                    max_ms: max,
                    marks: mean(&|f| f64::from(f.drawn.marks)),
                    lines: mean(&|f| f64::from(f.drawn.lines)),
                    models: mean(&|f| f64::from(f.drawn.models)),
                    bytes: mean(&|f| f64::from(f.drawn.bytes)),
                    parts: Part::ALL
                        .iter()
                        .zip(&p.parts)
                        .filter(|(_, t)| t.calls > 0)
                        .map(|(&part, t)| (part, ms(t.time), t.calls))
                        .collect(),
                }
            })
            .collect();
        out.sort_by(|a, b| b.mean_ms.total_cmp(&a.mean_ms).then(a.name.cmp(&b.name)));
        out
    }
}

/// The plugin of the innermost `lua/plugin/<name>` file in `sources`
/// (Lua chunk names, innermost first), else the innermost file's module.
fn plugin_name(sources: &[String]) -> String {
    let files = || {
        sources
            .iter()
            .filter_map(|s| s.strip_prefix('@'))
            .map(|path| path.replace('\\', "/"))
    };
    for path in files() {
        if let Some(rest) = after_dir(&path, "lua/plugin/") {
            let name = rest.split('/').next().unwrap_or(rest);
            return name.strip_suffix(".lua").unwrap_or(name).to_owned();
        }
    }
    if let Some(path) = files().next() {
        return match after_dir(&path, "lua/") {
            Some(module) => {
                let module = module.strip_suffix(".lua").unwrap_or(module);
                let module = module.strip_suffix("/init").unwrap_or(module);
                module.replace('/', ".")
            }
            None => path.rsplit('/').next().unwrap_or(&path).to_owned(),
        };
    }
    sources
        .iter()
        .filter_map(|s| s.strip_prefix('='))
        .find(|s| *s != "[C]")
        .unwrap_or("?")
        .to_owned()
}

/// What follows the last `dir` in `path` that starts it or a component.
fn after_dir<'a>(path: &'a str, dir: &str) -> Option<&'a str> {
    let at = path
        .rmatch_indices(dir)
        .map(|(i, _)| i)
        .find(|&i| i == 0 || path.as_bytes()[i - 1] == b'/')?;
    Some(&path[at + dir.len()..])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn name(sources: &[&str]) -> String {
        plugin_name(&sources.iter().map(|s| s.to_string()).collect::<Vec<_>>())
    }

    #[test]
    fn the_innermost_plugin_file_names_the_plugin() {
        assert_eq!(
            name(&[
                "=[C]",
                "@runtime/lua/ttymap/window.lua",
                "@/src/ttymap/plugins/lua/plugin/aircraft/init.lua",
                "@runtime/lua/ttymap/pack.lua",
            ]),
            "aircraft"
        );
        assert_eq!(name(&["@lua/plugin/mine.lua", "@init.lua"]), "mine");
    }

    #[test]
    fn without_a_plugin_file_the_innermost_file_names_it() {
        assert_eq!(
            name(&["=[C]", "@runtime/lua/ttymap/toast.lua", "@runtime/init.lua"]),
            "ttymap.toast"
        );
        assert_eq!(name(&["@runtime/lua/ttymap/pack/init.lua"]), "ttymap.pack");
        assert_eq!(name(&["=[C]", "@init.lua"]), "init.lua");
        assert_eq!(name(&["=[C]", "=ctl"]), "ctl");
        assert_eq!(name(&[]), "?");
    }

    #[test]
    fn nested_calls_charge_only_their_own_time() {
        let stats = PluginStats::default();
        let (a, b) = (stats.id("a"), stats.id("b"));
        let start = Instant::now();
        stats.time(a, Part::Key, || {
            std::thread::sleep(Duration::from_millis(5));
            stats.time(b, Part::Event, || {
                assert_eq!(stats.current(), Some(b));
                std::thread::sleep(Duration::from_millis(20));
            });
        });
        let total_ms = start.elapsed().as_secs_f64() * 1000.0;
        stats.end_frame();
        let report = stats.report();
        let named = |n: &str| report.iter().find(|r| r.name == n).expect(n);
        let (a_report, b_report) = (named("a"), named("b"));
        assert!(report[0].mean_ms >= report[1].mean_ms, "slowest first");
        assert!(b_report.mean_ms >= 20.0);
        assert!(a_report.mean_ms >= 5.0);
        assert!(a_report.mean_ms + b_report.mean_ms <= total_ms);
        assert_eq!(a_report.parts, vec![(Part::Key, a_report.mean_ms, 1)]);
        assert_eq!(stats.current(), None);
    }

    #[test]
    fn a_frame_mean_counts_frames_without_calls() {
        let stats = PluginStats::default();
        let a = stats.id("a");
        stats.drew(
            a,
            Drawn {
                marks: 10,
                bytes: 100,
                ..Drawn::default()
            },
        );
        stats.end_frame();
        stats.end_frame();
        let r = &stats.report()[0];
        assert_eq!((r.frames, r.marks, r.bytes), (2, 5.0, 50.0));
    }

    #[test]
    fn only_the_last_frames_are_kept() {
        let stats = PluginStats::default();
        let a = stats.id("a");
        for _ in 0..FRAMES + 5 {
            stats.drew(
                a,
                Drawn {
                    lines: 1,
                    ..Drawn::default()
                },
            );
            stats.end_frame();
        }
        let r = &stats.report()[0];
        assert_eq!((r.frames, r.lines), (FRAMES, 1.0));
    }
}
