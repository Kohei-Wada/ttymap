//! `ttymap -c <LUA>` as seen from a shell.

use std::path::PathBuf;
use std::process::{Command, Output};

fn ttymap(test: &str, args: &[&str]) -> Output {
    let home = std::env::temp_dir().join(format!("ttymap-c-{}-{test}", std::process::id()));
    let runtime = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../runtime");
    let mut command = Command::new(env!("CARGO_BIN_EXE_ttymap"));
    for var in ["CONFIG", "DATA", "CACHE", "STATE"] {
        command.env(format!("XDG_{var}_HOME"), home.join(var));
    }
    command
        .env("HOME", &home)
        .env("TTYMAP_RUNTIME", runtime)
        .args(args)
        .output()
        .expect("run ttymap")
}

#[test]
fn an_error_ends_ttymap_before_it_starts() {
    for (test, chunk, message) in [
        ("syntax", "x =", "ttymap: -c: syntax error: -c:1: "),
        (
            "comment",
            "-- a comment\nerror('no')",
            "ttymap: -c: runtime error: -c:2: no",
        ),
        (
            "runtime",
            "error('no')",
            "ttymap: -c: runtime error: -c:1: no",
        ),
    ] {
        let out = ttymap(test, &["-c", chunk]);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(1), "{stderr}");
        assert!(stderr.starts_with(message), "{stderr}");
        assert!(out.stdout.is_empty(), "the screen was drawn on");
    }
}

#[test]
fn only_the_interactive_app_takes_it() {
    for args in [["-c", "", "snap"], ["snap", "-c", ""]] {
        let out = ttymap("snap", &args);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(2), "{stderr}");
        assert!(stderr.contains("-c"), "{stderr}");
    }
}

#[test]
fn it_is_given_once() {
    let out = ttymap("twice", &["-c", "x =", "-c", "x ="]);
    assert_eq!(out.status.code(), Some(2));
}
