//! A connection a plugin keeps open and takes messages from as they
//! arrive. `ttymap.process.open(argv [, opts])` makes one over a
//! program: its stdout a line at a time, its stdin to send on.
//!
//! Lua-side: `local line, err = conn:try_take()` polls — the next line,
//! `nil, nil` when none waits, and `nil, err` from then on once the
//! program has ended and its lines are taken (`"closed"` after a clean
//! exit, else the exit code and the last line of stderr).
//! `conn:send(line)` queues a line for stdin: `true`, or `nil, "full"`
//! / `nil, "closed"`. `conn:close()` stops the program as
//! `job:cancel()` does. A connection nothing holds is closed when it
//! is collected: no one could take from it or close it again. The
//! Lua state itself is never closed, so [`Connections::close_all`]
//! stops what is still open when the host shuts down.
//!
//! Both queues are bounded, so a side that stops reading holds the
//! other up instead of growing memory.

use std::cell::RefCell;
use std::io::{BufRead, BufReader, ErrorKind, Read, Write};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::rc::Rc;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, Weak, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use mlua::UserData;

use super::process::{POLL_INTERVAL, detach_from_terminal, kill, terminate};

/// Lines waiting in each direction before the sender is held up.
const QUEUE: usize = 256;

/// A line longer than this arrives in pieces.
const MAX_LINE: u64 = 1 << 20;

/// How much of the end of stderr is kept to explain a failure.
const STDERR_TAIL: usize = 4096;

const CLOSED: &str = "closed";

pub struct Connection {
    incoming: RefCell<Option<mpsc::Receiver<String>>>,
    outgoing: RefCell<Option<mpsc::SyncSender<Vec<u8>>>>,
    link: Arc<Link>,
}

/// What the plugin's side and the supervisor thread share.
struct Link {
    state: Mutex<State>,
    /// Why the program ended; set before the last sender of lines drops.
    ended: OnceLock<String>,
}

struct State {
    closed: bool,
    /// The program while it runs: gone once reaped, so no signal can
    /// reach a pid that is no longer its own.
    child: Option<Child>,
}

impl Link {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().expect("connection mutex poisoned")
    }

    /// Ask the program to exit; the supervisor makes it.
    fn close(&self) {
        // A poisoned lock is skipped: this runs in drop, and the
        // supervisor that would stop the program is gone with it.
        let Ok(mut state) = self.state.lock() else {
            return;
        };
        if !state.closed {
            state.closed = true;
            if let Some(child) = state.child.as_mut() {
                terminate(child);
            }
        }
    }
}

/// Every connection a plugin may still hold.
#[derive(Default)]
pub struct Connections(RefCell<Vec<Weak<Link>>>);

impl Connections {
    /// Stop every program still running.
    pub(crate) fn close_all(&self) {
        for link in self.0.take().iter().filter_map(Weak::upgrade) {
            link.close();
        }
    }
}

pub(super) fn open(
    command: Command,
    connections: &Rc<Connections>,
    term_grace: Duration,
) -> Connection {
    let (lines_tx, lines_rx) = mpsc::sync_channel(QUEUE);
    let (sent_tx, sent_rx) = mpsc::sync_channel(QUEUE);
    let link = Arc::new(Link {
        state: Mutex::new(State {
            closed: false,
            child: None,
        }),
        ended: OnceLock::new(),
    });
    {
        let mut open = connections.0.borrow_mut();
        open.retain(|link| link.strong_count() > 0);
        open.push(Arc::downgrade(&link));
    }
    let shared = link.clone();
    thread::spawn(move || supervise(command, &shared, lines_tx, sent_rx, term_grace));
    Connection {
        incoming: RefCell::new(Some(lines_rx)),
        outgoing: RefCell::new(Some(sent_tx)),
        link,
    }
}

impl Connection {
    fn close(&self) {
        // The reader and the writer end once their channels are gone.
        self.incoming.take();
        self.outgoing.take();
        self.link.close();
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        self.close();
    }
}

