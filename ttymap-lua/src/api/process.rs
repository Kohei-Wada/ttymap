//! `ttymap.process` — run a program in the background.
//!
//! `:spawn(argv [, opts])` starts `argv[1]` with the remaining
//! elements as its arguments and returns a [`ProcessJob`] the plugin
//! polls. No shell is involved: `argv` goes straight to the OS.
//! `opts` (a table):
//!   - `cwd` — directory to run in
//!   - `env` — `{ NAME = "value" }` changes to the inherited
//!     environment; `false` removes a variable
//!
//! stdin is empty, both output streams are captured and the child has
//! no terminal, so it can't prompt on or draw over the raw-mode screen.
//!
//! Lua-side: `local result, err = job:try_take()` polls — `nil, nil`
//! while running, then exactly once either `{ code, stdout, stderr }`
//! or `nil, err`. A non-zero exit is a result; `err` means the program
//! could not be started or waited for. `code` is `nil` when a signal
//! ended the child. `job:cancel()` stops the child and discards the
//! outcome. Dropping the job does neither: garbage collection timing
//! should not decide whether a program is killed.
//!
//! `:open(argv [, opts])` starts the same way and returns a
//! [`Connection`](super::connection::Connection) instead: the program's
//! stdout a line at a time while it runs, and its stdin to send on.

use super::connection::Connections;
use super::ns::Methods;
use std::io::Read;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::thread::{self, JoinHandle};
use std::time::Duration;
#[cfg(unix)]
use std::time::Instant;

use mlua::{Table, UserData, Value};

/// How often a worker checks its child and the cancel flag.
pub(super) const POLL_INTERVAL: Duration = Duration::from_millis(20);

/// How long a cancelled child gets between SIGTERM and SIGKILL.
pub(super) const TERM_GRACE: Duration = Duration::from_secs(1);

pub struct HostProcess {
    /// What `open` started and may still run.
    pub(super) connections: Rc<Connections>,
    /// How long a stopped child gets between SIGTERM and SIGKILL.
    pub(super) term_grace: Duration,
}

impl HostProcess {
    pub(super) fn new(connections: Rc<Connections>) -> Self {
        Self {
            connections,
            term_grace: TERM_GRACE,
        }
    }
}

struct Outcome {
    code: Option<i32>,
    stdout: String,
    stderr: String,
}

impl HostProcess {
    pub(crate) fn add_methods(methods: &mut Methods<'_, Self>) {
        methods.add_method("spawn", |_, this, (argv, opts): (Table, Option<Table>)| {
            let command = parse_command("ttymap.process.spawn", &argv, opts.as_ref())?;
            Ok(ProcessJob::start(command, this.term_grace))
        });
        methods.add_method("open", |_, this, (argv, opts): (Table, Option<Table>)| {
            let command = parse_command("ttymap.process.open", &argv, opts.as_ref())?;
            Ok(super::connection::open(
                command,
                &this.connections,
                this.term_grace,
            ))
        });
    }
}

fn bad_argument(name: &str, what: &str, got: &Value) -> mlua::Error {
    mlua::Error::external(format!("{name}: {what}, got {}", got.type_name()))
}

/// The command `name` (the Lua function, for its errors) was asked to run.
fn parse_command(name: &str, argv: &Table, opts: Option<&Table>) -> mlua::Result<Command> {
    let mut words = Vec::new();
    for value in argv.sequence_values::<Value>() {
        match value? {
            Value::String(s) => words.push(s.to_str()?.to_string()),
            other => return Err(bad_argument(name, "argv must hold only strings", &other)),
        }
    }
    let Some((program, args)) = words.split_first() else {
        return Err(mlua::Error::external(format!(
            "{name}: argv must not be empty"
        )));
    };
    let mut command = Command::new(program);
    command.args(args);

    super::args::check_opts(opts, name, &["cwd", "env"])?;
    let Some(opts) = opts else {
        return Ok(command);
    };
    match opts.get::<Value>("cwd")? {
        Value::Nil => {}
        Value::String(dir) => {
            command.current_dir(dir.to_str()?.to_string());
        }
        other => return Err(bad_argument(name, "cwd must be a string", &other)),
    }
    if let Some(env) = opts.get::<Option<Table>>("env")? {
        for pair in env.pairs::<String, Value>() {
            match pair? {
                (name, Value::String(value)) => {
                    command.env(name, value.to_str()?.to_string());
                }
                (name, Value::Boolean(false)) => {
                    command.env_remove(name);
                }
                (_, other) => {
                    return Err(bad_argument(
                        name,
                        "env values must be strings or false",
                        &other,
                    ));
                }
            }
        }
    }
    Ok(command)
}

