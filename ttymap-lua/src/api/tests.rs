//! Coverage for the `ttymap` global that [`super::install`] builds:
//! namespace wiring, and the op-buffer shape each Lua call lowers to.

use super::*;
use ttymap_engine::map::{Alt, CameraChange, Ended, MapAction, View3d};
use ttymap_engine::theme::Indexed;
use ttymap_shared::UserCommand;

use crate::test_support::Vm;

/// Every `ttymap.<name>` userdata namespace [`super::install`] wires up.
///
/// The install itself is driven by a local `(name, userdata)` table;
/// this mirrors that list so drift in either direction fails
/// [`ttymap_table_is_installed_with_namespaces`] rather than silently
/// dropping a namespace from the plugin surface.
const NAMESPACES: &[&str] = &[
    "http", "map", "json", "sgp4", "tile", "log", "storage", "process", "window", "palette",
    "frame", "ctl", "keymap", "world", "areas",
];

/// Helper for tests: install the `ttymap` table into a fresh Lua
/// and hand back the host handles + the shared op buffer.
fn install_for_test() -> (
    mlua::Lua,
    LuaHostHandles,
    ttymap_tui::compositor::op::OpsBuffer,
) {
    // Resolve real XDG dirs so `ttymap.storage` wires up (it
    // gates on `AppDirs.data` and silently skips when None).
    // Matches pre-#362 behavior where every test relied on a
    // real `$HOME` being present.
    let vm = Vm::install(mlua::Lua::new(), ttymap_config::AppDirs::resolve().as_ref());
    (vm.lua, vm.handles, vm.ops)
}

#[test]
fn every_namespace_refuses_a_colon_call() {
    let (lua, _handles, _ops) = install_for_test();
    let ttymap: Table = lua.globals().get("ttymap").expect("ttymap global");

    let mut installed: Vec<String> = ttymap
        .pairs::<String, mlua::Value>()
        .map(|pair| pair.expect("ttymap pair"))
        .filter(|(name, value)| {
            matches!(value, mlua::Value::Table(_))
                && !["opt", "runtime_path", "api"].contains(&name.as_str())
        })
        .map(|(name, _)| name)
        .collect();
    installed.sort();
    let mut expected: Vec<String> = NAMESPACES.iter().map(|s| s.to_string()).collect();
    expected.sort();
    assert_eq!(installed, expected);

    for ns in NAMESPACES {
        let table: Table = ttymap.get(*ns).unwrap();
        for pair in table.pairs::<String, mlua::Value>() {
            let (key, value) = pair.unwrap();
            let mlua::Value::Function(f) = value else {
                continue;
            };
            let err = f
                .call::<mlua::Value>(table.clone())
                .unwrap_err()
                .to_string();
            assert!(
                err.contains(&format!("use ttymap.{ns}.{key}(...) with a dot")),
                "ttymap.{ns}:{key}: {err}"
            );
        }
    }
}

#[test]
fn the_old_api_paths_name_the_new_ones() {
    let (lua, _handles, _ops) = install_for_test();
    for (old, new) in [
        ("ttymap.api.window.open({})", "ttymap.window.open"),
        ("ttymap.api.frame.on_tick(function() end)", "ttymap.on_tick"),
        ("ttymap.api.frame.to_ansi()", "ttymap.frame.to_ansi"),
        ("ttymap.api.ctl.handle('x')", "ttymap.ctl.handle"),
    ] {
        let err = lua.load(old).exec().unwrap_err().to_string();
        assert!(err.contains(&format!("is now {new}")), "{old}: {err}");
    }
}

/// Each name a v0.9.0 plugin could use and that is gone names its new
/// place.
#[test]
fn names_from_v0_9_name_the_new_ones() {
    let vm = Vm::new();
    let tle = "ISS (ZARYA)\n\
        1 25544U 98067A   08264.51782528 -.00002182  00000-0 -11606-4 0  2927\n\
        2 25544  51.6416 247.4627 0006703 130.5360 325.0288 15.72125391563537";
    for (old, new) in [
        ("ttymap.map.jump(0, 0)", "is now ttymap.map.set_camera{"),
        ("ttymap.map:jump(0, 0)", "is now ttymap.map.set_camera{"),
        (
            "require('ttymap.geo').haversine_m(0, 0, 1, 1)",
            "is now geo.distance(a, b)",
        ),
        (
            "require('ttymap.geo').bearing_label(0, 0, 1, 1)",
            "is now geo.compass(",
        ),
        ("require('ttymap.animation')", "is now ttymap.map.fly("),
        (
            "require('ttymap.notify').setup{ ttl_s = 8 }",
            "require(\"ttymap.toast\").setup{ ttl_secs",
        ),
        ("require('ttymap.cities')", "plugin.geo_quiz.cities"),
        (
            &format!("ttymap.sgp4.parse_tle({tle:?}):name()"),
            "the line above",
        ),
    ] {
        let err = vm.lua.load(old).exec().unwrap_err().to_string();
        assert!(err.contains(new), "{old}: {err}");
    }
    let geo: mlua::Table = vm.lua.load("return require('ttymap.geo')").eval().unwrap();
    assert!(
        geo.get::<mlua::Value>("nope").unwrap().is_nil(),
        "other names are nil"
    );
}

fn install_with_dirs(dirs: Option<&ttymap_config::AppDirs>) -> mlua::Lua {
    Vm::install(mlua::Lua::new(), dirs).lua
}

#[test]
fn per_user_directories_are_exposed() {
    let root = std::env::temp_dir().join("ttymap-data-dir-test");
    let dirs = ttymap_config::AppDirs {
        config: root.join("config"),
        data: root.join("data"),
        cache: root.join("cache"),
        state: root.join("state"),
    };
    let lua = install_with_dirs(Some(&dirs));
    let data_dir: String = lua.load("return ttymap.data_dir").eval().expect("eval");
    assert_eq!(std::path::PathBuf::from(data_dir), dirs.data);
    let config_dir: String = lua.load("return ttymap.config_dir").eval().expect("eval");
    assert_eq!(std::path::PathBuf::from(config_dir), dirs.config);
}

#[test]
fn per_user_directories_are_nil_without_dirs() {
    let lua = install_with_dirs(None);
    for name in ["data_dir", "config_dir"] {
        let dir: mlua::Value = lua
            .load(format!("return ttymap.{name}"))
            .eval()
            .expect("eval");
        assert!(dir.is_nil(), "{name}: {dir:?}");
    }
}

fn drain_camera_change(ops: &ttymap_tui::compositor::op::OpsBuffer) -> CameraChange {
    let drained: Vec<ttymap_tui::compositor::op::Op> = std::mem::take(&mut *ops.borrow_mut());
    assert_eq!(drained.len(), 1);
    match drained.into_iter().next() {
        Some(ttymap_tui::compositor::op::Op::Command(UserCommand::Map(MapAction::SetCamera(
            change,
        )))) => change,
        other => panic!("expected Op::Command(Map(SetCamera)), got {other:?}"),
    }
}

#[test]
fn host_map_camera_reads_the_mirrored_view() {
    let (lua, handles, ops) = install_for_test();
    let read = || -> (f64, f64, f64, f64, f64, String) {
        lua.load(
            "local c = ttymap.map.camera() \
             return c.lon, c.lat, c.zoom, c.heading, c.pitch, c.mode",
        )
        .eval()
        .expect("eval")
    };
    {
        let mut view = handles.view.lock().unwrap();
        view.viewport.center = LonLat {
            lon: 139.7,
            lat: 35.6,
        };
        view.viewport.zoom = 9.25;
    }
    assert_eq!(read(), (139.7, 35.6, 9.25, 0.0, 0.0, "2d".into()));
    handles.view.lock().unwrap().viewport.heading = 405.0;
    assert_eq!(read(), (139.7, 35.6, 9.25, 45.0, 0.0, "2d".into()));
    {
        let mut view = handles.view.lock().unwrap();
        view.viewport.heading = -30.0;
        view.viewport.view3d = Some(View3d {
            heading: -30.0,
            pitch: 35.0,
            alt: None,
            ..View3d::default()
        });
    }
    // Easing out of 3D: still drawn tilted, but the mode is already 2d.
    assert_eq!(read(), (139.7, 35.6, 9.25, 330.0, 55.0, "2d".into()));
    handles.view.lock().unwrap().mode_3d = true;
    assert_eq!(read(), (139.7, 35.6, 9.25, 330.0, 55.0, "3d".into()));
    let driver = || -> String {
        lua.load("return ttymap.map.camera().driver")
            .eval()
            .unwrap()
    };
    assert_eq!(driver(), "user");
    handles.view.lock().unwrap().driver = ttymap_engine::map::Driver::Flight;
    assert_eq!(driver(), "flight");
    handles.view.lock().unwrap().driver = ttymap_engine::map::Driver::Follow;
    assert_eq!(driver(), "follow");
    assert!(ops.borrow().is_empty());
}

#[test]
fn host_map_set_camera_pushes_one_set_camera() {
    let (lua, _handles, ops) = install_for_test();
    lua.load("ttymap.map.set_camera{ lat = 35.68, zoom = 12, pitch = 0, mode = '3d' }")
        .exec()
        .expect("exec");
    assert_eq!(
        drain_camera_change(&ops),
        CameraChange {
            lat: Some(35.68),
            zoom: Some(12.0),
            heading: None,
            pitch: Some(90.0),
            view3d: Some(true),
            ..CameraChange::default()
        }
    );
    lua.load("ttymap.map.set_camera{ heading = 90 }")
        .exec()
        .expect("exec");
    assert_eq!(
        drain_camera_change(&ops),
        CameraChange {
            heading: Some(90.0),
            ..CameraChange::default()
        }
    );
}

