//! The seam between the 3D view's geometry and its dots: modules that
//! project the scene hand what they draw to `record` and never touch
//! the dot buffers or the cells, so another drawer could take their
//! output.

const DOT_SIDE: [&str; 6] = ["layers", "pack", "record", "mod", "seam_tests", "weather"];
/// Modules that still write cells themselves.
const KNOWN: [&str; 2] = ["labels", "marks"];
const BANNED: [&str; 7] = [
    "layers::",
    "pack::",
    "Layers",
    "Dots",
    "Tints",
    "MapCell",
    "FrameLabel",
];

#[test]
fn geometry_modules_stay_off_the_dots() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/map/render/view3d");
    let mut leaks = Vec::new();
    for entry in std::fs::read_dir(&dir).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_none_or(|e| e != "rs") {
            continue;
        }
        let name = path.file_stem().unwrap().to_str().unwrap().to_string();
        if DOT_SIDE.contains(&name.as_str())
            || KNOWN.contains(&name.as_str())
            || name.ends_with("_tests")
        {
            continue;
        }
        let src = std::fs::read_to_string(&path).unwrap();
        let code = src.split("#[cfg(test)]").next().unwrap();
        for (n, line) in code.lines().enumerate() {
            if line.trim_start().starts_with("//") {
                continue;
            }
            if let Some(b) = BANNED.iter().find(|b| line.contains(*b)) {
                leaks.push(format!("{name}.rs:{} uses {b}", n + 1));
            }
        }
    }
    assert!(
        leaks.is_empty(),
        "geometry reaches the dots:\n{}",
        leaks.join("\n")
    );
}
