//! South and west are negative: `--lat -34.6 --lon -58.4` must parse.

use std::process::Command;

#[test]
fn lat_and_lon_take_negative_numbers() {
    for command in [&[][..], &["snap"]] {
        let out = Command::new(env!("CARGO_BIN_EXE_ttymap"))
            .args(command)
            .args(["--lat", "-34.6", "--lon", "-58.4", "--help"])
            .output()
            .expect("run ttymap");
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "{command:?}: {stderr}");
    }
}