#[test]
fn host_map_set_camera_takes_the_pivot_height_from_the_ground_or_the_sea_and_distance() {
    let (lua, _handles, ops) = install_for_test();
    lua.load("ttymap.map.set_camera{ alt = 1200, distance = 150 }")
        .exec()
        .expect("exec");
    assert_eq!(
        drain_camera_change(&ops),
        CameraChange {
            alt: Some(Some(Alt {
                m: 1200.0,
                sea: false,
                eye: false,
            })),
            distance: Some(150.0),
            ..CameraChange::default()
        }
    );
    lua.load("ttymap.map.set_camera{ alt = 1200, sea = true }")
        .exec()
        .expect("exec");
    assert_eq!(
        drain_camera_change(&ops),
        CameraChange {
            alt: Some(Some(Alt {
                m: 1200.0,
                sea: true,
                eye: false,
            })),
            ..CameraChange::default()
        }
    );
    lua.load("ttymap.map.set_camera{ alt = 2, sea = true, eye = true, pitch = 150 }")
        .exec()
        .expect("exec");
    assert_eq!(
        drain_camera_change(&ops),
        CameraChange {
            alt: Some(Some(Alt {
                m: 2.0,
                sea: true,
                eye: true,
            })),
            pitch: Some(-60.0),
            ..CameraChange::default()
        }
    );
    for bad in [
        "{ eye = true }",
        "{ alt = false, eye = true }",
        "{ alt = 1, eye = 1 }",
    ] {
        let err = lua
            .load(format!("ttymap.map.set_camera{bad}"))
            .exec()
            .unwrap_err()
            .to_string();
        assert!(err.contains("eye"), "{bad}: {err}");
    }
    for bad in [
        "{ sea = true }",
        "{ alt = false, sea = true }",
        "{ alt = 1, sea = 1 }",
    ] {
        let err = lua
            .load(format!("ttymap.map.set_camera{bad}"))
            .exec()
            .unwrap_err()
            .to_string();
        assert!(err.contains("sea"), "{bad}: {err}");
    }
    lua.load("ttymap.map.set_camera{ alt = false }")
        .exec()
        .expect("exec");
    assert_eq!(
        drain_camera_change(&ops),
        CameraChange {
            alt: Some(None),
            ..CameraChange::default()
        }
    );
}

#[test]
fn host_map_set_camera_takes_fov_roll_and_look_at() {
    let (lua, _handles, ops) = install_for_test();
    lua.load(
        "ttymap.map.set_camera{ fov = 90, roll = -15, alt = 2, eye = true, \
         look_at = { lon = 139.7, lat = 35.68, alt = 240 } }",
    )
    .exec()
    .expect("exec");
    assert_eq!(
        drain_camera_change(&ops),
        CameraChange {
            alt: Some(Some(Alt {
                m: 2.0,
                sea: false,
                eye: true,
            })),
            fov: Some(90.0),
            roll: Some(-15.0),
            look_at: Some(Box::new(ttymap_engine::map::LookAt {
                lon: 139.7,
                lat: 35.68,
                alt: 240.0,
            })),
            ..CameraChange::default()
        }
    );
    // A look_at on the ground, and pitches past what the keys reach.
    lua.load("ttymap.map.set_camera{ look_at = { lon = 1, lat = 2 } }")
        .exec()
        .expect("exec");
    assert_eq!(
        drain_camera_change(&ops).look_at.map(|at| at.alt),
        Some(0.0)
    );
    lua.load("ttymap.map.set_camera{ pitch = 180 }")
        .exec()
        .expect("exec");
    assert_eq!(drain_camera_change(&ops).pitch, Some(-90.0));
    for (bad, says) in [
        ("{ fov = 0 }", "fov must be positive"),
        ("{ fov = 'wide' }", "fov must be a number"),
        ("{ roll = 0/0 }", "roll must be finite"),
        ("{ look_at = 3 }", "look_at must be a table"),
        ("{ look_at = { lon = 1 } }", "look_at needs lon and lat"),
        ("{ look_at = { lon = 1, lat = 95 } }", "lat must be within"),
        (
            "{ look_at = { lon = 1, lat = 2, up = 3 } }",
            "unknown field look_at.up",
        ),
        (
            "{ look_at = { lon = 1, lat = 2, alt = 'x' } }",
            "look_at.alt must be a finite number",
        ),
        (
            "{ heading = 10, look_at = { lon = 1, lat = 2 } }",
            "leave them out",
        ),
        (
            "{ pitch = 10, look_at = { lon = 1, lat = 2 } }",
            "leave them out",
        ),
    ] {
        let err = lua
            .load(format!("ttymap.map.set_camera{bad}"))
            .exec()
            .expect_err(bad)
            .to_string();
        assert!(err.contains(says), "{bad}: {err}");
    }
    assert!(ops.borrow().is_empty());
    // A flight glides the field of view and the roll, but aims at no point.
    lua.load("ttymap.map.fly{ fov = 30, roll = 10 }")
        .exec()
        .expect("exec");
    assert_eq!(ops.borrow().len(), 1);
    let err = lua
        .load("ttymap.map.fly{ look_at = { lon = 1, lat = 2 } }")
        .exec()
        .expect_err("fly has no look_at")
        .to_string();
    assert!(err.contains("unknown field"), "{err}");
}

#[test]
fn host_map_camera_reads_back_the_height_the_lens_and_the_roll() {
    let (lua, handles, ops) = install_for_test();
    let read = || -> (Option<f64>, bool, bool, f64, f64) {
        lua.load(
            "local c = ttymap.map.camera() \
             assert(c.alt ~= nil) \
             return c.alt or nil, c.sea, c.eye, c.fov, c.roll",
        )
        .eval()
        .expect("eval")
    };
    assert_eq!(read(), (None, false, false, 45.0, 0.0), "the flat map");
    let view = |alt| View3d {
        pitch: 35.0,
        alt,
        fov: 80.0,
        roll: 200.0,
        ..View3d::default()
    };
    handles.view.lock().unwrap().viewport.view3d = Some(view(None));
    assert_eq!(read(), (None, false, false, 80.0, -160.0));
    handles.view.lock().unwrap().viewport.view3d = Some(view(Some(Alt {
        m: 300.0,
        sea: true,
        eye: true,
    })));
    assert_eq!(read(), (Some(300.0), true, true, 80.0, -160.0));
    // What `camera()` gives, `set_camera` takes back.
    lua.load("ttymap.map.set_camera(ttymap.map.camera())")
        .exec()
        .expect_err("driver is not a field to set");
    let set_back = "local c = ttymap.map.camera() c.driver = nil ttymap.map.set_camera(c)";
    lua.load(set_back).exec().expect("a camera read back sets");
    let change = drain_camera_change(&ops);
    assert_eq!(
        (change.alt.flatten().map(|a| a.eye), change.fov, change.roll),
        (Some(true), Some(80.0), Some(-160.0))
    );
    handles.view.lock().unwrap().viewport.view3d = Some(view(None));
    lua.load(set_back).exec().expect("back on the ground");
    assert_eq!(drain_camera_change(&ops).alt, Some(None));
}

#[test]
fn host_map_set_camera_rejects_typos_and_bad_values() {
    let (lua, _handles, ops) = install_for_test();
    for bad in [
        "{ zom = 3 }",
        "{ zoom = 'far' }",
        "{ zoom = 0/0 }",
        "{ mode = '4d' }",
        "{ distance = 0 }",
        "{ alt = true }",
    ] {
        let err = lua
            .load(format!("ttymap.map.set_camera{bad}"))
            .exec()
            .expect_err(bad);
        assert!(err.to_string().contains("set_camera"), "{bad}: {err}");
    }
    assert!(ops.borrow().is_empty());
}

fn drain_map_actions(ops: &ttymap_tui::compositor::op::OpsBuffer) -> Vec<MapAction> {
    std::mem::take(&mut *ops.borrow_mut())
        .into_iter()
        .map(|op| match op {
            ttymap_tui::compositor::op::Op::Command(UserCommand::Map(action)) => action,
            other => panic!("expected Op::Command(Map), got {other:?}"),
        })
        .collect()
}