impl UserData for Connection {
    fn add_methods<M: mlua::UserDataMethods<Self>>(methods: &mut M) {
        methods.add_method("try_take", |_, this, _: ()| {
            let taken = match this.incoming.borrow().as_ref() {
                None => return Ok((None, Some(CLOSED.to_string()))),
                Some(lines) => lines.try_recv(),
            };
            match taken {
                Ok(line) => Ok((Some(line), None)),
                Err(mpsc::TryRecvError::Empty) => Ok((None, None)),
                Err(mpsc::TryRecvError::Disconnected) => {
                    // Lets the writer thread end.
                    this.outgoing.take();
                    let why = this.link.ended.get().map_or(CLOSED, String::as_str);
                    Ok((None, Some(why.to_string())))
                }
            }
        });
        methods.add_method("send", |_, this, line: mlua::LuaString| {
            let mut bytes = line.as_bytes().to_vec();
            bytes.push(b'\n');
            let sent = match this.outgoing.borrow().as_ref() {
                None => return Ok((None, Some(CLOSED))),
                Some(outgoing) => outgoing.try_send(bytes),
            };
            Ok(match sent {
                Ok(()) => (Some(true), None),
                Err(mpsc::TrySendError::Full(_)) => (None, Some("full")),
                Err(mpsc::TrySendError::Disconnected(_)) => (None, Some(CLOSED)),
            })
        });
        methods.add_method("close", |_, this, _: ()| {
            this.close();
            Ok(())
        });
    }
}

/// Run the program until it ends or the connection is closed.
fn supervise(
    mut command: Command,
    link: &Link,
    lines: mpsc::SyncSender<String>,
    sent: mpsc::Receiver<Vec<u8>>,
    term_grace: Duration,
) {
    command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    detach_from_terminal(&mut command);
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(e) => {
            let program = command.get_program().to_string_lossy();
            let _ = link.ended.set(format!("{program}: {e}"));
            return;
        }
    };
    let (stdin, stdout, stderr) = (child.stdin.take(), child.stdout.take(), child.stderr.take());
    thread::spawn(move || stdin.map(|pipe| write_lines(pipe, &sent)));
    // Kept until `ended` is set, so the plugin never sees the end without its reason.
    let reader_lines = lines.clone();
    let stdout = thread::spawn(move || stdout.map(|pipe| read_lines(pipe, &reader_lines)));
    let stderr = thread::spawn(move || stderr.map(read_tail).unwrap_or_default());
    {
        let mut state = link.lock();
        if state.closed {
            terminate(&mut child);
        }
        state.child = Some(child);
    }

    let mut status: Option<ExitStatus> = None;
    let mut closed_at: Option<Instant> = None;
    loop {
        {
            let mut state = link.lock();
            if let Some(child) = state.child.as_mut() {
                let overdue = closed_at.is_some_and(|at| at.elapsed() >= term_grace);
                if overdue {
                    kill(child);
                }
                match child.try_wait() {
                    Ok(None) => {}
                    Ok(Some(exit)) => {
                        status = Some(exit);
                        state.child = None;
                    }
                    Err(e) => {
                        let _ = link.ended.set(e.to_string());
                        state.child = None;
                        return;
                    }
                }
            }
            if state.closed {
                if state.child.is_none() {
                    // The readers are left alone: a grandchild may hold the pipes open.
                    return;
                }
                closed_at.get_or_insert_with(Instant::now);
            }
        }
        if let Some(status) = status
            && stdout.is_finished()
            && stderr.is_finished()
        {
            let _ = link
                .ended
                .set(reason(status, &stderr.join().unwrap_or_default()));
            drop(lines);
            return;
        }
        thread::sleep(POLL_INTERVAL);
    }
}

/// Why a program that ended by itself did: `"closed"` after a clean
/// exit, else how it exited and the last thing it said on stderr.
fn reason(status: ExitStatus, stderr: &[u8]) -> String {
    if status.success() {
        return CLOSED.to_string();
    }
    let how = match status.code() {
        Some(code) => format!("exit {code}"),
        None => status.to_string(),
    };
    let text = String::from_utf8_lossy(stderr);
    match text.lines().rev().map(str::trim).find(|l| !l.is_empty()) {
        Some(last) => format!("{how}: {last}"),
        None => how,
    }
}

fn read_lines(pipe: impl Read, lines: &mpsc::SyncSender<String>) {
    let mut reader = BufReader::new(pipe);
    let mut line = Vec::new();
    loop {
        line.clear();
        match (&mut reader).take(MAX_LINE).read_until(b'\n', &mut line) {
            Ok(0) | Err(_) => return,
            Ok(_) => {}
        }
        if line.last() == Some(&b'\n') {
            line.pop();
            if line.last() == Some(&b'\r') {
                line.pop();
            }
        }
        if lines
            .send(String::from_utf8_lossy(&line).into_owned())
            .is_err()
        {
            return;
        }
    }
}

