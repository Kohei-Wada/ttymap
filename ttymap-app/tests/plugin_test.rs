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

#[test]
fn the_bundled_plugins_pass_their_tests() {
    let out = test(&common::home("bundled"), &["plugins", "--main", "quake"]);
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert_eq!(out.status.code(), Some(0), "{stdout}");
    assert!(stdout.ends_with(" passed, 0 failed\n"), "{stdout}");
}

#[test]
fn each_test_passes_or_says_why_it_failed() {
    let home = common::home("pin");
    let config = home.join("CONFIG/ttymap");
    std::fs::create_dir_all(&config).unwrap();
    let ran = home.join("user-init-ran");
    std::fs::write(
        config.join("init.lua"),
        format!("io.open([[{}]], 'w'):close()", ran.display()),
    )
    .unwrap();

    let out = test(&home, &["ttymap-app/tests/fixtures/ttymap-pin"]);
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
fn a_plugin_it_cannot_find_is_an_error() {
    let out = test(&common::home("none"), &["plugins"]);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "{stderr}");
    assert!(stderr.contains("set main"), "{stderr}");
}