#[test]
fn host_map_fly_pushes_one_fly_and_runs_its_callbacks_once() {
    use ttymap_engine::map::FlyTo;
    let (lua, handles, ops) = install_for_test();
    lua.load(
        r#"log = {}
        local function note(s) return function() log[#log + 1] = s end end
        ttymap.map.fly({ lat = 35.68, turn = 360, pitch = 0, mode = "3d" },
            { duration = 2, on_done = note("done 1"), on_cancel = note("cancel 1") })
        ttymap.map.fly({ zoom = 4 }, { on_cancel = note("cancel 2") })
        ttymap.map.fly({ zoom = 5 })"#,
    )
    .exec()
    .expect("exec");
    let actions = drain_map_actions(&ops);
    let ids: Vec<u64> = actions
        .iter()
        .map(|a| match a {
            MapAction::Fly { id, .. } => *id,
            other => panic!("expected Fly, got {other:?}"),
        })
        .collect();
    assert!(ids[0] < ids[1] && ids[1] < ids[2], "{ids:?}");
    assert_eq!(
        actions[0],
        MapAction::Fly {
            id: ids[0],
            to: FlyTo {
                change: CameraChange {
                    lat: Some(35.68),
                    pitch: Some(90.0),
                    view3d: Some(true),
                    ..CameraChange::default()
                },
                turn: Some(360.0),
                duration: Some(2.0),
            },
        }
    );
    let ended = [
        (ids[1], Ended::Cancelled),
        (ids[0], Ended::Done),
        (ids[2], Ended::Done),
        (ids[0], Ended::Cancelled),
        (u64::MAX, Ended::Done),
    ];
    handles.drivers.ended(&ended);
    handles.drivers.ended(&ended);
    let log: Vec<String> = lua.load("return log").eval().expect("log");
    assert_eq!(log, ["cancel 2", "done 1"]);
}

#[test]
fn host_map_fly_rejects_typos_and_bad_values() {
    let (lua, _handles, ops) = install_for_test();
    for bad in ["{ zom = 3 }", "{ heading = 'x' }", "{ turn = 0/0 }"] {
        let err = lua
            .load(format!("ttymap.map.fly{bad}"))
            .exec()
            .expect_err(bad);
        assert!(err.to_string().contains("fly"), "{bad}: {err}");
    }
    let err = lua
        .load("ttymap.map.set_camera{ turn = 90 }")
        .exec()
        .expect_err("set_camera has no turn");
    assert!(err.to_string().contains("unknown field"), "{err}");
    assert!(ops.borrow().is_empty());
}

#[test]
fn host_map_follower_sets_until_it_ends() {
    use ttymap_engine::map::Ended;
    let (lua, handles, ops) = install_for_test();
    lua.load(
        r#"cancelled = 0
        f = ttymap.map.follow({
            on_cancel = function() cancelled = cancelled + 1 end,
            release = { zoom = 16, alt = false },
        })
        f:set({ lon = 3, zoom = 7 })"#,
    )
    .exec()
    .expect("exec");
    let actions = drain_map_actions(&ops);
    let [
        MapAction::Follow {
            id,
            change: taken,
            release,
        },
        MapAction::Follow {
            id: set,
            change,
            release: None,
        },
    ] = actions.as_slice()
    else {
        panic!("expected two Follows, got {actions:?}");
    };
    assert_eq!(
        (id, taken),
        (set, &CameraChange::default()),
        "takes the camera at once"
    );
    assert_eq!(
        release,
        &Some(Box::new(CameraChange {
            zoom: Some(16.0),
            alt: Some(None),
            ..CameraChange::default()
        }))
    );
    let id = *id;
    assert_eq!(
        change,
        &CameraChange {
            lon: Some(3.0),
            zoom: Some(7.0),
            ..CameraChange::default()
        }
    );
    handles.drivers.ended(&[(id, Ended::Cancelled)]);
    let (active, cancelled): (bool, u32) = lua
        .load("f:set({ lon = 4 }) f:stop() return f:active(), cancelled")
        .eval()
        .expect("eval");
    assert_eq!((active, cancelled), (false, 1));
    assert!(ops.borrow().is_empty(), "an ended follower sends nothing");

    lua.load("g = ttymap.map.follow() g:set({ heading = 9 }) g:stop() g:stop()")
        .exec()
        .expect("exec");
    let actions = drain_map_actions(&ops);
    let [
        MapAction::Follow { id, .. },
        MapAction::Follow { .. },
        MapAction::Release(released),
    ] = actions.as_slice()
    else {
        panic!("expected Follows then one Release, got {actions:?}");
    };
    assert_eq!(id, released);
    assert!(!lua.load("return g:active()").eval::<bool>().unwrap());
}

#[test]
fn a_flight_stops_on_its_own_handle_without_on_cancel() {
    let (lua, handles, ops) = install_for_test();
    lua.load(
        r#"cancelled, done = 0, 0
           a = ttymap.map.fly({ lon = 1 }, { on_cancel = function() cancelled = cancelled + 1 end })
           b = ttymap.map.fly({ lon = 2 }, { on_done = function() done = done + 1 end })
           a:stop() a:stop()"#,
    )
    .exec()
    .expect("exec");
    let actions = drain_map_actions(&ops);
    let [
        MapAction::Fly { id: a, .. },
        MapAction::Fly { id: b, .. },
        MapAction::Release(released),
    ] = actions.as_slice()
    else {
        panic!("expected two Flys then one Release, got {actions:?}");
    };
    assert_eq!(a, released);
    handles
        .drivers
        .ended(&[(*a, Ended::Cancelled), (*b, Ended::Done)]);
    let got: (bool, bool, u32, u32) = lua
        .load("return a:active(), b:active(), cancelled, done")
        .eval()
        .expect("eval");
    assert_eq!(got, (false, false, 0, 1));
}

#[test]
fn host_map_has_no_positional_camera_methods() {
    let (lua, _handles, _ops) = install_for_test();
    for name in ["fly_to", "zoom", "center", "is_3d"] {
        let err = lua
            .load(format!("return ttymap.map:{name}()"))
            .exec()
            .expect_err(name);
        assert!(err.to_string().contains(name), "{name}: {err}");
    }
}

#[test]
fn api_frame_to_ansi_returns_nil_until_a_frame_arrives() {
    // No frame has been mirrored into the shared cell yet, so
    // the read side returns nil. Plugins gate their export on
    // this and surface "no frame yet" via `ttymap.notify`.
    let (lua, _handles, _ops) = install_for_test();
    let v: mlua::Value = lua
        .load(r#"return ttymap.frame.to_ansi()"#)
        .eval()
        .expect("eval");
    assert!(matches!(v, mlua::Value::Nil), "got {:?}", v);
}

#[test]
fn api_frame_to_ansi_returns_string_after_frame_set() {
    // After a [`MapFrame`] is written into the shared cell —
    // which `App::handle_event` does on every `FrameReady` —
    // `to_ansi()` returns the rendered string.
    use ttymap_engine::map::render::frame::MapFrame;

    let Vm {
        lua,
        shared,
        handles: _handles,
        ..
    } = Vm::install(mlua::Lua::new(), None);

    // Empty frame still renders to something deterministic
    // (an empty string per `MapFrame::to_ansi` semantics).
    {
        let mut slot = shared.current_frame.lock().unwrap();
        *slot = Some(std::sync::Arc::new(MapFrame::new(Vec::new(), 0, 0)));
    }

    let s: String = lua
        .load(r#"return ttymap.frame.to_ansi()"#)
        .eval()
        .expect("eval");
    assert_eq!(s, "");
}

#[test]
fn api_frame_on_tick_subscribes_each_callback_against_the_tick_registry() {
    // Each `ttymap.on_tick(fn)` call subscribes
    // directly to the per-frame `TickRegistry` (not the
    // typed-event bus — the tick payload is a borrowed
    // `MapApi` that can't ride `&Event`).
    let Vm {
        lua,
        ticks,
        handles: _handles,
        ..
    } = Vm::install(mlua::Lua::new(), None);
    lua.load(
        r#"
        ttymap.on_tick(function() end)
        ttymap.on_tick(function() end)
        "#,
    )
    .exec()
    .expect("exec");
    assert_eq!(
        ticks.len(),
        2,
        "two on_tick calls -> two tick-registry subscribers",
    );
}

#[test]
fn an_animate_tick_asks_for_frames_until_removed() {
    let Vm {
        lua,
        ticks,
        handles: _handles,
        ..
    } = Vm::install(mlua::Lua::new(), None);
    lua.load("plain = ttymap.on_tick(function() end)")
        .exec()
        .expect("exec");
    assert!(!ticks.animating(), "a plain tick asks for nothing");
    lua.load("moving = ttymap.on_tick(function() end, { animate = true })")
        .exec()
        .expect("exec");
    assert!(ticks.animating());
    lua.load("moving:remove()").exec().expect("exec");
    assert!(!ticks.animating(), "removing it gives the frames up");
    let err = lua
        .load("ttymap.on_tick(function() end, { animated = true })")
        .exec()
        .expect_err("unknown field")
        .to_string();
    assert!(err.contains("animate"), "{err}");
}

#[test]
fn on_event_takes_only_bus_event_names() {
    // `ttymap.on_event(name, fn)` takes bus event names only; per-frame
    // work goes through `ttymap.on_tick`.
    let Vm {
        lua,
        bus,
        ticks,
        handles: _handles,
        ..
    } = Vm::install(mlua::Lua::new(), None);
    lua.load(
        r#"
        ttymap.on_event("notify", function() end)
        ttymap.on_event("notify", function() end)
        ttymap.on_tick(function() end)
        "#,
    )
    .exec()
    .expect("exec");
    assert_eq!(bus.count("notify"), 2);
    assert_eq!(ticks.len(), 1);
    for name in ["tick", "map_jumped", ""] {
        let err = lua
            .load(format!("ttymap.on_event({name:?}, function() end)"))
            .exec()
            .expect_err(name)
            .to_string();
        assert!(err.contains("unknown event"), "{name}: {err}");
    }
    assert_eq!(ticks.len(), 1, "on_event(\"tick\") subscribes nothing");
}

#[test]
fn on_event_returns_handle_whose_remove_drops_subscriber() {
    // The handle returned to Lua exposes a single `:remove()`
    // method; calling it must remove that exact subscriber from
    // the bus. Idempotent: a second call is a no-op.
    let Vm {
        lua,
        bus,
        handles: _handles,
        ..
    } = Vm::install(mlua::Lua::new(), None);
    lua.load(
        r#"
        handle = ttymap.on_event("notify", function() end)
        "#,
    )
    .exec()
    .expect("subscribe");
    assert_eq!(bus.count("notify"), 1);
    lua.load(r#"handle:remove(); handle:remove()"#)
        .exec()
        .expect("remove");
    assert_eq!(
        bus.count("notify"),
        0,
        "handle:remove() must drop the subscriber",
    );
}

#[test]
fn register_palette_command_and_keybind_land_in_registry() {
    use ttymap_shared::key::{KeyCode, KeyModifiers};
    // `register_palette_command` / `register_keybind` push directly
    // into the live `LuaRegistry`: visible the moment the chunk
    // returns.
    let vm = Vm::new();
    vm.exec(
        r#"
        ttymap.register_palette_command({ label = "Toggle x", invoke = function() end })
        ttymap.register_palette_command({ id = "y", label = "Toggle y", key = "y", invoke = function() end })
        ttymap.register_keybind({ id = "x", key = { "C-x", "Left" }, invoke = function() end })
        "#,
    );
    let r = vm.registry.borrow();
    let palette: Vec<String> = r
        .palette_entries()
        .into_iter()
        .map(|(_, e)| format!("{}|{}", e.label, e.hint))
        .collect();
    assert_eq!(palette, ["Toggle x|", "Toggle y|y"]);
    assert_eq!(r.key_count(), 2);
    assert!(
        r.find_key(KeyCode::Char('x'), KeyModifiers::CONTROL)
            .is_some()
    );
    assert!(r.find_key(KeyCode::Left, KeyModifiers::NONE).is_some());
    assert!(r.find_key(KeyCode::Char('C'), KeyModifiers::NONE).is_none());
    assert!(r.find_key(KeyCode::Char('y'), KeyModifiers::NONE).is_some());
}

#[test]
fn bad_key_registrations_are_errors() {
    let vm = Vm::new();
    vm.exec(r#"ttymap.register_keybind({ id = "taken", key = "t", invoke = function() end })"#);
    let cases = [
        (
            r#"{ id = "a", key = "Ctrl-x" }"#,
            "can't parse key \"Ctrl-x\"",
        ),
        (r#"{ id = "a", key = "xy" }"#, "can't parse key \"xy\""),
        (r#"{ id = "a", key = {} }"#, "spec.key is empty"),
        (r#"{ id = "a" }"#, "spec.key is required"),
        (r#"{ key = "a" }"#, "spec.id is required"),
        (r#"{ id = "zoom_in", key = "a" }"#, "is a built-in action"),
        (r#"{ id = "taken", key = "a" }"#, "is already registered"),
    ];
    for (spec, want) in cases {
        let err = vm
            .lua
            .load(format!(
                "local s = {spec}; s.invoke = function() end; ttymap.register_keybind(s)"
            ))
            .exec()
            .expect_err(spec)
            .to_string();
        assert!(err.contains(want), "{spec}: {err}");
    }
    let err = vm
        .lua
        .load(
            r#"ttymap.register_palette_command({ label = "p", key = "p", invoke = function() end })"#,
        )
        .exec()
        .expect_err("key without id")
        .to_string();
    assert!(err.contains("spec.key needs spec.id"), "{err}");
    assert_eq!(vm.registry.borrow().key_count(), 1);
}

#[test]
fn keys_live_and_die_with_their_registration() {
    use ttymap_shared::key::{KeyCode, KeyModifiers};
    let none = KeyModifiers::NONE;
    let lua = crate::new_lua();
    let overrides = crate::init_lua::install_ttymap_global(&lua, &ttymap_config::Config::default())
        .expect("opt");
    let vm = Vm::install(lua, None);
    vm.registry.borrow_mut().set_overrides(overrides);
    vm.exec(
        r#"
        local h = ttymap.register_keybind({ id = "k", key = "k", invoke = function() end })
        h:remove()
        ttymap.register_keybind({ id = "k", key = "K", invoke = function() end })
        ttymap.register_palette_command({ id = "unbound", label = "Unbound", invoke = function() end })
        "#,
    );
    let registry = &vm.registry;
    assert!(
        registry
            .borrow()
            .find_key(KeyCode::Char('k'), none)
            .is_none()
    );
    assert!(
        registry
            .borrow()
            .find_key(KeyCode::Char('K'), none)
            .is_some()
    );
    assert_eq!(registry.borrow().palette_entries()[0].1.hint, "");

    // Later, e.g. from a callback: takes effect on the next press.
    vm.exec(r#"ttymap.keymap.set("unbound", "u")"#);
    assert!(
        registry
            .borrow()
            .find_key(KeyCode::Char('u'), none)
            .is_some()
    );
    assert_eq!(registry.borrow().palette_entries()[0].1.hint, "u");

    let err = vm
        .lua
        .load(r#"ttymap.register_keybind("x", function() end)"#)
        .exec()
        .expect_err("old form")
        .to_string();
    assert!(
        err.contains("takes a spec { id, key, invoke }, not (key, fn)"),
        "{err}"
    );
}

#[test]
fn url_encode_round_trips_query_chars() {
    let (lua, _handles, _ops) = install_for_test();
    // Spaces become `+`, reserved chars become `%HH`, unicode is
    // percent-encoded byte by byte.
    let encoded: String = lua
        .load(r#"return ttymap.http.url_encode("São Paulo?")"#)
        .eval()
        .expect("eval");
    assert_eq!(encoded, "S%C3%A3o+Paulo%3F");
    let plain: String = lua
        .load(r#"return ttymap.http.url_encode("abc-_.~")"#)
        .eval()
        .expect("eval");
    assert_eq!(plain, "abc-_.~");
}

#[test]
fn parse_json_round_trips_primitives() {
    let (lua, _handles, _ops) = install_for_test();
    let n: i64 = lua
        .load(r#"return ttymap.json.parse("42")"#)
        .eval()
        .expect("eval");
    assert_eq!(n, 42);
    let s: String = lua
        .load(r#"return ttymap.json.parse('"hi"')"#)
        .eval()
        .expect("eval");
    assert_eq!(s, "hi");
    let b: bool = lua
        .load(r#"return ttymap.json.parse("true")"#)
        .eval()
        .expect("eval");
    assert!(b);
}

#[test]
fn parse_json_object_becomes_string_keyed_table() {
    let (lua, _handles, _ops) = install_for_test();
    let (name, age): (String, i64) = lua
        .load(
            r#"
            local t = ttymap.json.parse('{"name": "alice", "age": 30}')
            return t.name, t.age
            "#,
        )
        .eval()
        .expect("eval");
    assert_eq!(name, "alice");
    assert_eq!(age, 30);
}

#[test]
fn parse_json_array_is_one_indexed_in_lua() {
    let (lua, _handles, _ops) = install_for_test();
    // Lua arrays are 1-indexed; t[1] is the first element.
    let (first, third, len): (i64, i64, i64) = lua
        .load(
            r#"
            local t = ttymap.json.parse("[10, 20, 30]")
            return t[1], t[3], #t
            "#,
        )
        .eval()
        .expect("eval");
    assert_eq!(first, 10);
    assert_eq!(third, 30);
    assert_eq!(len, 3);
}

#[test]
fn parse_json_invalid_returns_nil() {
    let (lua, _handles, _ops) = install_for_test();
    let v: mlua::Value = lua
        .load(r#"return ttymap.json.parse("not json !")"#)
        .eval()
        .expect("eval");
    assert!(matches!(v, mlua::Value::Nil), "got {:?}", v);
}

#[test]
fn parse_json_null_is_nil() {
    let (lua, _handles, _ops) = install_for_test();
    let v: mlua::Value = lua
        .load(r#"return ttymap.json.parse("null")"#)
        .eval()
        .expect("eval");
    assert!(matches!(v, mlua::Value::Nil), "got {:?}", v);
}

#[test]
fn notify_lua_api_enqueues_publish_op_with_typed_level() {
    // `ttymap.notify(msg, opts)` enqueues `Op::Publish(Event::Notify
    // {...})` onto the shared `OpsBuffer`. `App::apply_ops` later
    // hands it to `EventBus::publish`. Default level is `info`;
    // explicit `level = "warn" / "error"` parses through.
    let (lua, _handles, ops) = install_for_test();

    lua.load(
        r#"
        ttymap.notify("ok")
        ttymap.notify("watch out", { level = "warn" })
        ttymap.notify("boom", { level = "error" })
        "#,
    )
    .exec()
    .expect("notify lua exec");

    let drained: Vec<Op> = std::mem::take(&mut *ops.borrow_mut());
    let notifies: Vec<(String, Level)> = drained
        .into_iter()
        .filter_map(|op| match op {
            Op::Publish(Event::Notify { message, level }) => Some((message, level)),
            _ => None,
        })
        .collect();
    assert_eq!(notifies.len(), 3, "three notify calls -> three publishes");
    assert_eq!(notifies[0], ("ok".to_string(), Level::Info));
    assert_eq!(notifies[1], ("watch out".to_string(), Level::Warn));
    assert_eq!(notifies[2], ("boom".to_string(), Level::Error));
}

#[test]
fn log_namespace_methods_round_trip() {
    // `ttymap.log.info/warn/error` are thin wrappers — no return
    // value, no error path. The unit test confirms the bindings
    // exist and accept a string. Anything observable downstream
    // (target = "lua[<plugin>]") is exercised by integration; here
    // we just want a panic-free round trip.
    let (lua, _handles, _ops) = install_for_test();
    lua.load(
        r#"
        ttymap.log.info("info-ok")
        ttymap.log.warn("warn-ok")
        ttymap.log.error("error-ok")
        "#,
    )
    .exec()
    .expect("log methods must round-trip");
}

#[test]
fn sgp4_namespace_propagates_iss_through_lua() {
    // End-to-end: a Lua script calls parse_tle + propagate and
    // gets a position table back. Catches bridge wiring bugs
    // (userdata borrow, namespace install, table return shape)
    // that the standalone sgp4 module tests miss.
    let (lua, _handles, _ops) = install_for_test();
    let pos: mlua::Table = lua
        .load(
            r#"
            local tle = ttymap.sgp4.parse_tle(
                "ISS (ZARYA)\n" ..
                "1 25544U 98067A   08264.51782528 -.00002182  00000-0 -11606-4 0  2927\n" ..
                "2 25544  51.6416 247.4627 0006703 130.5360 325.0288 15.72125391563537"
            )
            return ttymap.sgp4.propagate(tle, 1220568000)
            "#,
        )
        .eval()
        .expect("propagate from Lua");
    let lon: f64 = pos.get("lon").expect("lon");
    let lat: f64 = pos.get("lat").expect("lat");
    let alt: f64 = pos.get("alt").expect("alt");
    let speed: f64 = pos.get("speed").expect("speed");
    assert!((-180.0..=180.0).contains(&lon));
    assert!((-90.0..=90.0).contains(&lat));
    assert!(
        (300_000.0..500_000.0).contains(&alt),
        "altitude {alt} m not LEO-ish",
    );
    assert!(
        (7000.0..8000.0).contains(&speed),
        "speed {speed} m/s not ISS-ish"
    );
}

#[test]
fn api_card_open_pushes_component_and_returns_handle() {
    // `ttymap.window.open(spec)` must do two things on the same
    // call: enqueue an `Op::Push` onto the shared `OpsBuffer` so
    // the App can push the component onto the compositor stack,
    // and hand back an `OpsCloseHandle` whose `:close()` enqueues
    // `Op::Close` keyed by the same id. Both behaviours are
    // independent of any `App` plumbing — this is the unit-level
    // proof that the primitive itself is wired right.
    let (lua, _handles, ops) = install_for_test();
    lua.load(
        r#"
        local h = ttymap.window.open({
            name = "demo",
            render = function() return { "hello" } end,
        })
        ttymap_test_handle = h
        "#,
    )
    .exec()
    .expect("exec");
    // Exactly one Op::Push must be enqueued — `window.open` pushes
    // per call, no implicit dedup.
    let drained: Vec<ttymap_tui::compositor::op::Op> = std::mem::take(&mut *ops.borrow_mut());
    assert_eq!(drained.len(), 1, "one window.open -> one Op");
    let push_id = match &drained[0] {
        ttymap_tui::compositor::op::Op::Push { id, .. } => *id,
        other => panic!("expected Op::Push, got {:?}", other),
    };
    // Close the handle from Lua — must enqueue Op::Close keyed by
    // the same id reserved at the call site.
    lua.load("ttymap_test_handle:close()")
        .exec()
        .expect("close");
    let drained: Vec<ttymap_tui::compositor::op::Op> = std::mem::take(&mut *ops.borrow_mut());
    assert_eq!(drained.len(), 1, "one close() -> one Op");
    match &drained[0] {
        ttymap_tui::compositor::op::Op::Close(id) => assert_eq!(*id, push_id),
        other => panic!("expected Op::Close, got {:?}", other),
    }
}

#[test]
fn api_palette_open_pushes_component_and_returns_handle() {
    // Mirror of `api_card_open_pushes_component_and_returns_handle`:
    // `ttymap.palette.open(spec)` must enqueue an `Op::Push`
    // for the wrapped `PaletteComponent` and hand back a
    // `OpsCloseHandle` whose `:close()` enqueues `Op::Close` keyed
    // by the same id — no `App` plumbing required.
    let (lua, _handles, ops) = install_for_test();
    lua.load(
        r#"
        local h = ttymap.palette.open({
            prompt = "/",
            filter = function(_) end,
            items = function() return {} end,
            execute = function(_) return { close = true } end,
            is_loading = function() return false end,
        })
        ttymap_test_palette = h
        "#,
    )
    .exec()
    .expect("exec");
    let drained: Vec<ttymap_tui::compositor::op::Op> = std::mem::take(&mut *ops.borrow_mut());
    assert_eq!(drained.len(), 1, "one palette.open -> one Op");
    let push_id = match &drained[0] {
        ttymap_tui::compositor::op::Op::Push { id, .. } => *id,
        other => panic!("expected Op::Push, got {:?}", other),
    };
    // `:close()` is idempotent: each call enqueues an Op::Close —
    // close_by_id treats the second one as a no-op once the
    // component is already off the stack.
    lua.load("ttymap_test_palette:close(); ttymap_test_palette:close()")
        .exec()
        .expect("close");
    let drained: Vec<ttymap_tui::compositor::op::Op> = std::mem::take(&mut *ops.borrow_mut());
    assert_eq!(drained.len(), 2, "two close() -> two Op::Close");
    for op in drained {
        match op {
            ttymap_tui::compositor::op::Op::Close(id) => assert_eq!(id, push_id),
            other => panic!("expected Op::Close, got {:?}", other),
        }
    }
}

#[test]
fn api_frame_tick_stats_lists_on_tick_subscribers() {
    let (lua, _handles, _ops) = install_for_test();
    lua.load(
        r#"
        ttymap.on_tick(function() end)
        local s = ttymap.frame.tick_stats()
        stats_budget = s.budget_ms
        stats_count = #s.subscribers
        stats_label = s.subscribers[1].label
        stats_calls = s.subscribers[1].calls
        stats_total_calls = s.total.calls
        "#,
    )
    .set_name("@/x/lua/plugin/demo.lua")
    .exec()
    .expect("exec");
    let g = lua.globals();
    assert_eq!(g.get::<f64>("stats_budget").unwrap(), 16.0);
    assert_eq!(g.get::<i64>("stats_count").unwrap(), 1);
    assert_eq!(g.get::<String>("stats_label").unwrap(), "plugin/demo.lua:2");
    assert_eq!(g.get::<i64>("stats_calls").unwrap(), 0);
    assert_eq!(g.get::<i64>("stats_total_calls").unwrap(), 0);
}

#[test]
fn api_frame_now_is_the_clock_the_loop_gives() {
    let (lua, _handles, ticks, _bus, _registry, _ops) = install_with_ticks();
    let now = || -> f64 { lua.load("return ttymap.now()").eval().expect("now") };
    let t0 = std::time::Instant::now() + std::time::Duration::from_secs(1);
    ticks.set_now(t0);
    let a = now();
    std::thread::sleep(std::time::Duration::from_millis(20));
    assert_eq!(now(), a, "the clock moves only when the loop moves it");
    ticks.set_now(t0 + std::time::Duration::from_millis(1500));
    let b = now();
    assert!(a >= 0.0);
    assert!((b - a - 1.5).abs() < 1e-9, "{a} -> {b}");
}

fn object_ops(handles: &LuaHostHandles) -> Vec<ttymap_engine::map::render::objects::ObjectOp> {
    let theme = ttymap_tui::theme::UiTheme::from_palette(&ttymap_engine::theme::DARK);
    handles.objects.borrow_mut().take_ops(&theme)
}

#[test]
fn add_model_set_and_remove_reach_the_objects() {
    use ttymap_engine::map::render::objects::{Object, ObjectOp};

    let (lua, handles, _ops) = install_for_test();
    lua.load(
        r#"plane = ttymap.map.add_model{
            lon = 138.7, lat = 35.4, alt = 4000, sea = true, heading = 90,
            scale = 2, color = 9,
            segments = { { 0, -20, 2, 0, 19, 2 }, { -17, -7, 2, 17, -7, 2 } },
        }"#,
    )
    .exec()
    .expect("add_model");
    let ops = object_ops(&handles);
    let [
        ObjectOp::Put {
            id,
            object: Object::Model(model),
        },
    ] = &ops[..]
    else {
        panic!("{ops:?}");
    };
    assert_eq!(model.pose.at.lon, 138.7);
    assert_eq!(model.pose.alt, 4000.0);
    assert!(model.pose.sea);
    assert_eq!(model.pose.heading, 90.0);
    assert_eq!(model.scale, 2.0);
    assert_eq!(model.color, Indexed(9));
    assert_eq!(model.segments[1], [-17.0, -7.0, 2.0, 17.0, -7.0, 2.0]);
    assert!(model.faces.is_empty());

    lua.load("plane:set{ lon = 138.8, roll = -20 }")
        .exec()
        .expect("set");
    let ops = object_ops(&handles);
    let [ObjectOp::Move { id: posed, pose }] = &ops[..] else {
        panic!("{ops:?}");
    };
    assert_eq!(posed, id);
    assert_eq!(pose.at.lon, 138.8);
    assert_eq!(pose.at.lat, 35.4, "omitted fields keep their value");
    assert_eq!(pose.roll, -20.0);
    assert_eq!(pose.alt, 4000.0);

    lua.load("plane:remove(); plane:remove(); plane:set{ lon = 0 }")
        .exec()
        .expect("remove twice, then set");
    assert_eq!(object_ops(&handles), [ObjectOp::Remove { id: *id }]);
}

#[test]
fn add_model_and_add_marks_take_a_hex_color() {
    use ttymap_engine::map::render::objects::{Object, ObjectOp};

    let (lua, handles, _ops) = install_for_test();
    lua.load(
        r##"ttymap.opt = { render = { truecolor = true } }
        ttymap.map.add_model{ lon = 0, lat = 0, segments = {}, color = "#ff8800" }
        ttymap.opt.render.truecolor = false
        ttymap.map.add_marks{ { lon = 0, lat = 0, glyph = "x", color = "#f80" } }"##,
    )
    .exec()
    .expect("hex colors");
    let ops = object_ops(&handles);
    let orange = ttymap_engine::theme::Color::Rgb([0xff, 0x88, 0]);
    let [
        ObjectOp::Put {
            object: Object::Model(model),
            ..
        },
        ObjectOp::Put {
            object: Object::Marks(marks),
            ..
        },
    ] = &ops[..]
    else {
        panic!("{ops:?}");
    };
    assert_eq!(model.color, orange);
    assert_eq!(marks[0].color, Indexed(orange.indexed()), "in 256 colors");
}

#[test]
fn add_model_takes_faces() {
    use ttymap_engine::map::render::objects::{Object, ObjectOp};

    let (lua, handles, _ops) = install_for_test();
    lua.load(
        r#"ttymap.map.add_model{
            lon = 138.7, lat = 35.4, segments = {},
            faces = { { 0, 0, 0, 1, 0, 0, 1, 1, 0, 0, 1, 0 }, { 0, 0, 0, 0, 0, 1, 1, 0, 0 } },
        }"#,
    )
    .exec()
    .expect("add_model");
    let ops = object_ops(&handles);
    let [
        ObjectOp::Put {
            object: Object::Model(model),
            ..
        },
    ] = &ops[..]
    else {
        panic!("{ops:?}");
    };
    assert_eq!(model.faces.len(), 2);
    assert_eq!(model.faces[0][2], [1.0, 1.0, 0.0]);
    assert_eq!(model.faces[1].len(), 3);
    assert!(model.face_colors.is_empty());
}

#[test]
fn add_model_takes_a_shadow() {
    use ttymap_engine::map::render::objects::{Object, ObjectOp};

    let (lua, handles, _ops) = install_for_test();
    lua.load(
        r#"ttymap.map.add_model{ lon = 0, lat = 0, segments = {}, shadow = true }
        ttymap.map.add_model{ lon = 0, lat = 0, segments = {} }"#,
    )
    .exec()
    .expect("add_model");
    let shadows: Vec<bool> = object_ops(&handles)
        .iter()
        .map(|op| match op {
            ObjectOp::Put {
                object: Object::Model(model),
                ..
            } => model.shadow,
            _ => panic!("{op:?}"),
        })
        .collect();
    assert_eq!(shadows, [true, false]);
}

#[test]
fn add_model_takes_a_color_for_each_face() {
    use ttymap_engine::map::render::objects::{Object, ObjectOp};

    let (lua, handles, _ops) = install_for_test();
    let face = "{ 0, 0, 0, 1, 0, 0, 1, 1, 0 }";
    lua.load(format!(
        r#"ttymap.map.add_model{{
            lon = 138.7, lat = 35.4, segments = {{}}, color = 9,
            faces = {{ {face}, {face}, {face}, {face} }},
            face_colors = {{ 15, [3] = "accent_alt" }},
        }}"#
    ))
    .exec()
    .expect("add_model");
    let dark = ttymap_tui::theme::UiTheme::from_palette(&ttymap_engine::theme::DARK);
    let bright = ttymap_tui::theme::UiTheme::from_palette(&ttymap_engine::theme::BRIGHT);
    let colors = |theme| {
        handles.objects.borrow_mut().resend();
        let ops = handles.objects.borrow_mut().take_ops(theme);
        let [
            ObjectOp::Put {
                object: Object::Model(model),
                ..
            },
        ] = &ops[..]
        else {
            panic!("{ops:?}");
        };
        model.face_colors.to_vec()
    };
    let named = |theme: &ttymap_tui::theme::UiTheme| theme.named_color("accent_alt").unwrap();
    assert_eq!(
        colors(&dark),
        [Indexed(15), Indexed(9), named(&dark)],
        "the model's color where none is given, up to the last given"
    );
    assert_ne!(named(&dark), named(&bright));
    assert_eq!(colors(&bright)[2], named(&bright), "names follow the theme");
}

#[test]
fn add_model_and_set_reject_bad_fields() {
    let (lua, handles, _ops) = install_for_test();
    for (code, expected) in [
        (
            "ttymap.map.add_model{ lon = 0, segments = {} }",
            "lon and lat are required",
        ),
        (
            "ttymap.map.add_model{ lon = 0, lat = 0 }",
            "segments are required",
        ),
        (
            "ttymap.map.add_model{ lon = 0, lat = 0, segments = { { 1, 2, 3 } } }",
            "segment 1 value 4 must be a number",
        ),
        (
            "ttymap.map.add_model{ lon = 0, lat = 0, segments = {}, size = 3 }",
            "unknown field \"size\"",
        ),
        (
            "ttymap.map.add_model{ lon = 0, lat = 0, segments = {}, color = '#ff88' }",
            "unknown color \"#ff88\"",
        ),
        (
            "ttymap.map.add_model{ lon = 0, lat = 0, segments = {}, faces = 3 }",
            "faces must be a list",
        ),
        (
            "ttymap.map.add_model{ lon = 0, lat = 0, segments = {}, faces = { { 0, 0, 0, 1, 0, 0 } } }",
            "face 1 needs three corners or more",
        ),
        (
            "ttymap.map.add_model{ lon = 0, lat = 0, segments = {}, faces = { { 0, 0, 0, 1, 0, 0, 1, 1, 'x' } } }",
            "face 1 value 9 must be a number",
        ),
        (
            "ttymap.map.add_model{ lon = 0, lat = 0, segments = {}, face_colors = 3 }",
            "face_colors must be a list of colors",
        ),
        (
            "ttymap.map.add_model{ lon = 0, lat = 0, segments = {}, face_colors = { top = 3 } }",
            "face_colors must be a list of colors",
        ),
        (
            "ttymap.map.add_model{ lon = 0, lat = 0, segments = {}, faces = { { 0, 0, 0, 1, 0, 0, 1, 1, 0 } }, face_colors = { 3, 4 } }",
            "face_colors names face 2 of 1",
        ),
        (
            "ttymap.map.add_model{ lon = 0, lat = 0, segments = {}, faces = { { 0, 0, 0, 1, 0, 0, 1, 1, 0 } }, face_colors = { 'nocolor' } }",
            "unknown color \"nocolor\"",
        ),
        (
            "ttymap.map.add_model{ lon = 0, lat = 0, segments = {}, shadow = 1 }",
            "shadow must be a boolean",
        ),
        (
            "ttymap.map.add_model{ lon = 0, lat = 0, segments = {}, scale = 0 }",
            "scale must be positive",
        ),
        (
            "ttymap.map.add_model{ lon = 0, lat = 0/0, segments = {} }",
            "lat must be finite",
        ),
        (
            "ttymap.map.add_model{ lon = 0, lat = 0, segments = {} }:set{ zoom = 3 }",
            "unknown field \"zoom\"",
        ),
        (
            "ttymap.map.add_model{ lon = 0, lat = 0, segments = {} }:set{ sea = 1 }",
            "sea must be a boolean",
        ),
    ] {
        let err = lua.load(code).exec().expect_err(code).to_string();
        assert!(err.contains(expected), "{code}: {err}");
    }
    let kept = object_ops(&handles).len();
    assert_eq!(kept, 2, "only the two models that were made are kept");
}

#[test]
fn add_marks_set_and_remove_reach_the_objects() {
    use ttymap_engine::map::render::objects::{Object, ObjectOp};

    let (lua, handles, _ops) = install_for_test();
    lua.load(
        r#"planes = ttymap.map.add_marks{
            { lon = 8.6, lat = 50.0, glyph = "↗x", color = 9, alt = 3000, sea = true },
            { lon = 9.0, lat = 51.0, label = "LH400", color = "water" },
            { lon = 10, lat = 52, glyph = "◇", label = "ground" },
        }"#,
    )
    .exec()
    .expect("add_marks");
    let ops = object_ops(&handles);
    let [
        ObjectOp::Put {
            id,
            object: Object::Marks(marks),
        },
    ] = &ops[..]
    else {
        panic!("{ops:?}");
    };
    let got: Vec<_> = marks
        .iter()
        .map(|m| (m.at.lon, m.alt, m.sea, m.text.as_str(), m.color, m.skip))
        .collect();
    let dark = ttymap_tui::theme::UiTheme::from_palette(&ttymap_engine::theme::DARK);
    let accent = dark.named_color("accent").unwrap();
    assert_eq!(
        got,
        [
            (8.6, 3000.0, true, "↗", Indexed(9), 0),
            (
                9.0,
                0.0,
                false,
                "LH400",
                ttymap_engine::theme::DARK.water,
                1
            ),
            (10.0, 0.0, false, "◇", accent, 0),
            (10.0, 0.0, false, "ground", accent, 1),
        ],
        "a glyph keeps its first character; a label sits beside its point"
    );
    assert!(object_ops(&handles).is_empty(), "nothing changed since");

    lua.load(r#"planes:set{ { lon = 1, lat = 2, glyph = "x" } }"#)
        .exec()
        .expect("set");
    let ops = object_ops(&handles);
    let [
        ObjectOp::Put {
            id: replaced,
            object: Object::Marks(marks),
        },
    ] = &ops[..]
    else {
        panic!("{ops:?}");
    };
    assert_eq!(replaced, id);
    assert_eq!(marks.len(), 1);
    assert_eq!(marks[0].at.lon, 1.0);

    lua.load(r#"planes:remove(); planes:remove(); planes:set{}"#)
        .exec()
        .expect("remove twice, then set");
    assert_eq!(object_ops(&handles), [ObjectOp::Remove { id: *id }]);
}

#[test]
fn add_marks_and_set_reject_bad_marks() {
    let (lua, handles, _ops) = install_for_test();
    for (code, expected) in [
        (
            "ttymap.map.add_marks{ { lat = 0, glyph = 'x' } }",
            "mark 1 needs lon and lat",
        ),
        (
            "ttymap.map.add_marks{ { lon = 0, lat = 0, glyph = 'x' }, { lon = 0, lat = 0 } }",
            "mark 2 needs a glyph or a label",
        ),
        ("ttymap.map.add_marks{ 3 }", "mark 1 is not a table"),
        (
            "ttymap.map.add_marks{ { lon = 0, lat = 0, glyph = 'x', size = 3 } }",
            "unknown field \"size\" in mark 1",
        ),
        (
            "ttymap.map.add_marks{ { lon = 0, lat = 0/0, glyph = 'x' } }",
            "mark 1 lat must be finite",
        ),
        (
            "ttymap.map.add_marks{ { lon = 0, lat = 0, glyph = 3 } }",
            "mark 1 glyph must be a string",
        ),
        (
            "ttymap.map.add_marks{ { lon = 0, lat = 0, glyph = 'x', color = {} } }",
            "color must be a name or an xterm-256 index",
        ),
        (
            "ttymap.map.add_marks{ { lon = 0, lat = 0, glyph = 'x', sea = 1 } }",
            "mark 1 sea must be a boolean, got integer",
        ),
        (
            "ttymap.map.add_marks{}:set{ { lon = 0, lat = 0 } }",
            "set: mark 1 needs a glyph or a label",
        ),
    ] {
        let err = lua.load(code).exec().expect_err(code).to_string();
        assert!(err.contains(expected), "{code}: {err}");
    }
    let kept = object_ops(&handles).len();
    assert_eq!(kept, 1, "only the empty set that was made is kept");
}

#[test]
fn kept_marks_draw_on_the_flat_map_only() {
    use ratatui::layout::Rect;
    use ttymap_engine::geo::LonLat;
    use ttymap_engine::map::render::frame::MapFrame;
    use ttymap_engine::map::render::overlay::Overlays;

    let (lua, handles, _ops) = install_for_test();
    lua.load(
        r#"ttymap.map.add_marks{
            { lon = 0, lat = 0, glyph = "A", label = "bc", color = 9 },
            { lon = 179, lat = 0, glyph = "Z" },
        }"#,
    )
    .exec()
    .expect("add_marks");
    let theme = ttymap_tui::theme::UiTheme::from_palette(&ttymap_engine::theme::DARK);
    let area = Rect::new(0, 0, 20, 10);
    let draw = |view3d: Option<View3d>| {
        let frame = MapFrame {
            center: LonLat { lon: 0.0, lat: 0.0 },
            zoom: 3.0,
            view3d,
            ..MapFrame::new(Vec::new(), 20, 10)
        };
        let mut buf = crate::test_support::Canvas::new(area);
        let mut sink = Overlays::default();
        let mut map = crate::MapApi::new(&mut buf.grid, area, &frame, &theme, None, &mut sink);
        handles.objects.borrow_mut().draw_flat(&mut map);
        assert!(sink.is_empty(), "kept marks never go in the sink");
        buf.show();
        buf
    };
    let buf = draw(None);
    let row: String = (0..20).map(|x| buf[(x, 5)].symbol()).collect();
    assert_eq!(row.trim(), "Abc");
    assert_eq!(buf[(10, 5)].symbol(), "A");
    assert_eq!(buf[(11, 5)].fg, ratatui::style::Color::Indexed(9));

    let buf = draw(Some(View3d {
        heading: 0.0,
        pitch: 40.0,
        alt: None,
        ..View3d::default()
    }));
    assert!(
        (0..20).all(|x| (0..10).all(|y| buf[(x, y)].symbol() == " ")),
        "over a 3D frame the engine draws them"
    );
}

/// Install with the tick registry at hand, to dispatch frames.
fn install_with_ticks() -> (
    mlua::Lua,
    LuaHostHandles,
    std::rc::Rc<crate::tick::TickRegistry>,
    std::rc::Rc<ttymap_shared::event::EventBus>,
    crate::registrar::LuaRegistryHandle,
    ttymap_tui::compositor::op::OpsBuffer,
) {
    let vm = Vm::install(mlua::Lua::new(), None);
    (vm.lua, vm.handles, vm.ticks, vm.bus, vm.registry, vm.ops)
}

fn dispatch_frames(ticks: &crate::tick::TickRegistry, n: usize) {
    use ttymap_engine::map::render::overlay::Overlays;
    let (mut buf, area, frame, theme) = crate::test_support::fixture(40, 10);
    for _ in 0..n {
        let mut sink = Overlays::default();
        let mut api = crate::MapApi::new(&mut buf.grid, area, &frame, &theme, None, &mut sink);
        ticks.dispatch(&mut api);
    }
}

fn plugin_named<'a>(
    report: &'a [crate::plugin_stats::PluginReport],
    name: &str,
) -> &'a crate::plugin_stats::PluginReport {
    report
        .iter()
        .find(|r| r.name == name)
        .unwrap_or_else(|| panic!("no plugin {name} in {report:?}"))
}

#[test]
fn plugin_stats_charge_a_busy_plugin_and_not_an_idle_one() {
    use crate::plugin_stats::Part;

    let (lua, _handles, ticks, bus, registry, _ops) = install_with_ticks();
    let start = std::time::Instant::now();
    let wall = lua
        .create_function(move |_, ()| Ok(start.elapsed().as_secs_f64()))
        .unwrap();
    lua.globals().set("wall", wall).unwrap();
    lua.load(
        r#"
        local function spin(s) local t = wall() while wall() - t < s do end end
        ttymap.on_tick(function(map)
            spin(0.002)
            map:polyline({ { 0, 0 }, { 1, 1 } })
            map:point(0, 0, "x")
        end)
        ttymap.on_event("notify", function() spin(0.001) end)
        ttymap.register_palette_command({ label = "Busy", invoke = function() spin(0.001) end })
        "#,
    )
    .set_name("@/x/plugins/lua/plugin/busy/init.lua")
    .exec()
    .expect("busy");
    lua.load(
        r#"
        ttymap.register_palette_command({ label = "Idle", invoke = function() end })
        ttymap.ctl.handle("idle", { doc = "" }, function(_, reply) reply(true) end)
        "#,
    )
    .set_name("@runtime/lua/plugin/idle.lua")
    .exec()
    .expect("idle");

    dispatch_frames(&ticks, 4);
    bus.publish(ttymap_shared::event::Event::Notify {
        message: "hi".into(),
        level: ttymap_shared::event::Level::Info,
    });
    let entries = registry.borrow().palette_entries();
    let busy_entry = entries.iter().find(|(_, e)| e.label == "Busy").unwrap();
    let ctx = ttymap_tui::compositor::Context {
        theme_id: ttymap_tui::theme::ThemeId::Dark,
        cursor: None,
    };
    (busy_entry.1.spawn)(&ctx);
    ticks.plugins().end_frame();

    let report = ticks.plugins().report();
    let busy = plugin_named(&report, "busy");
    let idle = plugin_named(&report, "idle");
    assert_eq!(report[0].name, "busy", "the costliest first");
    assert!(busy.p95_ms >= 2.0, "{busy:?}");
    assert!(
        busy.marks > 0.0 && busy.lines > 0.0 && busy.bytes > 0.0,
        "{busy:?}"
    );
    let parts: Vec<(Part, u64)> = busy.parts.iter().map(|&(p, _, n)| (p, n)).collect();
    assert_eq!(
        parts,
        vec![(Part::Tick, 4), (Part::Key, 1), (Part::Event, 1)]
    );
    assert_eq!(
        (idle.mean_ms, idle.max_ms, idle.marks, idle.bytes),
        (0.0, 0.0, 0.0, 0.0)
    );
    assert!(idle.parts.is_empty(), "{idle:?}");
}

#[test]
fn plugin_stats_charge_windows_ctl_handlers_and_models_to_their_plugin() {
    use crate::plugin_stats::Part;

    let (lua, handles, ticks, _bus, _registry, ops) = install_with_ticks();
    lua.load(
        r#"
        ttymap.window.open({ name = "w", render = function() return { "row" } end })
        ttymap.ctl.handle("ping", { doc = "" }, function(_, reply)
            ttymap.map.add_model({ segments = { { 0, 0, 0, 1, 1, 1 } }, lon = 0, lat = 0 })
            reply(true)
        end)
        ttymap.map.fly({ lon = 1 }, { on_done = function() end })
        "#,
    )
    .set_name("@lua/plugin/mine.lua")
    .exec()
    .expect("mine");
    let mut component = None;
    let mut fly = None;
    for op in ops.borrow_mut().drain(..) {
        match op {
            Op::Push { component: c, .. } => component = Some(c),
            Op::Command(UserCommand::Map(MapAction::Fly { id, .. })) => fly = Some(id),
            _ => {}
        }
    }
    component.expect("window pushed").measure(30, 20);
    let fly = fly.expect("flight");
    handles
        .drivers
        .ended(&[(fly, ttymap_engine::map::Ended::Done)]);
    let (tx, rx) = std::sync::mpsc::channel();
    assert!(handles.ctl.call("ping", &serde_json::json!({}), tx).is_ok());
    assert_eq!(rx.try_recv().unwrap(), Ok(serde_json::json!(true)));
    ticks.plugins().end_frame();

    let report = ticks.plugins().report();
    let mine = plugin_named(&report, "mine");
    let parts: Vec<(Part, u64)> = mine.parts.iter().map(|&(p, _, n)| (p, n)).collect();
    assert_eq!(
        parts,
        vec![(Part::Window, 1), (Part::Ctl, 1), (Part::Camera, 1)]
    );
    assert_eq!(mine.models, 1.0);
    assert!(mine.bytes > 24.0, "{mine:?}");
}

#[test]
fn tick_stats_lists_plugins() {
    let (lua, _handles, ticks, _bus, _registry, _ops) = install_with_ticks();
    lua.load("ttymap.on_tick(function(map) map:point(0, 0, 'x') end)")
        .set_name("@lua/plugin/dot.lua")
        .exec()
        .expect("dot");
    dispatch_frames(&ticks, 3);
    let (name, frames, marks, tick_calls): (String, i64, f64, i64) = lua
        .load(
            r#"
            assert(ttymap.frame.tick_stats().plugins == nil)
            local p = ttymap.frame.tick_stats({ plugins = true }).plugins[1]
            return p.name, p.frames, p.marks, p.parts.tick.calls
            "#,
        )
        .eval()
        .expect("tick_stats");
    assert_eq!((name.as_str(), frames, tick_calls), ("dot", 3, 3));
    assert!((marks - 2.0 / 3.0).abs() < 1e-9, "{marks}");
}

fn notifications(ops: &ttymap_tui::compositor::op::OpsBuffer) -> Vec<(String, Level)> {
    ops.borrow_mut()
        .drain(..)
        .filter_map(|op| match op {
            ttymap_tui::compositor::op::Op::Publish(ttymap_shared::event::Event::Notify {
                message,
                level,
            }) => Some((message, level)),
            _ => None,
        })
        .collect()
}

#[test]
fn a_failing_callback_is_notified_once_with_its_file_and_line() {
    let (lua, _handles, ticks, bus, registry, ops) = install_with_ticks();
    lua.load(
        r#"
        ttymap.on_tick(function(map)
            map:point(35.6, 139.7, "x")
        end)
        ttymap.on_event("notify", function() error("boom") end)
        ttymap.register_palette_command({ label = "Bad", invoke = function() local t = nil; return t.x end })
        "#,
    )
    .set_name("@plugin/bad.lua")
    .exec()
    .expect("load");
    dispatch_frames(&ticks, 3);
    for _ in 0..2 {
        bus.publish(ttymap_shared::event::Event::Notify {
            message: "hi".into(),
            level: Level::Info,
        });
    }
    let entries = registry.borrow().palette_entries();
    let ctx = ttymap_tui::compositor::Context {
        theme_id: ttymap_tui::theme::ThemeId::Dark,
        cursor: None,
    };
    for _ in 0..2 {
        (entries[0].1.spawn)(&ctx);
    }
    let shown = notifications(&ops);
    assert_eq!(
        shown,
        vec![
            (
                "plugin/bad.lua:3: point: lat must be within -90..90, got 139.7 (lon comes first)"
                    .to_string(),
                Level::Error
            ),
            ("plugin/bad.lua:5: boom".to_string(), Level::Error),
            (
                "plugin/bad.lua:6: attempt to index a nil value (local 't')".to_string(),
                Level::Error
            ),
        ]
    );
}

#[test]
fn unknown_fields_and_values_are_errors() {
    let (lua, _handles, _ticks, _bus, _registry, _ops) = install_with_ticks();
    for (code, expected) in [
        (
            r#"ttymap.register_palette_command({ label = "x", hint = "H", invoke = function() end })"#,
            r#"ttymap.register_palette_command: unknown field "hint" (label, invoke, id, key)"#,
        ),
        (
            r#"ttymap.register_keybind({ id = "x", key = "H", invoke = function() end, callback = 1 })"#,
            r#"ttymap.register_keybind: unknown field "callback" (id, key, invoke, on_release, label)"#,
        ),
        (
            r#"ttymap.notify("hi", { level = "warning" })"#,
            r#"ttymap.notify: level: unknown "warning" (expected "info", "warn", "error")"#,
        ),
        (
            r#"ttymap.notify("hi", { lvl = "warn" })"#,
            r#"ttymap.notify: unknown field "lvl" (level)"#,
        ),
        (
            r#"ttymap.map.fly({ lon = 1 }, { durations = 1 })"#,
            r#"fly: unknown field "durations" (duration, on_done, on_cancel)"#,
        ),
        (
            r#"ttymap.map.follow({ on_done = function() end })"#,
            r#"follow: unknown field "on_done" (on_cancel, on_mouse, release)"#,
        ),
        (
            r#"ttymap.map.set_camera({ lat = 200 })"#,
            "set_camera: lat must be within -90..90, got 200",
        ),
        (
            r#"ttymap.map.add_marks({ { lon = 0, lat = 139, glyph = "x" } })"#,
            "add_marks: mark 1: lat must be within -90..90, got 139",
        ),
        (
            r#"ttymap.map.set_layer_visible("roads", false)"#,
            r#"set_layer_visible: unknown "roads" (expected "park""#,
        ),
        (
            r#"ttymap.on_tick(function() end, { before = true })"#,
            r#"on_tick: unknown field "before" (before_map, animate)"#,
        ),
        (
            r#"ttymap.http.fetch("http://127.0.0.1:1/", { timeout = 5 })"#,
            r#"ttymap.http.fetch: unknown field "timeout" (method, headers, form, json)"#,
        ),
        (
            r#"ttymap.palette.open({ submit_mode = "debounce" })"#,
            r#"palette.open: submit_mode: unknown "debounce" (expected "on_each_key", "debounced", "on_enter")"#,
        ),
        (
            r#"ttymap.palette.open({ submit_mode = { kind = "debounced", wait = 1 } })"#,
            r#"palette.open: submit_mode: unknown field "wait" (kind, ms)"#,
        ),
        (
            r#"ttymap.window.open({ name = "x", title = "X" })"#,
            r#"window.open: unknown field "title""#,
        ),
        (
            r#"ttymap.ctl.handle("x", { doc = "", param = {} }, function() end)"#,
            r#"ctl.handle("x"): unknown field "param" (doc, params)"#,
        ),
    ] {
        let err = lua.load(code).exec().expect_err(code).to_string();
        assert!(err.contains(expected), "{code}: {err}");
    }
    lua.load(r#"ttymap.map.set_layer_visible("water", false)"#)
        .exec()
        .expect("a known layer");
}

#[test]
fn json_and_sgp4_parse_say_why_they_fail() {
    let (lua, _handles, _ops) = install_for_test();
    let (value, err): (mlua::Value, Option<String>) = lua
        .load(r#"return ttymap.json.parse("{")"#)
        .eval()
        .expect("parse");
    assert!(value.is_nil());
    assert!(err.expect("err").starts_with("json: EOF"));
    let (value, err): (mlua::Value, Option<String>) = lua
        .load(r#"return ttymap.sgp4.parse_tle("not a tle")"#)
        .eval()
        .expect("parse_tle");
    assert!(value.is_nil());
    assert_eq!(err.as_deref(), Some("sgp4: a TLE has 2 or 3 lines, got 1"));
    let (n, err): (usize, Option<String>) = lua
        .load(r#"local t, err = ttymap.sgp4.parse_tles("x\ny\nz"); return #t, err"#)
        .eval()
        .expect("parse_tles");
    assert_eq!(n, 0);
    assert!(err.expect("err").starts_with("sgp4: "));
}

#[test]
fn frame_labels_say_what_each_name_is_and_its_color() {
    use ratatui::layout::Rect;
    use ttymap_engine::geo::LonLat;
    use ttymap_engine::map::render::frame::{FrameLabel, MapFrame};
    use ttymap_engine::map::render::overlay::Overlays;
    use ttymap_engine::theme::Color;

    let (lua, _handles, ticks, _bus, _registry, _ops) = install_with_ticks();
    lua.load(
        r#"
        got = {}
        ttymap.on_tick(function(map)
            for _, l in ipairs(map:labels()) do got[#got + 1] = l.kind .. " " .. tostring(l.color) end
        end)
        "#,
    )
    .exec()
    .expect("tick");
    let label = |text: &str, kind: &str, color| FrameLabel {
        street: None,
        text: text.into(),
        col: 0,
        row: 0,
        ll: LonLat { lon: 0.0, lat: 0.0 },
        kind: kind.into(),
        color,
    };
    let area = Rect::new(0, 0, 40, 10);
    let mut buf = crate::test_support::Canvas::new(area);
    let mut frame = MapFrame::new(Vec::new(), 40, 10);
    frame.labels = vec![
        label("Tokyo", "city", Indexed(214)),
        label("Biwa", "lake", Color::Rgb([0x90, 0xda, 0xee])),
    ];
    let theme = ttymap_tui::theme::UiTheme::from_palette(&ttymap_engine::theme::DARK);
    let mut sink = Overlays::default();
    let mut api = crate::MapApi::new(&mut buf.grid, area, &frame, &theme, None, &mut sink);
    ticks.dispatch(&mut api);
    let got: Vec<String> = lua.load("got").eval().unwrap();
    assert_eq!(got, ["city 214", "lake #90daee"]);
}

/// Press `c` the way the App does: through the registry's key lookup
/// while `held` knows the key being pressed.
fn press_key(registry: &crate::registrar::LuaRegistryHandle, held: &crate::HeldKeys, c: char) {
    use ttymap_tui::compositor::ActivationIndex;
    let index = crate::LuaActivationIndex::new(registry.clone());
    let code = ttymap_shared::key::KeyCode::Char(c);
    let spawn = index
        .find_spawn(code, ttymap_shared::key::KeyModifiers::NONE)
        .expect("bound");
    let ctx = ttymap_tui::compositor::Context {
        theme_id: ttymap_tui::theme::ThemeId::Dark,
        cursor: None,
    };
    held.pressing(code, || spawn(&ctx));
}

const HOLD_KEYS: &str = r#"
log = {}
local function bind(c)
    return ttymap.register_keybind({
        id = "hold_" .. c, key = c,
        invoke = function() log[#log + 1] = c end,
        on_release = function() log[#log + 1] = c .. " up" end,
    })
end
k_handle, l_handle = bind("k"), bind("l")
"#;

fn log(lua: &mlua::Lua) -> String {
    lua.load("return table.concat(log, ',')").eval().unwrap()
}

#[test]
fn on_release_comes_once_per_release_once_releases_are_known() {
    let (lua, _handles, _ticks, _bus, registry, _ops) = install_with_ticks();
    let held = crate::HeldKeys::new(registry.clone());
    lua.load(HOLD_KEYS).exec().unwrap();
    let k = ttymap_shared::key::KeyCode::Char('k');

    assert!(
        !lua.load("return ttymap.keymap.releases()")
            .eval::<bool>()
            .unwrap()
    );
    press_key(&registry, &held, 'k');
    held.release(k);
    assert_eq!(log(&lua), "k", "no on_release before the terminal sent one");

    held.saw_release();
    assert!(
        lua.load("return ttymap.keymap.releases()")
            .eval::<bool>()
            .unwrap()
    );
    for _ in 0..3 {
        press_key(&registry, &held, 'k');
    }
    held.release(k);
    held.release(k);
    assert_eq!(log(&lua), "k,k,k,k,k up");
}

#[test]
fn a_key_let_go_leaves_the_other_held() {
    let (lua, _handles, _ticks, _bus, registry, _ops) = install_with_ticks();
    let held = crate::HeldKeys::new(registry.clone());
    held.saw_release();
    lua.load(HOLD_KEYS).exec().unwrap();
    press_key(&registry, &held, 'k');
    press_key(&registry, &held, 'l');
    held.release(ttymap_shared::key::KeyCode::Char('l'));
    assert_eq!(log(&lua), "k,l,l up");
    held.release(ttymap_shared::key::KeyCode::Char('k'));
    assert_eq!(log(&lua), "k,l,l up,k up");
}

#[test]
fn a_held_key_is_let_go_when_its_keybind_goes_or_focus_is_lost() {
    let (lua, _handles, _ticks, _bus, registry, _ops) = install_with_ticks();
    let held = crate::HeldKeys::new(registry.clone());
    held.saw_release();
    lua.load(HOLD_KEYS).exec().unwrap();
    press_key(&registry, &held, 'k');
    press_key(&registry, &held, 'l');
    lua.load("k_handle:remove()").exec().unwrap();
    held.release_removed();
    assert_eq!(log(&lua), "k,l,k up");
    held.release_all();
    held.release_all();
    held.release(ttymap_shared::key::KeyCode::Char('l'));
    assert_eq!(log(&lua), "k,l,k up,l up");
}

#[test]
fn on_release_must_be_a_function() {
    let (lua, _handles, _ticks, _bus, _registry, _ops) = install_with_ticks();
    let err = lua
        .load(r#"ttymap.register_keybind({ id = "x", key = "x", invoke = function() end, on_release = 1 })"#)
        .exec()
        .unwrap_err()
        .to_string();
    assert!(err.contains("spec.on_release must be a function"), "{err}");
}

#[test]
fn sun_gives_the_point_under_the_sun_now_or_at_a_time() {
    let (lua, _handles, _ops) = install_for_test();
    // 2026-12-21 03:00 UTC: noon a little west of 135°E, over the
    // Tropic of Capricorn.
    let (lon, lat): (f64, f64) = lua
        .load("local s = ttymap.sun(1797822000); return s.lon, s.lat")
        .eval()
        .expect("sun at a time");
    assert!((lon - 134.5).abs() < 0.2, "{lon}");
    assert!((lat + 23.4).abs() < 0.2, "{lat}");
    let (lon, lat): (f64, f64) = lua
        .load("local s = ttymap.sun(); return s.lon, s.lat")
        .eval()
        .expect("sun now");
    assert!(
        (-180.0..180.0).contains(&lon) && lat.abs() < 23.5,
        "{lon} {lat}"
    );
    assert!(lua.load("ttymap.sun('noon')").exec().is_err());
}

#[test]
fn the_clock_is_the_wall_clock_until_a_plugin_sets_it() {
    let Vm {
        lua,
        ticks,
        handles: _handles,
        ..
    } = Vm::install(mlua::Lua::new(), None);
    let wall = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs_f64();
    let clock: f64 = lua.load("return ttymap.clock()").eval().expect("clock");
    assert!((clock - wall).abs() < 5.0, "{clock} {wall}");
    assert_eq!(ticks.held_clock(), None);

    let start = std::time::Instant::now();
    ticks.set_now(start);
    lua.load("held = ttymap.set_clock{ at = 1797822000, rate = 60 }")
        .exec()
        .expect("set");
    let at = |s: f64| {
        ticks.set_now(start + std::time::Duration::from_secs_f64(s));
        lua.load("return ttymap.clock()")
            .eval::<f64>()
            .expect("clock")
    };
    assert_eq!(at(0.0), 1_797_822_000.0);
    assert_eq!(at(2.0), 1_797_822_120.0, "a minute a second");
    assert_eq!(ticks.held_clock(), Some(1_797_822_120.0));
    assert_eq!(ticks.clock_turns_in(), Some(1.0));

    // The sun and the satellites read it when given no time.
    let (lon, at_lon): (f64, f64) = lua
        .load("return ttymap.sun().lon, ttymap.sun(ttymap.clock()).lon")
        .eval()
        .expect("sun");
    assert_eq!(lon, at_lon);
    let (lat, at_lat): (f64, f64) = lua
        .load(
            r#"
            local tle = ttymap.sgp4.parse_tle(
                "ISS (ZARYA)\n" ..
                "1 25544U 98067A   08264.51782528 -.00002182  00000-0 -11606-4 0  2927\n" ..
                "2 25544  51.6416 247.4627 0006703 130.5360 325.0288 15.72125391563537"
            )
            return ttymap.sgp4.propagate(tle).lat, ttymap.sgp4.propagate(tle, ttymap.clock()).lat
            "#,
        )
        .eval()
        .expect("propagate");
    assert_eq!(lat, at_lat);

    lua.load("ttymap.set_clock{ rate = 0 }")
        .exec()
        .expect("stop");
    assert_eq!(at(10.0), 1_797_822_120.0, "stopped where it was");
    assert_eq!(ticks.clock_turns_in(), None);
    lua.load("back = ttymap.set_clock{ rate = -120 }")
        .exec()
        .expect("back");
    assert_eq!(at(11.0), 1_797_822_000.0);
    assert_eq!(ticks.clock_turns_in(), Some(0.5), "the minute before");

    lua.load("held:remove()").exec().expect("remove");
    assert!(
        ticks.held_clock().is_some(),
        "an older hold gives nothing back"
    );
    lua.load("back:remove(); back:remove()")
        .exec()
        .expect("remove");
    assert_eq!(ticks.held_clock(), None, "back to the wall clock");

    for bad in [
        "ttymap.set_clock{ speed = 2 }",
        "ttymap.set_clock{ rate = 0/0 }",
        "ttymap.set_clock{ at = 'noon' }",
    ] {
        assert!(lua.load(bad).exec().is_err(), "{bad}");
    }
}

#[test]
fn a_world_clock_far_out_of_range_gives_answers_without_panicking() {
    let Vm {
        lua,
        ticks,
        handles: _handles,
        ..
    } = Vm::install(mlua::Lua::new(), None);
    let start = std::time::Instant::now();
    ticks.set_now(start);
    for spec in [
        "at = 1e300, rate = 1e300",
        "at = -1e300, rate = -1e300",
        "at = 1.7e308, rate = 1e308",
    ] {
        lua.load(format!("held = ttymap.set_clock{{ {spec} }}"))
            .exec()
            .expect(spec);
        for s in [0.0, 5.0] {
            ticks.set_now(start + std::time::Duration::from_secs_f64(s));
            lua.load(
                r#"
                local tle = ttymap.sgp4.parse_tle(
                    "ISS (ZARYA)\n" ..
                    "1 25544U 98067A   08264.51782528 -.00002182  00000-0 -11606-4 0  2927\n" ..
                    "2 25544  51.6416 247.4627 0006703 130.5360 325.0288 15.72125391563537"
                )
                local _ = ttymap.clock(), ttymap.sun(), ttymap.sun(ttymap.clock())
                local _ = ttymap.sgp4.propagate(tle), ttymap.sgp4.propagate_batch({ tle })
                "#,
            )
            .exec()
            .expect(spec);
        }
        assert!(ticks.clock_turns_in().is_none(), "{spec}");
    }
}

#[test]
fn scripted_says_what_the_binary_set() {
    let vm = Vm::new();
    let scripted = || -> bool {
        vm.lua
            .load("return ttymap.scripted()")
            .eval()
            .expect("scripted")
    };
    assert!(!scripted());
    vm.handle().set_scripted(true);
    assert!(scripted());
}

#[test]
fn a_waterway_is_nil_before_a_frame_and_a_bad_point_is_an_error() {
    let Vm {
        lua,
        handles: _handles,
        ..
    } = Vm::install(mlua::Lua::new(), None);
    let n: i64 = lua
        .load("return select('#', ttymap.world.waterway(139.76, 35.68))")
        .eval()
        .unwrap();
    let first: mlua::Value = lua
        .load("return (ttymap.world.waterway(139.76, 35.68))")
        .eval()
        .unwrap();
    assert_eq!((n, first), (3, mlua::Value::Nil));
    for bad in [
        "ttymap.world.waterway(0/0, 35.68)",
        "ttymap.world.waterway(139.76, 91)",
        "ttymap.world.waterway(139.76)",
    ] {
        assert!(lua.load(bad).exec().is_err(), "{bad}");
    }
}
