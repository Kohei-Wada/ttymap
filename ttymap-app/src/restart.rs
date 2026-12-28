use std::ffi::OsString;
use std::path::{Path, PathBuf};

use ttymap_engine::map::MapAction;
use ttymap_engine::map::action::CameraChange;
use ttymap_engine::map::state::MapState;

/// Carries the view to the next ttymap; read and removed first thing,
/// so neither the programs plugins start nor a later start see it.
const VIEW_VAR: &str = "TTYMAP_RESTART_VIEW";

/// Where the camera was when Restart ttymap quit.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct View {
    pub lon: f64,
    pub lat: f64,
    pub zoom: f64,
    pub heading: f64,
    /// Engine pitch, field of view and roll; `None` on the flat map.
    pub view3d: Option<(f64, f64, f64)>,
}

impl View {
    /// Where `map` is, with its heading and pitch where they come to rest.
    pub fn of(map: &MapState) -> Self {
        let center = map.center();
        let (heading, view3d) = map.resting();
        View {
            lon: center.lon,
            lat: center.lat,
            zoom: map.zoom(),
            heading: heading.rem_euclid(360.0),
            view3d: view3d.map(|v| (v.pitch, v.fov, v.roll)),
        }
    }

    /// Sets the camera at once: entering 3D eases, setting the pitch
    /// while in it does not.
    pub fn actions(&self) -> [MapAction; 2] {
        let (pitch, fov, roll) = match self.view3d {
            Some((p, f, r)) => (Some(p), Some(f), Some(r)),
            None => (None, None, None),
        };
        [
            MapAction::SetCamera(CameraChange {
                lon: Some(self.lon),
                lat: Some(self.lat),
                zoom: Some(self.zoom),
                view3d: Some(self.view3d.is_some()),
                ..CameraChange::default()
            }),
            MapAction::SetCamera(CameraChange {
                heading: Some(self.heading),
                pitch,
                fov,
                roll,
                ..CameraChange::default()
            }),
        ]
    }

    #[cfg_attr(not(unix), allow(dead_code))]
    fn encode(&self) -> String {
        let mut words = vec![self.lon, self.lat, self.zoom, self.heading];
        if let Some((pitch, fov, roll)) = self.view3d {
            words.extend([pitch, fov, roll]);
        }
        words
            .iter()
            .map(f64::to_string)
            .collect::<Vec<_>>()
            .join(",")
    }

    fn decode(s: &str) -> Option<Self> {
        let words: Vec<f64> = s
            .split(',')
            .map(|w| w.parse().ok().filter(|v: &f64| v.is_finite()))
            .collect::<Option<_>>()?;
        let (lon, lat, zoom, heading) = (words[0], *words.get(1)?, *words.get(2)?, *words.get(3)?);
        let view3d = match words[4..] {
            [] => None,
            [pitch, fov, roll] => Some((pitch, fov, roll)),
            _ => return None,
        };
        Some(View {
            lon,
            lat,
            zoom,
            heading,
            view3d,
        })
    }
}

/// The view the last ttymap handed over, taken out of the environment.
/// Call it before any other thread starts.
pub fn take_view() -> Option<View> {
    let value = std::env::var_os(VIEW_VAR)?;
    // SAFETY: the caller runs before any other thread starts.
    unsafe { std::env::remove_var(VIEW_VAR) };
    View::decode(value.to_str()?)
}

/// The programs to start again, best first: the one this start named
/// (a path, or a name found through `PATH`), so a wrapper or an updated
/// install runs; then this binary's path, where an update put the new one.
#[cfg_attr(not(unix), allow(dead_code))]
fn programs(arg0: Option<OsString>, exe: Option<PathBuf>) -> Vec<OsString> {
    let mut out: Vec<OsString> = arg0.into_iter().filter(|a| !a.is_empty()).collect();
    if let Some(exe) = exe {
        let exe = exe.into_os_string();
        let exe = match exe.to_str().and_then(|s| s.strip_suffix(" (deleted)")) {
            Some(path) => OsString::from(path),
            None => exe,
        };
        if !out.contains(&exe) {
            out.push(exe);
        }
    }
    out
}

