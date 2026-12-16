//! The `sky` plugin: the "Sky" palette command over `ttymap.map.set_sky`.

use ttymap_engine::config::{Sky, SkyTime};
use ttymap_shared::UserCommand;
use ttymap_tui::compositor::op::Op;

const PRELUDE: &str = r##"
spec, notes = nil, {}
ttymap.opt = { render = { style = "dark", sky = true } }
ttymap.notify = function(m) notes[#notes + 1] = m end
ttymap.palette.open = function(s) spec = s end
ttymap.register_palette_command = function(s)
    assert(s.id == "sky" and s.label == "Sky" and s.key == nil)
    open = s.invoke
end
mode = "3d"
local camera = ttymap.map.camera
ttymap.map.camera = function() local c = camera(); c.mode = mode; return c end

require "plugin.sky"

function rows()
    local out = {}
    for _, i in ipairs(spec.items()) do
        out[#out + 1] = i.label .. (i.hint ~= "" and " (" .. i.hint .. ")" or "")
    end
    return table.concat(out, "|")
end

function eq(a, b) assert(a == b, tostring(a) .. " ~= " .. tostring(b)) end
"##;

/// Run `body` after the prelude; the skies it sent.
fn run(body: &str) -> Vec<Sky> {
    super::runtimepath::ensure_runtime_path_for_tests();
    let lua = super::new_lua();
    let ops = super::op::new_ops_buffer();
    super::api::install(
        &lua,
        super::host::LuaHostShared::empty(),
        ops.clone(),
        std::rc::Rc::new(ttymap_shared::event::EventBus::default()),
        std::rc::Rc::new(crate::tick::TickRegistry::default()),
        super::new_lua_registry(),
        None,
    )
    .expect("install ttymap");
    lua.load(PRELUDE).exec().expect("prelude");
    if let Err(e) = lua.load(body).exec() {
        panic!("{e}");
    }
    ops.borrow()
        .iter()
        .filter_map(|op| match op {
            Op::Command(UserCommand::SetSky(sky)) => Some(*sky),
            _ => None,
        })
        .collect()
}

#[test]
fn the_list_marks_the_sky_now() {
    run(r#"
        open()
        eq(rows(), "Follow the time (current)|Morning|Noon|Evening|Night|Off")
        ttymap.map.set_sky("night")
        open()
        eq(rows(), "Follow the time|Morning|Noon|Evening|Night (current)|Off")
        "#);
}

#[test]
fn moving_shows_each_and_escape_puts_the_old_one_back() {
    let sent = run(r#"
        ttymap.opt.render.sky = "18:30"
        open()
        eq(spec.prompt, "sky (now 18:30): ")
        eq(rows(), "Follow the time|Morning|Noon|Evening|Night|Off")
        spec.select(2)
        eq(ttymap.map.sky(), "morning")
        spec.select(4)
        spec.cancel()
        eq(ttymap.map.sky(), "18:30")
        "#);
    assert_eq!(
        sent,
        [
            Sky::Look(SkyTime::Morning),
            Sky::Look(SkyTime::Evening),
            Sky::SolarTime(18 * 60 + 30),
        ]
    );
}

#[test]
fn enter_keeps_the_choice() {
    let sent = run(r#"
        open()
        spec.select(4)
        spec.execute(4)
        spec.cancel()
        eq(ttymap.map.sky(), "evening")
        eq(#notes, 0)
        "#);
    assert_eq!(sent.last(), Some(&Sky::Look(SkyTime::Evening)));
}

#[test]
fn where_no_sky_shows_a_notice_says_so() {
    run(r#"
        mode = "2d"
        open()
        spec.execute(3)
        eq(notes[1], "Sky: noon; the sky shows in the 3D view")
        mode = "3d"
        ttymap.opt.render.style = "bright"
        open()
        spec.execute(5)
        eq(notes[2], "Sky: night; the bright style draws no sky")
        open()
        spec.execute(6)
        eq(#notes, 2)
        "#);
}

#[test]
fn set_sky_takes_what_the_option_takes_and_names_a_wrong_value() {
    let sent = run(r#"
        eq(ttymap.map.sky(), true)
        ttymap.map.set_sky(false)
        eq(ttymap.map.sky(), false)
        ttymap.map.set_sky("05:40")
        eq(ttymap.map.sky(), "05:40")
        for _, bad in ipairs({ "dusk", "25:00", 18 }) do
            local ok, err = pcall(ttymap.map.set_sky, bad)
            assert(not ok)
            assert(tostring(err):find("set_sky: expected true, false, \"morning\"", 1, true), tostring(err))
        end
        eq(ttymap.map.sky(), "05:40")
        "#);
    assert_eq!(sent, [Sky::Off, Sky::SolarTime(5 * 60 + 40)]);
}
