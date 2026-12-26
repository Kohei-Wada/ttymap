//! How `require` finds plugins and libs: `package.path` over the
//! runtime layers and the builtin searcher (`vm.rs`).

use std::path::Path;

use mlua::Lua;

use crate::registrar::LuaRegistryHandle;
use crate::test_support::{Vm, temp_dir};
use crate::vm::{extend_package_path, install_builtin_searcher, prepend_package_path};

/// A [`Vm`] whose `package.path` starts at `layer`'s `lua/`, so
/// `require "plugin.<name>"` resolves from it before the runtime layers.
fn vm_over(layer: &Path) -> Vm {
    crate::runtimepath::ensure_runtime_path_for_tests();
    let lua = crate::new_lua();
    prepend_package_path(&lua, &layer.join("lua"));
    Vm::install(lua, None)
}

/// A temp runtime layer with an empty `lua/plugin/`.
fn temp_layer(unique: &str) -> tempfile::TempDir {
    let dir = temp_dir(unique);
    std::fs::create_dir_all(dir.path().join("lua").join("plugin")).expect("mkdir lua/plugin");
    dir
}

fn write_plugin(layer: &Path, file_name: &str, lua: &str) {
    std::fs::write(layer.join("lua").join("plugin").join(file_name), lua).expect("write plugin");
}

fn write_plugin_dir(layer: &Path, name: &str, lua: &str) {
    let dir = layer.join("lua").join("plugin").join(name);
    std::fs::create_dir_all(&dir).expect("mkdir plugin dir");
    std::fs::write(dir.join("init.lua"), lua).expect("write plugin init.lua");
}

fn labels(r: &LuaRegistryHandle) -> Vec<String> {
    r.borrow()
        .palette_entries()
        .iter()
        .map(|(_, e)| e.label.clone())
        .collect()
}