/// Whether `runtime` is the one installed beside `exe`, as a wrapper
/// sets it (Nix's `--set-default`): the next wrapper sets its own.
#[cfg_attr(not(unix), allow(dead_code))]
fn runtime_beside(runtime: &Path, exe: &Path) -> bool {
    let Some(prefix) = exe.parent().and_then(Path::parent) else {
        return false;
    };
    let beside = prefix.join("share/ttymap/runtime");
    match (runtime.canonicalize(), beside.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

/// Replace this process with ttymap started again: the same arguments,
/// environment and directory, plus the view. Returns only on failure.
#[cfg(unix)]
pub fn exec(view: &View) -> std::io::Error {
    use std::os::unix::process::CommandExt;

    let mut args = std::env::args_os();
    let arg0 = args.next();
    let args: Vec<OsString> = args.collect();
    let exe = std::env::current_exe().ok();
    let drop_runtime = match (std::env::var_os("TTYMAP_RUNTIME"), &exe) {
        (Some(runtime), Some(exe)) => runtime_beside(Path::new(&runtime), exe),
        _ => false,
    };
    let mut last = std::io::Error::other("no program to start");
    for program in programs(arg0.clone(), exe) {
        let mut command = std::process::Command::new(&program);
        command.args(&args).env(VIEW_VAR, view.encode());
        if let Some(arg0) = &arg0 {
            command.arg0(arg0);
        }
        if drop_runtime {
            command.env_remove("TTYMAP_RUNTIME");
        }
        let error = command.exec();
        log::warn!("restart: {}: {error}", Path::new(&program).display());
        last = std::io::Error::new(
            error.kind(),
            format!("{}: {error}", Path::new(&program).display()),
        );
    }
    last
}

#[cfg(test)]
mod tests {
    use super::*;
    use ttymap_engine::map::state::MapStateOptions;

    fn map() -> MapState {
        MapState::new(
            MapStateOptions {
                initial_lon: 13.4,
                initial_lat: 52.5,
                initial_zoom: Some(10.0),
                zoom_step: 0.5,
                max_zoom: 18.0,
            },
            400,
            200,
        )
    }

    fn tilted() -> View {
        View {
            lon: 2.2945,
            lat: 48.8584,
            zoom: 16.25,
            heading: 300.5,
            view3d: Some((40.0, 60.0, 0.0)),
        }
    }

    #[test]
    fn a_view_comes_back_as_it_went() {
        let flat = View {
            view3d: None,
            ..tilted()
        };
        for view in [tilted(), flat] {
            assert_eq!(View::decode(&view.encode()), Some(view));
        }
    }

    #[test]
    fn a_bad_view_is_none() {
        for s in [
            "",
            "1,2,3",
            "1,2,3,4,5",
            "1,2,3,4,5,6,7,8",
            "1,x,3,4",
            "1,2,NaN,4",
        ] {
            assert_eq!(View::decode(s), None, "{s:?}");
        }
    }

    #[test]
    fn the_view_set_is_the_view_read_at_once() {
        let mut map = map();
        for action in tilted().actions() {
            map.process_action(&action);
        }
        assert!(!map.easing());
        let got = View::of(&map);
        assert_eq!((got.lon, got.lat, got.zoom), (2.2945, 48.8584, 16.25));
        assert!((got.heading - 300.5).abs() < 1e-9);
        assert_eq!(got.view3d, Some((40.0, 60.0, 0.0)));
    }

    #[test]
    fn a_second_restart_hands_over_the_view_the_first_restored() {
        let mut first = map();
        for action in tilted().actions() {
            first.process_action(&action);
        }
        let mut second = map();
        for action in View::decode(&View::of(&first).encode()).unwrap().actions() {
            second.process_action(&action);
        }
        assert_eq!(View::of(&second), View::of(&first));
    }

    #[test]
    fn an_easing_camera_hands_over_where_it_comes_to_rest() {
        let mut map = map();
        map.process_action(&MapAction::Toggle3d);
        map.step(0.05);
        map.process_action(&MapAction::Rotate(1));
        assert!(map.easing());
        let handed = View::of(&map);
        map.step(10.0);
        assert_eq!(handed, View::of(&map));
    }

    #[test]
    fn a_flat_view_leaves_3d() {
        let mut map = map();
        map.process_action(&MapAction::Toggle3d);
        map.step(1.0);
        let flat = View {
            view3d: None,
            ..tilted()
        };
        for action in flat.actions() {
            map.process_action(&action);
        }
        map.step(1.0);
        assert_eq!(map.view3d(), None);
        assert_eq!(View::of(&map).zoom, 16.25);
    }

    #[test]
    fn the_program_named_comes_first_and_a_replaced_binary_by_its_path() {
        assert_eq!(
            programs(
                Some("ttymap".into()),
                Some("/usr/bin/ttymap (deleted)".into())
            ),
            ["ttymap", "/usr/bin/ttymap"]
        );
        assert_eq!(
            programs(
                Some("/usr/bin/ttymap".into()),
                Some("/usr/bin/ttymap".into())
            ),
            ["/usr/bin/ttymap"]
        );
        assert_eq!(
            programs(Some("".into()), Some("/opt/ttymap".into())),
            ["/opt/ttymap"]
        );
    }

    #[test]
    fn only_the_runtime_beside_the_binary_is_dropped() {
        let root = std::env::temp_dir().join(format!("ttymap-restart-{}", std::process::id()));
        let runtime = root.join("share/ttymap/runtime");
        std::fs::create_dir_all(&runtime).unwrap();
        std::fs::create_dir_all(root.join("bin")).unwrap();
        let exe = root.join("bin/.ttymap-wrapped");
        assert!(runtime_beside(&runtime, &exe));
        assert!(!runtime_beside(&root, &exe));
        assert!(!runtime_beside(&runtime, Path::new("/ttymap")));
        std::fs::remove_dir_all(&root).unwrap();
    }
}
