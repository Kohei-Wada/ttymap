//! `ttymap.wire`: the lines and faces each helper adds for `add_model`.

use crate::test_support::{Vm, fetched_plugins};

const PRELUDE: &str = r#"
wire = require("ttymap.wire")
function same(got, want)
    assert(#got == #want, #got .. " ~= " .. #want)
    for i = 1, #want do
        assert(got[i] == want[i], "[" .. i .. "] " .. tostring(got[i]) .. " ~= " .. tostring(want[i]))
    end
end
"#;

fn run(body: &str) {
    let vm = Vm::new();
    vm.exec(PRELUDE);
    vm.exec(body);
}

#[test]
fn seg_adds_one_line_from_a_to_b() {
    run(r#"
        local s = { "kept" }
        wire.seg(s, { 1, 2, 3 }, { 4, 5, 6 })
        assert(#s == 2 and s[1] == "kept")
        same(s[2], { 1, 2, 3, 4, 5, 6 })
    "#);
}

#[test]
fn ring_closes_its_points_into_a_loop() {
    run(r#"
        local s = {}
        wire.ring(s, { { 0, 0, 0 }, { 1, 0, 0 }, { 1, 1, 0 } })
        assert(#s == 3)
        same(s[1], { 0, 0, 0, 1, 0, 0 })
        same(s[3], { 1, 1, 0, 0, 0, 0 })
    "#);
}

#[test]
fn box_draws_twelve_edges_bottom_top_then_posts() {
    run(r#"
        local s = {}
        wire.box(s, -1, -2, 0, 1, 2, 3)
        assert(#s == 12)
        same(s[1], { -1, -2, 0, 1, -2, 0 })
        same(s[5], { -1, -2, 3, 1, -2, 3 })
        same(s[9], { -1, -2, 0, -1, -2, 3 })
        same(s[12], { -1, 2, 0, -1, 2, 3 })
    "#);
}

#[test]
fn face_flattens_its_corners_in_order() {
    run(r#"
        local f = {}
        wire.face(f, { { 1, 2, 3 }, { 4, 5, 6 }, { 7, 8, 9 }, { 0, 0, 1 } })
        assert(#f == 1)
        same(f[1], { 1, 2, 3, 4, 5, 6, 7, 8, 9, 0, 0, 1 })
    "#);
}

#[test]
fn band_joins_two_rings_with_a_quad_per_side() {
    run(r#"
        local f = {}
        local a = { { 0, 0, 0 }, { 1, 0, 0 }, { 1, 1, 0 } }
        local b = { { 0, 0, 1 }, { 1, 0, 1 }, { 1, 1, 1 } }
        wire.band(f, a, b)
        assert(#f == 3)
        same(f[1], { 0, 0, 0, 1, 0, 0, 1, 0, 1, 0, 0, 1 })
        same(f[3], { 1, 1, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1 })
    "#);
}

#[test]
fn cone_joins_a_ring_to_its_tip_with_a_triangle_per_side() {
    run(r#"
        local f = {}
        wire.cone(f, { { 0, 0, 0 }, { 1, 0, 0 }, { 1, 1, 0 }, { 0, 1, 0 } }, { 0.5, 0.5, 2 })
        assert(#f == 4)
        same(f[1], { 0, 0, 0, 1, 0, 0, 0.5, 0.5, 2 })
        same(f[4], { 0, 1, 0, 0, 0, 0, 0.5, 0.5, 2 })
    "#);
}

#[test]
fn paint_colors_only_the_faces_without_one_in_turn() {
    run(r#"
        local colors = { "red" }
        wire.paint(colors, { {}, {}, {}, {}, {} }, "a", "b")
        same(colors, { "red", "a", "b", "a", "b" })
        wire.paint(colors, { {}, {}, {}, {}, {} }, "c")
        same(colors, { "red", "a", "b", "a", "b" })
    "#);
}

#[test]
fn the_old_name_plugin_tps_wire_is_the_same_table() {
    let vm = Vm::new();
    // Appended, as `ttymap.pack` adds them: the runtime's `ttymap.wire` comes first.
    let plugins = fetched_plugins();
    vm.exec(&format!(
        r#"
        package.path = package.path .. [[;{0}/?.lua;{0}/?/init.lua]]
        local found = package.searchpath("ttymap.wire", package.path):gsub("\\", "/")
        assert(found:find("runtime/lua/ttymap/wire.lua", 1, true), found)
        assert(require("plugin.tps.wire") == require("ttymap.wire"))
        "#,
        plugins.display()
    ));
}

#[test]
fn the_plugins_copy_for_an_older_ttymap_is_the_runtimes_file() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let read = |p: &str| std::fs::read_to_string(root.join(p)).expect(p);
    let lib = read("runtime/lua/ttymap/wire.lua");
    let copy = read("plugins/lua/ttymap/wire.lua");
    let header = copy
        .strip_suffix(lib.as_str())
        .expect("the copy ends with the runtime's file");
    assert!(header.lines().all(|l| l.starts_with("--")), "{header}");
}
