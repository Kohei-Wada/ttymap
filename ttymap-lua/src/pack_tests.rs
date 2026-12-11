//! Drives the `ttymap.pack` Lua library through a real VM.

use std::path::{Path, PathBuf};
use std::rc::Rc;

use mlua::{FromLuaMulti, Lua};

use crate::api;
use crate::host::LuaHostShared;
use crate::tick::TickRegistry;
use ttymap_config::AppDirs;
use ttymap_shared::event::EventBus;
use ttymap_tui::compositor::op;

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

    ttymap.api.frame.on_tick = function(callback)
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

    function tick()
        for _, entry in ipairs({ table.unpack(callbacks) }) do entry.run() end
    end
"#;

struct PackVm {
    lua: Lua,
    root: PathBuf,
}

impl PackVm {
    fn new(test_name: &str) -> Self {
        let root =
            std::env::temp_dir().join(format!("ttymap-pack-{}-{test_name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for dir in ["config", "data"] {
            std::fs::create_dir_all(root.join(dir)).expect("temp root");
        }

        crate::runtimepath::ensure_runtime_path_for_tests();
        let lua = crate::new_lua();
        let dirs = AppDirs {
            config: root.join("config"),
            data: root.join("data"),
            cache: root.join("cache"),
            state: root.join("state"),
        };
        api::install(
            &lua,
            LuaHostShared::empty(),
            op::new_ops_buffer(),
            Rc::new(EventBus::default()),
            Rc::new(TickRegistry::default()),
            crate::new_lua_registry(),
            Some(&dirs),
        )
        .expect("install");
        lua.globals()
            .set("test_config_dir", path_str(&dirs.config))
            .unwrap();
        lua.load(HARNESS).exec().expect("harness");
        Self { lua, root }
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
    let (plugins, version): (usize, Option<String>) =
        parsed(&vm, r#""o/r""#, "#p.plugins, p.version");
    assert_eq!((plugins, version), (0, None));
}

#[test]
fn spec_reads_the_table_form() {
    let vm = PackVm::new("spec-table");
    let (version, plugin): (String, String) = parsed(
        &vm,
        r#"{ "o/r", version = "v1", plugins = { "a" } }"#,
        "p.version, p.plugins[1]",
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
        r#"{ "o/r", plugins = "a" }"#,
        r#"{ "o/r", plugins = { 1 } }"#,
        r#"{ "o/r", config = "x" }"#,
    ] {
        let (package, err): (mlua::Value, Option<String>) = vm.eval(&format!(
            r#"return require("ttymap.pack.spec").parse({entry})"#
        ));
        assert!(package.is_nil(), "{entry} was accepted");
        assert!(err.is_some_and(|e| !e.is_empty()), "{entry}: no message");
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
    vm.exec(r#"require("ttymap.pack").setup({ { "o/r", plugins = { "demo" } } })"#);
    assert!(vm.commands().contains("Demo"), "{}", vm.commands());
}

#[test]
fn setup_registers_the_two_commands() {
    let vm = PackVm::new("setup-commands");
    vm.exec(r#"require("ttymap.pack").setup({})"#);
    assert_eq!(vm.commands(), "Restore plugins,Update plugins");
    vm.exec(r#"require("ttymap.pack").setup({ "o/r" })"#);
    assert_eq!(vm.commands(), "Restore plugins,Update plugins");
    assert_eq!(vm.notes(), "");
    vm.tick();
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

#[test]
fn config_runs_before_plugins() {
    let vm = PackVm::new("setup-order");
    vm.fake_checkout(
        ID,
        &[
            ("lua/plugin/demo.lua", &recorder("plugin")),
            ("lua/ttymap/demo_lib.lua", r#"return { word = "lib" }"#),
        ],
    );
    vm.exec(
        r#"require("ttymap.pack").setup({ {
            "o/r",
            plugins = { "demo" },
            config = function()
                record[#record + 1] = "config"
                record[#record + 1] = require("ttymap.demo_lib").word
            end,
        } })"#,
    );
    assert_eq!(vm.record(), "config lib plugin");
}

#[test]
fn config_error_skips_that_package_only() {
    let vm = PackVm::new("setup-config-error");
    vm.fake_checkout(ID, &[("lua/plugin/one.lua", &recorder("one"))]);
    vm.fake_checkout(
        "github.com/o/other",
        &[("lua/plugin/two.lua", &recorder("two"))],
    );
    vm.exec(
        r#"require("ttymap.pack").setup({
            { "o/r", plugins = { "one" }, config = function() error("boom") end },
            { "o/other", plugins = { "two" } },
        })"#,
    );
    assert_eq!(vm.record(), "two");
    vm.tick();
    assert!(vm.notes().contains("r: config failed"), "{}", vm.notes());
}

#[test]
fn plugin_error_does_not_stop_the_rest() {
    let vm = PackVm::new("setup-plugin-error");
    vm.fake_checkout(
        ID,
        &[
            ("lua/plugin/bad.lua", r#"error("boom")"#),
            ("lua/plugin/good.lua", &recorder("good")),
        ],
    );
    vm.exec(r#"require("ttymap.pack").setup({ { "o/r", plugins = { "bad", "good" } } })"#);
    assert_eq!(vm.record(), "good");
    vm.tick();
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
        require("ttymap.pack").setup({ { "o/r", plugins = { "demo" } } })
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
    vm.fake_checkout(
        ID,
        &[
            ("lua/plugin/one.lua", &recorder("one")),
            ("lua/plugin/two.lua", &recorder("two")),
        ],
    );
    vm.write_lock(ID, SOURCE, None, HASH_A);
    vm.exec(
        r#"require("ttymap.pack").setup({
            { "o/r", plugins = { "one" } },
            { "https://github.com/o/r.git", plugins = { "two" } },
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
            { "o/r", plugins = { "one" } },
            { "noslash" },
            { "o/other", plugins = { "two" } },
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
        vm.exec(
            r#"require("ttymap.pack").setup({ { "o/r", version = "v1", plugins = { "demo" } } })"#,
        );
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
    vm.exec(r#"require("ttymap.pack").setup({ { "o/r", version = "v1", plugins = { "demo" } } })"#);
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
    vm.exec(r#"require("ttymap.pack").setup({ { "o/r", plugins = { "demo" } }, "o/missing" })"#);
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
