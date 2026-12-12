//! `ttymap snap`'s exit status when map tiles do and don't load.
//! Every request goes to a closed proxy port, so neither test uses the
//! network. Unix only: Windows finds the cache from its known-folder
//! API, which the environment can't point at a test directory.
#![cfg(unix)]

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const FIXTURE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../ttymap-engine/tests/fixtures/shinjuku-14-14549-6451.pbf"
);

fn home(test: &str) -> PathBuf {
    let home = std::env::temp_dir().join(format!("ttymap-snap-{}-{test}", std::process::id()));
    let _ = fs::remove_dir_all(&home);
    home
}

/// Snap the middle of tile 14/14549/6451, small enough that it is the
/// only tile in view.
fn snap(home: &Path) -> Output {
    let runtime = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../runtime");
    let mut command = Command::new(env!("CARGO_BIN_EXE_ttymap"));
    for var in ["CONFIG", "DATA", "CACHE", "STATE"] {
        command.env(format!("XDG_{var}_HOME"), home.join(var));
    }
    for var in ["ALL_PROXY", "HTTPS_PROXY", "HTTP_PROXY"] {
        command
            .env(var, "socks5h://127.0.0.1:1")
            .env(var.to_lowercase(), "socks5h://127.0.0.1:1");
    }
    command
        .env_remove("NO_PROXY")
        .env_remove("no_proxy")
        .env("HOME", home)
        .env("TTYMAP_RUNTIME", runtime)
        .args([
            "snap",
            "--lat",
            "35.68407",
            "--lon",
            "139.69116",
            "--zoom",
            "14.5",
            "--cols",
            "20",
            "--rows",
            "6",
            "--timeout-ms",
            "2000",
        ])
        .output()
        .expect("run ttymap")
}

#[test]
fn a_tile_that_never_loads_fails_snap() {
    let out = snap(&home("fail"));
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "{stderr}");
    assert!(
        stderr.contains("the map is incomplete: 1 map tiles missing (14/14549/6451)"),
        "{stderr}"
    );
    assert!(!out.stdout.is_empty(), "the frame is still written");
}

#[test]
fn a_tile_from_the_disk_cache_passes() {
    let home = home("cached");
    let cache = if cfg!(target_os = "macos") {
        home.join("Library/Caches/ttymap")
    } else {
        home.join("CACHE/ttymap")
    };
    let source = cache.join("openfreemap");
    fs::create_dir_all(source.join("b1/14")).unwrap();
    fs::write(
        source.join("tilejson.json"),
        r#"{"tiles":["https://tiles.invalid/b1/{z}/{x}/{y}.pbf"]}"#,
    )
    .unwrap();
    fs::copy(FIXTURE, source.join("b1/14/14549-6451.pbf")).unwrap();

    let out = snap(&home);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(0), "{stderr}");
    assert!(stderr.is_empty(), "{stderr}");
    assert!(String::from_utf8_lossy(&out.stdout).contains('⣿'));
}
