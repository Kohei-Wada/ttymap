//! What a plugin's command does while its window is open but hidden.

use std::rc::Rc;

use crossterm::event::KeyEvent;
use ttymap_tui::compositor::op::Op;
use ttymap_tui::compositor::window::{RenderWindow, Window};
use ttymap_tui::compositor::{Component, Compositor};

use crate::LuaHandle;
use crate::host::LuaHostShared;
use crate::tick::TickRegistry;

struct Map;

impl Component for Map {
    fn handle_key(&mut self, _: KeyEvent, _: &mut Window) {}
    fn render(&self, _: &mut RenderWindow) {}
}

struct Host {
    lua: mlua::Lua,
    handle: LuaHandle,
    compositor: Compositor,
}

impl Host {
    fn new() -> Self {
        crate::runtimepath::ensure_runtime_path_for_tests();
        let lua = crate::new_lua();
        let shared = LuaHostShared::empty();
        let ops = crate::op::new_ops_buffer();
        let ticks = Rc::new(TickRegistry::default());
        crate::api::install(
            &lua,
            shared.clone(),
            ops.clone(),
            Rc::new(ttymap_shared::event::EventBus::default()),
            ticks.clone(),
            crate::new_lua_registry(),
            None,
        )
        .expect("install ttymap");
        crate::vm::prepend_package_path(
            &lua,
            &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../plugins/lua"),
        );
        lua.load(
            r#"
            commands = {}
            ttymap.register_palette_command = function(spec) commands[spec.label] = spec.invoke end
            ttymap.storage = { open = function()
                return { get = function(_, _, default) return default end }
            end }
            ttymap.http = { fetch_cached = function()
                return { try_take = function() end, cancel = function() end }
            end }
            ttymap.api.palette.open = function(spec) prompt = spec end
            os.execute = function() end
            "#,
        )
        .exec()
        .expect("stubs");
        let mut compositor = Compositor::new();
        compositor.push(Box::new(Map));
        Self {
            lua,
            handle: LuaHandle::new(ticks, Vec::new(), ops, shared),
            compositor,
        }
    }

    /// Run `code` as a key would, and apply what it asks for.
    fn run(&mut self, code: &str) {
        self.handle.sync_focus(&self.compositor);
        self.lua.load(code).exec().expect(code);
        for op in self.handle.drain_ops() {
            match op {
                Op::Push { id, component } => self.compositor.push_with_id(id, component),
                Op::Close(id) => self.compositor.close_by_id(id),
                Op::Show(id) => self.compositor.show(id),
                Op::Command(_) | Op::Publish(_) => {}
            }
        }
    }

    /// The focused window, and how many are open.
    fn windows(&self) -> (&'static str, usize) {
        let (name, _) = self.compositor.focused_window().expect("no palette");
        (name, self.compositor.len() - 1)
    }
}

fn press_while_hidden(plugin: &str, open: &str, press: &str) -> (Host, &'static str) {
    let mut host = Host::new();
    host.run(&format!("require {plugin:?}"));
    host.run(open);
    let (name, count) = host.windows();
    assert_eq!(count, 1, "{plugin} opened its window");
    host.compositor.toggle_windows();
    host.run(press);
    assert!(!host.compositor.windows_hidden(), "{plugin} is shown");
    assert_eq!(host.windows(), (name, 1), "{plugin} is still open");
    (host, name)
}

#[test]
fn a_hidden_window_is_shown_first_and_closed_next() {
    let traceroute = r#"
        commands["Traceroute to host"]()
        prompt.filter("example.org")
        prompt.execute(1)
    "#;
    for (plugin, command, open) in [
        ("help", "Toggle help", None),
        ("bookmark", "Toggle bookmarks", None),
        ("plugins", "Plugins", None),
        ("aircraft", "Toggle aircraft", None),
        ("wiki", "Toggle wiki", None),
        ("satellite", "Toggle satellite", None),
        ("quake", "Show quake panel", None),
        ("travel", "Travel", None),
        ("geo_quiz", "Geo quiz · easy", None),
        ("traceroute", "Toggle traceroute display", Some(traceroute)),
    ] {
        let plugin = format!("plugin.{plugin}");
        let press = format!("commands[{command:?}]()");
        let (mut host, _) = press_while_hidden(&plugin, open.unwrap_or(&press), &press);
        host.run(&press);
        assert_eq!(host.windows(), ("", 0), "{plugin} closes when it is seen");
    }
}

#[test]
fn a_new_search_shows_its_hidden_window() {
    let geohash = r#"
        commands["Geohash in map-center graticule (date)"]()
        prompt.filter("2005-05-26")
        prompt.execute(1)
    "#;
    press_while_hidden("plugin.geohash", geohash, geohash);
    let traceroute = r#"
        commands["Traceroute to host"]()
        prompt.filter("example.org")
        prompt.execute(1)
    "#;
    press_while_hidden("plugin.traceroute", traceroute, traceroute);
}

#[test]
fn show_tells_whether_the_windows_were_hidden() {
    let mut host = Host::new();
    host.run(r#"a = ttymap.api.window.open({ name = "a" })"#);
    host.run(r#"b = ttymap.api.window.open({ name = "b" })"#);
    host.run("assert(a:show() == false)");
    assert_eq!(host.windows(), ("b", 2), "nothing to show");

    host.compositor.toggle_windows();
    host.run("assert(a:show() == true)");
    assert!(!host.compositor.windows_hidden());
    assert_eq!(host.windows(), ("a", 2));
}

#[test]
fn a_hidden_window_can_be_shown_from_the_palette() {
    struct Palette;
    impl Component for Palette {
        fn handle_key(&mut self, _: KeyEvent, _: &mut Window) {}
        fn render(&self, _: &mut RenderWindow) {}
        fn placement(&self) -> ttymap_tui::compositor::Placement {
            ttymap_tui::compositor::Placement::Floating
        }
    }
    let mut host = Host::new();
    host.run(r#"a = ttymap.api.window.open({ name = "a" })"#);
    host.compositor.toggle_windows();
    let palette = host.compositor.push(Box::new(Palette));
    host.handle.sync_focus(&host.compositor);
    host.compositor.close_by_id(palette);
    host.lua.load("assert(a:show())").exec().unwrap();
    host.run("");
    assert_eq!(host.windows(), ("a", 1));
}
