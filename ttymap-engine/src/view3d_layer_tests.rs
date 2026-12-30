//! The 3D view's layers, beside the engine's in `layer_tests.rs`: within
//! `map/render/view3d`, a module names none in a layer above its own.

use std::path::{Path, PathBuf};

/// The 3D view's modules by layer, lowest first; a module names none in
/// a layer above its own:
const LAYERS: [&[&str]; 6] = [
    // tools
    &["pool", "fog"],
    // the camera
    &["camera"],
    // the world's data
    &[
        "scene", "bridges", "deck", "stream", "tunnel", "cover", "stands", "blocks", "relief",
        "terrain", "store", "globe",
    ],
    // questions to it, where a point lands, and the output, which do
    // not call each other
    &["world", "lens", "place", "record", "layers", "pack"],
    // painters
    &[
        "buildings",
        "roads",
        "ground",
        "walls",
        "trees",
        "labels",
        "marks",
        "sky",
        "falling",
        "weather",
        "look",
    ],
    // the stages of a frame
    &["mod"],
];

/// Names that cross upward and stay, as no cost was found: painters
/// share `mod`'s `Painter` and `Bands`, the globe and the store hold
/// data and draw or fetch it too, and the output reads a few types and
/// constants of those that draw into it.
const CROSSINGS: [(&str, &str); 14] = [
    ("buildings", "mod"),
    ("trees", "mod"),
    ("ground", "mod"),
    ("roads", "mod"),
    ("walls", "mod"),
    ("globe", "mod"),
    ("globe", "labels"),
    ("globe", "look"),
    ("globe", "record"),
    ("store", "mod"),
    ("store", "buildings"),
    ("terrain", "record"),
    ("layers", "ground"),
    ("pack", "sky"),
];

#[test]
fn a_module_of_the_3d_view_names_none_above_its_layer() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/map/render/view3d");
    let layer = |m: &str| LAYERS.iter().position(|l| l.contains(&m));
    let mut leaks = Vec::new();
    for (name, path) in view3d_sources(&dir) {
        let Some(own) = layer(&name) else {
            leaks.push(format!("{name} has no layer"));
            continue;
        };
        let nested = path.parent() != Some(dir.as_path());
        for (n, line) in code_lines(&path) {
            for to in named(&line, nested) {
                let Some(theirs) = layer(&to) else {
                    leaks.push(format!("{name}.rs:{n} names {to}, which has no layer"));
                    continue;
                };
                if theirs > own && to != name && !CROSSINGS.contains(&(name.as_str(), to.as_str()))
                {
                    leaks.push(format!("{name}.rs:{n} names {to}"));
                }
            }
        }
    }
    leaks.sort();
    leaks.dedup();
    assert!(
        leaks.is_empty(),
        "a module names one in a layer above it:\n{}",
        leaks.join("\n")
    );
}

/// Each `.rs` file of the 3D view but tests, with the module it is part
/// of: `layers/*` are `layers`.
fn view3d_sources(dir: &Path) -> Vec<(String, PathBuf)> {
    let mut out = Vec::new();
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        let stem = path.file_stem().unwrap().to_str().unwrap().to_string();
        if path.is_dir() {
            out.extend(
                view3d_sources(&path)
                    .into_iter()
                    .map(|(_, p)| (stem.clone(), p)),
            );
        } else if path.extension().is_some_and(|e| e == "rs")
            && stem != "tests"
            && !stem.ends_with("_tests")
        {
            out.push((stem, path));
        }
    }
    out
}

/// The lines of `path` before its `mod tests`, but comments, numbered.
fn code_lines(path: &Path) -> Vec<(usize, String)> {
    let text = std::fs::read_to_string(path).unwrap();
    let lines: Vec<&str> = text.lines().collect();
    let mut out = Vec::new();
    for (n, line) in lines.iter().enumerate() {
        let next = lines.get(n + 1).map_or("", |l| l.trim());
        if line.trim() == "#[cfg(test)]" && next.contains("mod tests") && next.ends_with('{') {
            break;
        }
        if !line.trim_start().starts_with("//") {
            out.push((n + 1, line.to_string()));
        }
    }
    out
}

/// The modules of the 3D view a line names: through `super::` from a
/// file in the view's folder, `super::super::` from one nested in it,
/// or `self::` in `mod.rs`; an item of `mod.rs` itself names `mod`.
fn named(line: &str, nested: bool) -> Vec<String> {
    let modules: Vec<&str> = LAYERS.iter().flat_map(|l| l.iter().copied()).collect();
    let prefix = if nested { "super::super::" } else { "super::" };
    let mut out = Vec::new();
    for p in [prefix, "self::", "view3d::"] {
        for (i, _) in line.match_indices(p) {
            let before = line[..i].chars().next_back();
            if before.is_some_and(|c| c.is_alphanumeric() || c == '_' || c == ':') {
                continue;
            }
            if p == "self::" && nested {
                continue;
            }
            let rest = &line[i + p.len()..];
            let word: String = rest
                .chars()
                .take_while(|c| c.is_alphanumeric() || *c == '_')
                .collect();
            if rest.starts_with('{') {
                out.extend(group(rest, &modules));
            } else if modules.contains(&word.as_str()) {
                out.push(word);
            } else if p != "self::" && !word.is_empty() && word != "super" {
                out.push("mod".to_string());
            }
        }
    }
    out
}

/// The modules a `{a, b::c}` group names, and `mod` for its other items.
fn group(rest: &str, modules: &[&str]) -> Vec<String> {
    let inner = rest[1..].split('}').next().unwrap_or("");
    inner
        .split(',')
        .map(|item| item.trim().split("::").next().unwrap_or("").trim())
        .filter(|w| !w.is_empty())
        .map(|w| {
            if modules.contains(&w) {
                w.to_string()
            } else {
                "mod".to_string()
            }
        })
        .collect()
}
