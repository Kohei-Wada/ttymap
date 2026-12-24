//! The engine's layers, lowest first; a layer names none above it:
//!
//! - data: `map/{tile,terrain,area,styler}`
//! - drawing: `map/render`, but for its thread
//! - the wire: `ipc`, the commands and events with their format
//! - the child: `worker`, `map/render/thread`, `map/engine`
//! - the parent's camera: `map/state`, which reads from the drawing only
//!   the frame it was sent and the lens over it

use std::path::{Path, PathBuf};

const ORDER: &str = "the layers go data → drawing → ipc → the child \
                     (worker, thread, Engine); state reads only MapFrame and Lens \
                     from the drawing, and nothing below names it";

#[test]
fn drawing_and_data_name_neither_state_nor_ipc() {
    let mut leaks = Vec::new();
    for dir in [
        "map/render",
        "map/tile",
        "map/terrain",
        "map/area",
        "map/styler",
    ] {
        for path in sources(&src().join(dir)) {
            if path.ends_with("map/render/thread.rs") {
                continue;
            }
            for (at, line) in code(&path) {
                for name in [
                    "state::",
                    "MapState",
                    "ipc::",
                    "EngineCommand",
                    "EngineEvent",
                ] {
                    if names(&line, name) {
                        leaks.push(format!("{at} names {name}"));
                    }
                }
            }
        }
    }
    assert!(leaks.is_empty(), "{ORDER}:\n{}", leaks.join("\n"));
}

#[test]
fn ipc_names_neither_thread_nor_engine() {
    let mut leaks = Vec::new();
    for (at, line) in code(&src().join("ipc.rs")) {
        for name in ["thread::", "RenderHandle", "engine::", "Engine"] {
            if names(&line, name) {
                leaks.push(format!("{at} names {name}"));
            }
        }
    }
    assert!(leaks.is_empty(), "{ORDER}:\n{}", leaks.join("\n"));
}

#[test]
fn state_takes_only_the_frame_and_the_lens_from_the_drawing() {
    const TAKES: [&str; 2] = ["frame::MapFrame", "view3d::Lens"];
    // Cells to dots; it moves with the terminal's size, not the drawing.
    const KNOWN: [&str; 1] = ["canvas_size"];
    let mut leaks = Vec::new();
    for (at, line) in code(&src().join("map/state.rs")) {
        for (i, _) in line.match_indices("render::") {
            let rest = &line[i + "render::".len()..];
            if !TAKES
                .iter()
                .chain(&KNOWN)
                .any(|t| names(rest, t) && rest.starts_with(t))
            {
                leaks.push(format!("{at} takes render::{rest}"));
            }
        }
    }
    assert!(leaks.is_empty(), "{ORDER}:\n{}", leaks.join("\n"));
}

fn src() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("src")
}

/// The `.rs` files under `dir` but tests.
fn sources(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            out.extend(sources(&path));
        } else if path.extension().is_some_and(|e| e == "rs") {
            let stem = path.file_stem().unwrap().to_str().unwrap();
            if stem != "tests" && !stem.ends_with("_tests") {
                out.push(path);
            }
        }
    }
    out
}

/// The lines of `path` before its `mod tests`, but comments, each with
/// where it is.
fn code(path: &Path) -> Vec<(String, String)> {
    let text = std::fs::read_to_string(path).unwrap();
    let name = path.strip_prefix(src()).unwrap().display().to_string();
    let lines: Vec<&str> = text.lines().collect();
    let mut out = Vec::new();
    for (n, line) in lines.iter().enumerate() {
        let next = lines.get(n + 1).map_or("", |l| l.trim());
        if line.trim() == "#[cfg(test)]" && next.contains("mod tests") && next.ends_with('{') {
            break;
        }
        if !line.trim_start().starts_with("//") {
            out.push((format!("{name}:{}", n + 1), line.to_string()));
        }
    }
    out
}

/// `line` has `name` as a whole word or path.
fn names(line: &str, name: &str) -> bool {
    let word = |c: char| c.is_alphanumeric() || c == '_';
    line.match_indices(name).any(|(i, _)| {
        let before = line[..i].chars().next_back();
        let after = line[i + name.len()..].chars().next();
        before.is_none_or(|c| !word(c)) && (name.ends_with("::") || after.is_none_or(|c| !word(c)))
    })
}