/// Handle to one running program. A worker thread owns the child, so
/// neither polling nor cancelling ever blocks the caller.
pub struct ProcessJob {
    rx: mpsc::Receiver<Result<Outcome, String>>,
    cancelled: Arc<AtomicBool>,
}

impl ProcessJob {
    fn start(command: Command, term_grace: Duration) -> Self {
        let (tx, rx) = mpsc::channel();
        let cancelled = Arc::new(AtomicBool::new(false));
        let flag = cancelled.clone();
        thread::spawn(move || {
            if let Some(outcome) = run(command, &flag, term_grace) {
                let _ = tx.send(outcome);
            }
        });
        Self { rx, cancelled }
    }
}

impl UserData for ProcessJob {
    fn add_methods<M: mlua::UserDataMethods<Self>>(methods: &mut M) {
        methods.add_method("try_take", |lua, this, _: ()| {
            if this.cancelled.load(Ordering::Relaxed) {
                return Ok((None, None));
            }
            match this.rx.try_recv() {
                Ok(Ok(outcome)) => {
                    let result = lua.create_table()?;
                    result.set("code", outcome.code)?;
                    result.set("stdout", outcome.stdout)?;
                    result.set("stderr", outcome.stderr)?;
                    Ok((Some(result), None))
                }
                Ok(Err(err)) => Ok((None, Some(err))),
                Err(_) => Ok((None, None)),
            }
        });
        methods.add_method("cancel", |_, this, _: ()| {
            this.cancelled.store(true, Ordering::Relaxed);
            Ok(())
        });
    }
}

/// Run to completion. `None` means it was cancelled.
fn run(
    mut command: Command,
    cancelled: &AtomicBool,
    term_grace: Duration,
) -> Option<Result<Outcome, String>> {
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    detach_from_terminal(&mut command);
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(e) => {
            let program = command.get_program().to_string_lossy();
            return Some(Err(format!("{program}: {e}")));
        }
    };
    // One reader per pipe: a child blocks once either pipe's buffer is full.
    let stdout = read_in_background(child.stdout.take());
    let stderr = read_in_background(child.stderr.take());

    let mut status: Option<ExitStatus> = None;
    loop {
        if cancelled.load(Ordering::Relaxed) {
            if status.is_none() {
                stop(&mut child, term_grace);
            }
            // The readers are left alone: a grandchild may hold the pipes open.
            return None;
        }
        if status.is_none() {
            match child.try_wait() {
                Ok(s) => status = s,
                Err(e) => return Some(Err(e.to_string())),
            }
        }
        if let Some(status) = status
            && stdout.is_finished()
            && stderr.is_finished()
        {
            return Some(Ok(Outcome {
                code: status.code(),
                stdout: into_text(stdout),
                stderr: into_text(stderr),
            }));
        }
        thread::sleep(POLL_INTERVAL);
    }
}

/// Null stdin is not enough: ssh and others open the terminal themselves.
#[cfg(unix)]
pub(super) fn detach_from_terminal(command: &mut Command) {
    use std::os::unix::process::CommandExt;
    // SAFETY: setsid is async-signal-safe and the closure allocates nothing.
    unsafe {
        command.pre_exec(|| match libc::setsid() {
            -1 => Err(std::io::Error::last_os_error()),
            _ => Ok(()),
        });
    }
}

