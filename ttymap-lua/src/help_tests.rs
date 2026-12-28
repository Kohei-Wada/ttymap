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
    render(version, focused, list, width, false)
}

/// [`help_at`] with only the text in the accent color on each row.
fn accents(version: &str, width: usize) -> Vec<String> {
    render(version, ON_THE_MAP, PAN, Some(width), true).1
}

fn render(
    version: &str,
    focused: &str,
    list: &str,
    width: Option<usize>,
    accent_only: bool,
) -> (usize, Vec<String>) {
    let vm = Vm::new();
    vm.exec(&format!(
        r#"
        ttymap.version = "{version}"
        require("ttymap.whats_new").lines["9.9.0"] = {{
            {{ "Cars to drive", "Add ttymap-cars to ttymap.pack" }},
            {{ "Tunnels", "Dashes from a dark mouth" }},
            {{ "Bridges", "Twenty-five at their real height" }},
        }}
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
                for _, span in ipairs(line) do
                    if not {accent_only} or span.style == "accent" then text = text .. span.text end
                end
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
        squeezed(&rows)[..6],
        ["", "wiki", "↑↓ select", "q close", "", "windows"]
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
            "",
            "windows",
            "Tab/S-Tab Cycle focus",
            ": Command palette",
            "i Toggle wiki",
            "",
            "Get more plugins",
            "Drive a car, ride a dragon, see the wind.",
            "Browse them, and add one in init.lua:",
            "https://github.com/ttymap",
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
            "Bugs and PRs https://github.com/Kohei-Wada/ttymap",
            "",
        ]
    );
}

#[test]
fn help_asks_for_two_columns_and_draws_them_side_by_side() {
    let (width, rows) = help(ON_THE_MAP, PAN, None);
    assert_eq!(
        rows[1..4],
        [
            "  windows                                        map",
            "  Tab/S-Tab Cycle focus                          h j k l, arrows     Pan",
            "  :         Command palette                      gg                  Zoom to world",
        ]
    );
    // As wide as the columns; a longer link is cut on a narrow screen.
    let widest = rows
        .iter()
        .take_while(|r| !r.contains("ttymap v"))
        .map(|r| r.chars().count())
        .max()
        .unwrap();
    assert_eq!(width, widest + 2);
    // One cell less and it is one column.
    let (_, rows) = help(ON_THE_MAP, PAN, Some(width - 1));
    assert_eq!(squeezed(&rows)[1..3], ["windows", "Tab/S-Tab Cycle focus"]);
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
    let starts: Vec<usize> = rows[2..6]
        .iter()
        .zip(["h j k l", "gg", "Drag", "Right"])
        .map(|(row, right)| cells(&row[..row.find(right).expect(right)]))
        .collect();
    assert_eq!(starts, [starts[0]; 4], "{rows:#?}");
}

const WIKI: &str = r#"{ name = "wiki", keys = {
    { key = "↑↓", label = "select" }, { key = "Enter", label = "show the article" } } }"#;

/// [`PAN`] and a plugin key bound to a long list of keys.
const LONG_KEY: &str = r#"
    { id = "pan_left", keys = { "h", "Left" }, label = "Pan left", builtin = true },
    { id = "pan_right", keys = { "l", "Right" }, label = "Pan right", builtin = true },
    { id = "pan_up", keys = { "k", "Up" }, label = "Pan up", builtin = true },
    { id = "pan_down", keys = { "j", "Down" }, label = "Pan down", builtin = true },
    { id = "wiki", keys = { "C-S-PageDown", "C-S-PageUp", "F12" }, label = "Toggle wiki", builtin = false },
"#;