fn write_lines(mut pipe: impl Write, sent: &mpsc::Receiver<Vec<u8>>) {
    while let Ok(line) = sent.recv() {
        if pipe.write_all(&line).and_then(|()| pipe.flush()).is_err() {
            return;
        }
    }
}

/// Read to the end, keeping the last [`STDERR_TAIL`] bytes.
fn read_tail(mut pipe: impl Read) -> Vec<u8> {
    let mut tail = Vec::new();
    let mut chunk = [0; 4096];
    loop {
        match pipe.read(&mut chunk) {
            Ok(0) => return tail,
            Ok(n) => {
                tail.extend_from_slice(&chunk[..n]);
                let excess = tail.len().saturating_sub(STDERR_TAIL);
                tail.drain(..excess);
            }
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
            Err(_) => return tail,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use mlua::Lua;
    use ttymap_engine::map::render::overlay::Overlays;

    use super::*;
    #[cfg(unix)]
    use crate::api::process::{HostProcess, TERM_GRACE};
    use crate::map_api::MapApi;
    use crate::test_support::{Vm, fixture};

    /// git is the one program every CI image has; its aliases run a shell.
    const HELPERS: &str = r#"
        function sh(script)
            return { "git", "-c", "alias.x=!" .. script, "x" }
        end
        -- Every line that waits, then the error if the program has ended.
        function drain(conn)
            local lines = {}
            while true do
                local line, err = conn:try_take()
                if not line then return lines, err end
                lines[#lines + 1] = line
            end
        end
    "#;

    fn vm() -> Vm {
        let vm = Vm::new();
        vm.exec(HELPERS);
        vm
    }

    #[cfg(unix)]
    fn temp_dir(name: &str) -> tempfile::TempDir {
        crate::test_support::temp_dir(&format!("connection-{name}"))
    }

    /// Long enough that only a broken connection misses it, even on a loaded machine.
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

    fn truthy(lua: &Lua, expr: &str) -> bool {
        lua.load(format!("return ({expr}) and true or false"))
            .eval()
            .expect(expr)
    }

    /// Open `args` as the global `conn` and collect its lines into
    /// `lines` until it ends; the error it ended with.
    fn run_to_end(lua: &Lua, args: &str) -> String {
        lua.load(format!("conn = ttymap.process.open({args}); lines = {{}}"))
            .exec()
            .expect("open");
        let mut ended = None;
        wait_until(|| {
            ended = lua
                .load(
                    r#"
                    local more, err = drain(conn)
                    for _, line in ipairs(more) do lines[#lines + 1] = line end
                    return err
                    "#,
                )
                .eval::<Option<String>>()
                .expect("drain");
            ended.is_some()
        });
        ended.expect("the connection did not end")
    }

    fn one_frame(vm: &Vm) {
        let (mut buf, area, frame, theme) = fixture(40, 20);
        let mut sink = Overlays::default();
        vm.ticks.dispatch(&mut MapApi::new(
            &mut buf.grid,
            area,
            &frame,
            &theme,
            None,
            &mut sink,
        ));
    }

    #[test]
    fn a_plugin_talks_to_a_program_over_several_frames() {
        let vm = vm();
        vm.exec(
            r#"
            local conn = ttymap.process.open(
                sh([[echo hello; while read line; do echo "got $line"; done]]))
            frames, got = 0, {}
            local replies = { hello = "one", ["got one"] = "two" }
            ttymap.on_tick(function()
                frames = frames + 1
                local line, err = conn:try_take()
                if err then failed = err end
                if not line then return end
                got[#got + 1] = { line = line, frame = frames }
                if replies[line] then
                    assert(conn:send(replies[line]))
                elseif line == "got two" then
                    conn:close()
                    after_close = { conn:try_take() }
                    send_after_close = { conn:send("late") }
                end
            end)
            "#,
        );
        assert!(wait_until(|| {
            one_frame(&vm);
            truthy(&vm.lua, "after_close or failed")
        }));
        vm.exec(
            r#"
            assert(not failed, failed)
            assert(#got == 3, #got)
            assert(got[1].line == "hello" and got[2].line == "got one" and got[3].line == "got two")
            assert(got[1].frame < got[2].frame and got[2].frame < got[3].frame)
            assert(after_close[1] == nil and after_close[2] == "closed")
            assert(send_after_close[1] == nil and send_after_close[2] == "closed")
            "#,
        );
    }

    #[test]
    fn a_clean_exit_ends_with_closed_after_the_last_line() {
        let vm = vm();
        assert_eq!(run_to_end(&vm.lua, r#"sh("echo one; echo two")"#), "closed");
        vm.exec(r#"assert(#lines == 2 and lines[1] == "one" and lines[2] == "two")"#);
    }

    #[test]
    fn a_program_that_dies_says_why_and_stays_ended() {
        let vm = vm();
        let err = run_to_end(&vm.lua, r#"sh("echo last; echo oops >&2; exit 3")"#);
        assert_eq!(err, "exit 3: oops");
        vm.exec(
            r#"
            assert(#lines == 1 and lines[1] == "last")
            local line, again = conn:try_take()
            assert(line == nil and again == "exit 3: oops", again)
            local ok, why = conn:send("x")
            assert(ok == nil and why == "closed", why)
            conn:close()
            "#,
        );
    }

    #[test]
    fn a_missing_program_is_an_error() {
        let vm = vm();
        let err = run_to_end(&vm.lua, r#"{ "ttymap-no-such-program" }"#);
        assert!(err.starts_with("ttymap-no-such-program: "), "{err}");
    }

    #[test]
    fn every_line_arrives_in_order_when_the_program_outruns_the_plugin() {
        let vm = vm();
        let err = run_to_end(
            &vm.lua,
            r#"sh("i=0; while [ $i -lt 3000 ]; do echo $i; i=$((i+1)); done")"#,
        );
        assert_eq!(err, "closed");
        vm.exec(
            r#"
            assert(#lines == 3000, #lines)
            for i, line in ipairs(lines) do assert(line == tostring(i - 1), line) end
            "#,
        );
    }

    #[test]
    fn line_ends_are_cut_and_invalid_utf8_is_replaced() {
        let vm = vm();
        run_to_end(&vm.lua, r#"sh([[printf "a\r\nb\377\nc"]])"#);
        vm.exec(
            r#"
            assert(#lines == 3, #lines)
            assert(lines[1] == "a" and lines[2] == "b\u{fffd}" and lines[3] == "c")
            "#,
        );
    }

    #[test]
    fn a_line_over_the_limit_arrives_in_pieces() {
        let vm = vm();
        run_to_end(&vm.lua, r#"sh([[head -c 2500000 /dev/zero | tr "\0" a]])"#);
        vm.exec(
            r#"
            assert(#lines == 3, #lines)
            assert(#lines[1] == 1048576 and #lines[1] + #lines[2] + #lines[3] == 2500000)
            "#,
        );
    }

    #[test]
    fn send_says_full_when_the_program_does_not_read() {
        let vm = vm();
        vm.exec(
            r#"
            local conn = ttymap.process.open(sh("sleep 30"))
            local chunk = string.rep("x", 65536)
            for _ = 1, 1000 do
                ok, why = conn:send(chunk)
                if not ok then break end
            end
            conn:close()
            assert(ok == nil and why == "full", why)
            "#,
        );
    }

    #[test]
    fn bad_arguments_throw_and_name_the_function() {
        let vm = vm();
        for args in [
            "{}",
            "{ 1 }",
            r#"{ "git" }, { cwd = 1 }"#,
            r#"{ "git" }, { nope = 1 }"#,
        ] {
            let err = vm
                .lua
                .load(format!("ttymap.process.open({args})"))
                .exec()
                .expect_err(args)
                .to_string();
            assert!(err.contains("ttymap.process.open: "), "{err}");
        }
    }

    /// Open `script` under `sh` with `$1` a temp dir, as the global
    /// `conn`, and wait for its `ready` file. A stopped program gets
    /// `term_grace` before it is killed.
    #[cfg(unix)]
    fn open_when_ready(
        vm: &Vm,
        name: &str,
        script: &str,
        term_grace: Duration,
    ) -> tempfile::TempDir {
        let process = crate::api::ns::Namespace::build(
            &vm.lua,
            "ttymap.process",
            HostProcess {
                term_grace,
                ..HostProcess::new(vm.handles.connections.clone())
            },
            HostProcess::add_methods,
        )
        .unwrap();
        vm.lua
            .globals()
            .get::<mlua::Table>("ttymap")
            .unwrap()
            .set("process", process)
            .unwrap();
        let dir = temp_dir(name);
        vm.lua
            .globals()
            .set("dir", dir.path().to_str().unwrap())
            .unwrap();
        vm.lua.globals().set("script", script).unwrap();
        vm.exec(r#"conn = ttymap.process.open({ "sh", "-c", script, "sh", dir })"#);
        let ready = dir.path().join("ready");
        assert!(wait_until(|| ready.exists()));
        dir
    }

    /// Says when it is asked to exit, by a `cleaned` file. A loaded
    /// machine may not run the trap within `TERM_GRACE`, so it is given `PATIENCE`.
    #[cfg(unix)]
    const TIDY: &str = r#"trap 'echo > "$1/cleaned"; exit 0' TERM
        echo > "$1/ready"
        while :; do sleep 0.05; done"#;

    #[cfg(unix)]
    #[test]
    fn close_lets_the_program_clean_up() {
        let vm = vm();
        let dir = open_when_ready(&vm, "close", TIDY, PATIENCE);
        vm.exec("conn:close(); conn:close()");
        assert!(wait_until(|| dir.path().join("cleaned").exists()));
    }

    /// Ignores SIGTERM and writes its pid to `ready`.
    #[cfg(unix)]
    const STUBBORN: &str = r#"trap '' TERM
        echo $$ > "$1/tmp"; mv "$1/tmp" "$1/ready"
        while :; do sleep 0.05; done"#;

    #[cfg(unix)]
    #[test]
    fn close_does_not_wait_for_the_program() {
        let vm = vm();
        let dir = open_when_ready(&vm, "no-wait", STUBBORN, PATIENCE);
        let pid = read_pid(&dir.path().join("ready"));
        vm.exec("conn:close()");
        // SAFETY: the connection does not kill or reap the program within PATIENCE.
        let alive = unsafe { libc::kill(pid, 0) } == 0;
        unsafe { libc::kill(pid, libc::SIGKILL) };
        assert!(alive, "close waited for the program to end");
    }

    #[cfg(unix)]
    #[test]
    fn close_kills_a_stubborn_program() {
        let vm = vm();
        let dir = open_when_ready(&vm, "stubborn", STUBBORN, TERM_GRACE);
        let pid = read_pid(&dir.path().join("ready"));
        vm.exec("conn:close()");
        // SAFETY: signal 0 only checks; the connection reaps the program once it kills it.
        let gone = wait_until(|| unsafe { libc::kill(pid, 0) } == -1);
        assert!(gone, "the program is still running");
    }

    #[cfg(unix)]
    #[test]
    fn a_connection_nothing_holds_stops_its_program() {
        let vm = vm();
        let dir = open_when_ready(&vm, "collected", TIDY, PATIENCE);
        vm.exec("conn = nil; collectgarbage(); collectgarbage()");
        assert!(wait_until(|| dir.path().join("cleaned").exists()));
    }

    #[cfg(unix)]
    #[test]
    fn open_programs_stop_when_the_host_shuts_down() {
        let vm = vm();
        let dir = open_when_ready(&vm, "shutdown", TIDY, PATIENCE);
        drop(crate::LuaHandle::new(
            vm.ticks.clone(),
            Some(vm.handles),
            vm.ops.clone(),
            vm.shared.clone(),
        ));
        assert!(wait_until(|| dir.path().join("cleaned").exists()));
    }

    #[cfg(unix)]
    fn read_pid(file: &std::path::Path) -> libc::pid_t {
        std::fs::read_to_string(file)
            .unwrap()
            .trim()
            .parse()
            .unwrap()
    }

    #[cfg(unix)]
    #[test]
    fn a_program_killed_from_outside_ends_the_connection() {
        let vm = vm();
        let dir = temp_dir("killed");
        vm.lua
            .globals()
            .set("dir", dir.path().to_str().unwrap())
            .unwrap();
        vm.exec(
            r#"conn = ttymap.process.open({ "sh", "-c",
                'echo $$ > "$1/tmp"; mv "$1/tmp" "$1/pid"; exec sleep 30', "sh", dir })"#,
        );
        let file = dir.path().join("pid");
        assert!(wait_until(|| file.exists()));
        let pid = read_pid(&file);
        // SAFETY: the connection has not reaped the program, so the pid is its own.
        unsafe { libc::kill(pid, libc::SIGKILL) };
        let mut err = None;
        assert!(wait_until(|| {
            err = vm
                .lua
                .load("return select(2, conn:try_take())")
                .eval::<Option<String>>()
                .unwrap();
            err.is_some()
        }));
        assert!(err.unwrap().contains("signal"));
    }
}
