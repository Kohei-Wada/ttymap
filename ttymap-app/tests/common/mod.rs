//! What the app's integration tests share: a home of their own for
//! each test, a `ttymap` that uses no network, and the engine worker.
#![allow(dead_code)]

use std::fs;
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;

/// The one tile, 14/14549/6451 in Shinjuku, that tests put in the cache.
pub const FIXTURE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../ttymap-engine/tests/fixtures/shinjuku-14-14549-6451.pbf"
);

/// An empty directory for `test` in this test binary, removed on drop.
pub fn home(test: &str) -> tempfile::TempDir {
    tempfile::Builder::new()
        .prefix(&format!("ttymap-{}-{test}-", env!("CARGO_CRATE_NAME")))
        .tempdir()
        .unwrap()
}

/// `ttymap` with its XDG directories under `home`, every proxy
/// [`offline`], and no controlling terminal, so no request reaches the
/// network and an app that starts cannot draw or wait for keys.
pub fn ttymap(home: &Path) -> Command {
    let runtime = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../runtime");
    let mut command = Command::new(env!("CARGO_BIN_EXE_ttymap"));
    for var in ["CONFIG", "DATA", "CACHE", "STATE"] {
        command.env(format!("XDG_{var}_HOME"), home.join(var));
    }
    offline(&mut command)
        .env_remove("TTYMAP_LISTEN")
        .env("HOME", home)
        .env("TTYMAP_RUNTIME", runtime)
        .stdin(Stdio::null());
    without_terminal(&mut command);
    command
}

/// Start `command` in a session of its own, so it cannot open `/dev/tty`.
fn without_terminal(command: &mut Command) {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // SAFETY: `setsid` is async-signal-safe and touches no memory.
        unsafe {
            command.pre_exec(|| {
                libc::setsid();
                Ok(())
            });
        }
    }
    #[cfg(not(unix))]
    let _ = command;
}

/// `command` with every proxy a port that closes each connection at once.
fn offline(command: &mut Command) -> &mut Command {
    let proxy = format!("socks5h://127.0.0.1:{}", closing_port());
    for var in ["ALL_PROXY", "HTTPS_PROXY", "HTTP_PROXY"] {
        command.env(var, &proxy).env(var.to_lowercase(), &proxy);
    }
    command.env_remove("NO_PROXY").env_remove("no_proxy")
}

/// A port on this machine that takes each connection and closes it: a
/// closed port takes Windows about 2 s to refuse.
fn closing_port() -> u16 {
    static PORT: OnceLock<u16> = OnceLock::new();
    *PORT.get_or_init(|| {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || listener.incoming().for_each(drop));
        port
    })
}

/// Run `test` of this binary again in a child whose proxies go nowhere,
/// for a test that draws in its own process. True once the child
/// passed; false in the child, which runs the test.
pub fn rerun_offline(test: &str) -> bool {
    const CHILD: &str = "TTYMAP_TEST_OFFLINE";
    if std::env::var_os(CHILD).is_some() {
        return false;
    }
    let out = offline(&mut Command::new(std::env::current_exe().unwrap()))
        .args(["--exact", test, "--nocapture"])
        .env(CHILD, "1")
        .output()
        .expect("run the test again");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        out.status.success() && stdout.contains("1 passed"),
        "{test} offline:\n{stdout}\n{stderr}"
    );
    true
}

/// Where `ttymap` under `home` keeps its tile cache.
pub fn cache(home: &Path) -> PathBuf {
    if cfg!(target_os = "macos") {
        home.join("Library/Caches/ttymap")
    } else {
        home.join("CACHE/ttymap")
    }
}

/// Put [`FIXTURE`] in the cache under `home`, as served from `tiles`.
pub fn put_tile(home: &Path, tiles: &str) {
    let source = cache(home).join("openfreemap");
    fs::create_dir_all(source.join("b1/14")).unwrap();
    fs::write(
        source.join("tilejson.json"),
        format!(r#"{{"tiles":["{tiles}"]}}"#),
    )
    .unwrap();
    fs::copy(FIXTURE, source.join("b1/14/14549-6451.pbf")).unwrap();
}

/// `ttymap engine-worker` with its stdin and stdout piped, and no network.
pub fn engine_worker() -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_ttymap"));
    offline(&mut command)
        .arg("engine-worker")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped());
    command
}
