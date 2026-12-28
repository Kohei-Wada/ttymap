//! ttymap loads Lua only from its own runtime directories and its
//! packages: not from the directory it is started in, nor from Lua's
//! default paths.

mod common;

use std::fs;
use std::path::Path;

fn write(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

/// A module that leaves `marker` behind when it runs.
fn module(marker: &Path) -> String {
    format!(
        "io.open([[{}]], 'w'):close()\nreturn {{}}\n",
        marker.display()
    )
}

#[test]
fn lua_comes_only_from_the_runtime_and_the_packages() {
    let tmp = common::home("working-dir");
    let home = tmp.path();
    let marks = home.join("marks");
    fs::create_dir_all(&marks).unwrap();

    let package = home.join("package");
    write(
        &package.join("lua/plugin/aircraft.lua"),
        &module(&marks.join("package")),
    );
    write(
        &home.join("CONFIG/ttymap/lua/userprobe.lua"),
        &module(&marks.join("user")),
    );
    write(
        &home.join("CONFIG/ttymap/init.lua"),
        &format!(
            r#"local list = {{}}
for _, d in ipairs(require "ttymap.pack.defaults") do list[#list + 1] = {{ d.source, enabled = false }} end
list[#list + 1] = {{ "test/package", dir = [==[{}]==], main = "aircraft" }}
require("ttymap.pack").setup(list)
"#,
            package.display()
        ),
    );

    let work = home.join("work");
    write(
        &work.join("plugin/aircraft.lua"),
        &module(&marks.join("cwd-plugin")),
    );
    write(
        &work.join("cwdprobe/init.lua"),
        &module(&marks.join("cwd-init")),
    );
    let env_dir = home.join("env");
    write(&env_dir.join("envprobe.lua"), &module(&marks.join("env")));
    // `;;` keeps Lua's default path, `./?.lua` among it, after this one.
    let env_path = format!("{}/?.lua;;", env_dir.display());

    let chunk = r#"local loaded = {}
for _, name in ipairs({ "userprobe", "cwdprobe", "envprobe" }) do
    if pcall(require, name) then loaded[#loaded + 1] = name end
end
error("loaded: " .. table.concat(loaded, " ") .. ";", 0)"#;
    let out = common::ttymap(home)
        .current_dir(&work)
        .env("LUA_PATH", &env_path)
        .env("LUA_PATH_5_4", &env_path)
        .args(["-c", chunk])
        .output()
        .expect("run ttymap");
    let stderr = String::from_utf8_lossy(&out.stderr);

    // Elsewhere the config layer is the platform's own directory, not under `XDG_CONFIG_HOME`.
    let user = cfg!(target_os = "linux");
    let loaded = if user {
        "loaded: userprobe;"
    } else {
        "loaded: ;"
    };
    assert!(stderr.contains(loaded), "{stderr}");
    let mut ran: Vec<String> = fs::read_dir(&marks)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    ran.sort();
    let expected: &[&str] = if user {
        &["package", "user"]
    } else {
        &["package"]
    };
    assert_eq!(ran, expected, "{stderr}");
}
