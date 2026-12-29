//! Drives the `ttymap.pack` Lua library through a real VM.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::rc::Rc;
use std::time::{Duration, Instant};

use mlua::{FromLuaMulti, Lua};

/// Records what the library shows and subscribes, and lets a test tick.
const HARNESS: &str = r#"
    require("ttymap.user_config").config_dir = function() return test_config_dir end

    notes, commands, callbacks, record = {}, {}, {}, {}

    ttymap.notify = function(msg) notes[#notes + 1] = msg end

    local register = ttymap.register_palette_command
    ttymap.register_palette_command = function(spec)
        commands[#commands + 1] = spec.label
        commands[spec.label] = spec.invoke
        return register(spec)
    end

    ttymap.on_tick = function(callback)
        local entry = { run = callback }
        callbacks[#callbacks + 1] = entry
        local handle = {}
        function handle.remove()
            for i, e in ipairs(callbacks) do
                if e == entry then table.remove(callbacks, i) return end
            end
        end
        return handle
    end

    -- A fetch whose line holds a key of `slow` is held for that many
    -- polls, or while the value is `true`.
    local process = ttymap.process
    spawns, slow, live_fetches, most_fetches = {}, {}, 0, 0
    ttymap.process = {
        spawn = function(argv, opts)
            local line = table.concat(argv, " ")
            spawns[#spawns + 1] = { argv = argv, opts = opts, line = line }
            local job = process.spawn(argv, opts)
            if not line:find(" fetch ", 1, true) then return job end
            live_fetches = live_fetches + 1
            most_fetches = math.max(most_fetches, live_fetches)
            local held, key = 0, nil
            for part, polls in pairs(slow) do
                if line:find(part, 1, true) then
                    held, key = polls == true and 0 or polls, part
                end
            end
            return {
                try_take = function()
                    if key and slow[key] == true then return nil end
                    if held > 0 then
                        held = held - 1
                        return nil
                    end
                    local result, err = job:try_take()
                    if result or err then live_fetches = live_fetches - 1 end
                    return result, err
                end,
                cancel = function() job:cancel() end,
            }
        end,
    }

    function tick()
        for _, entry in ipairs({ table.unpack(callbacks) }) do entry.run() end
    end
"#;

struct PackVm {
    lua: Lua,
    root: PathBuf,
    dir: Rc<tempfile::TempDir>,
}

impl PackVm {
    fn new(test_name: &str) -> Self {
        // Short: a checkout nests this path in itself, and Windows stops at 260.
        let dir = tempfile::Builder::new()
            .prefix(&format!("tp-{test_name}-"))
            .tempdir()
            .expect("temp root");
        for sub in ["config", "data"] {
            std::fs::create_dir_all(dir.path().join(sub)).expect("temp root");
        }
        Self::open(Rc::new(dir))
    }

    /// A VM on the same directories: the next start of ttymap.
    fn restart(&self) -> Self {
        Self::open(self.dir.clone())
    }

    fn open(dir: Rc<tempfile::TempDir>) -> Self {
        let root = dir.path().to_path_buf();
        let dirs = crate::test_support::app_dirs(&root);
        let lua = crate::test_support::Vm::with_dirs(Some(&dirs)).lua;
        lua.globals()
            .set("test_config_dir", path_str(&dirs.config))
            .unwrap();
        lua.load(HARNESS).exec().expect("harness");
        Self { lua, root, dir }
    }

    fn eval<R: FromLuaMulti>(&self, source: &str) -> R {
        self.lua
            .load(source)
            .eval()
            .unwrap_or_else(|e| panic!("{source}: {e}"))
    }

    fn exec(&self, source: &str) {
        self.eval::<()>(source);
    }

    fn tick(&self) {
        self.exec("tick()");
    }

    /// Tick until nothing is subscribed any more, or fail after long enough
    /// that only a hung git does, even on a loaded machine.
    fn run_to_end(&self) {
        let start = Instant::now();
        while self.callback_count() > 0 {
            assert!(start.elapsed() < Duration::from_secs(300), "still running");
            self.tick();
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// `setup` with `list`, where `url` is the upstream's; returns its id.
    fn declare(&self, upstream: &Upstream, list: &str) -> String {
        self.lua.globals().set("url", upstream.url()).unwrap();
        self.exec(&format!(r#"require("ttymap.pack").setup({list})"#));
        self.eval(r#"return require("ttymap.pack.spec").parse(url).id"#)
    }

    /// Invoke a palette command and run it to the end.
    fn command(&self, label: &str) {
        self.exec(&format!("commands[{label:?}]()"));
        self.run_to_end();
    }

    fn clear(&self) {
        self.exec("notes, spawns, record = {}, {}, {}");
    }

    fn head(&self, id: &str) -> String {
        let text = std::fs::read_to_string(self.checkout_dir(id).join(".git/HEAD"));
        text.expect("HEAD").trim().to_string()
    }

    /// The lock entry of `id`: source, version, commit.
    fn locked(&self, id: &str) -> (String, Option<String>, String) {
        self.eval(&format!(
            r#"local e = assert(require("ttymap.pack.lock").read())[{id:?}]
            return e.source, e.version, e.commit"#
        ))
    }

    fn notes(&self) -> String {
        self.eval(r#"return table.concat(notes, "\n")"#)
    }

    fn record(&self) -> String {
        self.eval(r#"return table.concat(record, " ")"#)
    }

    fn commands(&self) -> String {
        self.eval(r#"return table.concat(commands, ",")"#)
    }

    fn callback_count(&self) -> usize {
        self.eval("return #callbacks")
    }

    fn checkout_dir(&self, id: &str) -> PathBuf {
        self.root.join("data").join("pack").join(id)
    }

    /// An installed package: `files` plus a detached HEAD at `HASH_A`.
    fn fake_checkout(&self, id: &str, files: &[(&str, &str)]) {
        let dir = self.checkout_dir(id);
        for (path, content) in files
            .iter()
            .chain(&[(".git/HEAD", &*format!("{HASH_A}\n"))])
        {
            write_file(&dir.join(path), content);
        }
    }

    fn write_lock(&self, id: &str, source: &str, version: Option<&str>, commit: &str) {
        let version = version.map_or("nil".to_string(), |v| format!("{v:?}"));
        self.exec(&format!(
            r#"assert(require("ttymap.pack.lock").write({{
                [{id:?}] = {{ source = {source:?}, version = {version}, commit = {commit:?} }},
            }}))"#
        ));
    }

    /// Replace `runner.start` with a spy that writes `kind:name,name` to `record`.
    fn spy_on_runner(&self) {
        self.exec(
            r#"
            require("ttymap.pack.runner").start = function(kind, packages)
                local names = {}
                for i, p in ipairs(packages) do names[i] = p.name end
                record[#record + 1] = kind .. ":" .. table.concat(names, ",")
            end
            "#,
        );
    }

    fn lock_path(&self) -> PathBuf {
        self.root.join("config").join("pack-lock.json")
    }
}

/// Run git in `dir`, away from any repository a git hook points at.
fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
        .args(["-c", "commit.gpgsign=false", "-c", "tag.gpgsign=false"])
        .args(["-c", "core.autocrlf=false"])
        .args(args)
        .current_dir(dir)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .output()
        .expect("run git");
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

/// A git repository to install from.
struct Upstream {
    dir: PathBuf,
}

impl Upstream {
    fn new(vm: &PackVm) -> Self {
        Self::named(vm, "up")
    }

    fn named(vm: &PackVm, name: &str) -> Self {
        let dir = vm.root.join(name);
        std::fs::create_dir_all(&dir).unwrap();
        git(&dir, &["init", "-q", "-b", "main"]);
        Self { dir }
    }

    fn commit(&self, files: &[(&str, &str)]) -> String {
        for (path, content) in files {
            write_file(&self.dir.join(path), content);
        }
        git(&self.dir, &["add", "-A"]);
        git(&self.dir, &["commit", "-q", "-m", "c"]);
        git(&self.dir, &["rev-parse", "HEAD"])
    }

    /// A commit of the demo plugin, which leaves `word` in `record`.
    fn commit_demo(&self, word: &str) -> String {
        self.commit(&[("lua/plugin/demo.lua", &recorder(word))])
    }

    fn tag(&self, name: &str) {
        git(&self.dir, &["tag", "-a", name, "-m", name]);
    }

    fn url(&self) -> String {
        let path = path_str(&self.dir);
        format!("file:///{}", path.trim_start_matches('/'))
    }
}

fn write_file(path: &Path, content: &str) {
    std::fs::create_dir_all(path.parent().expect("parent")).expect("create dir");
    std::fs::write(path, content).expect("write file");
}

fn path_str(path: &Path) -> String {
    path.to_str().expect("UTF-8 path").replace('\\', "/")
}

const HASH_A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const HASH_B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

// ── spec ────────────────────────────────────────────────────────────

/// `spec.parse(entry)`, with `expr` evaluated against the package `p`.
fn parsed<R: FromLuaMulti>(vm: &PackVm, entry: &str, expr: &str) -> R {
    vm.eval(&format!(
        r#"local p = assert(require("ttymap.pack.spec").parse({entry})); return {expr}"#
    ))
}

#[test]
fn spec_expands_the_short_form() {
    let vm = PackVm::new("spec-short");
    let (id, name, url, source): (String, String, String, String) =
        parsed(&vm, r#""o/r""#, "p.id, p.name, p.url, p.source");
    assert_eq!(id, "github.com/o/r");
    assert_eq!(name, "r");
    assert_eq!(url, "https://github.com/o/r.git");
    assert_eq!(source, url);
    let (unknown, main, version): (bool, Option<String>, Option<String>) =
        parsed(&vm, r#""o/r""#, "p.plugins == nil, p.main, p.version");
    assert_eq!((unknown, main, version), (true, None, None));
}

#[test]
fn spec_reads_the_table_form() {
    let vm = PackVm::new("spec-table");
    let (version, plugin): (String, String) = parsed(
        &vm,
        r#"{ "o/r", version = "v1", main = "a" }"#,
        "p.version, p.main",
    );
    assert_eq!((version.as_str(), plugin.as_str()), ("v1", "a"));
}

#[test]
fn spec_derives_the_id_from_the_source() {
    let vm = PackVm::new("spec-id");
    for (source, id) in [
        ("https://github.com/o/r.git", "github.com/o/r"),
        ("https://github.com/o/r", "github.com/o/r"),
        ("https://github.com/o/r/", "github.com/o/r"),
        ("ssh://git@github.com/o/r.git", "github.com/o/r"),
        ("o/r.git", "github.com/o/r"),
        ("git@github.com:o/r.git", "github.com_o/r"),
        ("https://host:8443/o/r", "host_8443/o/r"),
        ("file:///tmp/x/repo", "tmp/x/repo"),
        ("file:///tmp/a@b/repo", "tmp/a_b/repo"),
    ] {
        let got: String = parsed(&vm, &format!("{source:?}"), "p.id");
        assert_eq!(got, id, "{source}");
    }
    let url: String = parsed(&vm, r#""git@github.com:o/r.git""#, "p.url");
    assert_eq!(url, "git@github.com:o/r.git");
}

#[test]
fn spec_keeps_credentials_out_of_the_lockfile_source() {
    let vm = PackVm::new("spec-credentials");
    for (url, source) in [
        ("https://user:tok@host/x.git", "https://host/x.git"),
        ("https://tok@host/x.git", "https://host/x.git"),
        ("https://u:p@ss@host/x.git", "https://host/x.git"),
        ("ssh://git:pw@host/x.git", "ssh://git@host/x.git"),
        ("ssh://git@host/x.git", "ssh://git@host/x.git"),
    ] {
        let (id, got_url, got_source): (String, String, String) =
            parsed(&vm, &format!("{url:?}"), "p.id, p.url, p.source");
        assert_eq!(id, "host/x", "{url}");
        assert_eq!(got_url, url);
        assert_eq!(got_source, source, "{url}");
    }
}

#[test]
fn spec_rejects_bad_declarations() {
    let vm = PackVm::new("spec-bad");
    for entry in [
        r#""""#,
        r#""noslash""#,
        r#""-o/r""#,
        r#""--upload-pack=x://h/y""#,
        r#""https://h/../x""#,
        r#""https://h/./x""#,
        r#""https://h//x""#,
        r#""https://""#,
        r#""a/b/c""#,
        r#""../r""#,
        "42",
        "nil",
        "{}",
        r#"{ "o/r", version = "-x" }"#,
        r#"{ "o/r", version = "" }"#,
        r#"{ "o/r", version = 1 }"#,
        r#"{ "o/r", plugins = { "a" } }"#,
        r#"{ "o/r", plugins = {} }"#,
        r#"{ "o/r", main = 1 }"#,
        r#"{ "o/r", main = "a.b" }"#,
        r#"{ "Kohei-Wada/ttymap", main = "tps" }"#,
        r#"{ "Kohei-Wada/ttymap", plugins = "a" }"#,
        r#"{ "Kohei-Wada/ttymap", plugins = { 1 } }"#,
        r#"{ "o/r", config = "x" }"#,
        r#"{ "o/r", enabled = 0 }"#,
        r#"{ "o/r", opts = 1 }"#,
        r#"{ "Kohei-Wada/ttymap", plugins = { "tps" }, opts = { greeting = "hi" } }"#,
        r#"{ "o/r", dir = 1 }"#,
        r#"{ "o/r", dir = "" }"#,
        r#"{ "o/r", dir = "/x", version = "v1" }"#,
        r#"{ "o/r", root = 1 }"#,
        r#"{ "o/r", root = "" }"#,
        r#"{ "o/r", root = "/a" }"#,
        r#"{ "o/r", root = "a\\b" }"#,
        r#"{ "o/r", root = "a//b" }"#,
        r#"{ "o/r", root = "." }"#,
        r#"{ "o/r", root = "a/../b" }"#,
        r#"{ "o/r", root = "a/" }"#,
        r#"{ "o/r", root = "C:/a" }"#,
    ] {
        let (package, err): (mlua::Value, Option<String>) = vm.eval(&format!(
            r#"return require("ttymap.pack.spec").parse({entry})"#
        ));
        assert!(package.is_nil(), "{entry} was accepted");
        assert!(err.is_some_and(|e| !e.is_empty()), "{entry}: no message");
    }
}

#[test]
fn spec_says_plugins_is_gone_and_shows_the_new_form() {
    let vm = PackVm::new("spec-gone");
    let err: String = vm.eval(
        r#"return select(2, require("ttymap.pack.spec").parse({ "o/r", plugins = { "a" } }))"#,
    );
    assert!(err.contains(r#"{ "o/r" }"#), "{err}");
    assert!(
        err.contains("main") && err.contains("docs/migrating.md"),
        "{err}"
    );
}

#[test]
fn spec_reads_the_root() {
    let vm = PackVm::new("spec-root");
    let (root, same_id): (String, bool) = parsed(
        &vm,
        r#"{ "o/r", root = "a/b" }"#,
        r#"p.root, p.id == require("ttymap.pack.spec").parse("o/r").id"#,
    );
    assert_eq!(root, "a/b");
    assert!(same_id);
}

/// `entry` parsed: root, version, follows, bundled, name, number of plugins.
type Parsed = (
    Option<String>,
    Option<String>,
    Option<bool>,
    Option<bool>,
    String,
    usize,
);

fn parsed_all(vm: &PackVm, entry: &str) -> Parsed {
    parsed(
        vm,
        entry,
        "p.root, p.version, p.follows, p.bundled, p.name, #(p.plugins or {})",
    )
}

#[test]
fn spec_knows_the_ttymap_repository() {
    let vm = PackVm::new("spec-ttymap");
    let following = |root: &str, plugins: usize| -> Parsed {
        (
            Some(root.into()),
            Some(format!("v{}", env!("CARGO_PKG_VERSION"))),
            Some(true),
            Some(true),
            "ttymap plugins".into(),
            plugins,
        )
    };
    let pinned: Parsed = (
        Some("plugins".into()),
        Some("v9".into()),
        Some(false),
        Some(true),
        "ttymap plugins".into(),
        1,
    );
    for (entry, want) in [
        (r#""Kohei-Wada/ttymap""#, following("plugins", 1)),
        (
            r#""https://github.com/Kohei-Wada/ttymap.git""#,
            following("plugins", 1),
        ),
        (r#"{ "Kohei-Wada/ttymap", version = "v9" }"#, pinned),
        (
            r#"{ "Kohei-Wada/ttymap", plugins = {} }"#,
            following("plugins", 0),
        ),
        (
            r#"{ "Kohei-Wada/ttymap", root = "x", plugins = { "tps" } }"#,
            following("x", 1),
        ),
    ] {
        assert_eq!(parsed_all(&vm, entry), want, "{entry}");
    }
}

#[test]
fn spec_keys_opts_by_name_where_the_repository_has_several_plugins() {
    let vm = PackVm::new("spec-keyed");
    for (entry, keyed) in [
        (r#"{ "o/r" }"#, false),
        (r#"{ "o/r", opts = { b = 1 } }"#, false),
        (r#"{ "Kohei-Wada/ttymap", plugins = { "tps" } }"#, true),
    ] {
        let got: bool = vm.eval(&format!(
            r#"return assert(require("ttymap.pack.spec").parse({entry})).keyed"#
        ));
        assert_eq!(got, keyed, "{entry}");
    }
}

#[test]
fn spec_gives_other_repositories_no_defaults() {
    let vm = PackVm::new("spec-forks");
    for entry in [r#""kohei-wada/TTYMAP""#, r#""me/ttymap""#] {
        let (root, version, follows, bundled, _, plugins) = parsed_all(&vm, entry);
        assert_eq!((root, version, plugins), (None, None, 0), "{entry}");
        assert_eq!((follows, bundled), (Some(false), Some(false)), "{entry}");
    }
}

#[test]
fn spec_copies_the_default_plugin_list() {
    let vm = PackVm::new("spec-copy");
    let names: usize = vm.eval(
        r#"
        local p = assert(require("ttymap.pack.spec").parse("Kohei-Wada/ttymap"))
        p.plugins[#p.plugins + 1] = "extra"
        return #require("ttymap.pack.defaults")[1].plugins
        "#,
    );
    assert_eq!(names, 1);
}

#[test]
fn spec_reads_enabled() {
    let vm = PackVm::new("spec-enabled");
    for (entry, enabled) in [
        (r#""o/r""#, true),
        (r#"{ "o/r", enabled = true }"#, true),
        (r#"{ "o/r", enabled = false }"#, false),
        (r#"{ "Kohei-Wada/ttymap", enabled = false }"#, false),
    ] {
        assert_eq!(parsed::<bool>(&vm, entry, "p.enabled"), enabled, "{entry}");
    }
}

// ── lock ────────────────────────────────────────────────────────────

#[test]
fn lock_format_is_one_sorted_line_per_package() {
    let vm = PackVm::new("lock-format");
    let text: String = vm.eval(&format!(
        r#"
        local packages = {{}}
        packages["b/y"] = {{ source = "https://b/y.git", version = "v1", commit = "{HASH_B}" }}
        packages["a/x"] = {{ source = "https://a/x.git", commit = "{HASH_A}" }}
        return require("ttymap.pack.lock").format(packages)
        "#
    ));
    let want = format!(
        r#"{{
  "version": 1,
  "packages": {{
    "a/x": {{ "source": "https://a/x.git", "commit": "{HASH_A}" }},
    "b/y": {{ "source": "https://b/y.git", "version": "v1", "commit": "{HASH_B}" }}
  }}
}}
"#
    );
    assert_eq!(text, want);
}

#[test]
fn lock_format_of_nothing_parses_back() {
    let vm = PackVm::new("lock-empty");
    let empty: bool = vm.eval(
        r#"
        local lock = require("ttymap.pack.lock")
        return next(assert(lock.parse(lock.format({})))) == nil
        "#,
    );
    assert!(empty);
}

#[test]
fn lock_round_trips() {
    let vm = PackVm::new("lock-round-trip");
    let same: bool = vm.eval(&format!(
        r#"
        local lock = require("ttymap.pack.lock")
        local version = 'v"1\\2'
        local back = assert(lock.parse(lock.format({{
            ["a/x"] = {{ source = "s", version = version, commit = "{HASH_A}" }},
            ["b/y"] = {{ source = "t", commit = "{HASH_B}" }},
        }})))
        return back["a/x"].version == version
            and back["a/x"].source == "s"
            and back["a/x"].commit == "{HASH_A}"
            and back["b/y"].source == "t"
            and back["b/y"].version == nil
            and back["b/y"].commit == "{HASH_B}"
        "#
    ));
    assert!(same);
}

#[test]
fn lock_is_written_and_read_next_to_init_lua() {
    let vm = PackVm::new("lock-io");
    let commit: String = vm.eval(&format!(
        r#"
        local lock = require("ttymap.pack.lock")
        assert(lock.write({{ ["a/x"] = {{ source = "s", commit = "{HASH_A}" }} }}))
        return assert(lock.read())["a/x"].commit
        "#
    ));
    assert_eq!(commit, HASH_A);
    assert!(vm.lock_path().is_file());
}

#[test]
fn lock_missing_file_is_empty() {
    let vm = PackVm::new("lock-missing");
    let empty: bool = vm.eval(r#"return next(assert(require("ttymap.pack.lock").read())) == nil"#);
    assert!(empty);
}

#[test]
fn lock_rejects_bad_content() {
    let vm = PackVm::new("lock-bad");
    for text in [
        "",
        "{",
        "[]",
        "1",
        r#"{"version":2,"packages":{}}"#,
        r#"{"version":1}"#,
        r#"{"version":1,"packages":1}"#,
        r#"{"version":1,"packages":{"a/x":1}}"#,
        r#"{"version":1,"packages":{"a/x":{"source":"s","commit":"abc"}}}"#,
        r#"{"version":1,"packages":{"a/x":{"source":"s","commit":"zzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzz"}}}"#,
        r#"{"version":1,"packages":{"a/x":{"commit":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"}}}"#,
    ] {
        std::fs::write(vm.lock_path(), text).unwrap();
        let (packages, err): (mlua::Value, Option<String>) =
            vm.eval(r#"return require("ttymap.pack.lock").read()"#);
        assert!(packages.is_nil(), "{text:?} was accepted");
        assert!(err.is_some(), "{text:?}: no message");
    }
}

#[test]
fn lock_write_failure_is_reported() {
    let vm = PackVm::new("lock-read-only");
    std::fs::create_dir(vm.lock_path()).unwrap();
    let (ok, err): (mlua::Value, Option<String>) =
        vm.eval(r#"return require("ttymap.pack.lock").write({})"#);
    assert!(ok.is_nil());
    assert!(err.is_some());
}

// ── user_config ─────────────────────────────────────────────────────

#[test]
fn config_dir_holds_the_init_lua_that_load_reads() {
    let vm = PackVm::new("config-dir");
    vm.exec(
        r#"
        package.loaded["ttymap.user_config"] = nil
        local user_config = require("ttymap.user_config")
        for _, env in ipairs({
            { XDG_CONFIG_HOME = "/xdg", HOME = "/home/me" },
            { XDG_CONFIG_HOME = "", HOME = "/home/me" },
            { HOME = "/home/me" },
            {},
        }) do
            os.getenv = function(name) return env[name] end
            local opened
            io.open = function(path) opened = path end
            user_config.load()
            local dir = user_config.config_dir()
            assert(opened == (dir and dir .. "/init.lua"), tostring(opened))
        end
        os.getenv = function(name) return name == "XDG_CONFIG_HOME" and "/xdg" or nil end
        assert(user_config.config_dir() == "/xdg/ttymap")
        "#,
    );
}

/// Load `init.lua` with `files` in the config directory; what it notified.
fn load_user_config(name: &str, files: &[(&str, &str)]) -> String {
    let vm = PackVm::new(name);
    for (path, content) in files {
        write_file(&vm.root.join("config").join(path), content);
    }
    vm.exec(
        r#"
        package.path = test_config_dir .. "/lua/?.lua;" .. package.path
        local plain = require
        require("ttymap.user_config").load()
        assert(require == plain, "require is put back")
        "#,
    );
    vm.notes()
}

#[test]
fn a_user_init_lua_that_loads_notifies_nothing() {
    let init = "local fmt = require 'ttymap.fmt'\nassert(fmt.width)\n";
    assert_eq!(load_user_config("init-ok", &[("init.lua", init)]), "");
}

#[test]
fn a_user_init_lua_error_notifies_its_file_line_and_message() {
    let mine = "lua/mine.lua";
    for (name, files, note) in [
        (
            "init-syntax",
            vec![(
                "init.lua",
                "ttymap.opt.render.style = 'dark'\nttymap.opt = = 1\n",
            )],
            "init.lua:2: unexpected symbol near '='",
        ),
        (
            "init-runtime",
            vec![("init.lua", "\n\nnope()\n")],
            "init.lua:3: attempt to call a nil value (global 'nope')",
        ),
        (
            "init-missing",
            vec![("init.lua", "-- plugins\nrequire \"plugin.travel\"\n")],
            "init.lua:2: module 'plugin.travel' not found",
        ),
        (
            "init-error-value",
            vec![(
                "init.lua",
                "error(setmetatable({}, { __tostring = function() return 'mine' end }))",
            )],
            "mine",
        ),
        (
            "init-mine-runtime",
            vec![
                ("init.lua", "require 'mine'\n"),
                (mine, "local t = nil\nreturn t.x\n"),
            ],
            "lua/mine.lua:2: attempt to index a nil value (local 't')",
        ),
        (
            "init-mine-syntax",
            vec![("init.lua", "\nrequire 'mine'\n"), (mine, "return {\n")],
            "lua/mine.lua:2: unexpected symbol near <eof>",
        ),
        (
            "init-mine-missing",
            vec![
                ("init.lua", "require 'mine'\n"),
                (mine, "\n\nrequire 'gone'\n"),
            ],
            "lua/mine.lua:3: module 'gone' not found",
        ),
    ] {
        assert_eq!(load_user_config(name, &files), note, "{name}");
    }
}

/// Run `init` as the bundled init.lua with `files` in the config
/// directory, which shadows the runtime; what it notified.
fn run_bundled_init(name: &str, init: &str, files: &[(&str, &str)]) -> String {
    bundled_init_vm(name, init, files).notes()
}

fn bundled_init_vm(name: &str, init: &str, files: &[(&str, &str)]) -> PackVm {
    let vm = PackVm::new(name);
    for (path, content) in files {
        write_file(&vm.root.join("config").join(path), content);
    }
    let init_path = vm.root.join("runtime").join("init.lua");
    write_file(&init_path, init);
    vm.exec(r#"package.path = test_config_dir .. "/lua/?.lua;" .. package.path"#);
    crate::init_lua::run_init_file(&vm.lua, &init_path);
    vm
}

#[test]
fn a_bundled_init_lua_that_loads_notifies_nothing() {
    let init = "require 'plugin.help'\n";
    let help = "return {}\n";
    let files = [("lua/plugin/help.lua", help)];
    assert_eq!(run_bundled_init("rt-ok", init, &files), "");
}

#[test]
fn a_bundled_init_lua_error_notifies_the_shadowing_file() {
    let help = "lua/plugin/help.lua";
    for (name, content, note) in [
        (
            "rt-syntax",
            "local M = {}\nlocal x = = 1\n",
            "lua/plugin/help.lua:2: unexpected symbol near '='",
        ),
        (
            "rt-runtime",
            "\nnope()\n",
            "lua/plugin/help.lua:2: attempt to call a nil value (global 'nope')",
        ),
    ] {
        let notes = run_bundled_init(name, "require 'plugin.help'\n", &[(help, content)]);
        assert_eq!(notes, note, "{name}");
    }
}

#[test]
fn a_long_config_dir_still_notifies_the_file_and_line() {
    let long = "a-config-dir-long-enough-that-lua-would-cut-the-file-and-line-off";
    for (name, files, note) in [
        (
            "syntax",
            vec![("init.lua", "\nlocal x = = 1\n")],
            "init.lua:2: unexpected symbol near '='",
        ),
        (
            "runtime",
            vec![("init.lua", "\n\nnope()\n")],
            "init.lua:3: attempt to call a nil value (global 'nope')",
        ),
        (
            "shadow-syntax",
            vec![("lua/plugin/help.lua", "return {\n")],
            "lua/plugin/help.lua:2: unexpected symbol near <eof>",
        ),
        (
            "shadow-runtime",
            vec![("lua/plugin/help.lua", "\nnope()\n")],
            "lua/plugin/help.lua:2: attempt to call a nil value (global 'nope')",
        ),
    ] {
        let vm = PackVm::new(&format!("{name}-{long}"));
        assert!(vm.root.to_string_lossy().len() > 60);
        for (path, content) in &files {
            write_file(&vm.root.join("config").join(path), content);
        }
        vm.exec(
            r#"
            package.path = test_config_dir .. "/lua/?.lua;" .. package.path
            local user_config = require("ttymap.user_config")
            user_config.try("plugin.help")
            user_config.load()
            "#,
        );
        assert_eq!(vm.notes(), note, "{name}");
    }
}

#[test]
fn a_traceback_names_files_from_their_root() {
    let vm = PackVm::new("traceback-a-config-dir-long-enough-that-lua-would-cut-it");
    write_file(
        &vm.root.join("config/lua/mine.lua"),
        "local fmt = require 'ttymap.fmt'\nreturn function() fmt.width(nil) end\n",
    );
    let err = vm
        .lua
        .load(
            r#"
            package.path = test_config_dir .. "/lua/?.lua;" .. package.path
            require("mine")()
            "#,
        )
        .exec()
        .expect_err("fmt.width(nil) throws")
        .to_string();
    assert!(err.contains("\n\truntime/lua/ttymap/fmt.lua:"), "{err}");
    assert!(err.contains("\n\tlua/mine.lua:2:"), "{err}");
}

#[test]
fn a_failing_bundled_plugin_is_skipped_and_the_rest_still_load() {
    let init = r#"
        local try = require("ttymap.user_config").try
        try("ttymap.toast", function(toast) toast.setup() end)
        try "plugin.help"
        try "plugin.after"
        require("ttymap.user_config").load()
    "#;
    for (name, file, content, note) in [
        (
            "rt-skip-plugin",
            "lua/plugin/help.lua",
            "\nnope()\n",
            "lua/plugin/help.lua:2: attempt to call a nil value (global 'nope')",
        ),
        (
            "rt-skip-lib",
            "lua/ttymap/toast.lua",
            "return {\n",
            "lua/ttymap/toast.lua:2: unexpected symbol near <eof>",
        ),
    ] {
        let files = [
            (file, content),
            ("lua/plugin/after.lua", &recorder("after")),
            ("init.lua", &recorder("init.lua")),
        ];
        let vm = bundled_init_vm(name, init, &files);
        assert_eq!(vm.notes(), note, "{name}");
        assert_eq!(vm.record(), "after init.lua", "{name}");
    }
}

// ── setup ───────────────────────────────────────────────────────────

const ID: &str = "github.com/o/r";
const SOURCE: &str = "https://github.com/o/r.git";

/// A plugin file that leaves `name` in `record` when it loads.
fn recorder(name: &str) -> String {
    format!("record[#record + 1] = {name:?}")
}

#[test]
fn setup_loads_an_installed_package() {
    let vm = PackVm::new("setup-loads");
    vm.fake_checkout(
        ID,
        &[(
            "lua/plugin/demo.lua",
            r#"ttymap.register_palette_command({ label = "Demo", invoke = function() end })"#,
        )],
    );
    vm.exec(r#"require("ttymap.pack").setup({ { "o/r" } })"#);
    assert!(vm.commands().contains("Demo"), "{}", vm.commands());
}

#[test]
fn package_with_root_loads_from_it() {
    let vm = PackVm::new("setup-root");
    vm.fake_checkout(
        ID,
        &[(
            "sub/lua/plugin/demo.lua",
            r#"ttymap.register_palette_command({ label = "Demo", invoke = function() end })"#,
        )],
    );
    vm.exec(r#"require("ttymap.pack").setup({ { "o/r", root = "sub" } })"#);
    assert!(vm.commands().contains("Demo"), "{}", vm.commands());
}

#[test]
fn a_package_from_a_dir_loads_in_place_without_git() {
    let vm = PackVm::new("setup-dir");
    let dir = vm.root.join("src/r");
    let plugin = dir.join("sub/lua/plugin/demo.lua");
    write_file(&plugin, &recorder("first"));
    let declare = format!(
        r#"require("ttymap.pack").setup({{ {{ "o/r", dir = "{}/", root = "sub" }} }})"#,
        path_str(&dir)
    );
    vm.exec(&declare);
    for _ in 0..3 {
        vm.tick();
    }
    assert_eq!(vm.record(), "first");
    let (spawns, dir_shown, state): (usize, String, String) = vm.eval(
        r#"local p = require("ttymap.pack").list().packages[1]
           return #spawns, p.dir, p.plugins[1].state"#,
    );
    assert_eq!((spawns, state.as_str()), (0, "loaded"), "{}", vm.notes());
    assert_eq!(dir_shown, path_str(&dir));
    assert!(!vm.root.join("config/pack-lock.json").exists());

    write_file(&plugin, &recorder("edited"));
    let next = vm.restart();
    next.exec(&declare);
    assert_eq!(next.record(), "edited");
}

#[test]
fn setup_registers_the_two_commands() {
    let vm = PackVm::new("setup-commands");
    vm.fake_checkout(ID, &[]);
    vm.write_lock(ID, SOURCE, None, HASH_A);
    vm.exec(r#"require("ttymap.pack").setup({ "o/r" })"#);
    assert_eq!(vm.commands(), "Restore plugins,Update plugins");
    vm.exec(r#"require("ttymap.pack").setup({ "o/r" })"#);
    assert_eq!(vm.commands(), "Restore plugins,Update plugins");
    assert!(vm.notes().contains("twice"), "{}", vm.notes());
    assert_eq!(vm.callback_count(), 0);
}

#[test]
fn commands_run_on_every_declared_package() {
    let vm = PackVm::new("setup-invoke");
    vm.spy_on_runner();
    vm.fake_checkout(ID, &[]);
    vm.exec(
        r#"
        require("ttymap.pack").setup({ "o/r", "o/missing" })
        commands["Restore plugins"]()
        commands["Update plugins"]()
        "#,
    );
    assert_eq!(vm.record(), "restore:r,missing update:r,missing");
}

/// A plugin file that leaves `name` in `record` when it loads, and
/// `name` and the opts' `word` when its `setup` is called.
fn with_setup(name: &str) -> String {
    format!(
        r#"record[#record + 1] = {name:?}
        return {{ setup = function(opts)
            record[#record + 1] = {name:?} .. " setup " .. tostring(opts.word)
        end }}"#
    )
}

#[test]
fn setup_gets_the_opts_once_the_plugin_is_required() {
    let vm = PackVm::new("setup-opts");
    vm.fake_checkout(ID, &[("lua/plugin/demo.lua", &with_setup("demo"))]);
    vm.exec(
        r#"require("ttymap.pack").setup({
            { "o/r", opts = { word = "hi" } },
        })"#,
    );
    assert_eq!(vm.record(), "demo demo setup hi");
}

#[test]
fn setup_without_opts_gets_an_empty_table() {
    let vm = PackVm::new("setup-no-opts");
    vm.fake_checkout(ID, &[("lua/plugin/demo.lua", &with_setup("demo"))]);
    vm.exec(r#"require("ttymap.pack").setup({ { "o/r" } })"#);
    assert_eq!(vm.record(), "demo demo setup nil");
}

#[test]
fn the_plugin_named_like_the_repository_is_found() {
    let vm = PackVm::new("find-named");
    let id = "github.com/o/ttymap-geo-quiz";
    vm.fake_checkout(
        id,
        &[
            ("lua/plugin/geo_quiz/init.lua", &with_setup("geo_quiz")),
            ("lua/plugin/other.lua", &recorder("other")),
            ("lua/plugin/notes.txt", ""),
        ],
    );
    let plugins: String = vm.eval(
        r#"local pack = require("ttymap.pack")
        pack.setup({ { "o/ttymap-geo-quiz", opts = { word = "hi" } } })
        return pack.list().packages[1].plugins[1].name"#,
    );
    assert_eq!(plugins, "geo_quiz");
    assert_eq!(vm.record(), "geo_quiz geo_quiz setup hi");
}

#[test]
fn main_names_the_plugin_that_cannot_be_found() {
    let vm = PackVm::new("find-main");
    vm.fake_checkout(
        ID,
        &[
            ("lua/plugin/one.lua", &recorder("one")),
            ("lua/plugin/two.lua", &recorder("two")),
        ],
    );
    vm.exec(r#"require("ttymap.pack").setup({ { "o/r", main = "two" } })"#);
    assert_eq!(vm.record(), "two");
}

#[test]
fn no_plugin_found_says_what_is_there_and_to_set_main() {
    let vm = PackVm::new("find-none");
    vm.fake_checkout(
        ID,
        &[
            ("lua/plugin/one.lua", &recorder("one")),
            ("lua/plugin/two/init.lua", &recorder("two")),
        ],
    );
    vm.fake_checkout("github.com/o/empty", &[("lua/ttymap/lib.lua", "")]);
    vm.exec(r#"require("ttymap.pack").setup({ "o/r", "o/empty" })"#);
    assert_eq!(vm.record(), "");
    let notes = vm.notes();
    assert!(
        notes.contains(
            r#"r: lua/plugin/ holds one, two, none named like the repository; set main = "name""#
        ),
        "{notes}"
    );
    assert!(
        notes.contains(r#"empty: no plugin in lua/plugin/; set main = "name""#),
        "{notes}"
    );
    let states: String = vm.eval(
        r#"local out = {}
        for _, p in ipairs(require("ttymap.pack").list().packages) do
            out[#out + 1] = p.state .. ":" .. #p.plugins
        end
        return table.concat(out, " ")"#,
    );
    assert_eq!(states, "failed:0 failed:0");
}

#[test]
fn opts_for_an_unknown_plugin_name_the_known_ones() {
    let vm = PackVm::new("setup-keyed-unknown");
    let (_, err): (mlua::Value, String) = vm.eval(
        r#"return require("ttymap.pack.spec").parse({ "Kohei-Wada/ttymap", opts = { three = {} } })"#,
    );
    assert_eq!(err, "opts: no plugin three here; the plugins: tps");
}

#[test]
fn setup_error_fails_that_plugin_only() {
    let vm = PackVm::new("setup-error");
    vm.fake_checkout(
        ID,
        &[(
            "lua/plugin/bad.lua",
            r#"return { setup = function() error("no option x", 0) end }"#,
        )],
    );
    vm.fake_checkout(
        "github.com/o/other",
        &[("lua/plugin/good.lua", &with_setup("good"))],
    );
    vm.exec(r#"require("ttymap.pack").setup({ "o/r", "o/other" })"#);
    assert_eq!(vm.record(), "good good setup nil");
    assert!(
        vm.notes()
            .contains("r: plugin bad setup failed: no option x"),
        "{}",
        vm.notes()
    );
    let states: String = vm.eval(
        r#"local out = {}
        for _, p in ipairs(require("ttymap.pack").list().packages) do
            out[#out + 1] = p.plugins[1].name .. "=" .. p.plugins[1].state
        end
        return table.concat(out, " ")"#,
    );
    assert_eq!(states, "bad=failed good=loaded");
}

#[test]
fn config_runs_after_the_plugins_in_place_of_setup() {
    let vm = PackVm::new("setup-config");
    vm.fake_checkout(ID, &[("lua/plugin/demo.lua", &with_setup("demo"))]);
    vm.exec(
        r#"require("ttymap.pack").setup({ {
            "o/r",
            opts = { word = "hi" },
            config = function(opts)
                record[#record + 1] = "config " .. opts.word
            end,
        } })"#,
    );
    assert_eq!(vm.record(), "demo config hi");
}

#[test]
fn config_error_fails_that_package_only() {
    let vm = PackVm::new("setup-config-error");
    vm.fake_checkout(ID, &[("lua/plugin/one.lua", &recorder("one"))]);
    vm.fake_checkout(
        "github.com/o/other",
        &[("lua/plugin/two.lua", &recorder("two"))],
    );
    vm.exec(
        r#"require("ttymap.pack").setup({
            { "o/r", config = function() error("boom") end },
            { "o/other" },
        })"#,
    );
    assert_eq!(vm.record(), "one two");
    assert!(vm.notes().contains("r: config failed"), "{}", vm.notes());
}

#[test]
fn plugin_error_does_not_stop_the_rest() {
    let vm = PackVm::new("setup-plugin-error");
    vm.fake_checkout(ID, &[("lua/plugin/bad.lua", r#"error("boom")"#)]);
    vm.fake_checkout(
        "github.com/o/other",
        &[("lua/plugin/good.lua", &recorder("good"))],
    );
    vm.exec(r#"require("ttymap.pack").setup({ "o/r", "o/other" })"#);
    assert_eq!(vm.record(), "good");
    assert!(vm.notes().contains("bad"), "{}", vm.notes());
}

#[test]
fn package_cannot_shadow_a_bundled_lib() {
    let vm = PackVm::new("setup-shadow");
    vm.fake_checkout(ID, &[("lua/ttymap/fmt.lua", r#"return "shadowed""#)]);
    vm.exec(r#"require("ttymap.pack").setup({ "o/r" })"#);
    let bundled: bool = vm.eval(r#"return require("ttymap.fmt") ~= "shadowed""#);
    assert!(bundled);
}

#[test]
fn plugin_name_already_loaded_warns() {
    let vm = PackVm::new("setup-already-loaded");
    vm.fake_checkout(ID, &[("lua/plugin/demo.lua", &recorder("demo"))]);
    vm.exec(
        r#"
        package.loaded["plugin.demo"] = true
        require("ttymap.pack").setup({ { "o/r" } })
        "#,
    );
    assert_eq!(vm.record(), "");
    vm.tick();
    let notes = vm.notes();
    assert!(
        notes.contains("demo") && notes.contains("already loaded"),
        "{notes}"
    );
}

#[test]
fn duplicate_source_keeps_the_first() {
    let vm = PackVm::new("setup-duplicate");
    vm.fake_checkout(ID, &[("lua/plugin/one.lua", &recorder("one"))]);
    vm.write_lock(ID, SOURCE, None, HASH_A);
    vm.exec(
        r#"require("ttymap.pack").setup({
            { "o/r" },
            { "https://github.com/o/r.git" },
        })"#,
    );
    assert_eq!(vm.record(), "one");
    vm.tick();
    assert!(vm.notes().contains("r: declared twice"), "{}", vm.notes());
}

#[test]
fn invalid_entries_are_reported() {
    let vm = PackVm::new("setup-invalid");
    vm.fake_checkout(ID, &[("lua/plugin/one.lua", &recorder("one"))]);
    vm.fake_checkout(
        "github.com/o/other",
        &[("lua/plugin/two.lua", &recorder("two"))],
    );
    vm.write_lock(ID, SOURCE, None, HASH_A);
    vm.exec(
        r#"require("ttymap.pack").setup({
            { "o/r" },
            { "noslash" },
            { "o/other" },
        })"#,
    );
    assert_eq!(vm.record(), "one two");
    vm.tick();
    assert!(vm.notes().contains("entry 2"), "{}", vm.notes());
}

#[test]
fn setup_without_a_list_is_reported() {
    for (i, list) in [
        "nil",
        r#""x""#,
        r#"{ "o/r", version = "v1" }"#, // one entry where a list belongs: unpinned
    ]
    .iter()
    .enumerate()
    {
        let vm = PackVm::new(&format!("setup-no-list-{i}"));
        vm.spy_on_runner();
        vm.exec(&format!(r#"require("ttymap.pack").setup({list})"#));
        vm.tick();
        assert!(vm.notes().contains("list"), "{list}: {}", vm.notes());
        assert_eq!(vm.record(), "", "{list}");
    }
}

#[test]
fn missing_package_starts_an_install() {
    let vm = PackVm::new("setup-missing");
    vm.spy_on_runner();
    vm.fake_checkout(ID, &[]);
    vm.write_lock(ID, SOURCE, None, HASH_A);
    vm.exec(r#"require("ttymap.pack").setup({ "o/r", "o/missing" })"#);
    assert_eq!(vm.record(), "");
    vm.tick();
    assert_eq!(vm.record(), "install:missing");
    assert_eq!(vm.callback_count(), 0);
}

#[test]
fn lock_mismatch_asks_for_restore() {
    for (i, lock) in [
        Some((SOURCE, Some("v1"), HASH_B)),
        Some((SOURCE, Some("v0"), HASH_A)),
        Some(("https://elsewhere/o/r.git", Some("v1"), HASH_A)),
        None,
    ]
    .into_iter()
    .enumerate()
    {
        let vm = PackVm::new(&format!("setup-mismatch-{i}"));
        vm.spy_on_runner();
        vm.fake_checkout(ID, &[("lua/plugin/demo.lua", &recorder("demo"))]);
        if let Some((source, version, commit)) = lock {
            vm.write_lock(ID, source, version, commit);
        }
        vm.exec(r#"require("ttymap.pack").setup({ { "o/r", version = "v1" } })"#);
        vm.tick();
        assert_eq!(vm.record(), "demo", "case {i}");
        assert!(vm.notes().contains("Restore plugins"), "case {i}");
    }
}

#[test]
fn matching_lock_is_silent() {
    let vm = PackVm::new("setup-match");
    vm.fake_checkout(ID, &[("lua/plugin/demo.lua", &recorder("demo"))]);
    vm.write_lock(ID, SOURCE, Some("v1"), HASH_A);
    vm.exec(r#"require("ttymap.pack").setup({ { "o/r", version = "v1" } })"#);
    assert_eq!(vm.record(), "demo");
    assert_eq!(vm.notes(), "");
    assert_eq!(vm.callback_count(), 0);
}

#[test]
fn corrupt_lockfile_still_loads() {
    let vm = PackVm::new("setup-corrupt");
    vm.spy_on_runner();
    vm.fake_checkout(ID, &[("lua/plugin/demo.lua", &recorder("demo"))]);
    std::fs::write(vm.lock_path(), "{").unwrap();
    vm.exec(r#"require("ttymap.pack").setup({ { "o/r" }, "o/missing" })"#);
    vm.tick();
    assert_eq!(vm.record(), "demo");
    assert!(vm.notes().contains("pack-lock.json"), "{}", vm.notes());
}

#[test]
fn head_reads_only_a_detached_commit() {
    let vm = PackVm::new("runner-head");
    let dir = vm.checkout_dir(ID);
    vm.lua.globals().set("dir", path_str(&dir)).unwrap();
    let head = || vm.eval::<Option<String>>(r#"return require("ttymap.pack.runner").head(dir)"#);
    assert_eq!(head(), None);
    write_file(&dir.join(".git/HEAD"), "ref: refs/heads/main\n");
    assert_eq!(head(), None);
    write_file(&dir.join(".git/HEAD"), &format!("{HASH_B}\n"));
    assert_eq!(head().as_deref(), Some(HASH_B));
}

// ── install, restore, update ────────────────────────────────────────

const DEMO: &str = r#"{ { url } }"#;
const DEMO_MAIN: &str = r#"{ { url, version = "main" } }"#;
const DEMO_V1: &str = r#"{ { url, version = "v1" } }"#;

/// A VM with the demo plugin installed from `main`, and what that took forgotten.
fn installed(test_name: &str, list: &str) -> (PackVm, Upstream, String, String) {
    let vm = PackVm::new(test_name);
    let up = Upstream::new(&vm);
    let commit = up.commit_demo("one");
    up.tag("v1");
    let id = vm.declare(&up, list);
    vm.run_to_end();
    assert_eq!(vm.head(&id), commit, "{}", vm.notes());
    vm.clear();
    (vm, up, id, commit)
}

#[test]
fn install_fetches_loads_and_locks() {
    let vm = PackVm::new("i-basic");
    let up = Upstream::new(&vm);
    let tagged = up.commit(&[(
        "lua/plugin/demo.lua",
        r#"ttymap.register_palette_command({ label = "Demo", invoke = function() end })"#,
    )]);
    up.tag("v1");
    up.commit_demo("later");
    let id = vm.declare(&up, DEMO_V1);
    vm.run_to_end();
    assert!(vm.commands().contains("Demo"), "{}", vm.notes());
    assert_eq!(vm.head(&id), tagged);
    assert_eq!(vm.locked(&id), (up.url(), Some("v1".into()), tagged));
    assert_eq!(vm.notes(), "");
}

#[test]
fn install_without_version_uses_remote_head() {
    let vm = PackVm::new("i-head");
    let up = Upstream::new(&vm);
    up.commit_demo("one");
    let last = up.commit_demo("two");
    let id = vm.declare(&up, DEMO);
    vm.run_to_end();
    assert_eq!(vm.head(&id), last);
    assert_eq!(vm.locked(&id), (up.url(), None, last));
}

#[test]
fn install_prefers_the_lock() {
    let vm = PackVm::new("i-lock");
    let up = Upstream::new(&vm);
    let older = up.commit_demo("one");
    up.commit_demo("two");
    let id: String = vm.eval(&format!(
        r#"return require("ttymap.pack.spec").parse({:?}).id"#,
        up.url()
    ));
    vm.write_lock(&id, &up.url(), Some("main"), &older);
    vm.declare(&up, DEMO_MAIN);
    vm.run_to_end();
    assert_eq!(vm.head(&id), older, "{}", vm.notes());
    assert_eq!(vm.record(), "one");
}

#[test]
fn lock_for_another_version_is_ignored() {
    let (vm, up, id, _) = installed("i-version", DEMO_V1);
    let second = up.commit_demo("two");
    up.tag("v2");
    std::fs::remove_dir_all(vm.checkout_dir(&id)).unwrap();
    vm.exec(r#"package.loaded["ttymap.pack"], package.loaded["plugin.demo"] = nil, nil"#);
    vm.declare(&up, r#"{ { url, version = "v2" } }"#);
    vm.run_to_end();
    assert_eq!(vm.head(&id), second);
    assert_eq!(vm.locked(&id), (up.url(), Some("v2".into()), second));
}

#[test]
fn restore_returns_to_the_locked_commit() {
    let (vm, up, id, first) = installed("r-back", DEMO_MAIN);
    up.commit_demo("two");
    vm.command("Update plugins");
    assert_ne!(vm.head(&id), first);
    vm.write_lock(&id, &up.url(), Some("main"), &first);
    vm.clear();
    vm.command("Restore plugins");
    assert_eq!(vm.head(&id), first);
    assert_eq!(vm.notes(), "1 changed: up. Restart ttymap to load changes");
}

#[test]
fn restore_at_the_locked_commit_runs_no_process() {
    let (vm, _up, _, _) = installed("r-same", DEMO_MAIN);
    vm.command("Restore plugins");
    assert_eq!(vm.eval::<usize>("return #spawns"), 0);
    assert_eq!(vm.notes(), "0 changed, 0 failed");
}

#[test]
fn restore_installs_and_loads_a_missing_package() {
    let vm = PackVm::new("r-missing");
    let up = Upstream::new(&vm);
    vm.declare(&up, DEMO); // no commit yet: the install fails
    vm.run_to_end();
    assert!(vm.notes().contains("up: fetch failed"), "{}", vm.notes());
    up.commit_demo("one");
    vm.clear();
    vm.command("Restore plugins");
    assert_eq!(vm.record(), "one");
    assert_eq!(vm.notes(), "1 changed: up");
}

#[test]
fn update_follows_a_branch() {
    let (vm, up, id, first) = installed("u-branch", DEMO_MAIN);
    let second = up.commit_demo("two");
    vm.command("Update plugins");
    assert_ne!(first, second);
    assert_eq!(vm.head(&id), second);
    assert_eq!(vm.locked(&id).2, second);
    assert_eq!(vm.notes(), "1 changed: up. Restart ttymap to load changes");
}

#[test]
fn update_keeps_a_tag() {
    let (vm, up, id, first) = installed("u-tag", DEMO_V1);
    up.commit_demo("two");
    vm.command("Update plugins");
    assert_eq!(vm.head(&id), first);
    assert_eq!(vm.notes(), "0 changed, 0 failed");
}

#[test]
fn one_failure_does_not_stop_the_rest() {
    let vm = PackVm::new("i-failure");
    let up = Upstream::new(&vm);
    up.commit_demo("one");
    vm.declare(&up, r#"{ url .. "-gone", { url } }"#);
    vm.run_to_end();
    assert_eq!(vm.record(), "one");
    assert_eq!(vm.notes(), "up-gone: fetch failed");
}

#[test]
fn edited_checkout_is_not_overwritten() {
    let (vm, up, id, first) = installed("u-edited", DEMO_MAIN);
    let file = vm.checkout_dir(&id).join("lua/plugin/demo.lua");
    write_file(&file, "-- mine");
    up.commit_demo("two");
    vm.command("Update plugins");
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "-- mine");
    assert_eq!(vm.notes(), "up: checkout failed\n0 changed, 1 failed");
    assert_eq!(vm.locked(&id).2, first);
}

#[test]
fn interrupted_first_checkout_recovers() {
    let vm = PackVm::new("i-resume");
    let up = Upstream::new(&vm);
    let commit = up.commit_demo("one");
    vm.lua.globals().set("url", up.url()).unwrap();
    let id: String = vm.eval(r#"return require("ttymap.pack.spec").parse(url).id"#);
    let dir = vm.checkout_dir(&id);
    write_file(&dir.join("lua/plugin/demo.lua"), "half");
    git(&dir, &["init", "-q"]);
    vm.declare(&up, DEMO);
    vm.run_to_end();
    assert_eq!(vm.head(&id), commit, "{}", vm.notes());
    assert_eq!(vm.record(), "one");
}

#[test]
fn checkout_on_a_branch_keeps_its_edits() {
    let (vm, up, id, _) = installed("i-branch", DEMO_MAIN);
    let dir = vm.checkout_dir(&id);
    git(&dir, &["checkout", "-q", "-b", "mine"]);
    let file = dir.join("lua/plugin/demo.lua");
    write_file(&file, "-- mine");
    let moved = up.commit_demo("two");
    vm.write_lock(&id, &up.url(), Some("main"), &moved);
    vm.exec(r#"package.loaded["ttymap.pack"] = nil"#); // the next start
    vm.declare(&up, DEMO_MAIN);
    vm.run_to_end();
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "-- mine");
    assert!(vm.notes().contains("up: checkout failed"), "{}", vm.notes());
}

#[test]
fn corrupt_lockfile_blocks_operations() {
    let (vm, _up, _, _) = installed("u-corrupt", DEMO_MAIN);
    std::fs::write(vm.lock_path(), "{ oops").unwrap();
    for label in ["Update plugins", "Restore plugins"] {
        vm.clear();
        vm.command(label);
        assert_eq!(vm.eval::<usize>("return #spawns"), 0);
        assert!(vm.notes().contains("pack-lock.json"), "{}", vm.notes());
    }
    let text = std::fs::read_to_string(vm.lock_path()).unwrap();
    assert_eq!(text, "{ oops");
}

#[test]
fn undeclared_lock_entries_survive() {
    let vm = PackVm::new("i-others");
    let up = Upstream::new(&vm);
    up.commit_demo("one");
    vm.write_lock("elsewhere/x", "https://elsewhere/x.git", None, HASH_B);
    let id = vm.declare(&up, DEMO);
    vm.run_to_end();
    assert_eq!(vm.locked("elsewhere/x").2, HASH_B);
    assert_eq!(vm.locked(&id).2, vm.head(&id));
}

#[test]
fn read_only_lockfile_still_loads() {
    let vm = PackVm::new("i-readonly");
    let up = Upstream::new(&vm);
    up.commit_demo("one");
    vm.declare(&up, DEMO);
    std::fs::create_dir(vm.lock_path()).unwrap();
    vm.run_to_end();
    assert_eq!(vm.record(), "one");
    assert!(vm.notes().contains("up: lock failed"), "{}", vm.notes());
}

#[test]
fn missing_git_is_reported_once() {
    let vm = PackVm::new("i-no-git");
    vm.exec(
        r#"
        ttymap.process = { spawn = function()
            return { try_take = function() return nil, "git: not found" end }
        end }
        require("ttymap.pack").setup({ "o/r", "o/other" })
        "#,
    );
    vm.run_to_end();
    assert_eq!(vm.notes(), "r: cannot run git");
}

#[test]
fn second_operation_is_refused() {
    let (vm, _up, _, _) = installed("u-second", DEMO_MAIN);
    vm.exec(r#"commands["Update plugins"]()"#);
    vm.command("Update plugins");
    assert!(vm.notes().contains("in progress"), "{}", vm.notes());
    let fetches: usize = vm.eval(
        r#"
        local n = 0
        for _, s in ipairs(spawns) do
            if s.line:find(" fetch ", 1, true) then n = n + 1 end
        end
        return n
        "#,
    );
    assert_eq!(fetches, 1);
}

#[test]
fn git_runs_without_prompts_or_inherited_repo() {
    let (vm, up, _, _) = installed("u-env", DEMO_MAIN);
    up.commit_demo("two");
    vm.command("Update plugins");
    let checked: usize = vm.eval(
        r#"
        for _, s in ipairs(spawns) do
            local env = s.opts.env
            assert(env.GIT_TERMINAL_PROMPT == "0", s.line)
            for _, name in ipairs({
                "GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE", "GIT_COMMON_DIR",
                "GIT_OBJECT_DIRECTORY", "GIT_ALTERNATE_OBJECT_DIRECTORIES",
                "GIT_SHALLOW_FILE", "GIT_NAMESPACE",
            }) do
                assert(env[name] == false, name .. ": " .. s.line)
            end
            local user = os.getenv("GIT_SSH_COMMAND")
            assert(env.GIT_SSH_COMMAND == (not user and "ssh -oBatchMode=yes" or nil), s.line)
        end
        return #spawns
        "#,
    );
    assert!(checked >= 4, "{checked} commands");
}

#[test]
fn slow_command_is_cancelled() {
    let vm = PackVm::new("i-slow");
    vm.exec(
        r#"
        ttymap.process = { spawn = function()
            return {
                try_take = function() end,
                cancel = function() record[#record + 1] = "cancel" end,
            }
        end }
        require("ttymap.pack").setup({ "o/r" })
        tick() tick() tick()
        assert(#record == 0)
        local now = os.time
        os.time = function(...) return now(...) + 121 end
        "#,
    );
    vm.run_to_end();
    assert_eq!(vm.record(), "cancel");
    assert_eq!(vm.notes(), "r: init failed");
}

#[test]
fn token_goes_to_git_but_not_to_the_lockfile() {
    let vm = PackVm::new("i-token");
    vm.exec(&format!(
        r#"
        ttymap.process = {{ spawn = function(argv)
            record[#record + 1] = table.concat(argv, " ")
            return {{ try_take = function()
                return {{ code = 0, stdout = "{HASH_A}\n", stderr = "" }}
            end }}
        end }}
        require("ttymap.pack").setup({{ "https://me:tok@host/r.git" }})
        "#
    ));
    vm.run_to_end();
    assert!(vm.record().contains("https://me:tok@host/r.git"));
    let text = std::fs::read_to_string(vm.lock_path()).unwrap();
    assert!(text.contains(HASH_A) && !text.contains("tok"), "{text}");
}

#[test]
fn internal_error_ends_the_operation() {
    let vm = PackVm::new("i-error");
    vm.exec(
        r#"
        ttymap.process = { spawn = function() error("boom") end }
        require("ttymap.pack").setup({ "o/r" })
        "#,
    );
    vm.run_to_end();
    assert!(vm.notes().contains("pack: "), "{}", vm.notes());
    vm.clear();
    vm.command("Restore plugins");
    assert!(!vm.notes().contains("in progress"), "{}", vm.notes());
}

#[test]
fn hand_made_directory_is_not_overwritten() {
    let vm = PackVm::new("i-byhand");
    let up = Upstream::new(&vm);
    up.commit_demo("one");
    vm.lua.globals().set("url", up.url()).unwrap();
    let id: String = vm.eval(r#"return require("ttymap.pack.spec").parse(url).id"#);
    let file = vm.checkout_dir(&id).join("lua/plugin/demo.lua");
    write_file(&file, "-- mine");
    for start in 1..=2 {
        vm.clear();
        vm.exec(r#"package.loaded["ttymap.pack"] = nil"#);
        vm.declare(&up, DEMO);
        vm.run_to_end();
        let text = std::fs::read_to_string(&file).unwrap();
        assert_eq!(text, "-- mine", "start {start}");
        assert_eq!(vm.notes(), "up: init failed", "start {start}");
    }
}

#[test]
fn plugin_replaced_by_an_earlier_file_warns() {
    let vm = PackVm::new("setup-earlier");
    vm.fake_checkout(ID, &[("lua/plugin/demo.lua", &recorder("package"))]);
    vm.write_lock(ID, SOURCE, None, HASH_A);
    let user = vm.root.join("config/lua");
    write_file(&user.join("plugin/demo.lua"), &recorder("user"));
    vm.lua.globals().set("user", path_str(&user)).unwrap();
    vm.exec(
        r#"
        package.path = user .. "/?.lua;" .. package.path
        require("ttymap.pack").setup({ { "o/r" } })
        "#,
    );
    assert_eq!(vm.record(), "user");
    vm.tick();
    // package.searchpath joins the module's parts with the platform's separator.
    assert_eq!(
        vm.notes().replace('\\', "/"),
        format!(
            "r: plugin demo is replaced by another file: {}",
            path_str(&user.join("plugin/demo.lua"))
        )
    );
}

#[test]
fn setup_of_nothing_registers_no_commands() {
    let vm = PackVm::new("setup-nothing");
    vm.exec(r#"require("ttymap.pack").setup({})"#);
    assert_eq!(vm.commands(), "");
}

// ── at once, and the box that shows it ──────────────────────────────

/// Upstreams named `names`, each with a plugin of its name, declared in that order.
fn several(vm: &PackVm, names: &[&str]) -> Vec<Upstream> {
    let ups: Vec<Upstream> = names
        .iter()
        .map(|name| {
            let up = Upstream::named(vm, name);
            up.commit(&[(&format!("lua/plugin/{name}.lua"), &recorder(name))]);
            up
        })
        .collect();
    let urls: Vec<String> = ups.iter().map(|up| format!("{:?}", up.url())).collect();
    vm.exec(&format!(
        r#"require("ttymap.pack").setup({{ {} }})"#,
        urls.join(", ")
    ));
    ups
}

/// Tick until `done` holds, at most `ticks` times.
fn tick_until(vm: &PackVm, ticks: usize, done: impl Fn(&PackVm) -> bool) {
    for _ in 0..ticks {
        if done(vm) {
            return;
        }
        vm.tick();
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("never happened");
}

/// Have the packages named `names` arrived?
fn installed_ids(vm: &PackVm, names: &[&str]) -> bool {
    names.iter().all(|name| {
        vm.eval(&format!(
            r#"for _, p in ipairs(require("ttymap.pack").list().packages) do
                if p.id:match("[^/]+$") == {name:?} then return p.state == "ok" end
            end
            return false"#
        ))
    })
}

#[test]
fn fetches_run_at_once_and_plugins_load_in_their_order() {
    let vm = PackVm::new("p-once");
    vm.exec(r#"slow["/pslow"] = true"#);
    several(&vm, &["pslow", "pb", "pc"]);
    tick_until(&vm, 3000, |vm| installed_ids(vm, &["pb", "pc"]));
    assert!(!installed_ids(&vm, &["pslow"]));
    let most: usize = vm.eval("return most_fetches");
    assert!(most >= 2, "{most}");
    assert_eq!(vm.record(), "", "pb and pc wait for pslow before them");
    vm.exec(r#"slow["/pslow"] = nil"#);
    vm.run_to_end();
    assert_eq!(vm.record(), "pslow pb pc");
}

#[test]
fn no_more_fetches_at_once_than_the_limit() {
    let vm = PackVm::new("p-limit");
    vm.exec(
        r#"require("ttymap.pack.runner").CONCURRENCY = 2
        slow["/p"] = 20"#,
    );
    several(&vm, &["p1", "p2", "p3", "p4", "p5"]);
    vm.run_to_end();
    let most: usize = vm.eval("return most_fetches");
    assert_eq!(most, 2);
    assert_eq!(vm.record(), "p1 p2 p3 p4 p5");
}

#[test]
fn a_failure_does_not_wait_for_a_slow_package() {
    let vm = PackVm::new("p-fail");
    vm.exec(r#"slow["/pslow"] = true"#);
    let ups = several(&vm, &["pslow", "pgone"]);
    std::fs::remove_dir_all(&ups[1].dir).unwrap();
    tick_until(&vm, 3000, |vm| vm.notes().contains("pgone: fetch failed"));
    assert!(!installed_ids(&vm, &["pslow"]));
    vm.exec(r#"slow["/pslow"] = nil"#);
    vm.run_to_end();
    assert_eq!(vm.record(), "pslow");
}

#[test]
fn the_window_opens_at_a_start_with_something_to_install() {
    let vm = PackVm::new("p-opens");
    vm.watch_with_plugin_window();
    vm.exec(r#"slow["/pslow"] = true"#);
    several(&vm, &["pslow", "pb"]);
    assert!(
        vm.eval::<bool>("return card == nil"),
        "not before the first frame"
    );
    tick_until(&vm, 3000, |vm| installed_ids(vm, &["pb"]));
    let window = vm.whole_window_at(80);
    let lines: Vec<&str> = window.lines().collect();
    assert!(
        lines[0].starts_with("  Update (u)   Restore (R)"),
        "{window}"
    );
    assert!(lines[0].ends_with("2 repositories"), "{window}");
    assert!(
        lines[1].starts_with(&format!("  {}", "━".repeat(36))),
        "{window}"
    );
    assert!(lines[1].ends_with("─ 1/2"), "{window}");
    assert!(window.contains("\n  Working (1)\n  ◌ pslow "), "{window}");
    assert!(window.contains("fetching  0.0 s"), "{window}");
    assert!(window.contains("\n  Installed (1)\n  ▸ pb"), "{window}");
    assert!(window.contains("installed  0.0 s"), "{window}");
    vm.exec(r#"slow["/pslow"] = nil"#);
    tick_until(&vm, 3000, |vm| installed_ids(vm, &["pslow"]));
    assert_eq!(vm.notes(), "");
}

const MOVING_CLOCK: &str = r#"
    clock = 0
    ttymap.now = function() return clock end
"#;

#[test]
fn the_window_closes_a_moment_after_an_install_went_well() {
    let vm = PackVm::new("p-closes");
    vm.exec(MOVING_CLOCK);
    vm.watch_with_plugin_window();
    several(&vm, &["pa", "pb"]);
    tick_until(&vm, 3000, |vm| installed_ids(vm, &["pa", "pb"]));
    vm.tick();
    assert!(
        vm.whole_window_at(80).contains("2 installed, 0 failed"),
        "{}",
        vm.whole_window_at(80)
    );
    vm.exec("clock = 1.5");
    vm.tick();
    assert!(vm.eval::<bool>("return card ~= nil"));
    vm.exec("clock = 2");
    vm.tick();
    assert!(vm.eval::<bool>("return card == nil"));
    assert_eq!(vm.callback_count(), 0);
}

#[test]
fn a_key_the_window_acts_on_keeps_it_open() {
    let vm = PackVm::new("p-stays");
    vm.exec(MOVING_CLOCK);
    vm.watch_with_plugin_window();
    several(&vm, &["pa"]);
    vm.tick();
    assert!(vm.press("j"), "the map's keys go to the map");
    vm.press_all(&["<C-n>"]);
    tick_until(&vm, 3000, |vm| installed_ids(vm, &["pa"]));
    vm.exec("clock = 100");
    vm.run_to_end();
    assert!(vm.eval::<bool>("return card ~= nil"));
}

#[test]
fn the_window_keeps_a_failure_and_says_it_in_place_of_a_toast() {
    let vm = PackVm::new("p-keep");
    vm.exec(MOVING_CLOCK);
    vm.watch_with_plugin_window();
    let ups = several(&vm, &["pa", "pgone"]);
    std::fs::remove_dir_all(&ups[1].dir).unwrap();
    tick_until(&vm, 3000, |vm| installed_ids(vm, &["pa"]));
    vm.exec("clock = 1000");
    vm.run_to_end();
    assert!(vm.eval::<bool>("return card ~= nil"));
    let window = vm.whole_window_at(80);
    assert!(window.contains("1 installed, 1 failed"), "{window}");
    assert!(
        window.contains("\n  Failed (1)\n  ✗ pgone            fetch failed\n      fatal:"),
        "{window}"
    );
    assert_eq!(vm.notes(), "");
}

#[test]
fn an_update_shows_its_commits_and_asks_for_a_restart_once() {
    let vm = PackVm::new("p-update");
    vm.exec(MOVING_CLOCK);
    let ups = several(&vm, &["pa", "pb"]);
    vm.run_to_end();
    vm.watch_with_plugin_window();
    let id: String = vm.eval(r#"return require("ttymap.pack").list().packages[2].id"#);
    let from = vm.head(&id);
    let mut to = String::new();
    for n in 2..=5 {
        to = ups[1].commit(&[("lua/plugin/pb.lua", &format!("-- {n}"))]);
    }
    vm.command("Update plugins");
    let window = vm.whole_window_at(80);
    assert!(window.contains("1 changed: pb"), "{window}");
    assert_eq!(window.matches("restart ttymap").count(), 1, "{window}");
    assert!(
        window.contains(&format!(
            "\n  Updated (1)  just now\n  ● pb                        {} → {}",
            &from[..7],
            &to[..7]
        )),
        "{window}"
    );
    assert!(
        window.contains(&format!("\n      {} c\n", &to[..7])),
        "{window}"
    );
    assert!(window.contains("\n      1 more\n"), "{window}");
    assert!(window.contains("\n  Loaded (2)\n"), "{window}");
    assert_eq!(vm.notes(), "", "the window says it all");
    vm.exec("clock = 1000");
    vm.tick();
    assert!(vm.eval::<bool>("return card ~= nil"), "an update stays");
    assert_eq!(vm.whole_window_at(80).matches(" c\n").count(), 3);
    assert!(vm.selection().0.contains("● pb"), "{:?}", vm.selection());
    vm.press_all(&["<Enter>"]);
    let window = vm.whole_window_at(80);
    assert_eq!(window.matches(" c\n").count(), 4, "{window}");
}

#[test]
fn an_update_with_the_window_closed_says_it_in_a_toast() {
    let vm = PackVm::new("p-toast");
    let ups = several(&vm, &["pa"]);
    vm.run_to_end();
    ups[0].commit(&[("lua/plugin/pa.lua", "-- 2")]);
    vm.command("Update plugins");
    assert_eq!(vm.notes(), "1 changed: pa. Restart ttymap to load changes");
}

#[test]
fn a_start_with_nothing_to_do_opens_nothing() {
    let vm = PackVm::new("p-quiet");
    several(&vm, &["pa"]);
    vm.run_to_end();
    let vm = vm.restart();
    vm.watch_with_plugin_window();
    vm.lua
        .globals()
        .set(
            "url",
            Upstream {
                dir: vm.root.join("pa"),
            }
            .url(),
        )
        .unwrap();
    vm.exec(r#"require("ttymap.pack").setup({ url })"#);
    vm.tick();
    assert_eq!(vm.callback_count(), 0);
    assert!(vm.eval::<bool>("return card == nil"));
    assert_eq!(vm.record(), "pa");
}

#[test]
fn the_selection_stays_on_its_source_as_it_changes_section() {
    let vm = PackVm::new("p-select");
    vm.exec(r#"slow["/p"] = true"#);
    vm.watch_with_plugin_window();
    several(&vm, &["pb", "pslow"]);
    vm.tick();
    let (at, _): (usize, Option<usize>) = vm.eval("return card.selected()");
    assert!(vm.selection().0.contains("◌ pb"), "{:?}", vm.selection());
    vm.exec(r#"slow["/p"] = nil; slow["/pslow"] = true"#);
    tick_until(&vm, 3000, |vm| installed_ids(vm, &["pb"]));
    assert!(vm.selection().0.contains("▸ pb"), "{:?}", vm.selection());
    assert_ne!(vm.eval::<usize>("return (card.selected())"), at);
    vm.exec(r#"slow["/pslow"] = nil"#);
}

#[test]
fn the_bar_is_a_thin_line_in_two_styles() {
    let vm = PackVm::new("p-bar");
    let bar = |args: &str| -> String {
        vm.eval(&format!(
            r#"local out = {{}}
            for _, s in ipairs(require("ttymap.window").bar({args})) do
                out[#out + 1] = s.style .. ":" .. s.text
            end
            return table.concat(out, " ")"#
        ))
    };
    assert_eq!(
        bar("5, 9, 18"),
        format!("accent:{} muted:{}", "━".repeat(10), "─".repeat(8))
    );
    assert_eq!(bar("0, 0, 4"), "accent: muted:────");
    assert_eq!(bar("12, 9, 4"), "accent:━━━━ muted:");
    assert_eq!(bar("1, 2, 0"), "accent: muted:");
}

/// Two packages installed, then `pb` updated by two commits; the
/// commits it moved from and to.
fn updated_pb(name: &str) -> (PackVm, Vec<Upstream>, String, String) {
    let vm = PackVm::new(name);
    let ups = several(&vm, &["pa", "pb"]);
    vm.run_to_end();
    let id: String = vm.eval(r#"return require("ttymap.pack").list().packages[2].id"#);
    let from = vm.head(&id);
    ups[1].commit(&[("lua/plugin/pb.lua", "-- 2")]);
    let to = ups[1].commit(&[("lua/plugin/pb.lua", "-- 3")]);
    vm.command("Update plugins");
    (vm, ups, from, to)
}

/// The next start of ttymap with the same declarations, window open.
fn restarted(vm: &PackVm, ups: &[Upstream]) -> PackVm {
    let vm = vm.restart();
    let urls: Vec<String> = ups.iter().map(|up| format!("{:?}", up.url())).collect();
    vm.exec(&format!(
        r#"require("ttymap.pack").setup({{ {} }})"#,
        urls.join(", ")
    ));
    vm.open_plugin_window();
    vm
}

#[test]
fn the_last_update_is_still_shown_after_a_restart() {
    let (vm, ups, from, to) = updated_pb("p-remember");
    let vm = restarted(&vm, &ups);
    let window = vm.whole_window_at(80);
    assert!(
        window.contains(&format!(
            "\n  Updated (1)  just now\n  ● pb                        {} → {}\n      {} c\n      {} c\n",
            &from[..7],
            &to[..7],
            &to[..7],
            git(&ups[1].dir, &["rev-parse", "--short=7", "HEAD~1"]),
        )),
        "{window}"
    );
    assert!(window.contains("\n  ▸ pa "), "{window}");
}

#[test]
fn an_update_that_changes_nothing_keeps_the_last_one() {
    let (vm, ups, _, _) = updated_pb("p-keep-last");
    let vm = restarted(&vm, &ups);
    vm.command("Update plugins");
    let vm = restarted(&vm, &ups);
    assert!(
        vm.whole_window_at(80).contains("\n  ● pb "),
        "{}",
        vm.whole_window_at(80)
    );
    ups[0].commit(&[("lua/plugin/pa.lua", "-- 2")]);
    vm.command("Update plugins");
    let vm = restarted(&vm, &ups);
    let window = vm.whole_window_at(80);
    assert!(
        window.contains("\n  Updated (1)  just now\n  ● pa "),
        "{window}"
    );
    assert!(window.contains("\n  ▸ pb "), "{window}");
}

#[test]
fn the_last_update_says_when_it_was() {
    let (vm, ups, _, _) = updated_pb("p-when");
    vm.lua
        .globals()
        .set("file", path_str(&vm.root.join("data/pack/updated.json")))
        .unwrap();
    for (ago, says) in [(7200, "2 h ago"), (3 * 86400, "3 days ago")] {
        vm.exec(&format!(
            r#"local f = assert(io.open(file, "rb"))
            local doc = ttymap.json.parse(f:read("a"))
            f:close()
            doc.at = os.time() - {ago}
            f = assert(io.open(file, "wb"))
            f:write(ttymap.json.stringify(doc))
            f:close()"#
        ));
        let vm = restarted(&vm, &ups);
        let window = vm.whole_window_at(80);
        assert!(
            window.contains(&format!("\n  Updated (1)  {says}\n")),
            "{window}"
        );
    }
}

#[test]
fn a_remembered_update_not_checked_out_or_unreadable_is_not_shown() {
    let (vm, ups, from, _) = updated_pb("p-forget");
    let id: String = vm.eval(r#"return require("ttymap.pack").list().packages[2].id"#);
    let file = vm.root.join("data/pack/updated.json");
    let text = std::fs::read_to_string(&file).expect("updated.json");
    for broken in ["", "{", r#"{"version":2,"at":1,"packages":{}}"#, "[1]"] {
        std::fs::write(&file, broken).unwrap();
        let vm = restarted(&vm, &ups);
        let window = vm.whole_window_at(80);
        assert!(!window.contains("Updated"), "{broken}: {window}");
        assert_eq!(vm.notes(), "", "{broken}");
    }
    std::fs::write(&file, &text).unwrap();
    write_file(
        &vm.checkout_dir(&id).join(".git/HEAD"),
        &format!("{from}\n"),
    );
    let vm = restarted(&vm, &ups);
    let window = vm.whole_window_at(80);
    assert!(!window.contains("Updated"), "{window}");
}

#[test]
fn a_changed_row_has_a_mark_and_a_color_of_its_own() {
    let (vm, _, _, _) = updated_pb("p-mark");
    vm.open_plugin_window();
    let styles: String = vm.eval(
        r#"for _, row in ipairs(card.items(80)) do
            local text, styles = "", {}
            for _, span in ipairs(row) do
                text = text .. span.text
                styles[#styles + 1] = span.style or "-"
            end
            if text:find("● pb", 1, true) then return table.concat(styles, " ") end
        end"#,
    );
    assert!(styles.starts_with("- road - road "), "{styles}");
    assert!(!styles.contains("highlight"), "{styles}");
}

#[test]
fn the_selection_goes_to_the_first_changed_row_when_an_update_ends() {
    let vm = PackVm::new("p-to-changed");
    let ups = several(&vm, &["pa", "pb", "pc"]);
    vm.run_to_end();
    vm.watch_with_plugin_window();
    ups[2].commit(&[("lua/plugin/pc.lua", "-- 2")]);
    vm.command("Update plugins");
    assert!(vm.selection().0.contains("● pc"), "{:?}", vm.selection());

    ups[1].commit(&[("lua/plugin/pb.lua", "-- 2")]);
    vm.exec(r#"slow["/pa"] = true"#);
    vm.exec(r#"commands["Update plugins"]()"#);
    vm.tick();
    let name = |row: String| row.split_whitespace().nth(1).unwrap_or("").to_string();
    vm.press_all(&["<C-n>"]);
    while name(vm.selection().0) == "pb" {
        vm.press_all(&["<C-n>"]);
    }
    let moved = name(vm.selection().0);
    vm.exec(r#"slow["/pa"] = nil"#);
    vm.run_to_end();
    assert_eq!(name(vm.selection().0), moved);
}

#[test]
fn the_summary_names_what_changed() {
    let vm = PackVm::new("p-names");
    let names = ["pa", "pb", "pc", "pd", "pe"];
    let ups = several(&vm, &names);
    vm.run_to_end();
    vm.watch_with_plugin_window();
    for (up, name) in ups.iter().zip(names) {
        up.commit(&[(&format!("lua/plugin/{name}.lua"), "-- 2")]);
    }
    std::fs::remove_dir_all(&ups[0].dir).unwrap();
    vm.command("Update plugins");
    let window = vm.whole_window_at(100);
    assert!(
        window.contains("\n  1 failed, 4 changed: pb, pc, pd, pe   restart ttymap"),
        "{window}"
    );
    let window = vm.whole_window_at(34);
    assert!(
        window
            .contains("\n1 failed, 4 changed: pb and 3 more\nrestart ttymap to load the changes\n"),
        "{window}"
    );
}

#[test]
fn the_toast_names_what_changed() {
    let vm = PackVm::new("p-toast-names");
    let names = [
        "plugin_a", "plugin_b", "plugin_c", "plugin_d", "plugin_e", "plugin_f", "plugin_g",
        "plugin_h",
    ];
    let ups = several(&vm, &names);
    vm.run_to_end();
    ups[0].commit(&[("lua/plugin/plugin_a.lua", "-- 2")]);
    vm.command("Update plugins");
    assert_eq!(
        vm.notes(),
        "1 changed: plugin_a. Restart ttymap to load changes"
    );
    vm.clear();
    for (up, name) in ups.iter().zip(names) {
        up.commit(&[(&format!("lua/plugin/{name}.lua"), "-- 3")]);
    }
    vm.command("Update plugins");
    let notes = vm.notes();
    let (summary, restart) = notes.split_once('\n').expect("two toasts");
    assert!(summary.starts_with("8 changed: plugin_a, "), "{notes}");
    assert!(summary.ends_with(" more"), "{notes}");
    assert!(summary.chars().count() <= 60, "{notes}");
    assert_eq!(restart, "Restart ttymap to load changes");
}

// ── ttymap's own plugins ────────────────────────────────────────────

const ADD_DEFAULTS: &str = r#"require("ttymap.pack").add_defaults()"#;
const BUNDLED_DEMO: &str = "plugins/lua/plugin/demo.lua";

/// A stand-in for ttymap's own repository, with tags v1.0.0 and v2.0.0
/// whose plugins leave `<name>1` and `<name>2` in `record`.
fn bundled_upstream(vm: &PackVm) -> Upstream {
    let up = Upstream::named(vm, "tt");
    for n in ["1", "2"] {
        up.commit(&[
            (BUNDLED_DEMO, &recorder(&format!("demo{n}"))),
            (
                "plugins/lua/plugin/other/init.lua",
                &recorder(&format!("other{n}")),
            ),
        ]);
        up.tag(&format!("v{n}.0.0"));
    }
    up
}

impl PackVm {
    /// Run as ttymap `version`, with `up` as ttymap's own repository.
    fn pose_as(&self, up: &Upstream, version: &str) -> String {
        self.lua.globals().set("own_url", up.url()).unwrap();
        self.exec(&format!(
            r#"
            ttymap.version = {version:?}
            ttymap.runtime_path = {{}}
            local all = require("ttymap.pack.defaults")
            for i = #all, 2, -1 do all[i] = nil end
            local defaults = all[1]
            defaults.id = require("ttymap.pack.spec").parse(own_url).id
            defaults.source = own_url
            defaults.plugins = {{ "demo", "other" }}
            "#
        ));
        self.eval(r#"return require("ttymap.pack.defaults")[1].id"#)
    }

    /// The same directories, started as ttymap `version`.
    fn restart_as(&self, up: &Upstream, version: &str) -> PackVm {
        let vm = self.restart();
        vm.pose_as(up, version);
        vm
    }

    fn following_path(&self) -> PathBuf {
        self.root.join("data/pack/following.json")
    }

    /// The record of following package `id`: version and commit.
    fn followed(&self, id: &str) -> (Option<String>, String) {
        self.eval(&format!(
            r#"local path = ttymap.data_dir .. "/pack/following.json"
            local e = assert(require("ttymap.pack.lock").read(path))[{id:?}]
            return e.version, e.commit"#
        ))
    }

    fn spawn_count(&self) -> usize {
        self.eval("return #spawns")
    }

    /// A ttymap checkout whose plugins leave `<name>-checkout` in `record`,
    /// as the highest-priority runtime layer.
    fn in_checkout(&self) {
        let runtime = self.root.join("co").join("runtime");
        std::fs::create_dir_all(runtime.join("lua")).unwrap();
        for name in ["demo", "other"] {
            write_file(
                &self.root.join(format!("co/plugins/lua/plugin/{name}.lua")),
                &recorder(&format!("{name}-checkout")),
            );
        }
        self.lua
            .globals()
            .set("layer", runtime.to_str().unwrap())
            .unwrap();
        crate::vm::prepend_package_path(&self.lua, &runtime.join("lua"));
        self.exec("ttymap.runtime_path = { layer }");
    }
}

/// ttymap 1.0.0 with its plugins installed, and the upstream's id.
fn with_defaults(test_name: &str) -> (PackVm, Upstream, String) {
    let vm = PackVm::new(test_name);
    let up = bundled_upstream(&vm);
    let id = vm.pose_as(&up, "1.0.0");
    vm.exec(ADD_DEFAULTS);
    vm.run_to_end();
    assert_eq!(vm.record(), "demo1 other1", "{}", vm.notes());
    (vm, up, id)
}

#[test]
fn defaults_install_on_first_start() {
    let (vm, up, id) = with_defaults("d-first");
    let tagged = git(&up.dir, &["rev-parse", "v1.0.0^{commit}"]);
    assert_eq!(vm.followed(&id), (Some("v1.0.0".into()), tagged));
    assert_eq!(vm.notes(), "");
    assert!(!vm.lock_path().exists());
}

#[test]
fn defaults_second_start_is_silent() {
    let (vm, up, _) = with_defaults("d-second");
    let vm = vm.restart_as(&up, "1.0.0");
    vm.exec(ADD_DEFAULTS);
    assert_eq!(vm.record(), "demo1 other1");
    assert_eq!((vm.callback_count(), vm.spawn_count()), (0, 0));
    assert_eq!(vm.notes(), "");
    vm.exec(ADD_DEFAULTS);
    assert_eq!(vm.record(), "demo1 other1");
}

#[test]
fn defaults_follow_the_running_version() {
    let (vm, up, id) = with_defaults("d-follow");
    for (version, record) in [("2.0.0", "demo2 other2"), ("1.0.0", "demo1 other1")] {
        let vm = vm.restart_as(&up, version);
        vm.exec(ADD_DEFAULTS);
        assert_eq!(vm.record(), "", "before the fetch");
        vm.run_to_end();
        assert_eq!(vm.record(), record);
        assert_eq!(vm.notes(), "");
        let tag = format!("v{version}");
        let commit = git(&up.dir, &["rev-parse", &format!("{tag}^{{commit}}")]);
        assert_eq!(vm.followed(&id), (Some(tag), commit));
        assert!(!vm.lock_path().exists());
    }
}

#[test]
fn defaults_fall_back_to_old_code() {
    let (vm, up, id) = with_defaults("d-fallback");
    let record = vm.followed(&id);
    let vm = vm.restart_as(&up, "3.0.0");
    vm.watch_with_plugin_window();
    vm.exec(ADD_DEFAULTS);
    vm.run_to_end();
    assert_eq!(vm.record(), "demo1 other1");
    assert_eq!(
        vm.notes(),
        "ttymap plugins: using v1.0.0 until v3.0.0 can be fetched"
    );
    assert!(
        vm.eval::<bool>("return card == nil"),
        "an older copy opens nothing"
    );
    assert_eq!(vm.followed(&id), record);
    let state: String = vm.eval(r#"return require("ttymap.pack").list().packages[1].state"#);
    assert_eq!(state, "differs");
}

/// A clock that moves 100 s each time it is read.
const RUSHING_CLOCK: &str = r#"
    local t = 0
    ttymap.now = function() t = t + 100 return t end
"#;

#[test]
fn defaults_fall_back_while_the_fetch_hangs() {
    let (vm, up, _) = with_defaults("d-hang");
    let vm = vm.restart_as(&up, "2.0.0");
    vm.exec(RUSHING_CLOCK);
    vm.exec(
        r#"ttymap.process = { spawn = function()
            return { try_take = function() end, cancel = function() end }
        end }"#,
    );
    vm.exec(ADD_DEFAULTS);
    vm.tick();
    vm.tick();
    assert_eq!(vm.record(), "demo1 other1");
    assert_eq!(
        vm.notes(),
        "ttymap plugins: using v1.0.0 until v2.0.0 can be fetched"
    );
}

#[test]
fn a_fetch_that_lands_after_the_fallback_asks_for_a_restart() {
    let (vm, up, id) = with_defaults("d-late");
    let vm = vm.restart_as(&up, "2.0.0");
    vm.exec(RUSHING_CLOCK);
    vm.exec(ADD_DEFAULTS);
    vm.run_to_end();
    assert_eq!(vm.record(), "demo1 other1");
    assert_eq!(
        vm.notes(),
        "ttymap plugins: using v1.0.0 until v2.0.0 can be fetched\n\
         Restart ttymap to load changes"
    );
    assert_eq!(vm.followed(&id).0.as_deref(), Some("v2.0.0"));
}

#[test]
fn a_restart_after_an_install_is_the_open_windows_to_say() {
    let (vm, up, _) = with_defaults("d-late-open");
    let vm = vm.restart_as(&up, "2.0.0");
    vm.exec(RUSHING_CLOCK);
    vm.open_plugin_window();
    vm.exec(ADD_DEFAULTS);
    vm.run_to_end();
    assert!(vm.eval::<bool>("return card ~= nil"));
    assert_eq!(
        vm.notes(),
        "ttymap plugins: using v1.0.0 until v2.0.0 can be fetched"
    );
    assert!(
        vm.whole_window_at(80)
            .contains("restart ttymap to load the changes"),
        "{}",
        vm.whole_window_at(80)
    );
}

#[test]
fn defaults_keep_local_edits() {
    let (vm, up, id) = with_defaults("d-edited");
    let file = vm.checkout_dir(&id).join(BUNDLED_DEMO);
    write_file(&file, &recorder("mine"));
    let vm = vm.restart_as(&up, "2.0.0");
    vm.exec(ADD_DEFAULTS);
    vm.run_to_end();
    assert_eq!(std::fs::read_to_string(&file).unwrap(), recorder("mine"));
    assert_eq!(
        vm.notes(),
        "ttymap plugins: checkout failed\n\
         ttymap plugins: using v1.0.0 until v2.0.0 can be fetched"
    );
    assert_eq!(vm.record(), "mine other1");
}

#[test]
fn missing_git_still_loads_old_code() {
    let (vm, up, _) = with_defaults("d-no-git");
    let vm = vm.restart_as(&up, "2.0.0");
    vm.exec(
        r#"
        ttymap.process = { spawn = function()
            return { try_take = function() return nil, "git: not found" end }
        end }
        require("ttymap.pack").setup({ "o/r" })
        "#,
    );
    vm.exec(ADD_DEFAULTS);
    vm.run_to_end();
    assert_eq!(vm.record(), "demo1 other1");
    assert_eq!(
        vm.notes(),
        "r: cannot run git\nttymap plugins: using v1.0.0 until v2.0.0 can be fetched"
    );
}

#[test]
fn internal_error_still_loads_old_code() {
    let (vm, up, _) = with_defaults("d-error");
    let vm = vm.restart_as(&up, "2.0.0");
    vm.exec(r#"ttymap.process = { spawn = function() error("boom") end }"#);
    vm.exec(ADD_DEFAULTS);
    vm.run_to_end();
    assert_eq!(vm.record(), "demo1 other1");
    assert_eq!(
        vm.notes(),
        "pack: internal error\nttymap plugins: using v1.0.0 until v2.0.0 can be fetched"
    );
}

#[test]
fn update_retries_a_failed_install_and_loads_it() {
    let vm = PackVm::new("d-retry");
    let up = bundled_upstream(&vm);
    vm.pose_as(&up, "3.0.0");
    vm.exec(ADD_DEFAULTS);
    vm.run_to_end();
    assert_eq!(vm.notes(), "ttymap plugins: fetch failed");
    assert_eq!(vm.record(), "");
    up.tag("v3.0.0");
    vm.clear();
    vm.command("Update plugins");
    assert_eq!(vm.record(), "demo2 other2");
    assert_eq!(vm.notes(), "1 changed: ttymap plugins");
    assert!(!vm.lock_path().exists());
}

#[test]
fn user_declaration_replaces_the_default() {
    let (vm, up, _) = with_defaults("d-user");
    let vm = vm.restart_as(&up, "1.0.0");
    vm.declare(&up, r#"{ { url, plugins = { "other" } } }"#);
    vm.exec(ADD_DEFAULTS);
    vm.run_to_end();
    assert_eq!(vm.record(), "other1");
    assert_eq!(vm.notes(), "");
}

#[test]
fn user_declaration_without_plugins_loads_all() {
    let (vm, up, _) = with_defaults("d-user-all");
    let vm = vm.restart_as(&up, "1.0.0");
    vm.declare(&up, "{ url }");
    vm.exec(ADD_DEFAULTS);
    assert_eq!(vm.record(), "demo1 other1");
}

#[test]
fn empty_plugins_fetches_nothing() {
    let vm = PackVm::new("d-empty");
    let up = bundled_upstream(&vm);
    vm.pose_as(&up, "1.0.0");
    vm.declare(&up, "{ { url, plugins = {} } }");
    vm.exec(ADD_DEFAULTS);
    vm.run_to_end();
    assert_eq!(vm.spawn_count(), 0);
    assert_eq!(vm.commands(), "");
    assert_eq!(vm.notes(), "");
    assert!(!vm.root.join("data/pack").exists());
}

#[test]
fn explicit_version_uses_the_user_lockfile() {
    let vm = PackVm::new("d-pinned");
    let up = bundled_upstream(&vm);
    vm.pose_as(&up, "2.0.0");
    let id = vm.declare(&up, r#"{ { url, version = "v1.0.0" } }"#);
    vm.exec(ADD_DEFAULTS);
    vm.run_to_end();
    assert_eq!(vm.record(), "demo1 other1");
    assert_eq!(vm.locked(&id).1.as_deref(), Some("v1.0.0"));
    assert!(!vm.following_path().exists());
}

#[test]
fn dropping_the_version_drops_its_lock_row() {
    let vm = PackVm::new("d-unpinned");
    let up = bundled_upstream(&vm);
    vm.pose_as(&up, "1.0.0");
    vm.write_lock("elsewhere/x", "https://elsewhere/x.git", None, HASH_B);
    let others = std::fs::read_to_string(vm.lock_path()).unwrap();
    let id = vm.declare(&up, r#"{ { url, version = "v2.0.0" } }"#);
    vm.exec(ADD_DEFAULTS);
    vm.run_to_end();
    assert_eq!(vm.locked(&id).1.as_deref(), Some("v2.0.0"));

    let vm = vm.restart_as(&up, "1.0.0");
    vm.declare(&up, "{ url }");
    vm.exec(ADD_DEFAULTS);
    vm.run_to_end();
    assert_eq!(vm.record(), "demo1 other1", "{}", vm.notes());
    assert_eq!(vm.followed(&id).0.as_deref(), Some("v1.0.0"));
    assert_eq!(std::fs::read_to_string(vm.lock_path()).unwrap(), others);
}

#[test]
fn an_update_keeps_the_row_of_an_undeclared_plugin() {
    let vm = PackVm::new("d-undeclared");
    let own = bundled_upstream(&vm);
    vm.pose_as(&own, "1.0.0");
    let up = Upstream::new(&vm);
    up.commit_demo("one");
    vm.declare(&up, DEMO);
    vm.exec(ADD_DEFAULTS);
    vm.run_to_end();
    let before = std::fs::read_to_string(vm.lock_path()).unwrap();

    let vm = vm.restart_as(&own, "1.0.0");
    vm.exec(ADD_DEFAULTS);
    vm.command("Update plugins");
    assert_eq!(std::fs::read_to_string(vm.lock_path()).unwrap(), before);
}

#[test]
fn an_update_keeps_the_row_of_a_pinned_default() {
    let vm = PackVm::new("d-still-pinned");
    let up = bundled_upstream(&vm);
    vm.pose_as(&up, "2.0.0");
    let id = vm.declare(&up, r#"{ { url, version = "v1.0.0" } }"#);
    vm.exec(ADD_DEFAULTS);
    vm.run_to_end();
    let tagged = git(&up.dir, &["rev-parse", "v1.0.0^{commit}"]);

    let vm = vm.restart_as(&up, "2.0.0");
    vm.declare(&up, r#"{ { url, version = "v1.0.0" } }"#);
    vm.exec(ADD_DEFAULTS);
    vm.command("Update plugins");
    assert_eq!(vm.locked(&id), (up.url(), Some("v1.0.0".into()), tagged));
    assert!(!vm.following_path().exists());
}

#[test]
fn defaults_survive_a_broken_user_config() {
    let vm = PackVm::new("d-broken");
    let up = bundled_upstream(&vm);
    vm.pose_as(&up, "1.0.0");
    write_file(&vm.root.join("config/init.lua"), r#"error("boom")"#);
    vm.exec(r#"require("ttymap.user_config").load()"#);
    vm.exec(ADD_DEFAULTS);
    vm.run_to_end();
    assert_eq!(vm.record(), "demo1 other1");
}

#[test]
fn defaults_work_next_to_setup() {
    let vm = PackVm::new("d-next-to");
    let own = bundled_upstream(&vm);
    vm.pose_as(&own, "1.0.0");
    let up = Upstream::new(&vm);
    up.commit(&[("lua/plugin/mine.lua", &recorder("mine"))]);
    vm.declare(&up, r#"{ { url } }"#);
    vm.exec(ADD_DEFAULTS);
    vm.run_to_end();
    assert_eq!(vm.record(), "mine demo1 other1");
    assert_eq!(vm.commands(), "Restore plugins,Update plugins");
    vm.spy_on_runner();
    vm.exec(r#"commands["Restore plugins"]() commands["Update plugins"]()"#);
    assert_eq!(
        vm.record(),
        "mine demo1 other1 restore:up,ttymap plugins update:up,ttymap plugins"
    );
}

#[test]
fn corrupt_user_lockfile_leaves_the_defaults_alone() {
    let (vm, up, _) = with_defaults("d-corrupt-user");
    let vm = vm.restart_as(&up, "2.0.0");
    std::fs::write(vm.lock_path(), "{").unwrap();
    vm.exec(r#"require("ttymap.pack").setup({ "o/missing" })"#);
    vm.exec(ADD_DEFAULTS);
    vm.run_to_end();
    assert_eq!(vm.record(), "demo2 other2");
    assert_eq!(
        vm.notes(),
        "pack: cannot read pack-lock.json: not valid JSON"
    );
}

#[test]
fn corrupt_record_leaves_other_packages_alone() {
    let (vm, own, _) = with_defaults("d-corrupt-own");
    let vm = vm.restart_as(&own, "2.0.0");
    std::fs::write(vm.following_path(), "{").unwrap();
    let up = Upstream::new(&vm);
    up.commit(&[("lua/plugin/mine.lua", &recorder("mine"))]);
    let id = vm.declare(&up, r#"{ { url, version = "main" } }"#);
    vm.exec(ADD_DEFAULTS);
    vm.run_to_end();
    assert_eq!(vm.record(), "demo1 other1 mine");
    assert_eq!(
        vm.notes(),
        "pack: cannot read following.json: not valid JSON"
    );

    let moved = up.commit(&[("lua/plugin/mine.lua", &recorder("moved"))]);
    vm.clear();
    vm.command("Update plugins");
    assert_eq!(vm.head(&id), moved);
    assert!(vm.notes().contains("following.json"), "{}", vm.notes());
    let text = std::fs::read_to_string(vm.following_path()).unwrap();
    assert_eq!(text, "{");
}

#[test]
fn checkout_loads_in_place() {
    for data_dir in ["ttymap.data_dir", "nil"] {
        let vm = PackVm::new("d-checkout");
        let up = bundled_upstream(&vm);
        vm.pose_as(&up, "1.0.0");
        vm.in_checkout();
        vm.exec(&format!("ttymap.data_dir = {data_dir}"));
        vm.exec(ADD_DEFAULTS);
        assert_eq!(vm.record(), "demo-checkout other-checkout");
        assert_eq!((vm.callback_count(), vm.spawn_count()), (0, 0));
        assert_eq!((vm.notes(), vm.commands()), ("".into(), "".into()));
        assert!(!vm.root.join("data/pack").exists());
    }
}

#[test]
fn checkout_serves_a_user_declaration_without_a_data_dir() {
    let vm = PackVm::new("d-checkout-user");
    let up = bundled_upstream(&vm);
    vm.pose_as(&up, "1.0.0");
    vm.in_checkout();
    vm.exec("ttymap.data_dir = nil");
    vm.declare(&up, r#"{ "o/r", { url, plugins = { "other" } } }"#);
    vm.exec(ADD_DEFAULTS);
    assert_eq!(vm.record(), "other-checkout");
    assert_eq!((vm.notes(), vm.commands()), ("".into(), "".into()));
}

#[test]
fn checkout_outranks_a_stale_install() {
    let vm = PackVm::new("d-checkout-stale");
    let up = bundled_upstream(&vm);
    vm.pose_as(&up, "1.0.0");
    vm.in_checkout();
    write_file(
        &vm.root.join("data/lua/plugin/demo.lua"),
        &recorder("stale"),
    );
    vm.exec(
        r#"
        local checkout, rest = package.path:match("^([^;]*;[^;]*);(.*)$")
        package.path = checkout .. ";" .. ttymap.data_dir .. "/lua/?.lua;" .. rest
        "#,
    );
    vm.exec(ADD_DEFAULTS);
    assert_eq!(vm.record(), "demo-checkout other-checkout");
    assert_eq!((vm.notes(), vm.callback_count()), ("".into(), 0));
}

#[test]
fn checkout_ignored_with_explicit_version() {
    let vm = PackVm::new("d-checkout-pinned");
    let up = bundled_upstream(&vm);
    vm.pose_as(&up, "1.0.0");
    vm.in_checkout();
    vm.declare(&up, r#"{ { url, version = "v2.0.0" } }"#);
    vm.exec(ADD_DEFAULTS);
    vm.run_to_end();
    assert_eq!(vm.record(), "demo2 other2");
}

#[test]
fn other_directories_are_not_checkouts() {
    for (i, broken) in ["renamed", "no plugins"].iter().enumerate() {
        let vm = PackVm::new(&format!("d-not-checkout-{i}"));
        let up = bundled_upstream(&vm);
        vm.pose_as(&up, "1.0.0");
        vm.in_checkout();
        if i == 0 {
            vm.exec(r#"ttymap.runtime_path = { (layer:gsub("runtime$", "run")) }"#);
        } else {
            std::fs::remove_file(vm.root.join("co").join(BUNDLED_DEMO)).unwrap();
        }
        vm.exec(ADD_DEFAULTS);
        assert_eq!(vm.record(), "", "{broken}");
        vm.run_to_end();
        assert_eq!(vm.record(), "demo1 other1", "{broken}");
    }
}

#[test]
fn config_runs_after_the_plugins_in_a_checkout() {
    let vm = PackVm::new("d-checkout-config");
    let up = bundled_upstream(&vm);
    vm.pose_as(&up, "1.0.0");
    vm.in_checkout();
    vm.declare(
        &up,
        r#"{ { url, plugins = { "demo" }, config = function()
            record[#record + 1] = "config"
        end } }"#,
    );
    assert_eq!(vm.record(), "demo-checkout config");
}

#[test]
fn opts_alone_keep_the_default_plugins_and_version() {
    let vm = PackVm::new("d-opts-only");
    let up = bundled_upstream(&vm);
    vm.pose_as(&up, "1.0.0");
    vm.in_checkout();
    write_file(
        &vm.root.join("co/plugins/lua/plugin/demo.lua"),
        &with_setup("demo"),
    );
    let id = vm.declare(&up, r#"{ { url, opts = { demo = { word = "hi" } } } }"#);
    vm.exec(ADD_DEFAULTS);
    assert_eq!(vm.record(), "demo other-checkout demo setup hi");
    let (version, follows): (String, bool) = vm.eval(&format!(
        r#"local p = require("ttymap.pack").list().packages[1]
        assert(p.id == {id:?})
        return p.version, require("ttymap.pack.spec").parse({{ url, opts = {{}} }}).follows"#
    ));
    assert_eq!((version.as_str(), follows), ("v1.0.0", true));
}

#[test]
fn user_replacement_is_silent() {
    let (vm, up, _) = with_defaults("d-replaced");
    let vm = vm.restart_as(&up, "1.0.0");
    let user = vm.root.join("config/lua");
    write_file(&user.join("plugin/demo.lua"), &recorder("user"));
    vm.lua.globals().set("user", path_str(&user)).unwrap();
    vm.exec(
        r#"
        package.path = user .. "/?.lua;" .. package.path
        package.loaded["plugin.other"] = true
        "#,
    );
    vm.exec(ADD_DEFAULTS);
    assert_eq!(vm.record(), "user");
    assert_eq!((vm.notes(), vm.callback_count()), ("".into(), 0));
}

#[test]
fn stale_copy_in_data_dir_warns() {
    let (vm, up, _) = with_defaults("d-stale");
    let vm = vm.restart_as(&up, "1.0.0");
    write_file(
        &vm.root.join("data/lua/plugin/demo.lua"),
        &recorder("stale"),
    );
    vm.exec(r#"package.path = ttymap.data_dir .. "/lua/?.lua;" .. package.path"#);
    vm.exec(ADD_DEFAULTS);
    vm.tick();
    assert!(
        vm.notes()
            .starts_with("ttymap plugins: plugin demo is replaced by another file: ")
            && vm.notes().ends_with("demo.lua"),
        "{}",
        vm.notes()
    );
}

#[test]
fn a_fork_does_not_replace_the_defaults() {
    let (vm, own, _) = with_defaults("d-fork");
    let vm = vm.restart_as(&own, "1.0.0");
    vm.fake_checkout(ID, &[("lua/plugin/fork.lua", &recorder("fork"))]);
    vm.write_lock(ID, SOURCE, None, HASH_A);
    vm.exec(r#"require("ttymap.pack").setup({ "o/r" })"#);
    vm.exec(ADD_DEFAULTS);
    assert_eq!(vm.record(), "fork demo1 other1");
    assert_eq!(vm.notes(), "");
}

#[test]
fn defaults_do_nothing_without_the_plugin_api() {
    let vm = PackVm::new("d-snap");
    vm.exec("ttymap.register_palette_command = nil");
    vm.exec(ADD_DEFAULTS);
    assert_eq!((vm.notes(), vm.callback_count()), ("".into(), 0));
}

// ── other default repositories ──────────────────────────────────────

/// A stand-in for an org repository among the defaults, with tags v1.0.0
/// and v2.0.0 whose plugin `org` leaves `solo1` and `solo2` in `record`.
fn org_upstream(vm: &PackVm) -> Upstream {
    let up = Upstream::named(vm, "org");
    for n in ["1", "2"] {
        up.commit(&[("lua/plugin/org.lua", &with_setup(&format!("solo{n}")))]);
        up.tag(&format!("v{n}.0.0"));
    }
    up
}

impl PackVm {
    /// Put `up` among the defaults after ttymap's own, pinned at `version`
    /// and its commit, or a commit `up` lacks when it has no such tag.
    fn pin_org(&self, up: &Upstream, version: &str) -> String {
        let untagged = git(&up.dir, &["tag", "-l", version]).is_empty();
        let commit = if untagged {
            HASH_A.to_string()
        } else {
            git(&up.dir, &["rev-parse", &format!("{version}^{{commit}}")])
        };
        self.pin_org_at(up, version, &commit)
    }

    fn pin_org_at(&self, up: &Upstream, version: &str, commit: &str) -> String {
        self.lua.globals().set("org_url", up.url()).unwrap();
        self.eval(&format!(
            r#"
            local id = require("ttymap.pack.spec").parse(org_url).id
            require("ttymap.pack.defaults")[2] = {{
                id = id, source = org_url, version = {version:?}, commit = {commit:?},
            }}
            return id
            "#
        ))
    }
}

/// ttymap 1.0.0 with its own plugins and `org` at v1.0.0 installed.
fn with_org(test_name: &str) -> (PackVm, Upstream, Upstream, String) {
    let vm = PackVm::new(test_name);
    let own = bundled_upstream(&vm);
    let org = org_upstream(&vm);
    vm.pose_as(&own, "1.0.0");
    let id = vm.pin_org(&org, "v1.0.0");
    vm.exec(ADD_DEFAULTS);
    vm.run_to_end();
    assert_eq!(
        vm.record(),
        "demo1 other1 solo1 solo1 setup nil",
        "{}",
        vm.notes()
    );
    (vm, own, org, id)
}

#[test]
fn a_second_default_installs_at_its_pin() {
    let (vm, _, org, id) = with_org("o-first");
    let tagged = git(&org.dir, &["rev-parse", "v1.0.0^{commit}"]);
    assert_eq!(vm.followed(&id), (Some("v1.0.0".into()), tagged));
    assert_eq!(vm.notes(), "");
    assert!(!vm.lock_path().exists());
}

#[test]
fn a_second_default_follows_a_new_pin() {
    let (vm, own, org, id) = with_org("o-follow");
    let vm = vm.restart_as(&own, "1.0.0");
    vm.pin_org(&org, "v2.0.0");
    vm.exec(ADD_DEFAULTS);
    assert_eq!(vm.record(), "demo1 other1", "before the fetch");
    vm.run_to_end();
    assert_eq!(vm.record(), "demo1 other1 solo2 solo2 setup nil");
    assert_eq!(vm.notes(), "");
    let tagged = git(&org.dir, &["rev-parse", "v2.0.0^{commit}"]);
    assert_eq!(vm.followed(&id), (Some("v2.0.0".into()), tagged));
}

#[test]
fn a_second_default_falls_back_to_old_code() {
    let (vm, own, org, id) = with_org("o-fallback");
    let record = vm.followed(&id);
    let vm = vm.restart_as(&own, "1.0.0");
    vm.pin_org(&org, "v3.0.0");
    vm.exec(ADD_DEFAULTS);
    vm.run_to_end();
    assert_eq!(vm.record(), "demo1 other1 solo1 solo1 setup nil");
    assert_eq!(vm.notes(), "org: using v1.0.0 until v3.0.0 can be fetched");
    assert_eq!(vm.followed(&id), record);
}

#[test]
fn a_second_default_does_not_follow_a_moved_tag() {
    let vm = PackVm::new("o-moved");
    let own = bundled_upstream(&vm);
    let org = org_upstream(&vm);
    vm.pose_as(&own, "1.0.0");
    let id = vm.pin_org(&org, "v1.0.0");
    let pinned = git(&org.dir, &["rev-parse", "v1.0.0^{commit}"]);
    org.commit(&[("lua/plugin/org.lua", &with_setup("moved"))]);
    git(&org.dir, &["tag", "-f", "-a", "v1.0.0", "-m", "moved"]);
    vm.exec(ADD_DEFAULTS);
    vm.run_to_end();
    assert_eq!(
        vm.record(),
        "demo1 other1 solo1 solo1 setup nil",
        "{}",
        vm.notes()
    );
    assert_eq!(vm.followed(&id), (Some("v1.0.0".into()), pinned));
}

#[test]
fn a_checkout_at_a_moved_tag_returns_to_the_pin() {
    let (vm, own, org, id) = with_org("o-moved-back");
    let pinned = git(&org.dir, &["rev-parse", "v1.0.0^{commit}"]);
    let moved = git(&org.dir, &["rev-parse", "v2.0.0^{commit}"]);
    let checkout = vm.checkout_dir(&id);
    git(&checkout, &["fetch", "-q", &org.url(), &moved]);
    git(&checkout, &["checkout", "-q", "--detach", &moved]);
    let record = vm.following_path();
    let text = std::fs::read_to_string(&record).unwrap();
    std::fs::write(&record, text.replace(&pinned, &moved)).unwrap();
    let vm = vm.restart_as(&own, "1.0.0");
    vm.pin_org(&org, "v1.0.0");
    vm.exec(ADD_DEFAULTS);
    vm.run_to_end();
    assert_eq!(vm.head(&id), pinned);
    assert_eq!(vm.followed(&id), (Some("v1.0.0".into()), pinned));
}

#[test]
fn a_second_default_at_another_commit_than_its_pin_fails() {
    let vm = PackVm::new("o-wrong");
    let own = bundled_upstream(&vm);
    let org = org_upstream(&vm);
    vm.pose_as(&own, "1.0.0");
    let tag_object = git(&org.dir, &["rev-parse", "v1.0.0"]);
    let tagged = git(&org.dir, &["rev-parse", "v1.0.0^{commit}"]);
    let id = vm.pin_org_at(&org, "v1.0.0", &tag_object);
    vm.exec(ADD_DEFAULTS);
    vm.run_to_end();
    assert_eq!(vm.record(), "demo1 other1");
    assert_eq!(vm.notes(), "org: not the pinned commit");
    let listed = vm.listed();
    let want = format!("not the pinned commit: {tagged} fetched, {tag_object} pinned");
    assert!(listed.contains(&want), "{listed}");
    assert!(vm.head(&id).starts_with("ref:"), "nothing is checked out");
}

#[test]
fn a_second_default_at_another_commit_than_its_pin_keeps_the_old_code() {
    let (vm, own, org, id) = with_org("o-wrong-old");
    let installed = vm.followed(&id);
    let tag_object = git(&org.dir, &["rev-parse", "v2.0.0"]);
    let vm = vm.restart_as(&own, "1.0.0");
    vm.pin_org_at(&org, "v2.0.0", &tag_object);
    vm.exec(ADD_DEFAULTS);
    vm.run_to_end();
    assert_eq!(vm.record(), "demo1 other1 solo1 solo1 setup nil");
    assert_eq!(
        vm.notes(),
        "org: not the pinned commit\norg: using v1.0.0 until v2.0.0 can be fetched"
    );
    assert_eq!(vm.followed(&id), installed);
    assert_eq!(vm.head(&id), installed.1);
}

#[test]
fn the_default_pins_are_the_commits_ci_loads() {
    let vm = PackVm::new("o-ci-pins");
    let defaults: Vec<String> = vm.eval(
        r#"local out = {}
        for _, d in ipairs(require("ttymap.pack.defaults")) do
            if d.commit then out[#out + 1] = d.source .. " " .. d.commit end
        end
        return out"#,
    );
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../.github/org-plugins.txt");
    let ci = std::fs::read_to_string(path).unwrap();
    let ci: Vec<&str> = ci.lines().filter(|l| !l.starts_with('#')).collect();
    assert_eq!(defaults.len(), 7);
    for pin in &defaults {
        assert!(
            ci.contains(&pin.as_str()),
            "{pin} is not in .github/org-plugins.txt"
        );
    }
}

#[test]
fn a_second_default_is_named_by_its_repository_in_the_plugin_window() {
    let (vm, _, _, _) = with_org("o-window");
    vm.open_plugin_window();
    let names: Vec<String> = vm
        .window_at(80)
        .lines()
        .map(|l| {
            let name = l.trim_start().trim_start_matches("▸ ");
            name.split("  ").next().unwrap().to_string()
        })
        .collect();
    assert_eq!(names, ["ttymap extras", "org", "ttymap built-in"]);
}

#[test]
fn a_second_default_takes_its_own_opts() {
    let (vm, own, org, _) = with_org("o-opts");
    let vm = vm.restart_as(&own, "1.0.0");
    vm.pin_org(&org, "v1.0.0");
    vm.exec(r#"require("ttymap.pack").setup({ { org_url, opts = { word = "hi" } } })"#);
    vm.exec(ADD_DEFAULTS);
    assert_eq!(vm.record(), "solo1 solo1 setup hi demo1 other1");
    assert_eq!((vm.notes(), vm.spawn_count()), ("".into(), 0));
}

#[test]
fn enabled_false_neither_fetches_nor_loads() {
    let vm = PackVm::new("o-disabled");
    let own = bundled_upstream(&vm);
    let org = org_upstream(&vm);
    vm.pose_as(&own, "1.0.0");
    vm.pin_org(&org, "v1.0.0");
    vm.exec(
        r#"require("ttymap.pack").setup({
            { org_url, enabled = false },
            { own_url, enabled = false },
            { "o/r", enabled = false },
        })"#,
    );
    vm.exec(ADD_DEFAULTS);
    vm.run_to_end();
    assert_eq!((vm.record(), vm.notes()), ("".into(), "".into()));
    assert_eq!((vm.spawn_count(), vm.commands()), (0, "".into()));
    assert_eq!(vm.listed(), "");
}

#[test]
fn a_moved_name_in_the_old_form_names_its_repository() {
    for (i, entry) in [
        r#"{ own_url, opts = { org = { word = "hi" } } }"#,
        r#"{ own_url, plugins = { "demo", "org" } }"#,
    ]
    .iter()
    .enumerate()
    {
        let vm = PackVm::new(&format!("o-moved-{i}"));
        let own = bundled_upstream(&vm);
        let org = org_upstream(&vm);
        vm.pose_as(&own, "1.0.0");
        vm.pin_org(&org, "v1.0.0");
        vm.exec(&format!(r#"require("ttymap.pack").setup({{ {entry} }})"#));
        assert_eq!(
            vm.notes(),
            format!(
                r#"pack: entry 1: org is in {0} now: declare {{ "{0}" }} (docs/migrating.md)"#,
                org.url()
            ),
            "{entry}"
        );
    }
}

// ── the ttymap a package needs ──────────────────────────────────────

/// `up` at a commit whose plugin `demo` needs ttymap `needs`, installed
/// and started under ttymap `running`.
fn needing(test_name: &str, needs: &str, running: &str) -> PackVm {
    let vm = PackVm::new(test_name);
    let up = Upstream::new(&vm);
    up.commit(&[
        ("lua/plugin/demo.lua", &recorder("demo")),
        ("ttymap-version", needs),
    ]);
    vm.exec(&format!("ttymap.version = {running:?}"));
    vm.declare(&up, r#"{ { url } }"#);
    vm.run_to_end();
    vm
}

#[test]
fn a_package_for_a_newer_ttymap_says_so_once() {
    let vm = needing("v-old", "0.14.0\n", "0.13.2");
    assert_eq!(vm.record(), "");
    assert_eq!(
        vm.notes(),
        "up: needs ttymap 0.14.0 or newer, this is 0.13.2"
    );
    assert!(
        vm.listed_one()
            .ends_with("failed(needs ttymap 0.14.0 or newer, this is 0.13.2) demo=failed"),
        "{}",
        vm.listed_one()
    );
}

#[test]
fn a_package_for_this_ttymap_or_an_older_one_loads() {
    for (i, (needs, running)) in [
        ("0.14.0", "0.14.0"),
        ("v0.9.9", "0.14.0"),
        ("0.14.0", "1.0.0"),
    ]
    .iter()
    .enumerate()
    {
        let vm = needing(&format!("v-ok-{i}"), needs, running);
        assert_eq!(vm.record(), "demo", "{needs} on {running}");
        assert_eq!(vm.notes(), "");
    }
}

#[test]
fn a_ttymap_version_that_is_not_one_warns_and_loads() {
    let vm = needing("v-bad", "soon", "0.14.0");
    assert_eq!(vm.record(), "demo");
    assert_eq!(vm.notes(), "up: ttymap-version is not a version: soon");
}

// ── list ────────────────────────────────────────────────────────────

impl PackVm {
    /// `ttymap.pack.list()`, one line per package and problem.
    fn listed(&self) -> String {
        self.eval(
            r#"
            local list = require("ttymap.pack").list()
            local out = {}
            for _, p in ipairs(list.packages) do
                local plugins = {}
                for _, l in ipairs(p.plugins) do
                    plugins[#plugins + 1] = l.name .. "=" .. l.state
                end
                out[#out + 1] = table.concat({
                    p.source,
                    p.version or "-",
                    p.checkout and "checkout" or p.commit and p.commit:sub(1, 7) or "-",
                    p.state .. (p.message and ("(" .. p.message .. ")") or ""),
                    table.concat(plugins, ","),
                }, " ")
            end
            for _, problem in ipairs(list.problems) do out[#out + 1] = "! " .. problem end
            return table.concat(out, "\n")
            "#,
        )
    }

    /// `listed` without the source of the only package.
    fn listed_one(&self) -> String {
        let all = self.listed();
        assert!(!all.contains('\n'), "{all}");
        all.split_once(' ').expect("a package").1.to_string()
    }
}

#[test]
fn list_is_empty_before_setup() {
    let vm = PackVm::new("l-empty");
    assert_eq!(vm.listed(), "");
}

#[test]
fn list_follows_an_install() {
    let vm = PackVm::new("l-install");
    let up = Upstream::new(&vm);
    let commit = up.commit_demo("one");
    up.tag("v1");
    vm.declare(&up, DEMO_V1);
    assert_eq!(vm.listed(), format!("{} v1 - waiting ", up.url()));
    vm.tick(); // starts the operation
    vm.tick();
    assert_eq!(vm.listed_one(), "v1 - working ");
    vm.run_to_end();
    let installed = format!("v1 {} ok demo=loaded", &commit[..7]);
    assert_eq!(vm.listed_one(), installed);

    let vm = vm.restart();
    vm.declare(&up, DEMO_V1);
    assert_eq!(vm.listed_one(), installed);
}

#[test]
fn list_names_what_failed_until_it_works() {
    let (vm, up, _, first) = installed("l-failed", DEMO_MAIN);
    let moved = up.dir.with_extension("gone");
    std::fs::rename(&up.dir, &moved).unwrap();
    vm.command("Update plugins");
    let failed = vm.listed_one();
    assert!(
        failed.starts_with(&format!("main {} failed(fetch failed: ", &first[..7])),
        "{failed}"
    );
    assert!(failed.ends_with(") demo=loaded"), "{failed}");

    std::fs::rename(&moved, &up.dir).unwrap();
    let second = up.commit_demo("two");
    vm.command("Update plugins");
    assert_eq!(
        vm.listed_one(),
        format!("main {} ok demo=loaded", &second[..7])
    );
}

#[test]
fn list_tells_what_differs_from_the_lockfile() {
    let (vm, up, id, first) = installed("l-differs", DEMO_MAIN);
    let second = up.commit_demo("two");
    vm.write_lock(&id, &up.url(), Some("main"), &second);
    let vm = vm.restart();
    vm.declare(&up, DEMO_MAIN);
    assert_eq!(
        vm.listed_one(),
        format!("main {} differs demo=loaded", &first[..7])
    );
    vm.command("Restore plugins");
    assert_eq!(
        vm.listed_one(),
        format!("main {} ok demo=loaded", &second[..7])
    );
}

#[test]
fn list_at_the_locked_commit_stays_ok() {
    let (vm, _up, _, commit) = installed("l-same", DEMO_MAIN);
    vm.command("Restore plugins");
    assert_eq!(
        vm.listed_one(),
        format!("main {} ok demo=loaded", &commit[..7])
    );
}

#[test]
fn list_names_an_unreadable_lockfile() {
    let vm = PackVm::new("l-corrupt");
    vm.fake_checkout(ID, &[]);
    std::fs::write(vm.lock_path(), "{").unwrap();
    vm.exec(r#"require("ttymap.pack").setup({ "o/r", "o/missing" })"#);
    assert_eq!(
        vm.listed(),
        "o/r - aaaaaaa failed(cannot read pack-lock.json) \n\
         o/missing - - failed(cannot read pack-lock.json) "
    );
}

#[test]
fn list_of_a_silent_failure_has_no_reason() {
    let vm = PackVm::new("l-silent");
    vm.exec(
        r#"
        ttymap.process = { spawn = function()
            return { try_take = function() return { code = 1, stdout = "", stderr = "\n" } end }
        end }
        require("ttymap.pack").setup({ "o/r" })
        "#,
    );
    vm.run_to_end();
    assert_eq!(vm.listed(), "o/r - - failed(init failed) ");
}

#[test]
fn list_says_git_is_missing_for_every_package() {
    let vm = PackVm::new("l-no-git");
    vm.exec(
        r#"
        ttymap.process = { spawn = function()
            return { try_take = function() return nil, "git: not found" end }
        end }
        require("ttymap.pack").setup({ "o/r", "o/other" })
        "#,
    );
    vm.run_to_end();
    assert_eq!(
        vm.listed(),
        "o/r - - failed(cannot run git: git: not found) \n\
         o/other - - failed(cannot run git: git: not found) "
    );
}

#[test]
fn list_after_an_internal_error() {
    let vm = PackVm::new("l-error");
    vm.exec(
        r#"
        ttymap.process = { spawn = function() error("boom") end }
        require("ttymap.pack").setup({ "o/r" })
        "#,
    );
    vm.run_to_end();
    assert_eq!(vm.listed(), "o/r - - failed(internal error) ");
}

#[test]
fn list_marks_a_plugin_that_failed() {
    let vm = PackVm::new("l-plugin");
    vm.fake_checkout(ID, &[("lua/plugin/bad.lua", r#"error("boom")"#)]);
    vm.write_lock(ID, SOURCE, None, HASH_A);
    vm.exec(r#"require("ttymap.pack").setup({ "o/r" })"#);
    assert_eq!(vm.listed(), "o/r - aaaaaaa ok bad=failed");
}

#[test]
fn list_keeps_a_failed_config_after_an_update() {
    let vm = PackVm::new("l-config");
    let up = Upstream::new(&vm);
    up.commit_demo("one");
    vm.declare(
        &up,
        r#"{ { url, config = function() error("boom", 0) end } }"#,
    );
    vm.run_to_end();
    for _ in 0..2 {
        let got = vm.listed_one();
        assert!(
            got.ends_with(" failed(config failed: boom) demo=failed"),
            "{got}"
        );
        vm.command("Update plugins");
    }
}

#[test]
fn list_shows_a_checkout() {
    let vm = PackVm::new("l-checkout");
    let up = bundled_upstream(&vm);
    vm.pose_as(&up, "1.0.0");
    vm.in_checkout();
    vm.exec(ADD_DEFAULTS);
    assert_eq!(
        vm.listed_one(),
        "v1.0.0 checkout ok demo=loaded,other=loaded"
    );
}

#[test]
fn list_hides_credentials() {
    for url in [
        "https://user:secret@host/r.git",
        "https://secret@host/r.git",
        "ssh://git:secret@host/r.git",
    ] {
        let vm = PackVm::new("l-secret");
        vm.exec(&format!(
            r#"
            ttymap.process = {{ spawn = function()
                return {{ try_take = function()
                    return {{ code = 1, stdout = "",
                        stderr = "fatal: cannot\n  read '{url}/'\n" }}
                end }}
            end }}
            require("ttymap.pack").setup({{ {url:?} }})
            "#
        ));
        vm.run_to_end();
        let got = vm.listed();
        assert!(got.contains("init failed: fatal: cannot read"), "{got}");
        assert!(got.contains("host/r.git"), "{got}");
        assert!(!got.contains("secret"), "{got}");
    }
}

#[test]
fn list_hides_credentials_in_a_config_error() {
    let vm = PackVm::new("l-secret-config");
    vm.fake_checkout(ID, &[("lua/plugin/r.lua", "")]);
    vm.exec(
        r#"require("ttymap.pack").setup({ {
            "o/r", config = function() error("no https://a:secret@host/x", 0) end,
        } })"#,
    );
    assert!(vm.listed().contains("no https://host/x"), "{}", vm.listed());
}

#[test]
fn list_reports_entries_that_could_not_be_read() {
    let vm = PackVm::new("l-problems");
    vm.fake_checkout(ID, &[("lua/plugin/r.lua", "")]);
    vm.write_lock(ID, SOURCE, None, HASH_A);
    vm.exec(r#"require("ttymap.pack").setup({ "o/r", {}, "https://github.com/o/r" })"#);
    assert_eq!(
        vm.listed(),
        "o/r - aaaaaaa ok r=loaded\n! entry 2: no source\n! entry 3: r: declared twice, using the first"
    );

    let vm = PackVm::new("l-no-list");
    vm.exec(r#"require("ttymap.pack").setup("x")"#);
    assert_eq!(vm.listed(), "! setup expects a list of plugins");
}

#[test]
fn list_is_in_load_order_with_ttymaps_own_last() {
    let vm = PackVm::new("l-order");
    let up = bundled_upstream(&vm);
    vm.pose_as(&up, "1.0.0");
    vm.in_checkout();
    vm.declare(&up, r#"{ url, "o/z", "https://host/a.git" }"#);
    vm.exec(ADD_DEFAULTS);
    let listed = vm.listed();
    let sources: Vec<&str> = listed
        .lines()
        .map(|l| l.split_once(' ').unwrap().0)
        .collect();
    assert_eq!(sources, ["o/z", "https://host/a.git", &*up.url()]);
}

#[test]
fn list_tells_ttymaps_own_package_from_a_fork() {
    let vm = PackVm::new("l-own");
    let up = bundled_upstream(&vm);
    let own = vm.pose_as(&up, "1.0.0");
    vm.in_checkout();
    vm.exec(r#"require("ttymap.pack").setup({ "me/ttymap" })"#);
    vm.exec(ADD_DEFAULTS);
    let listed: String = vm.eval(
        r#"
        local out = {}
        for _, p in ipairs(require("ttymap.pack").list().packages) do
            out[#out + 1] = p.id .. "=" .. tostring(p.bundled)
        end
        return table.concat(out, " ")
        "#,
    );
    assert_eq!(listed, format!("github.com/me/ttymap=false {own}=true"));
}

#[test]
fn list_is_a_copy() {
    let vm = PackVm::new("l-copy");
    vm.fake_checkout(ID, &[("lua/plugin/demo.lua", "")]);
    vm.write_lock(ID, SOURCE, None, HASH_A);
    vm.exec(r#"require("ttymap.pack").setup({ { "o/r" }, {} })"#);
    let before = vm.listed();
    vm.exec(
        r#"
        local list = require("ttymap.pack").list()
        list.packages[1].plugins[1].state = "x"
        list.packages[1].state = "x"
        list.packages[2] = {}
        list.problems[1] = "x"
        "#,
    );
    assert_eq!(vm.listed(), before);
}

#[test]
fn run_starts_an_update_or_a_restore() {
    let vm = PackVm::new("l-run");
    vm.spy_on_runner();
    vm.exec(r#"require("ttymap.pack").run("update")"#);
    assert_eq!(vm.record(), "", "nothing to fetch");
    vm.fake_checkout(ID, &[]);
    vm.exec(
        r#"
        local pack = require("ttymap.pack")
        pack.setup({ "o/r" })
        pack.run("update")
        pack.run("restore")
        "#,
    );
    assert_eq!(vm.record(), "update:r restore:r");
}

// ── the plugin window ───────────────────────────────────────────────

impl PackVm {
    /// Open the plugin window. Its spec becomes the global `card`.
    /// Load the plugin window, which opens when an operation starts.
    fn watch_with_plugin_window(&self) {
        self.exec(
            r#"
            ttymap.window.open = function(spec)
                card = spec
                return { close = function() card = nil end, show = function() return false end }
            end
            require "plugin.plugins"
            "#,
        );
    }

    fn open_plugin_window(&self) {
        self.watch_with_plugin_window();
        self.exec(r#"commands["Plugins"]()"#);
        self.window();
    }

    /// The lines of the plugin window, `width` columns wide inside.
    fn whole_window_at(&self, width: usize) -> String {
        let text: String = self.eval(&format!(
            r#"
            local out = {{}}
            for _, row in ipairs(card.items({width})) do
                local text = ""
                for _, span in ipairs(row) do text = text .. span.text end
                out[#out + 1] = text
            end
            return table.concat(out, "\n")
            "#
        ));
        text.trim_end_matches('\n').to_string()
    }

    /// Its rows of sources, without the lines along the top, the
    /// section titles and the blank lines between them.
    fn window_at(&self, width: usize) -> String {
        let whole = self.whole_window_at(width);
        let rows: Vec<&str> = whole
            .lines()
            .skip(1)
            .filter(|l| {
                let t = l.trim_start();
                !(t.is_empty()
                    || t.ends_with("https://github.com/ttymap")
                    || t.starts_with(['━', '─'])
                    || (t.contains(" failed") || t.contains(" changed"))
                        && t.starts_with(|c: char| c.is_ascii_digit())
                    || t.ends_with(')') && t.starts_with(|c: char| c.is_ascii_uppercase()))
            })
            .collect();
        rows.join("\n")
    }

    fn window(&self) -> String {
        self.window_at(40)
    }

    /// The row the selection is on, and the last one to keep in view.
    fn selection(&self) -> (String, Option<String>) {
        let window = self.whole_window_at(40);
        let (at, last): (usize, Option<usize>) = self.eval("return card.selected()");
        let row = |n: usize| window.lines().nth(n - 1).expect("a row").to_string();
        (row(at), last.map(row))
    }

    /// Press `key` in the plugin window; was it left to the map?
    fn press(&self, key: &str) -> bool {
        self.eval(&format!(
            r#"
            local name, char = {key:?}
            name, char = name:match("^<C%-(.)>$"), name
            local key = {{ code = "Char", char = name or char, ctrl = name ~= nil }}
            if char:match("^<%a+>$") then key = {{ code = char:sub(2, -2) }} end
            local ret = card.handle_key(key)
            return ret ~= nil and ret.ignore == true
            "#
        ))
    }

    /// Press `keys` one after the other, drawing in between.
    fn press_all(&self, keys: &[&str]) {
        for key in keys {
            assert!(!self.press(key), "{key} went to the map");
            self.window();
        }
    }

    /// Show `packages` (a Lua list) in the plugin window.
    fn fake_list(&self, packages: &str, problems: &str) {
        self.exec(&format!(
            r#"
            ttymap.version = "1.0.0"
            ttymap.runtime_path = {{}}
            require("ttymap.pack").list = function()
                return {{ problems = {problems}, packages = {packages} }}
            end
            "#
        ));
    }

    /// Load `lua/plugin/<name>.lua` from runtime layer `dir`.
    fn load_from_layer(&self, dir: &str, name: &str) {
        let lua = self.root.join(dir).join("lua");
        write_file(&lua.join(format!("plugin/{name}.lua")), "");
        crate::vm::prepend_package_path(&self.lua, &lua);
        self.exec(&format!(r#"require "plugin.{name}""#));
    }
}

/// One package for `fake_list`.
fn package(id: &str, rest: &str) -> String {
    format!(r#"{{ id = {id:?}, source = {id:?}, state = "ok", plugins = {{}}, {rest} }}"#)
}

#[test]
fn plugin_window_has_one_row_per_source() {
    let vm = PackVm::new("w-all");
    let up = bundled_upstream(&vm);
    vm.pose_as(&up, "1.0.0");
    vm.in_checkout();
    vm.lua
        .globals()
        .set("shipped", path_str(&vm.root.join("shipped")))
        .unwrap();
    vm.exec("ttymap.runtime_path[#ttymap.runtime_path + 1] = shipped");
    vm.load_from_layer("shipped", "zoom");
    vm.load_from_layer("shipped", "app");
    vm.load_from_layer("config", "mine");
    vm.fake_checkout(ID, &[("lua/plugin/b.lua", "error('x')")]);
    vm.write_lock(ID, SOURCE, Some("v2"), HASH_A);
    vm.exec(
        r#"require("ttymap.pack").setup({
            {}, { "o/r", version = "v2" },
        })"#,
    );
    vm.exec(ADD_DEFAULTS);
    vm.open_plugin_window();
    assert_eq!(vm.eval::<String>("return card.place"), "center");
    assert_eq!(
        vm.window(),
        "✗ setup\n\
         \x20   entry 1: no source\n\
         ▸ ttymap built-in  v1.0.0  2 plugins\n\
         ▸ ttymap extras    v1.0.0  2 plugins\n\
         ▸ init.lua                 1 plugin\n\
         ▸ r                v2      1 plugin"
    );

    vm.press_all(&["<Enter>", "<C-n>", "<Enter>", "<C-n>", "<Enter>"]);
    vm.press_all(&["<C-n>", "<Enter>", "<C-n>", "<Enter>"]);
    assert_eq!(
        vm.window_at(200),
        format!(
            "  ✗ setup\n\
             \x20     entry 1: no source\n\
             \x20 ▾ ttymap built-in  v1.0.0  2 plugins\n\
             \x20     app\n\
             \x20     zoom\n\
             \x20 ▾ ttymap extras    v1.0.0  2 plugins\n\
             \x20     {} checkout\n\
             \x20     demo\n\
             \x20     other\n\
             \x20 ▾ init.lua                 1 plugin\n\
             \x20     mine\n\
             \x20 ▾ r                v2      1 plugin\n\
             \x20     o/r aaaaaaa\n\
             \x20     b  failed",
            up.url()
        )
    );
}

#[test]
fn plugin_window_opens_and_closes_a_source() {
    let vm = PackVm::new("w-open");
    vm.fake_list(
        &format!(
            "{{ {} }}",
            package("h/o/r", "plugins = { { name = 'a', state = 'waiting' } }")
        ),
        "{}",
    );
    vm.open_plugin_window();
    let closed = vm.window();
    vm.press_all(&["<C-n>", "<Enter>"]);
    assert!(
        vm.window()
            .ends_with("\n▾ r                        1 plugin\n    h/o/r\n    a  not loaded"),
        "{}",
        vm.window()
    );
    vm.press_all(&["<Enter>"]);
    assert_eq!(vm.window(), closed);

    vm.press_all(&["<Enter>"]);
    vm.press("q");
    vm.exec(r#"commands["Plugins"]()"#);
    assert_eq!(vm.window(), closed, "all closed when opened again");
}

#[test]
fn plugin_window_tells_packages_of_the_same_name_apart() {
    let vm = PackVm::new("w-names");
    let packages = ["h/a/same", "h/b/same", "h/a/one", "i/c/twin", "j/c/twin"];
    let list: Vec<String> = packages.iter().map(|id| package(id, "")).collect();
    vm.fake_list(&format!("{{ {} }}", list.join(", ")), "{}");
    vm.open_plugin_window();
    let window = vm.window();
    let names: Vec<&str> = window
        .lines()
        .skip(1)
        .map(|l| l.split_whitespace().nth(1).unwrap())
        .collect();
    assert_eq!(names, ["a/same", "b/same", "one", "i/c/twin", "j/c/twin"]);
}

#[test]
fn plugin_window_shows_a_package_at_a_git_address() {
    let vm = PackVm::new("w-git-address");
    let list = [package("host_me/x.git/r", ""), package("git_host_repo", "")];
    vm.fake_list(&format!("{{ {} }}", list.join(", ")), "{}");
    vm.open_plugin_window();
    assert!(
        vm.window().contains("\n▸ git_host_repo "),
        "{}",
        vm.window()
    );
}

#[test]
fn plugin_window_ignores_a_slash_at_the_end_of_a_directory() {
    let vm = PackVm::new("w-slash");
    vm.lua
        .globals()
        .set("shipped", path_str(&vm.root.join("shipped")) + "/")
        .unwrap();
    vm.exec(
        r#"
        ttymap.version, ttymap.runtime_path = "1.0.0", { shipped }
        test_config_dir = test_config_dir .. "/"
        "#,
    );
    vm.load_from_layer("shipped", "app");
    vm.load_from_layer("config", "mine");
    vm.open_plugin_window();
    assert_eq!(
        vm.window(),
        "▸ ttymap built-in  v1.0.0  1 plugin\n\
         ▸ init.lua                 1 plugin"
    );
}

/// On macOS ttymap's own configuration directory, a runtime layer, is not
/// the one `init.lua` is in.
#[test]
fn plugin_window_knows_the_users_plugins_in_a_second_directory() {
    let vm = PackVm::new("w-two-dirs");
    vm.exec(
        r#"
        ttymap.version, ttymap.runtime_path = "1.0.0", { ttymap.config_dir }
        test_config_dir = "/somewhere/else"
        "#,
    );
    vm.load_from_layer("config", "mine");
    vm.open_plugin_window();
    assert_eq!(
        vm.window(),
        "▸ ttymap built-in  v1.0.0  0 plugins\n\
         ▸ init.lua                 1 plugin"
    );
}

#[test]
fn plugin_window_leaves_out_what_is_not_there() {
    let vm = PackVm::new("w-none");
    vm.exec(r#"ttymap.version, ttymap.runtime_path = "1.0.0", {}"#);
    vm.fake_checkout(ID, &[("lua/plugin/r.lua", "")]);
    vm.write_lock(ID, SOURCE, None, HASH_A);
    vm.exec(r#"require("ttymap.pack").setup({ "o/r" })"#);
    vm.open_plugin_window();
    assert_eq!(
        vm.window(),
        "▸ ttymap built-in  v1.0.0  0 plugins\n\
         ▸ r                        1 plugin"
    );
}

#[test]
fn plugin_window_lists_the_users_copy_once() {
    let vm = PackVm::new("w-copy");
    vm.exec(r#"ttymap.version, ttymap.runtime_path = "1.0.0", {}"#);
    vm.load_from_layer("config", "wiki");
    vm.fake_checkout(ID, &[("lua/plugin/wiki.lua", "")]);
    vm.write_lock(ID, SOURCE, None, HASH_A);
    vm.exec(r#"require("ttymap.pack").setup({ "o/r" })"#);
    vm.open_plugin_window();
    vm.press_all(&["<C-p>", "<Enter>", "<C-p>", "<Enter>"]);
    let window = vm.window();
    assert!(
        window
            .ends_with("1 plugin\n    wiki\n▾ r                        0 plugins\n    o/r aaaaaaa"),
        "{window}"
    );
}

#[test]
fn plugin_window_says_what_state_a_package_is_in() {
    let vm = PackVm::new("w-states");
    vm.fake_list("{}", "{}");
    vm.open_plugin_window();
    for (state, row) in [
        ("state = 'waiting'", "◌ r                v2      waiting"),
        ("state = 'working'", "◌ r                v2      fetching"),
        (
            "state = 'differs'",
            "▸ r                v2      differs from…",
        ),
        (
            "state = 'failed', message = 'fetch failed: no: x'",
            "✗ r                fetch failed",
        ),
        (
            "state = 'failed', message = 'cannot run git'",
            "✗ r                cannot run git",
        ),
        ("state = 'failed'", "✗ r                failed"),
    ] {
        let package = package("h/o/r", &format!("version = 'v2', {state}"));
        vm.fake_list(&format!("{{ {package} }}"), "{}");
        let window = vm.window();
        let r = window
            .lines()
            .find(|l| l.split_whitespace().nth(1) == Some("r"));
        assert_eq!(r, Some(row));
    }
}

#[test]
fn plugin_window_shows_a_whole_message_when_opened() {
    let vm = PackVm::new("w-message");
    let message = "fetch failed: remote: Repository not found. fatal: 終";
    let package = package(
        "h/o/r",
        &format!("version = 'v2', state = 'failed', message = {message:?}"),
    );
    vm.fake_list(&format!("{{ {package} }}"), "{}");
    vm.open_plugin_window();
    let under = ["    remote: Repository not found. fatal:", "    終"];
    assert_eq!(
        vm.window().lines().skip(1).take(2).collect::<Vec<_>>(),
        under
    );
    vm.press_all(&["<Enter>"]);
    assert_eq!(vm.window().lines().nth(3), Some("    h/o/r v2"));
}

#[test]
fn plugin_window_shows_setup_problems_first() {
    let vm = PackVm::new("w-problems");
    let long = "entry 1: a source cannot start with '-'";
    vm.fake_list("{}", &format!("{{ {long:?}, 'entry 2: no source' }}"));
    vm.open_plugin_window();
    let rows = |vm: &PackVm| -> Vec<String> { vm.window().lines().map(String::from).collect() };
    assert_eq!(
        rows(&vm)[..5],
        [
            "✗ setup",
            "    entry 1: a source cannot start with",
            "    '-'",
            "✗ setup",
            "    entry 2: no source"
        ]
    );
}

#[test]
fn plugin_window_rows_never_wrap() {
    use unicode_width::UnicodeWidthStr;
    let vm = PackVm::new("w-narrow");
    let packages = [
        package("h/o/a-very-long-repository-name-indeed", "version = 'v1'"),
        package("h/o/r", "version = 'feature/東京都千代田区永田町一丁目'"),
        package("h/o/s", "state = 'failed', message = 'fetch failed: x'"),
        package("h/o/t", "version = 'v2', state = 'differs'"),
        package("東京都/大阪府/千代田区永田町千代田区永田町", ""),
    ];
    vm.fake_list(
        &format!("{{ {} }}", packages.join(", ")),
        "{ 'entry 1: 東京都千代田区永田町一丁目東京都千代田区永田町一丁目' }",
    );
    vm.open_plugin_window();
    for width in 1..=70 {
        let window = vm.whole_window_at(width);
        for row in window.lines() {
            assert!(row.width() <= width, "{width}: {row}");
        }
    }
    let narrow = vm.window_at(26);
    for row in ["▸ ttymap built-in v1.0.0", "✗ s               fetch f…"] {
        assert!(narrow.contains(row), "{narrow}");
    }
}

#[test]
fn plugin_window_cuts_a_long_name_not_the_other_rows() {
    let vm = PackVm::new("w-long-name");
    let list = [
        package(&format!("h/o/{}", "n".repeat(60)), "version = 'v1.0.0'"),
        package("h/o/r", "state = 'failed', message = 'fetch failed: x'"),
    ];
    vm.fake_list(
        &format!("{{ {} }}", list.join(", ")),
        "{ 'entry 1: no source' }",
    );
    vm.open_plugin_window();
    for width in [36, 58] {
        let window = vm.window_at(width);
        for text in ["entry 1: no source", "v1.0.0", "0 plugins", "fetch failed"] {
            assert!(window.contains(text), "{width}: {window}");
        }
        let cut = window.lines().filter(|l| l.contains('…')).count();
        assert_eq!(cut, 1, "only the long name: {window}");
    }
}

#[test]
fn plugin_window_fits_a_forty_column_terminal() {
    let vm = PackVm::new("w-forty");
    vm.fake_list("{}", "{}");
    vm.open_plugin_window();
    assert_eq!(vm.window_at(36), "▸ ttymap built-in v1.0.0 0 plugins");
}

#[test]
fn plugin_window_ends_with_the_org_on_a_row_no_key_selects() {
    let vm = PackVm::new("w-org");
    vm.fake_list(&format!("{{ {} }}", package("h/o/r", "")), "{}");
    vm.open_plugin_window();
    let window = vm.whole_window_at(80);
    let last = window.lines().last().unwrap();
    assert_eq!(last, "  Find more plugins at https://github.com/ttymap");
    assert_eq!(window.matches("github.com/ttymap").count(), 1, "{window}");
    assert_eq!(
        vm.whole_window_at(30).lines().last().unwrap(),
        "https://github.com/ttymap"
    );
    for key in ["<C-n>", "<C-n>", "<C-p>", "<C-p>", "<C-p>"] {
        vm.press_all(&[key]);
        assert!(vm.selection().0.contains("▸ "), "{key}: {window}");
    }
}

#[test]
fn plugin_window_selects_sources() {
    let vm = PackVm::new("w-select");
    let plugins =
        "plugins = { { name = 'a', state = 'loaded' }, { name = 'b', state = 'loaded' } }";
    let list = [package("h/o/r", plugins), package("h/o/s", "")];
    vm.fake_list(&format!("{{ {} }}", list.join(", ")), "{}");
    vm.open_plugin_window();
    let on = |text: &str| {
        let (row, _) = vm.selection();
        assert!(
            row.trim_start().starts_with(text),
            "{row} is selected, not {text}"
        );
    };
    on("▸ ttymap built-in");
    for (key, row) in [
        ("<C-n>", "▸ r"),
        ("<Enter>", "▾ r"),
        ("<C-n>", "▸ s"),
        ("<C-n>", "▸ ttymap built-in"),
        ("<C-p>", "▸ s"),
        ("<C-p>", "▾ r"),
        ("<Down>", "h/o/r"),
        ("<Down>", "a"),
        ("<C-n>", "▸ s"),
        ("<Up>", "b"),
        ("<C-p>", "▾ r"),
        ("<Down>", "h/o/r"),
        ("<Enter>", "▸ r"),
        ("<Up>", "▸ ttymap built-in"),
        ("<Up>", "▸ s"),
    ] {
        vm.press_all(&[key]);
        on(row);
    }
}

#[test]
fn plugin_window_keeps_an_opened_source_in_view() {
    let vm = PackVm::new("w-view");
    let plugins = "plugins = { { name = 'a', state = 'loaded' } }";
    vm.fake_list(&format!("{{ {} }}", package("h/o/r", plugins)), "{}");
    vm.open_plugin_window();
    assert_eq!(vm.selection().1, None);
    vm.press_all(&["<C-n>", "<Enter>"]);
    assert_eq!(vm.selection().1.as_deref(), Some("    a"));
    vm.press_all(&["<Down>"]);
    assert_eq!(vm.selection().1, None);
}

#[test]
fn plugin_window_selection_stays_when_states_change() {
    let vm = PackVm::new("w-stays");
    let list = |first: &str, second: &str| {
        let list = [package("h/o/r", first), package("h/o/s", second)];
        vm.fake_list(&format!("{{ {} }}", list.join(", ")), "{}");
    };
    let plugin = "plugins = { { name = 'a', state = 'loaded' } }";
    list(
        &format!("state = 'failed', message = 'x: y', {plugin}"),
        plugin,
    );
    vm.open_plugin_window();
    vm.press_all(&["<Enter>", "<C-n>", "<C-n>"]);
    assert!(vm.selection().0.starts_with("▸ s"));
    list(plugin, "state = 'working'");
    assert!(vm.selection().0.starts_with("◌ s"), "{:?}", vm.selection());

    list(
        &format!("state = 'failed', message = 'x: y', {plugin}"),
        plugin,
    );
    vm.window();
    vm.press_all(&["<Up>", "<Up>"]);
    assert_eq!(vm.selection().0, "    a");
    list("", "");
    assert_eq!(
        vm.selection().0,
        "    h/o/r",
        "the last row left of the source"
    );
}

#[test]
fn plugin_window_follows_an_install() {
    let vm = PackVm::new("w-live");
    let up = Upstream::new(&vm);
    let commit = up.commit_demo("one");
    vm.declare(&up, DEMO);
    vm.open_plugin_window();
    vm.press_all(&["<Enter>"]);
    let window = vm.window_at(200);
    assert!(window.contains("  waiting\n"), "{window}");
    assert!(!window.contains("demo"), "{window}");
    vm.run_to_end();
    let window = vm.window_at(200);
    assert!(window.contains("  installed  "), "{window}");
    assert!(
        window.contains(&format!(" {}\n      demo\n", &commit[..7])),
        "{window}"
    );
}

#[test]
fn plugin_window_keys() {
    let vm = PackVm::new("w-keys");
    vm.spy_on_runner();
    vm.fake_checkout(ID, &[]);
    vm.exec(r#"require("ttymap.pack").setup({ "o/r" })"#);
    vm.open_plugin_window();

    for key in ["h", "r", "<C-u>", "<Left>"] {
        assert!(vm.press(key), "{key} is the map's");
    }
    assert_eq!(vm.record(), "");
    vm.press_all(&["u", "R"]);
    assert_eq!(vm.record(), "update:r restore:r");

    for key in ["q", "<Esc>"] {
        assert!(!vm.press(key));
        assert!(vm.eval::<bool>("return card == nil"), "{key}");
        vm.exec(r#"commands["Plugins"]()"#);
    }
}

#[test]
fn plugin_window_shows_the_lua_time_of_each_plugin_once_there_are_frames() {
    let vm = PackVm::new("w-costs");
    vm.fake_list(
        &format!(
            "{{ {} }}",
            package(
                "h/o/r",
                "plugins = { { name = 'slow', state = 'loaded' }, \
                 { name = 'quiet', state = 'loaded' }, { name = 'fast', state = 'loaded' } }"
            )
        ),
        "{}",
    );
    vm.exec(
        r#"
        ttymap.frame.tick_stats = function(opts)
            assert(opts.plugins)
            return { plugins = {
                { name = "slow", frames = 10, mean_ms = 1.5 },
                { name = "fast", frames = 10, mean_ms = 0.25 },
                { name = "quiet", frames = 0, mean_ms = 0 },
            } }
        end
        "#,
    );
    vm.open_plugin_window();
    vm.press_all(&["<C-n>", "<Enter>"]);
    assert!(
        vm.window_at(60).ends_with(
            "\n  ▾ r                        3 plugins  1.75 ms\n      h/o/r\n      slow   1.50 ms\n      quiet\n      fast   0.25 ms"
        ),
        "{}",
        vm.window_at(60)
    );
}
