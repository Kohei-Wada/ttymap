//! The `help` plugin's text.

use crate::test_support::Vm;

const ON_THE_MAP: &str = r#"{ name = "", keys = {} }"#;

const PAN: &str = r#"
    { id = "pan_left", keys = { "h", "Left" }, label = "Pan left", builtin = true },
    { id = "pan_right", keys = { "l", "Right" }, label = "Pan right", builtin = true },
    { id = "pan_up", keys = { "k", "Up" }, label = "Pan up", builtin = true },
    { id = "pan_down", keys = { "j", "Down" }, label = "Pan down", builtin = true },
"#;

/// Help opened with `focused` having focus and `ttymap.keymap.list()`
/// returning `list`: the width it asks for, and its rows `width` cells
/// wide (None: as wide as it asks for), one string each.
fn help(focused: &str, list: &str, width: Option<usize>) -> (usize, Vec<String>) {
    help_at("9.9", focused, list, width)
}

/// [`help`] in ttymap `version`.
fn help_at(version: &str, focused: &str, list: &str, width: Option<usize>) -> (usize, Vec<String>) {
    let vm = Vm::new();
    vm.exec(&format!(
        r#"
        ttymap.version = "{version}"
        require("ttymap.whats_new").lines["9.9.0"] = {{ "Cars to drive", "Tunnels" }}
        ttymap.window.open = function(spec)
            spec_open = spec
            return {{ close = function() end }}
        end
        ttymap.window.focused = function() return focused end
        ttymap.register_palette_command = function(spec) toggle = spec.invoke end
        ttymap.keymap.list = function() return {{ {list} }} end
        require "plugin.help"
        "#
    ));
    vm.lua
        .load(format!("focused = {focused}\ntoggle()"))
        .exec()
        .expect("open help");
    let width = width.map_or("spec_open.width".to_string(), |w| w.to_string());
    // What has focus later does not matter.
    vm.lua
        .load(format!(
            r#"
            focused = {{ name = "help", keys = {{ {{ key = "x", label = "later" }} }} }}
            local out = {{}}
            for _, line in ipairs(spec_open.render({width}, 30)) do
                local text = ""
                for _, span in ipairs(line) do text = text .. span.text end
                out[#out + 1] = text
            end
            return spec_open.width, out
            "#
        ))
        .eval()
        .expect("render help")
}

/// Rows with each run of spaces made one.
fn squeezed(rows: &[String]) -> Vec<String> {
    rows.iter()
        .map(|l| l.split_whitespace().collect::<Vec<_>>().join(" "))
        .collect()
}

#[test]
fn help_starts_with_the_keys_of_the_focused_window() {
    let (_, rows) = help(
        r#"{ name = "wiki", keys = {
            { key = "↑↓", label = "select" }, { key = "q", label = "close" } } }"#,
        PAN,
        Some(30),
    );
    assert_eq!(
        squeezed(&rows)[..5],
        ["wiki", "↑↓ select", "q close", "", "windows"]
    );
}

#[test]
fn narrow_help_is_one_column() {
    let list = format!(
        r#"{PAN}
        {{ id = "pan_left_fast", keys = {{}}, label = "Pan left (fast)", builtin = true }},
        {{ id = "wiki", keys = {{ "i" }}, label = "Toggle wiki", builtin = false }},
        {{ id = "quiet", keys = {{ "z" }}, label = "", builtin = false }},"#
    );
    let (_, rows) = help(ON_THE_MAP, &list, Some(40));
    assert_eq!(
        squeezed(&rows),
        [
            "windows",
            "Tab/S-Tab Cycle focus",
            ": Command palette",
            "i Toggle wiki",
            "",
            "map",
            "h j k l, arrows Pan",
            "gg Zoom to world",
            "Drag / Scroll Pan / zoom",
            "Right / C-Left drag Turn, tilt in 3D",
            "",
            "ttymap v9.9",
            "How to use https://kohei-wada.github.io/ttymap/docs/usage.html",
            "Inspired by https://github.com/rastapasta/mapscii",
            "More plugins https://github.com/ttymap",
            "Bugs and PRs https://github.com/Kohei-Wada/ttymap",
        ]
    );
}

#[test]
fn help_asks_for_two_columns_and_draws_them_side_by_side() {
    let (width, rows) = help(ON_THE_MAP, PAN, None);
    assert_eq!(
        rows[..3],
        [
            " windows                     map",
            " Tab/S-Tab Cycle focus       h j k l, arrows     Pan",
            " :         Command palette   gg                  Zoom to world",
        ]
    );
    // As wide as the columns; a longer link is cut on a narrow screen.
    let widest = rows
        .iter()
        .take_while(|r| !r.contains("ttymap v"))
        .map(|r| r.chars().count())
        .max()
        .unwrap();
    assert_eq!(width, widest + 1);
    // One cell less and it is one column.
    let (_, rows) = help(ON_THE_MAP, PAN, Some(width - 1));
    assert_eq!(squeezed(&rows)[..2], ["windows", "Tab/S-Tab Cycle focus"]);
}