#[cfg(windows)]
pub(super) fn detach_from_terminal(command: &mut Command) {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    command.creation_flags(CREATE_NO_WINDOW);
}

fn read_in_background<R: Read + Send + 'static>(pipe: Option<R>) -> JoinHandle<Vec<u8>> {
    thread::spawn(move || {
        let mut bytes = Vec::new();
        if let Some(mut pipe) = pipe {
            let _ = pipe.read_to_end(&mut bytes);
        }
        bytes
    })
}

fn into_text(reader: JoinHandle<Vec<u8>>) -> String {
    let bytes = reader.join().unwrap_or_default();
    String::from_utf8_lossy(&bytes).into_owned()
}

/// Ask a child that is not reaped yet to exit, without waiting for it.
#[cfg(unix)]
pub(super) fn terminate(child: &mut Child) {
    if let Ok(pid) = libc::pid_t::try_from(child.id()) {
        // SAFETY: the child is not reaped yet, so the pid is still its own.
        unsafe { libc::kill(pid, libc::SIGTERM) };
    }
}

/// There is no asking on Windows.
#[cfg(not(unix))]
pub(super) fn terminate(child: &mut Child) {
    kill(child);
}

/// Ask the child to exit, so it can remove its lock files, then make it.
#[cfg(unix)]
fn stop(child: &mut Child, term_grace: Duration) {
    terminate(child);
    let asked = Instant::now();
    while asked.elapsed() < term_grace {
        if !matches!(child.try_wait(), Ok(None)) {
            return;
        }
        thread::sleep(POLL_INTERVAL);
    }
    kill(child);
}

#[cfg(not(unix))]
fn stop(child: &mut Child, _: Duration) {
    kill(child);
}

pub(super) fn kill(child: &mut Child) {
    let _ = child.kill();
    let _ = child.wait();
}

#[cfg(test)]
mod tests {
    use super::*;
    use mlua::{Lua, Table};
    use std::path::PathBuf;
    use std::time::Instant;

    fn new_lua() -> Lua {
        new_lua_with_grace(TERM_GRACE)
    }

    fn new_lua_with_grace(term_grace: Duration) -> Lua {
        let lua = Lua::new();
        let process = crate::api::ns::Namespace::build(
            &lua,
            "process",
            HostProcess {
                term_grace,
                ..HostProcess::new(Rc::default())
            },
            HostProcess::add_methods,
        )
        .expect("namespace");
        lua.globals().set("process", process).expect("set process");
        lua.load(
            r#"
            -- git is the one program every CI image has; its aliases run a shell.
            function sh(script)
                return { "git", "-c", "alias.x=!" .. script, "x" }
            end
            "#,
        )
        .exec()
        .expect("helpers");
        lua
    }