#[test]
fn wide_help_puts_what_is_new_in_a_third_column() {
    let (width, rows) = help_at("9.9.0", ON_THE_MAP, PAN, None);
    let rows = squeezed(&rows);
    assert_eq!(
        rows[..8],
        [
            "",
            "windows map What's new in 9.9.0",
            "Tab/S-Tab Cycle focus h j k l, arrows Pan",
            ": Command palette gg Zoom to world Cars to drive",
            "Drag / Scroll Pan / zoom Add ttymap-cars to ttymap.pack",
            "Get more plugins Right / C-Left drag Turn, tilt in 3D",
            "Drive a car, ride a dragon, see the wind. Tunnels",
            "Browse them, and add one in init.lua: Dashes from a dark mouth",
        ]
    );
    assert_eq!(rows[8], "https://github.com/ttymap");
    // The release link sits with What's new, and only there.
    let link = "https://github.com/Kohei-Wada/ttymap/releases/tag/v9.9.0";
    assert_eq!(rows.iter().filter(|r| r.contains(link)).count(), 1);
    assert!(rows[..13].iter().any(|r| r.ends_with(link)), "{rows:#?}");
    // Items stand out from their explanations.
    let accented = accents("9.9.0", width);
    assert!(accented.iter().any(|r| r.ends_with("Cars to drive")));
    assert!(!accented.iter().any(|r| r.contains("Add ttymap-cars")));
}

#[test]
fn help_has_a_blank_row_and_two_blank_columns_inside_the_border() {
    for version in ["9.9.0", "9.10.0"] {
        let (width, rows) = help_at(version, ON_THE_MAP, PAN, None);
        assert_eq!(rows[0].trim(), "", "{version}");
        assert_eq!(rows.last().unwrap().trim(), "", "{version}");
        assert!(
            rows.iter()
                .all(|r| r.trim().is_empty() || r.starts_with("  "))
        );
        let widest = rows.iter().map(|r| r.chars().count()).max().unwrap();
        assert_eq!(width, widest + 2, "{version}: {rows:#?}");
    }
}

#[test]
fn without_lines_help_is_two_columns_with_the_wider_gap() {
    let (_, rows) = help_at("9.10.1", ON_THE_MAP, PAN, None);
    assert!(!rows.iter().any(|r| r.contains("new")), "{rows:#?}");
    assert_eq!(
        rows[1],
        "  windows                                        map"
    );
}

/// The layout at `width`: 3 columns, 2 with What's new in `k` columns
/// below them (k 0 without it), or 1.
fn layout(rows: &[String]) -> (usize, usize) {
    let header = squeezed(&rows[1..2]).remove(0);
    if header.ends_with("What's new in 9.9.0") {
        return (3, 0);
    }
    if !header.contains(" map") {
        return (1, 0);
    }
    let items = rows.iter().find(|r| r.contains("Cars to drive"));
    let k = items.map_or(0, |r| {
        ["Cars to drive", "Tunnels", "Bridges"]
            .iter()
            .filter(|t| r.contains(*t))
            .count()
    });
    (2, k)
}

/// Where each column of the rows `from..to` starts, from the row that
/// names them all.
fn starts(rows: &[String], names: &[&str]) -> (usize, Vec<usize>) {
    let at = rows
        .iter()
        .position(|r| names.iter().all(|n| r.contains(n)))
        .expect("a row that names every column");
    let row: Vec<char> = rows[at].chars().collect();
    let text: String = row.iter().collect();
    let starts = names[1..]
        .iter()
        .map(|n| text[..text.find(n).unwrap()].chars().count())
        .collect();
    (at, starts)
}

/// No row of `rows[from..to]` runs into the six cells before a column.
fn gaps_clear(rows: &[String], from: usize, to: usize, starts: &[usize], width: usize) {
    // The release link runs across the items under it.
    for row in rows[from..to]
        .iter()
        .filter(|r| !r.trim_start().starts_with("https://"))
    {
        let chars: Vec<char> = row.chars().collect();
        for &s in starts {
            let gap = &chars[s.saturating_sub(6).min(chars.len())..s.min(chars.len())];
            assert!(
                gap.iter().all(|c| *c == ' '),
                "at {width}, a column touches the one at {s}: {row:?}\n{rows:#?}"
            );
        }
    }
}

