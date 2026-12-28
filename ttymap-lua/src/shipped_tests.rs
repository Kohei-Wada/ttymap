//! What the shipped `runtime/init.lua` registers.

use ttymap_config::Config;
use ttymap_shared::key::{KeyCode, KeyModifiers};

use crate::registrar::LuaRegistryHandle;
use crate::test_support::{Vm, app_dirs, fetched_plugins, temp_dir};

/// Run the shipped `runtime/init.lua` after `stubs`, without the
/// developer's own init.lua or a spawned process.
fn run_shipped_init(name: &str, stubs: &str) -> (Vm, tempfile::TempDir) {
    crate::runtimepath::ensure_runtime_path_for_tests();
    let lua = crate::new_lua();
    crate::init_lua::install_ttymap_global(&lua, &Config::default()).expect("install opt + keymap");
    let home = temp_dir(name);
    let vm = Vm::install(lua, Some(&app_dirs(home.path())));
    vm.exec(
        r#"
        require("ttymap.user_config").load = function() end
        spawned = 0
        ttymap.process = { spawn = function() spawned = spawned + 1 end }
        "#,
    );
    vm.exec(stubs);
    let init = crate::runtime_path()[0].join("init.lua");
    vm.lua
        .load(std::fs::read_to_string(init).expect("init.lua"))
        .exec()
        .expect("run init.lua");
    (vm, home)
}

fn palette_of(registry: &LuaRegistryHandle) -> Vec<String> {
    let mut palette: Vec<String> = registry
        .borrow()
        .palette_entries()
        .iter()
        .map(|(_, e)| format!("{}|{}", e.label, e.hint))
        .collect();
    palette.sort();
    palette
}

const SHIPPED_PALETTE: [&str; 16] = [
    "Export frame as ANSI|",
    "Find a place in view|/",
    "Flight: look back|",
    "Fly|",
    "Jump to here (current location)|",
    "Plugins|",
    "Restore plugins|",
    "Save this area|",
    "Saved areas|",
    "Search the world|s",
    "Sky|",
    "Toggle bookmarks|m",
    "Toggle center marker|c",
    "Toggle help|?",
    "Toggle minimap|M",
    "Update plugins|",
];

/// Moving a plugin out of `runtime/` must not change what a checkout
/// registers. The plugins with their own repositories are fetched from
/// the first frame on, not while init.lua runs.
#[test]
fn checkout_registers_the_same_surface() {
    let (vm, _home) = run_shipped_init("same-surface", "");

    let spawned: usize = vm.lua.globals().get("spawned").unwrap();
    assert_eq!(spawned, 0);
    // The plugins' own subscriptions, the chrome's frame count, and the
    // wait for the first frame to install the others.
    assert_eq!(vm.ticks.len(), 10);
    assert_eq!(palette_of(&vm.registry), SHIPPED_PALETTE);
    let registry = vm.registry.borrow();
    // Seven keys, and `sky` and the two each of `areas` and of the
    // flight's palette, which have none until a user binds one.
    assert_eq!(registry.key_count(), 12);
    for key in "/?cfmsM".chars() {
        assert!(
            registry
                .find_key(KeyCode::Char(key), KeyModifiers::NONE)
                .is_some(),
            "{key}"
        );
    }
}

#[test]
fn a_failing_shipped_plugin_leaves_out_only_itself() {
    let (vm, _home) = run_shipped_init(
        "help-fails",
        r#"
        package.preload["plugin.help"] = function() error("broken help", 0) end
        notes = {}
        ttymap.notify = function(msg) notes[#notes + 1] = msg end
        require("ttymap.user_config").load = function() user_ran = true end
        "#,
    );

    let notes: Vec<String> = vm.lua.globals().get("notes").unwrap();
    assert_eq!(notes, ["broken help"]);
    assert!(vm.lua.globals().get::<bool>("user_ran").unwrap());
    let without_help: Vec<&str> = SHIPPED_PALETTE
        .into_iter()
        .filter(|e| *e != "Toggle help|?")
        .collect();
    assert_eq!(palette_of(&vm.registry), without_help);
}

#[test]
fn default_list_matches_the_plugins_directory() {
    crate::runtimepath::ensure_runtime_path_for_tests();
    let listed: Vec<String> = crate::new_lua()
        .load(r#"return require("ttymap.pack.defaults")[1].plugins"#)
        .eval()
        .expect("defaults");
    let mut present: Vec<String> = std::fs::read_dir(fetched_plugins().join("plugin"))
        .expect("plugins directory")
        .map(|e| e.unwrap().path())
        .map(|p| p.file_stem().unwrap().to_string_lossy().into_owned())
        .collect();
    present.sort();
    assert_eq!(listed, present);
}

#[test]
fn other_default_repositories_pin_a_version_and_hold_one_plugin() {
    crate::runtimepath::ensure_runtime_path_for_tests();
    let bad: Vec<String> = crate::new_lua()
        .load(
            r#"
            ttymap = { version = "0.0.0" }
            local spec, bad = require("ttymap.pack.spec"), {}
            for i, d in ipairs(require("ttymap.pack.defaults")) do
                local ok = d.id == spec.parse(d.source).id
                if i > 1 then
                    ok = ok and type(d.version) == "string" and not d.root and d.plugins == nil
                end
                if not ok then bad[#bad + 1] = d.source end
            end
            return bad
            "#,
        )
        .eval()
        .expect("defaults");
    assert!(bad.is_empty(), "{bad:?}");
}

#[test]
fn a_moved_plugin_named_in_the_old_form_names_its_repository() {
    crate::runtimepath::ensure_runtime_path_for_tests();
    let errors: Vec<String> = crate::new_lua()
        .load(
            r#"
            ttymap = { version = "0.0.0" }
            local spec, out = require("ttymap.pack.spec"), {}
            for _, name in ipairs({ "aircraft", "geo_quiz", "geohash", "quake", "satellite", "terminator", "wiki" }) do
                local _, err = spec.parse({ "Kohei-Wada/ttymap", opts = { [name] = {} } })
                out[#out + 1] = err
            end
            local _, err = spec.parse({ "Kohei-Wada/ttymap", plugins = { "satellite" } })
            out[#out + 1] = err
            return out
            "#,
        )
        .eval()
        .expect("parse");
    let want: Vec<String> = [
        "aircraft",
        "geo_quiz",
        "geohash",
        "quake",
        "satellite",
        "terminator",
        "wiki",
        "satellite",
    ]
    .iter()
    .map(|name| {
        let repo = format!("ttymap/ttymap-{}", name.replace('_', "-"));
        format!("{name} is in {repo} now: declare {{ \"{repo}\" }} (docs/migrating.md)")
    })
    .collect();
    assert_eq!(errors, want);
}
