//! Lua VM setup — fresh [`Lua`] state with runtime-path-aware
//! `package.searchers` and `package.path` extensions.
//!
//! [`new_lua`] is the single entry point for building a state. The
//! merged `build_subsystem` calls it once per ttymap process; the
//! same VM hosts init.lua and every `require`-d plugin
//! (nvim-style single state).
//!
//! What this module wires up:
//!
//! - **Lib searcher** (`install_builtin_searcher`, appended after
//!   the stdlib `package.searchers`): walks every runtime layer's
//!   `<layer>/lua/<rel>.lua` for `require "ttymap.fmt"`-style
//!   lookups; returns a plain chunk.
//! - **`package.path` extension** (`prepend_package_path`): sets
//!   `package.path` to each layer's `lua/`, and nothing else, so the
//!   `package.path` searcher resolves the same lib paths.
//! - **`package.path` searcher** (`install_file_searcher`, in place
//!   of the stdlib one): names each file from its root, so errors
//!   and tracebacks keep the file and line (see [`chunk_name`]).
//!
//! Plugins resolve as **plain Lua modules** under
//! `<layer>/lua/plugin/<name>.lua` — same `package.path` mechanism
//! as any other lib (`ttymap.fmt`, `ttymap.notify`, …). The
//! bundled `runtime/init.lua` activates each by name with
//! `require "plugin.<name>"`. There is no special plugin searcher;
//! "plugin" is just a Lua-side organisational unit (a `.lua` file
//! that calls `register_*`).

use std::path::{Path, PathBuf};

use mlua::{Function, Lua, Table};

use crate::runtime_path;

/// Build a fresh Lua state. Sandboxing / standard-library trimming
/// would happen here; for now we hand back the unmodified VM with
/// these extras wired in:
///
/// 0. `package.path` and `package.cpath` emptied first: ttymap
///    searches only its own runtime directories.
/// 1. A custom `package.searchers` entry that resolves `require` by
///    reading `<layer>/lua/<name>.lua` from disk, walking every
///    runtime-path layer in priority order — first hit wins, so a
///    user-tier `~/.config/ttymap/lua/ttymap/fmt.lua` shadows the
///    bundled one. Mirrors Neovim's runtime-path searcher.
/// 2. `package.path` extended with each runtime-path layer's `lua/`,
///    so the stdlib `package.path` searcher resolves the same lib
///    paths.
///
/// `<layer>/lua/plugin/<name>.lua` resolves via the same
/// `package.path` mechanism as any other lib — `require
/// "plugin.<name>"` from `runtime/init.lua` Just Works.
pub fn new_lua() -> Lua {
    let lua = Lua::new();
    if let Err(e) = clear_package_paths(&lua) {
        log::warn!("lua: failed to clear package.path: {}", e);
    }
    if let Err(e) = install_file_searcher(&lua) {
        log::warn!("lua: failed to install file searcher: {}", e);
    }
    if let Err(e) = install_builtin_searcher(&lua) {
        log::warn!("lua: failed to install builtin searcher: {}", e);
    }
    extend_package_path(&lua, runtime_path());
    lua
}

/// Empty `package.path` and `package.cpath`, so that `require` looks
/// only where ttymap puts: never in the working directory (`./?.lua`),
/// `$LUA_PATH` or Lua's built-in `/usr/local` paths.
fn clear_package_paths(lua: &Lua) -> mlua::Result<()> {
    let package: Table = lua.globals().get("package")?;
    package.set("path", "")?;
    package.set("cpath", "")
}

/// Put every layer's `lua/` in front of `package.path`, keeping
/// `layers` (highest priority first) in that order. Each prepend
/// lands in front of the previous one, so walk lowest priority first.
pub(super) fn extend_package_path(lua: &Lua, layers: &[PathBuf]) {
    for layer in layers.iter().rev() {
        prepend_package_path(lua, &layer.join("lua"));
    }
}

/// Append a `package.searchers` entry that resolves `require "x.y"`
/// by walking [`runtime_path`] and trying `<layer>/lua/x/y.lua` on
/// each layer in priority order. First hit wins.
///
/// When [`runtime_path`] is empty (early test, or runtime resolution
/// failed), the searcher reports a miss for every name and Lua falls
/// through to the standard `package.searchers`.
///
/// The searcher returns:
/// - `function` (the loaded chunk) on hit
/// - `string` (error message) on miss, which Lua appends to the
///   `module 'X' not found:` accumulator before trying the next
///   searcher
pub(super) fn install_builtin_searcher(lua: &Lua) -> mlua::Result<()> {
    let searcher = lua.create_function(|lua, name: String| -> mlua::Result<mlua::Value> {
        let layers = runtime_path();
        if layers.is_empty() {
            let msg = format!("\n\tno runtime path set, can't resolve '{}'", name);
            return Ok(mlua::Value::String(lua.create_string(&msg)?));
        }
        let rel = name.replace('.', "/");
        let mut tried: Vec<String> = Vec::new();
        for layer in layers {
            let path = layer.join("lua").join(format!("{}.lua", rel));
            match std::fs::read_to_string(&path) {
                Ok(source) => {
                    let name = format!("@{}", chunk_name(lua, &path.to_string_lossy()));
                    let chunk = lua.load(source).set_name(name).into_function()?;
                    return Ok(mlua::Value::Function(chunk));
                }
                Err(_) => tried.push(path.display().to_string()),
            }
        }
        let msg = format!(
            "\n\tno builtin lib '{}' (tried: {})",
            name,
            tried.join(", ")
        );
        Ok(mlua::Value::String(lua.create_string(&msg)?))
    })?;
    let package: Table = lua.globals().get("package")?;
    let searchers: Table = package.get("searchers")?;
    let len = searchers.len()?;
    searchers.set(len + 1, searcher)?;
    Ok(())
}

