//! `ttymap snap`'s exit status when map tiles do and don't load.
//! Every request goes to a closed proxy port, so neither test uses the
//! network. Unix only: Windows finds the cache from its known-folder
//! API, which the environment can't point at a test directory.
#![cfg(unix)]

mod common;

use std::path::Path;
use std::process::Output;

use common::{home, ttymap};

/// Snap the middle of tile 14/14549/6451, small enough that it is the
/// only tile in view.
fn snap(home: &Path) -> Output {
    ttymap(home)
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
    let out = snap(home("fail").path());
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
    let tmp = home("cached");
    let home = tmp.path();
    common::put_tile(home, "https://tiles.invalid/b1/{z}/{x}/{y}.pbf");

    let out = snap(home);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(0), "{stderr}");
    assert!(stderr.is_empty(), "{stderr}");
    assert!(String::from_utf8_lossy(&out.stdout).contains('⣿'));
}

#[test]
fn a_tile_cache_turned_off_is_not_read() {
    let tmp = home("cache-off");
    let home = tmp.path();
    common::put_tile(home, "https://tiles.invalid/b1/{z}/{x}/{y}.pbf");
    let config = home.join("CONFIG/ttymap");
    std::fs::create_dir_all(&config).unwrap();
    std::fs::write(config.join("init.lua"), "ttymap.opt.cache.tiles = false\n").unwrap();

    let out = snap(home);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "{stderr}");
    assert!(
        stderr.contains("1 map tiles missing (14/14549/6451)"),
        "{stderr}"
    );
}