#[test]
fn keys_that_belong_together_share_a_row_only_while_bound_alike() {
    let list = r#"
        { id = "zoom_in", keys = { "a", "+" }, label = "Zoom in", builtin = true },
        { id = "zoom_out", keys = { "z", "-" }, label = "Zoom out", builtin = true },
        { id = "rotate_left", keys = { "<", "H" }, label = "Rotate left", builtin = true },
        { id = "rotate_right", keys = { ">" }, label = "Rotate right", builtin = true },
        { id = "pitch_up", keys = { "(" }, label = "Pitch toward the horizon (3D)", builtin = true },
        { id = "pitch_down", keys = {}, label = "Pitch toward straight down (3D)", builtin = true },
        { id = "pan_left", keys = { "y" }, label = "Pan left", builtin = true },
        { id = "pan_right", keys = { "l" }, label = "Pan right", builtin = true },
        { id = "pan_up", keys = { "k" }, label = "Pan up", builtin = true },
        { id = "pan_down", keys = { "j" }, label = "Pan down", builtin = true },
        { id = "restart_engine", keys = { "F5" }, label = "Restart engine", builtin = true },
    "#;
    let (_, rows) = help(ON_THE_MAP, list, Some(40));
    let rows = squeezed(&rows);
    let map = rows.iter().position(|r| r == "map").unwrap();
    assert_eq!(
        rows[map + 1..map + 9],
        [
            "y j k l Pan",
            "a z, + - Zoom in / out",
            "gg Zoom to world",
            "<, H Rotate left",
            "> Rotate right",
            "( Pitch toward the horizon (3D)",
            "F5 Restart engine",
            "Drag / Scroll Pan / zoom",
        ]
    );
}

#[test]
fn wide_characters_keep_the_columns_straight() {
    let list = format!(
        r#"{PAN}
        {{ id = "jp", keys = {{ "J" }}, label = "日本語のラベル", builtin = false }},
        {{ id = "wiki", keys = {{ "i" }}, label = "Toggle wiki", builtin = false }},"#
    );
    let (_, rows) = help(ON_THE_MAP, &list, None);
    let cells = |s: &str| -> usize {
        s.chars()
            .map(|c| {
                if ('\u{3000}'..='\u{9fff}').contains(&c) {
                    2
                } else {
                    1
                }
            })
            .sum()
    };
    let starts: Vec<usize> = rows[1..5]
        .iter()
        .zip(["h j k l", "gg", "Drag", "Right"])
        .map(|(row, right)| cells(&row[..row.find(right).expect(right)]))
        .collect();
    assert_eq!(starts, [starts[0]; 4], "{rows:#?}");
}

#[test]
fn help_says_what_is_new_in_this_version_below_the_windows() {
    let (_, rows) = help_at("9.9.0", ON_THE_MAP, PAN, Some(40));
    let rows = squeezed(&rows);
    assert_eq!(
        rows[..10],
        [
            "windows",
            "Tab/S-Tab Cycle focus",
            ": Command palette",
            "",
            "What's new in 9.9.0",
            "Cars to drive",
            "Tunnels",
            "",
            "map",
            "h j k l, arrows Pan",
        ]
    );
    assert_eq!(
        rows[rows.len() - 6..rows.len() - 4],
        [
            "ttymap v9.9.0",
            "What's new https://github.com/Kohei-Wada/ttymap/releases/tag/v9.9.0",
        ]
    );

    let (_, rows) = help_at("9.9.0", ON_THE_MAP, PAN, None);
    assert_eq!(
        squeezed(&rows[4..6]),
        [
            "What's new in 9.9.0 Right / C-Left drag Turn, tilt in 3D",
            "Cars to drive"
        ]
    );
}

#[test]
fn help_without_lines_for_this_version_says_nothing_new() {
    let (_, rows) = help_at("9.10.1", ON_THE_MAP, PAN, Some(40));
    assert!(!rows.iter().any(|r| r.contains("new")), "{rows:#?}");
}

#[test]
fn help_at_a_patch_version_says_what_is_new_in_its_minor() {
    let (_, rows) = help_at("9.9.1", ON_THE_MAP, PAN, Some(40));
    let rows = squeezed(&rows);
    assert!(
        rows.contains(&"What's new in 9.9.0".to_string()),
        "{rows:#?}"
    );
    assert!(
        rows.contains(
            &"What's new https://github.com/Kohei-Wada/ttymap/releases/tag/v9.9.0".to_string()
        ),
        "{rows:#?}"
    );
}