    fn temp_dir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("ttymap-process-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");
        dir
    }

    /// Long enough that only a broken job misses it, even on a loaded machine.
    const PATIENCE: Duration = Duration::from_secs(60);

    fn wait_until(mut done: impl FnMut() -> bool) -> bool {
        let start = Instant::now();
        while start.elapsed() < PATIENCE {
            if done() {
                return true;
            }
            thread::sleep(Duration::from_millis(10));
        }
        done()
    }

    /// Spawn with `args` (a Lua argument list) and poll for the outcome.
    fn run(lua: &Lua, args: &str) -> (Option<Table>, Option<String>) {
        lua.load(format!("job = process.spawn({args})"))
            .exec()
            .expect("spawn");
        let mut outcome = (None, None);
        wait_until(|| {
            outcome = lua
                .load("return job:try_take()")
                .eval::<(Option<Table>, Option<String>)>()
                .expect("try_take");
            outcome.0.is_some() || outcome.1.is_some()
        });
        outcome
    }

    fn run_ok(lua: &Lua, args: &str) -> Table {
        let (result, err) = run(lua, args);
        assert_eq!(err, None);
        result.expect("no outcome")
    }

    fn text(result: &Table, field: &str) -> String {
        result.get(field).expect(field)
    }

    fn code(result: &Table) -> Option<i32> {
        result.get("code").expect("code")
    }

    #[test]
    fn captures_stdout_and_exit_code() {
        let lua = new_lua();
        let r = run_ok(&lua, r#"{ "git", "--version" }"#);
        assert_eq!(code(&r), Some(0));
        assert!(text(&r, "stdout").starts_with("git version"));
    }

    #[test]
    fn outcome_is_delivered_once() {
        let lua = new_lua();
        run_ok(&lua, r#"{ "git", "--version" }"#);
        let again: (mlua::Value, mlua::Value) =
            lua.load("return job:try_take()").eval().expect("try_take");
        assert!(again.0.is_nil() && again.1.is_nil(), "{again:?}");
    }

    #[test]
    fn non_zero_exit_is_a_result() {
        let lua = new_lua();
        let r = run_ok(&lua, r#"sh("echo oops >&2; exit 3")"#);
        assert_eq!(code(&r), Some(3));
        assert!(text(&r, "stderr").contains("oops"));
    }

    #[test]
    fn missing_program_is_an_error() {
        let lua = new_lua();
        let (result, err) = run(&lua, r#"{ "ttymap-no-such-program" }"#);
        assert!(result.is_none());
        assert!(!err.expect("an error").is_empty());
    }

    #[test]
    fn cwd_is_used() {
        let dir = temp_dir("cwd");
        let lua = new_lua();
        lua.globals().set("dir", dir.to_str().unwrap()).unwrap();
        // GIT_* removed: a pre-commit hook sets them, and init would hit this repo.
        let r = run_ok(
            &lua,
            r#"{ "git", "init", "-q" }, { cwd = dir, env = {
                GIT_DIR = false, GIT_WORK_TREE = false, GIT_INDEX_FILE = false,
            } }"#,
        );
        assert_eq!(code(&r), Some(0));
        assert!(dir.join(".git").is_dir());
    }

    #[test]
    fn env_sets_a_variable() {
        let lua = new_lua();
        let r = run_ok(&lua, r#"sh('echo "$FOO"'), { env = { FOO = "bar" } }"#);
        assert_eq!(text(&r, "stdout").trim(), "bar");
    }

    #[test]
    fn env_false_removes_a_variable() {
        let lua = new_lua();
        let script = r#"sh('echo "$CARGO_MANIFEST_DIR"')"#;
        assert_ne!(text(&run_ok(&lua, script), "stdout").trim(), "");
        let r = run_ok(
            &lua,
            &format!("{script}, {{ env = {{ CARGO_MANIFEST_DIR = false }} }}"),
        );
        assert_eq!(text(&r, "stdout").trim(), "");
    }

    #[test]
    fn large_output_on_both_pipes() {
        let lua = new_lua();
        let r = run_ok(
            &lua,
            r#"sh([[head -c 300000 /dev/zero | tr "\0" a; head -c 300000 /dev/zero | tr "\0" b >&2]])"#,
        );
        assert_eq!(text(&r, "stdout").len(), 300_000);
        assert_eq!(text(&r, "stderr").len(), 300_000);
    }

    #[test]
    fn invalid_utf8_is_replaced() {
        let lua = new_lua();
        let r = run_ok(&lua, r#"sh([[printf "a\377b"]])"#);
        assert_eq!(text(&r, "stdout"), "a\u{fffd}b");
    }

    #[test]
    fn bad_arguments_throw() {
        let lua = new_lua();
        for args in [
            "{}",
            "{ 1 }",
            r#"{ "git" }, { env = { A = true } }"#,
            r#"{ "git" }, { env = { A = 1 } }"#,
            r#"{ "git" }, { cwd = 1 }"#,
        ] {
            let result = lua.load(format!("process.spawn({args})")).exec();
            assert!(result.is_err(), "spawn({args}) did not throw");
        }
    }

    #[test]
    fn cancel_hides_the_outcome() {
        let lua = new_lua();
        lua.load(r#"job = process.spawn(sh("sleep 5"))"#)
            .exec()
            .unwrap();
        lua.load("job:cancel(); job:cancel()").exec().unwrap();
        thread::sleep(Duration::from_millis(300));
        let after: (mlua::Value, mlua::Value) =
            lua.load("return job:try_take()").eval().expect("try_take");
        assert!(after.0.is_nil() && after.1.is_nil(), "{after:?}");
    }

    /// Start `script` under `sh` with `$1` a temp dir, wait for its `ready` file, cancel.
    #[cfg(unix)]
    fn cancel_when_ready(name: &str, script: &str, term_grace: Duration) -> PathBuf {
        let dir = temp_dir(name);
        let lua = new_lua_with_grace(term_grace);
        lua.globals().set("dir", dir.to_str().unwrap()).unwrap();
        lua.globals().set("script", script).unwrap();
        lua.load(r#"job = process.spawn({ "sh", "-c", script, "sh", dir })"#)
            .exec()
            .unwrap();
        let ready = dir.join("ready");
        assert!(wait_until(|| ready.exists()));
        lua.load("job:cancel()").exec().unwrap();
        dir
    }

    #[cfg(unix)]
    #[test]
    fn cancel_lets_the_child_clean_up() {
        // A loaded machine may not run the trap within TERM_GRACE.
        let dir = cancel_when_ready(
            "cleanup",
            r#"trap 'echo > "$1/cleaned"; exit 0' TERM
               echo > "$1/ready"
               while :; do sleep 0.05; done"#,
            PATIENCE,
        );
        let cleaned = dir.join("cleaned");
        assert!(wait_until(|| cleaned.exists()));
    }

    /// Ignores SIGTERM and writes its pid to `ready`.
    #[cfg(unix)]
    const STUBBORN: &str = r#"trap '' TERM
        echo $$ > "$1/tmp"; mv "$1/tmp" "$1/ready"
        while :; do sleep 0.05; done"#;

    #[cfg(unix)]
    #[test]
    fn cancel_does_not_wait_for_the_child() {
        let dir = cancel_when_ready("no-wait", STUBBORN, PATIENCE);
        let pid = read_pid(&dir.join("ready"));
        // SAFETY: the job does not kill or reap the child within PATIENCE.
        let alive = unsafe { libc::kill(pid, 0) } == 0;
        unsafe { libc::kill(pid, libc::SIGKILL) };
        assert!(alive, "cancel waited for the child to end");
    }

    #[cfg(unix)]
    #[test]
    fn cancel_kills_a_stubborn_child() {
        let dir = cancel_when_ready("stubborn", STUBBORN, TERM_GRACE);
        let pid = read_pid(&dir.join("ready"));
        // SAFETY: signal 0 only checks; the job reaps the child once it kills it.
        let gone = wait_until(|| unsafe { libc::kill(pid, 0) } == -1);
        assert!(gone, "the child is still running");
    }

    #[cfg(unix)]
    fn read_pid(file: &std::path::Path) -> libc::pid_t {
        std::fs::read_to_string(file)
            .unwrap()
            .trim()
            .parse()
            .unwrap()
    }

    /// A terminal belongs to a session, so a session leader has none to prompt on.
    #[cfg(unix)]
    #[test]
    fn child_is_cut_off_from_the_terminal() {
        let dir = temp_dir("session");
        let lua = new_lua();
        lua.globals().set("dir", dir.to_str().unwrap()).unwrap();
        lua.load(
            r#"job = process.spawn({ "sh", "-c",
                'echo $$ > "$1/tmp"; mv "$1/tmp" "$1/pid"; sleep 5', "sh", dir })"#,
        )
        .exec()
        .unwrap();
        let file = dir.join("pid");
        assert!(wait_until(|| file.exists()));
        let pid = read_pid(&file);
        // SAFETY: getsid only reads.
        assert_eq!(unsafe { libc::getsid(pid) }, pid);
        lua.load("job:cancel()").exec().unwrap();
    }
}