#[test]
fn require_pushes_palette_entry_into_registry() {
    // `require "plugin.demo"` from init.lua-equivalent driver
    // executes the chunk via standard `package.path`; the
    // chunk's `register_*` calls push directly into the live
    // registry.
    let layer_tmp = temp_layer("require-pushes-entry");
    let layer = layer_tmp.path();
    write_plugin(
        layer,
        "demo.lua",
        r#"
        ttymap.on_tick(function(_map) end)
        ttymap.register_palette_command({ id = "demo", label = "Toggle demo", key = "d", invoke = function() return true end })
        "#,
    );

    let vm = vm_over(layer);
    vm.lua
        .load(r#"require "plugin.demo""#)
        .exec()
        .expect("require plugin.demo");

    let labels = labels(&vm.registry);
    assert!(
        labels.iter().any(|l| l == "Toggle demo"),
        "plugin's palette entry should be pushed into the registry, got {:?}",
        labels
    );

    let rows = vm.registry.borrow().key_rows();
    assert_eq!(
        rows,
        [("demo".into(), vec!["d".into()], "Toggle demo".into())]
    );
}

#[test]
fn directory_plugin_is_required_via_init_lua() {
    // `<layer>/lua/plugin/wiki/init.lua` is the plugin entry;
    // user does `require "plugin.wiki"`. Mirrors a directory-
    // shaped bundled plugin (e.g. satellite/).
    let layer_tmp = temp_layer("require-dir-plugin");
    let layer = layer_tmp.path();
    write_plugin_dir(
        layer,
        "biggie",
        r#"ttymap.register_palette_command({ label = "biggie", invoke = function() return true end })"#,
    );

    let vm = vm_over(layer);
    vm.lua
        .load(r#"require "plugin.biggie""#)
        .exec()
        .expect("require plugin.biggie");
    let ls = labels(&vm.registry);
    assert!(
        ls.iter().any(|l| l.contains("biggie")),
        "expected biggie/init.lua to register, got {:?}",
        ls
    );
}

#[test]
fn lib_require_does_not_register_anything() {
    // A lib at `lua/ttymap/foo.lua` is required via
    // `require "ttymap.foo"`. Resolves through package.path the
    // same way a plugin require does — there is no special
    // attribution path. The lib just returns a value; no
    // `register_*` calls fire, so the registry stays empty.
    let layer_tmp = temp_layer("lib-require");
    let layer = layer_tmp.path();
    std::fs::create_dir_all(layer.join("lua").join("ttymap")).expect("mkdir lua/ttymap");
    std::fs::write(
        layer.join("lua").join("ttymap").join("foo.lua"),
        r#"return { value = 42 }"#,
    )
    .expect("write lib");

    let vm = vm_over(layer);
    let v: i64 = vm
        .lua
        .load(r#"return require("ttymap.foo").value"#)
        .eval()
        .expect("require ttymap.foo");
    assert_eq!(v, 42);
    assert_eq!(vm.registry.borrow().palette_entry_count(), 0);
}

#[test]
fn requiring_same_plugin_twice_only_fires_once() {
    // Lua's `package.loaded` cache: after the first require runs
    // the chunk, subsequent `require "plugin.demo"` calls return
    // the cached value without re-executing. So system + user
    // init.lua both doing the same require register exactly
    // one entry.
    let layer_tmp = temp_layer("dedup");
    let layer = layer_tmp.path();
    write_plugin(
        layer,
        "demo.lua",
        r#"ttymap.register_palette_command({ label = "demo", invoke = function() return true end })"#,
    );

    let vm = vm_over(layer);
    vm.lua
        .load(r#"require "plugin.demo"; require "plugin.demo""#)
        .exec()
        .expect("double require");

    assert_eq!(
        vm.registry.borrow().palette_entry_count(),
        1,
        "duplicate require must not double-register"
    );
}

#[test]
fn submodule_require_resolves_as_plain_module() {
    // `require "plugin.tour.routes.italy"` from inside the
    // tour plugin's init.lua resolves through package.path
    // the same way the top-level `require "plugin.tour"`
    // does — both are just Lua module requires now. The
    // submodule returns a value used by the parent plugin's
    // `register_palette_command` call.
    let layer_tmp = temp_layer("submodule");
    let layer = layer_tmp.path();
    let tour_dir = layer.join("lua").join("plugin").join("tour");
    std::fs::create_dir_all(tour_dir.join("routes")).expect("mkdir routes");
    std::fs::write(
        tour_dir.join("routes").join("italy.lua"),
        r#"return { city = "Rome" }"#,
    )
    .expect("write submodule");
    std::fs::write(
        tour_dir.join("init.lua"),
        r#"
        local italy = require "plugin.tour.routes.italy"
        ttymap.register_palette_command({
            label = italy.city,
            invoke = function() return true end,
        })
        "#,
    )
    .expect("write tour/init.lua");

    let vm = vm_over(layer);
    vm.lua
        .load(r#"require "plugin.tour""#)
        .exec()
        .expect("require plugin.tour");
    // Exactly one palette entry — the submodule returned a
    // value, parent registered with that value as label.
    assert_eq!(labels(&vm.registry), vec!["Rome"]);
}

#[test]
fn package_path_extension_lets_require_find_siblings() {
    // Drop a `helper.lua` into a tempdir, point Lua's
    // `package.path` at it, then `require "helper"` from a
    // plain Lua chunk. The require must resolve to the file
    // we wrote — proves the extension is wired.
    let tmp = temp_dir("pkgpath-helper");
    let dir = tmp.path();
    std::fs::write(
        dir.join("helper.lua"),
        "return { greet = function(name) return 'hi ' .. name end }",
    )
    .unwrap();

    let lua = Lua::new();
    prepend_package_path(&lua, dir);
    let greeting: String = lua
        .load(r#"return require("helper").greet("world")"#)
        .eval()
        .expect("require should find helper.lua via prepended package.path");
    assert_eq!(greeting, "hi world");
}

#[test]
fn higher_priority_layer_shadows_lower_through_package_path() {
    // Mirrors new_lua: builtin searcher appended, then package.path
    // extended. The stdlib package.path searcher runs first, so it
    // decides which layer wins.
    let high_tmp = temp_layer("pkgpath-order-high");
    let high = high_tmp.path();
    let low_tmp = temp_layer("pkgpath-order-low");
    let low = low_tmp.path();
    for (layer, tag) in [(&high, "high"), (&low, "low")] {
        std::fs::create_dir_all(layer.join("lua")).expect("mkdir lua");
        std::fs::write(
            layer.join("lua").join("shadowed.lua"),
            format!("return '{tag}'"),
        )
        .expect("write module");
    }

    crate::runtimepath::ensure_runtime_path_for_tests();
    let lua = Lua::new();
    install_builtin_searcher(&lua).expect("install searcher");
    extend_package_path(&lua, &[high.to_path_buf(), low.to_path_buf()]);
    let got: String = lua
        .load(r#"return require("shadowed")"#)
        .eval()
        .expect("require shadowed");
    assert_eq!(got, "high");
}

#[test]
fn builtin_searcher_resolves_ttymap_fmt() {
    // Bundled lib script `ttymap.fmt` must be reachable via
    // `require` once the searcher is installed — proves the disk-
    // backed runtime-path searcher is wired into package.searchers.
    crate::runtimepath::ensure_runtime_path_for_tests();
    let lua = Lua::new();
    install_builtin_searcher(&lua).expect("install searcher");
    let out: String = lua
        .load(r#"return require("ttymap.fmt").distance(1500)"#)
        .eval()
        .expect("require ttymap.fmt should succeed");
    assert_eq!(out, "1.5km");
}

#[test]
fn builtin_searcher_misses_fall_through_to_standard_searchers() {
    // The custom searcher must signal "no match" with a string
    // (Lua's searcher protocol) rather than throwing, so unknown
    // requires still hit the standard "module not found" path.
    crate::runtimepath::ensure_runtime_path_for_tests();
    let lua = Lua::new();
    install_builtin_searcher(&lua).expect("install searcher");
    let res: mlua::Result<i64> = lua.load(r#"return require("nope.nope")"#).eval();
    assert!(res.is_err(), "unknown require should error normally");
}

#[test]
fn package_path_unchanged_for_unrelated_modules() {
    // The extension only adds a *prefix*; existing entries
    // (system Lua paths, mlua's defaults) stay reachable, so
    // a `require "doesnotexist"` still produces the standard
    // "module not found" error rather than something exotic.
    let tmp = temp_dir("pkgpath-passthrough");
    let dir = tmp.path();
    let lua = Lua::new();
    prepend_package_path(&lua, dir);
    let res: mlua::Result<i64> = lua.load(r#"return require("doesnotexist")"#).eval();
    assert!(res.is_err(), "non-existent require should still error");
}

/// The whole point of unifying init.lua's VM with the plugin VM:
/// a config-holder lib at `runtime/lua/ttymap/<name>.lua` is
/// reachable via `require "ttymap.<name>"` from BOTH init.lua
/// AND a plugin script, and both round-trips return the same
/// cached table — so a user's init.lua can pre-mutate the table
/// and the plugin sees the mutation when it loads later.
#[test]
fn init_lua_can_seed_config_for_a_plugin_via_require() {
    let layer_tmp = temp_layer("init-seeds-plugin-config");
    let layer = layer_tmp.path();
    std::fs::create_dir_all(layer.join("lua").join("ttymap")).expect("mkdir lua/ttymap");
    std::fs::write(
        layer.join("lua").join("ttymap").join("myplug.lua"),
        "return { label = 'default-label' }",
    )
    .expect("write lib");
    write_plugin(
        layer,
        "myplug.lua",
        r#"
        local cfg = require "ttymap.myplug"
        ttymap.register_palette_command({
            label = cfg.label,
            invoke = function() return true end,
        })
        "#,
    );

    let vm = vm_over(layer);
    // init.lua-style pre-pass: mutate the lib's table BEFORE the
    // plugin requires it. Lua's module cache makes the plugin's
    // `require "ttymap.myplug"` return the same table.
    vm.lua
        .load(r#"require("ttymap.myplug").label = "from-init""#)
        .exec()
        .expect("init pre-pass");
    // Now activate the plugin; it should pick up the mutated
    // label.
    vm.lua
        .load(r#"require "plugin.myplug""#)
        .exec()
        .expect("require plugin.myplug");

    let labels = labels(&vm.registry);
    assert!(
        labels.iter().any(|l| l == "from-init"),
        "plugin should read the mutated lib's `label`, got {:?}",
        labels,
    );
}

/// Driver test for the Lua-driven user-config flow: bundled
/// `runtime/init.lua` runs the plugins it ships FIRST, then
/// pulls in user config via
/// `require("ttymap.user_config").load()`. User init.lua
/// activates user plugins via `require "plugin.<name>"` (same
/// path as bundled — both go through `package.path`).
///
/// Stubs `ttymap.user_config` via `package.preload` so the test
/// doesn't have to mutate the real `~/.config/ttymap/init.lua`
/// (or the user's HOME).
#[test]
fn user_init_lua_runs_after_bundled_plugin_set() {
    let layer_tmp = temp_layer("user-after-bundled");
    let layer = layer_tmp.path();
    // Bundled plugin.
    write_plugin(
        layer,
        "alpha.lua",
        r#"ttymap.register_palette_command({ label = "alpha", invoke = function() return true end })"#,
    );
    // "User" plugin (lives in the same layer for the test;
    // production would put this under
    // `~/.config/ttymap/lua/plugin/`).
    write_plugin(
        layer,
        "user_beta.lua",
        r#"ttymap.register_palette_command({ label = "user-beta", invoke = function() return true end })"#,
    );
    // Bundled init.lua: standard order — bundled plugin first,
    // user config last.
    std::fs::write(
        layer.join("init.lua"),
        r#"
        require "plugin.alpha"
        require("ttymap.user_config").load()
        "#,
    )
    .expect("write bundled init.lua");

    let vm = vm_over(layer);

    // Stub `ttymap.user_config.load()`: simulates a user
    // init.lua. At the point it runs, the bundled plugin's
    // palette entry must already exist — proving user runs
    // AFTER bundled. Then it requires a user plugin.
    vm.lua
        .load(
            r#"
            package.preload["ttymap.user_config"] = function()
                return {
                    load = function()
                        _G.bundled_loaded_at_user_time =
                            package.loaded["plugin.alpha"] and 1 or 0
                        require "plugin.user_beta"
                    end,
                }
            end
            "#,
        )
        .exec()
        .expect("install user_config stub");

    let bundled_init = std::fs::read_to_string(layer.join("init.lua")).unwrap();
    vm.lua
        .load(&bundled_init)
        .set_name("bundled-init")
        .exec()
        .expect("run bundled init");

    // Bundled was already loaded by the time user_config.load ran.
    let count: i64 = vm
        .lua
        .globals()
        .get("bundled_loaded_at_user_time")
        .expect("global");
    assert_eq!(
        count, 1,
        "bundled plugin should have loaded BEFORE user config"
    );
    // Both entries land in registration order: bundled first,
    // then user.
    assert_eq!(labels(&vm.registry), vec!["alpha", "user-beta"]);
}