/// From the narrowest width at which one column is cut nowhere to a
/// little past the widest: every row fits, columns keep apart, and the
/// layout only ever gets wider with the width.
fn every_width_fits(focused: &str, list: &str) -> Vec<(usize, usize)> {
    let (asked, _) = help_at("9.9.0", focused, list, None);
    let narrowest = help_at("9.9.0", focused, list, Some(20))
        .1
        .iter()
        .map(|r| r.chars().count() + 2)
        .max()
        .unwrap();
    let mut seen = Vec::new();
    for width in narrowest..=asked + 2 {
        let (_, rows) = help_at("9.9.0", focused, list, Some(width));
        for row in &rows {
            assert!(
                row.chars().count() <= width,
                "cut at {width}: {row:?}\n{rows:#?}"
            );
        }
        let (cols, k) = layout(&rows);
        let first = squeezed(&rows[1..2])[0]
            .split(' ')
            .next()
            .unwrap()
            .to_string();
        let end = rows.iter().position(|r| r.contains("ttymap v")).unwrap();
        match cols {
            3 => {
                let (at, s) = starts(&rows, &[&first, "map", "What's new in"]);
                gaps_clear(&rows, at, end, &s, width);
            }
            2 => {
                let (at, s) = starts(&rows, &[&first, "map"]);
                let news = rows
                    .iter()
                    .position(|r| r.contains("What's new in"))
                    .unwrap();
                gaps_clear(&rows, at, news, &s, width);
                let titles = ["Cars to drive", "Tunnels", "Bridges"];
                let (at, s) = starts(&rows, &titles[..k]);
                gaps_clear(&rows, at, end, &s, width);
            }
            _ => {}
        }
        if seen.last() != Some(&(cols, k)) {
            seen.push((cols, k));
        }
    }
    assert!(seen.is_sorted() && seen.len() > 3, "{focused}: {seen:?}");
    assert_eq!(
        (seen[0], seen[seen.len() - 1]),
        ((1, 0), (3, 0)),
        "{focused}"
    );
    seen
}

#[test]
fn help_fits_at_every_width_and_falls_back_to_fewer_columns() {
    assert_eq!(
        every_width_fits(ON_THE_MAP, PAN),
        [(1, 0), (2, 2), (2, 3), (3, 0)]
    );
}

#[test]
fn help_fits_with_a_plugin_window_focused() {
    every_width_fits(WIKI, PAN);
}

#[test]
fn help_fits_with_a_long_key_binding() {
    every_width_fits(ON_THE_MAP, LONG_KEY);
}

#[test]
fn narrow_help_says_what_is_new_right_after_the_windows_and_the_org() {
    let (_, rows) = help_at("9.9.0", ON_THE_MAP, PAN, Some(40));
    let rows = squeezed(&rows);
    assert_eq!(
        rows[..22],
        [
            "",
            "windows",
            "Tab/S-Tab Cycle focus",
            ": Command palette",
            "",
            "Get more plugins",
            "Drive a car, ride a dragon, see the wind.",
            "Browse them, and add one in init.lua:",
            "https://github.com/ttymap",
            "",
            "What's new in 9.9.0",
            "",
            "Cars to drive",
            "Add ttymap-cars to ttymap.pack",
            "",
            "Tunnels",
            "Dashes from a dark mouth",
            "",
            "Bridges",
            "Twenty-five at their real height",
            "",
            "https://github.com/Kohei-Wada/ttymap/releases/tag/v9.9.0",
        ]
    );
    assert_eq!(rows[23], "map");
}

#[test]
fn help_at_a_patch_version_says_what_is_new_in_its_minor() {
    let (_, rows) = help_at("9.9.1", ON_THE_MAP, PAN, Some(40));
    let rows = squeezed(&rows);
    assert!(rows.contains(&"What's new in 9.9.0".to_string()));
    assert!(rows.contains(&"https://github.com/Kohei-Wada/ttymap/releases/tag/v9.9.0".to_string()));
}
