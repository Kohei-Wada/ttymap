//! The `help` plugin's text.

use crate::test_support::Vm;

/// The text help shows, one line per row.
fn help_lines(focused: &str) -> Vec<String> {
    let vm = Vm::new();
    vm.exec(
        r#"
        ttymap.version = "9.9"
        ttymap.window.open = function(spec)
            spec_render = spec.render
            return { close = function() end }
        end
        ttymap.window.focused = function() return focused end
        ttymap.register_palette_command = function(spec) toggle = spec.invoke end
        ttymap.keymap.list = function()
            return {
                { id = "pan_left", keys = { "h", "Left" }, label = "Pan left", builtin = true },
                { id = "pan_up", keys = {}, label = "Pan up", builtin = true },
                { id = "wiki", keys = { "i" }, label = "Toggle wiki", builtin = false },
                { id = "quiet", keys = { "z" }, label = "", builtin = false },
            }
        end
        require "plugin.help"
        "#,
    );
    vm.lua
        .load(format!("focused = {focused}\ntoggle()"))
        .exec()
        .expect("open help");
    // What has focus later does not matter.
    let lines: Vec<String> = vm
        .lua
        .load(
            r#"
            focused = { name = "help", keys = { { key = "x", label = "later" } } }
            local out = {}
            for _, line in ipairs(spec_render()) do
                local text = ""
                for _, span in ipairs(line) do text = text .. span.text end
                out[#out + 1] = text
            end
            return out
            "#,
        )
        .eval()
        .expect("render help");
    lines
        .iter()
        .map(|l| l.split_whitespace().collect::<Vec<_>>().join(" "))
        .collect()
}

#[test]
fn help_starts_with_the_keys_of_the_focused_window() {
    let lines = help_lines(
        r#"{ name = "wiki", keys = {
            { key = "↑↓", label = "select" }, { key = "q", label = "close" } } }"#,
    );
    assert_eq!(lines[..5], ["wiki", "↑↓ select", "q close", "", "windows"]);
}

#[test]
fn help_on_the_map_starts_with_the_windows() {
    let lines = help_lines(r#"{ name = "", keys = {} }"#);
    assert_eq!(
        lines[..10],
        [
            "windows",
            "Tab/S-Tab Cycle focus",
            ": Command palette",
            "i Toggle wiki",
            "",
            "map",
            "h, Left Pan left",
            "gg Zoom to world",
            "Drag / Scroll Pan / zoom (mouse)",
            "Right / C-Left drag Turn, and tilt in 3D (mouse)",
        ]
    );
    assert_eq!(lines[11], "ttymap v9.9");
}
