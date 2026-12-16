//! `runtime/lua/ttymap/_meta.lua` names what the host gives a plugin:
//! every name in it exists, and every name ttymap gives is in it.

use std::collections::BTreeSet;
use std::rc::Rc;

use ratatui::{buffer::Buffer, layout::Rect};
use ttymap_engine::map::render::frame::MapFrame;
use ttymap_engine::map::render::overlay::Overlays;
use ttymap_tui::theme::{DARK, UiTheme};

use crate::map_api::MapApi;
use crate::tick::TickRegistry;

/// What the VM gives: `ttymap.<a>` and `ttymap.<a>.<b>`, and the
/// per-frame table's methods as `Frame:<m>`.
const WALK: &str = r#"
require "ttymap.window"
require "ttymap.ctl"
local names = {}
for k, v in pairs(ttymap) do
    names[#names + 1] = "ttymap." .. k
    if type(v) == "table" and k ~= "opt" and k ~= "runtime_path" then
        for k2 in pairs(v) do names[#names + 1] = "ttymap." .. k .. "." .. k2 end
    end
end
ttymap.on_tick(function(frame)
    for k in pairs(frame) do names[#names + 1] = "Frame:" .. k end
end)
return names
"#;

fn given() -> BTreeSet<String> {
    crate::runtimepath::ensure_runtime_path_for_tests();
    let lua = crate::new_lua();
    let ticks = Rc::new(TickRegistry::default());
    let root = std::env::temp_dir().join(format!("ttymap-meta-{}", std::process::id()));
    let dirs = ttymap_config::AppDirs {
        config: root.join("config"),
        data: root.join("data"),
        cache: root.join("cache"),
        state: root.join("state"),
    };
    crate::init_lua::install_ttymap_global(&lua, &ttymap_config::Config::default())
        .expect("opt and keymap");
    crate::api::install(
        &lua,
        crate::host::LuaHostShared::empty(),
        crate::op::new_ops_buffer(),
        Rc::new(ttymap_shared::event::EventBus::default()),
        ticks.clone(),
        crate::new_lua_registry(),
        Some(&dirs),
    )
    .expect("install ttymap");
    let names: mlua::Table = lua.load(WALK).eval().expect("walk");
    let area = Rect::new(0, 0, 40, 10);
    let mut buf = Buffer::empty(area);
    let frame = MapFrame::new(Vec::new(), 40, 10);
    let theme = UiTheme::from_palette(&DARK);
    let mut sink = Overlays::default();
    let mut api = MapApi::new(&mut buf, area, &frame, &theme, None, &mut sink);
    ticks.dispatch(&mut api);
    names
        .sequence_values::<String>()
        .map(|n| n.expect("name"))
        .filter(|n| n != "ttymap.api")
        .collect()
}

/// What `_meta.lua` declares: `ttymap.x.y = …`, `function ttymap.x.y(`,
/// and `function Frame:m(`.
fn declared() -> BTreeSet<String> {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../runtime/lua/ttymap/_meta.lua"
    );
    let text = std::fs::read_to_string(path).expect("_meta.lua");
    text.lines()
        .filter_map(|line| {
            let line = line.strip_prefix("function ").unwrap_or(line);
            let end = line.find(['(', ' '])?;
            let name = &line[..end];
            (name.starts_with("ttymap.") || name.starts_with("Frame:")).then(|| name.to_string())
        })
        .collect()
}

#[test]
fn the_meta_file_names_exactly_what_the_host_gives() {
    let (given, declared) = (given(), declared());
    let missing: Vec<_> = given.difference(&declared).collect();
    let stale: Vec<_> = declared.difference(&given).collect();
    assert!(
        missing.is_empty() && stale.is_empty(),
        "not in _meta.lua: {missing:?}; in _meta.lua but not given: {stale:?}"
    );
    assert!(given.contains("Frame:point") && given.contains("ttymap.map.fly"));
}
