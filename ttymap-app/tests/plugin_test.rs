//! `ttymap test`: the bundled plugins' tests pass, and a run says which
//! of a plugin's tests failed and why, without the user's own files.
#![cfg(unix)]

mod common;

use std::path::Path;
use std::process::Output;

fn test(home: &Path, args: &[&str]) -> Output {
    common::ttymap(home)
        .arg("test")
        .args(args)
        .current_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/.."))
        .output()
        .expect("run ttymap")
}

// About 6 s in a debug build: the flight's 149 specs run one after another.
#[test]
fn the_bundled_plugins_pass_their_tests() {
    let out = test(
        common::home("bundled").path(),
        &["plugins", "--main", "tps"],
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert_eq!(out.status.code(), Some(0), "{stdout}");
    assert!(stdout.ends_with(" passed, 0 failed\n"), "{stdout}");
}

#[test]
fn each_test_passes_or_says_why_it_failed() {
    let tmp = common::home("pin");
    let home = tmp.path();
    let config = home.join("CONFIG/ttymap");
    std::fs::create_dir_all(&config).unwrap();
    let ran = home.join("user-init-ran");
    std::fs::write(
        config.join("init.lua"),
        format!("io.open([[{}]], 'w'):close()", ran.display()),
    )
    .unwrap();

    let out = test(home, &["ttymap-app/tests/fixtures/ttymap-pin"]);
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert_eq!(out.status.code(), Some(1), "{stdout}");
    assert_eq!(
        stdout,
        "ok   test/pin_spec.lua: pin pins the map center
FAIL test/pin_spec.lua: pin fails with the whole message
     test/pin_spec.lua:12: one
     two
FAIL test/pin_spec.lua: pin fails on an error a callback raises
     test/pin_spec.lua:15: in a tick
FAIL test/pin_spec.lua: pin fails on a request no answer matches
     no saved answer for https://example.com/none
ok   test/pin_spec.lua: pin answers from what it saved
ok   test/pin_spec.lua: pin moves the clock it is given
ok   test/pin_spec.lua: pin starts the world's clock at noon UTC on 2026-01-01 and steps it
4 passed, 3 failed
"
    );
    assert!(!ran.exists(), "the user's init.lua ran");
    for dir in ["DATA", "CACHE", "STATE"] {
        assert!(!home.join(dir).exists(), "wrote under {dir}");
    }
}

#[test]
fn the_plugin_loads_its_own_modules_first() {
    let tmp = common::home("own");
    let home = tmp.path();
    let write = |file: &str, text: &str| {
        let file = home.join(file);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, text).unwrap();
    };
    write("ttymap-own/lua/plugin/own.lua", "return {}");
    write("ttymap-own/lua/own/util.lua", "return 'own'");
    write(
        "ttymap-own/test/own_spec.lua",
        "it('loads its own', function() assert(require 'own.util' == 'own', package.path) end)",
    );
    for decoy in ["DATA/ttymap/lua", "."] {
        write(&format!("{decoy}/plugin/own.lua"), "error 'not its own'");
        write(&format!("{decoy}/own/util.lua"), "return 'not its own'");
    }

    let out = common::ttymap(home)
        .args(["test", "ttymap-own"])
        .current_dir(home)
        .output()
        .expect("run ttymap");
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert_eq!(out.status.code(), Some(0), "{stdout}");
    assert_eq!(
        stdout,
        "ok   test/own_spec.lua: loads its own\n1 passed, 0 failed\n"
    );
}

/// Run `ttymap test` from `home` on a repository `ttymap-own` there,
/// with `files` written into it beside a plugin `own`.
fn own(home: &Path, files: &[(&str, &str)]) -> Output {
    let repo = home.join("ttymap-own");
    for (file, text) in [("lua/plugin/own.lua", "return {}")].iter().chain(files) {
        let file = repo.join(file);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, text).unwrap();
    }
    common::ttymap(home)
        .args(["test", "ttymap-own"])
        .current_dir(home)
        .output()
        .expect("run ttymap")
}

#[test]
fn specs_share_what_test_holds_and_run_in_the_repository() {
    let out = own(
        common::home("shared").path(),
        &[
            (
                "test/helper.lua",
                "return io.open('lua/plugin/own.lua') ~= nil",
            ),
            (
                "test/own_spec.lua",
                "it('shares a helper', function() assert(require 'helper') end)",
            ),
        ],
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert_eq!(out.status.code(), Some(0), "{stdout}");
    assert_eq!(
        stdout,
        "ok   test/own_spec.lua: shares a helper\n1 passed, 0 failed\n"
    );
}

#[test]
fn a_test_lets_go_of_keys_as_a_terminal_does() {
    let spec = r#"local t = require "ttymap.test"
local log = {}
local function bind()
    ttymap.register_keybind({
        id = "own_hold", key = "b",
        invoke = function() log[#log + 1] = "down" end,
        on_release = function() log[#log + 1] = "up" end,
    })
end
it("holds no key where releases do not come", function()
    bind()
    t.keys("b", "b")
    t.step(10)
    assert(not ttymap.keymap.releases())
    assert(table.concat(log, " ") == "down down", table.concat(log, " "))
end)
it("lets go of a key once releases come", function()
    log = {}
    bind()
    t.keys("b")
    t.release("b")
    assert(ttymap.keymap.releases())
    t.keys("b", "b")
    t.step(10)
    assert(table.concat(log, " ") == "down down down", table.concat(log, " "))
    t.release("b")
    assert(table.concat(log, " ") == "down down down up", table.concat(log, " "))
end)
"#;
    let out = own(
        common::home("release").path(),
        &[("test/own_spec.lua", spec)],
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert_eq!(out.status.code(), Some(0), "{stdout}");
    assert_eq!(
        stdout,
        "ok   test/own_spec.lua: holds no key where releases do not come
ok   test/own_spec.lua: lets go of a key once releases come
2 passed, 0 failed
"
    );
}

#[test]
fn a_test_stands_on_the_ground_it_sets() {
    let spec = r#"local t = require "ttymap.test"
it("stands on the ground it sets", function()
    assert(ttymap.world.elevation(139.7, 35.7) == nil)
    local seen
    ttymap.on_tick(function(frame) seen = frame:elevation(139.7, 35.7) end)
    t.ground(120)
    t.step()
    assert(ttymap.world.elevation(139.7, 35.7) == 120)
    assert(seen == 120, tostring(seen))
end)
"#;
    let out = own(
        common::home("ground").path(),
        &[("test/own_spec.lua", spec)],
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert_eq!(out.status.code(), Some(0), "{stdout}");
    assert_eq!(
        stdout,
        "ok   test/own_spec.lua: stands on the ground it sets\n1 passed, 0 failed\n"
    );
}

#[test]
fn a_plugin_it_cannot_find_is_an_error() {
    let tmp = common::home("none");
    let home = tmp.path();
    for name in ["a", "b"] {
        let file = home.join(format!("two/lua/plugin/{name}.lua"));
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, "return {}").unwrap();
    }
    std::fs::create_dir(home.join("two/test")).unwrap();
    std::fs::write(home.join("two/test/a_spec.lua"), "").unwrap();
    let out = common::ttymap(home)
        .args(["test", "two"])
        .current_dir(home)
        .output()
        .expect("run ttymap");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "{stderr}");
    assert!(stderr.contains("set main"), "{stderr}");
}
