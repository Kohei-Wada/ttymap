//! Every ```lua block in the docs and the README compiles.

#[test]
fn lua_blocks_in_the_docs_compile() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut pages = vec![root.join("README.md")];
    for entry in std::fs::read_dir(root.join("docs")).expect("docs/") {
        let path = entry.expect("docs/ entry").path();
        if path.extension().is_some_and(|e| e == "md") {
            pages.push(path);
        }
    }
    let lua = mlua::Lua::new();
    let mut failed = Vec::new();
    for page in &pages {
        let text = std::fs::read_to_string(page)
            .expect("page")
            .replace("\r\n", "\n");
        for (i, block) in text.split("```lua\n").skip(1).enumerate() {
            let code = block.split("```").next().unwrap_or_default();
            if let Err(e) = lua.load(code).into_function() {
                failed.push(format!("{} block {}: {e}", page.display(), i + 1));
            }
        }
    }
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}