/// What Lua calls `file` in messages and tracebacks: its path from the
/// user's config dir, from another runtime layer behind `runtime/`, or
/// else all of it. Lua keeps only the last 60 bytes of a name.
pub(crate) fn chunk_name(lua: &Lua, file: &str) -> String {
    let config = lua
        .globals()
        .get::<Table>("ttymap")
        .and_then(|ttymap| ttymap.get::<Option<String>>("config_dir"))
        .ok()
        .flatten();
    short_name(
        Path::new(file),
        config.as_deref().map(Path::new),
        runtime_path(),
    )
    .unwrap_or_else(|| file.to_owned())
}

fn short_name(file: &Path, config: Option<&Path>, layers: &[PathBuf]) -> Option<String> {
    let from = |root: &Path| {
        let rel = file.strip_prefix(root).ok()?;
        (rel.starts_with("lua") || rel == Path::new("init.lua")).then(|| {
            rel.iter()
                .map(|part| part.to_string_lossy())
                .collect::<Vec<_>>()
                .join("/")
        })
    };
    config.and_then(from).or_else(|| {
        layers
            .iter()
            .find_map(|layer| from(layer))
            .map(|rel| format!("runtime/{rel}"))
    })
}

/// Replace the stdlib `package.path` searcher with one that names each
/// file by [`chunk_name`]. The full path still goes to the loader and
/// into a load error's message.
fn install_file_searcher(lua: &Lua) -> mlua::Result<()> {
    let name = lua.create_function(|lua, file: String| Ok(chunk_name(lua, &file)))?;
    let searcher: Function = lua
        .load(
            r#"
            local chunk_name = ...
            return function(name)
                local file, err = package.searchpath(name, package.path)
                if not file then return err end
                local f, text
                f, err = io.open(file, "rb")
                if f then
                    text, err = f:read("a")
                    f:close()
                end
                local chunk
                if text then
                    -- As loadfile does.
                    text = text:gsub("^\239\187\191", ""):gsub("^#", "--")
                    chunk, err = load(text, "@" .. chunk_name(file))
                end
                if not chunk then
                    error(("error loading module '%s' from file '%s':\n\t%s"):format(name, file, err), 0)
                end
                return chunk, file
            end
            "#,
        )
        .set_name("=file_searcher")
        .call(name)?;
    let package: Table = lua.globals().get("package")?;
    let searchers: Table = package.get("searchers")?;
    searchers.set(2, searcher)
}

/// Prepend `<dir>/?.lua` and `<dir>/?/init.lua` to Lua's
/// `package.path` so `require "name"` finds files siblings of the
/// caller in `dir`. Failure is logged; a Lua state without the extra
/// path finds only what other layers hold.
pub(super) fn prepend_package_path(lua: &Lua, dir: &Path) {
    let Some(dir_str) = dir.to_str() else {
        return;
    };
    let extra = format!("{0}/?.lua;{0}/?/init.lua", dir_str);
    let result: mlua::Result<()> = (|| {
        let package: Table = lua.globals().get("package")?;
        let existing: String = package.get("path")?;
        if existing.is_empty() {
            package.set("path", extra)
        } else {
            package.set("path", format!("{};{}", extra, existing))
        }
    })();
    if let Err(e) = result {
        log::warn!("lua: failed to extend package.path with {}: {}", dir_str, e);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lua_evaluates_a_basic_expression() {
        let lua = new_lua();
        let n: i64 = lua.load("return 2 + 2").eval().expect("eval 2+2");
        assert_eq!(n, 4);
    }

    #[test]
    fn lua_can_call_a_rust_closure() {
        let lua = new_lua();
        let double = lua
            .create_function(|_, n: i64| Ok(n * 2))
            .expect("create_function");
        lua.globals().set("double", double).expect("set global");
        let n: i64 = lua.load("return double(7)").eval().expect("call");
        assert_eq!(n, 14);
    }

    #[test]
    fn lua_can_return_a_table_to_rust() -> mlua::Result<()> {
        let lua = new_lua();
        let table: mlua::Table = lua.load("return { name = 'hi', n = 3 }").eval()?;
        let name: String = table.get("name")?;
        let n: i64 = table.get("n")?;
        assert_eq!(name, "hi");
        assert_eq!(n, 3);
        Ok(())
    }

    const LONG: &str = "/home/someone/a-directory-long-enough-that-lua-would-cut-the-line-off";

    fn name(file: &str) -> Option<String> {
        let config = PathBuf::from(LONG).join("config");
        let layers = [config.clone(), PathBuf::from(LONG).join("data")];
        short_name(Path::new(file), Some(&config), &layers)
    }

    #[test]
    fn user_files_are_named_from_the_config_dir() {
        assert_eq!(
            name(&format!("{LONG}/config/init.lua")).unwrap(),
            "init.lua"
        );
        assert_eq!(
            name(&format!("{LONG}/config/lua/plugin/help.lua")).unwrap(),
            "lua/plugin/help.lua"
        );
    }

    #[test]
    fn runtime_files_are_named_behind_runtime() {
        assert_eq!(
            name(&format!("{LONG}/data/lua/plugin/help.lua")).unwrap(),
            "runtime/lua/plugin/help.lua"
        );
        assert_eq!(
            name(&format!("{LONG}/data/init.lua")).unwrap(),
            "runtime/init.lua"
        );
    }

    #[test]
    fn other_files_keep_their_path() {
        assert_eq!(
            name(&format!("{LONG}/data/pack/o/r/lua/plugin/demo.lua")),
            None
        );
        assert_eq!(name("/elsewhere/lua/plugin/help.lua"), None);
    }
}
