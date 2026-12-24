//! The App's answers to control-socket requests (`--listen`).
//!
//! Every request is first held to its method's params
//! (`LuaHandle::ctl_check`). Built in: `state`, `stats`, `command`,
//! `wait`, `screen`, `lua`, `methods`. Any other method goes to the Lua handler
//! registered under its name (`ttymap.ctl.handle`), which is where
//! camera moves live. A request with `wait: true` (for a method that
//! takes it) is answered once its handler has replied and the view has
//! settled, as `wait` would answer, with the handler's other fields.

use std::collections::VecDeque;
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::time::{Duration, Instant};

use base64::Engine;
use ratatui::buffer::Buffer;
use serde_json::{Value, json};

use ttymap_engine::map::Driver;
use ttymap_engine::map::render::frame::MapFrame;
use ttymap_engine::map::render::pipeline::DrawMode;
use ttymap_shared::UserCommand;
use ttymap_tui::app_event::{ControlReply, ControlRequest};
use ttymap_tui::screen::Screen;

use super::{App, screen};

/// How long `wait` lets a view with missing tiles sit without a new
/// frame before calling it settled anyway (a tile that failed to load
/// never arrives).
const QUIET_MS: u64 = 2000;
const WAIT_TIMEOUT_MS: u64 = 30_000;

struct Wait {
    quiet: Duration,
    deadline: Instant,
    reply: Sender<ControlReply>,
    /// The handler's result whose fields the answer adds to the state.
    result: Value,
}

/// A `wait: true` request whose handler has not replied yet.
struct Settle {
    handler: Receiver<ControlReply>,
    reply: Sender<ControlReply>,
}

#[derive(Clone, Copy)]
enum Format {
    Text,
    Png,
}

pub(super) struct Pending {
    settles: Vec<Settle>,
    waits: Vec<Wait>,
    /// `screen` requests, each with the `Draw` its answer waits for.
    screens: Vec<(Format, u64, Sender<ControlReply>)>,
    last_frame: Instant,
    /// When each frame of the last second arrived and how many
    /// milliseconds the engine took to draw it.
    recent: VecDeque<(Instant, f32)>,
}

impl Default for Pending {
    fn default() -> Self {
        Self {
            settles: Vec::new(),
            waits: Vec::new(),
            screens: Vec::new(),
            last_frame: Instant::now(),
            recent: VecDeque::new(),
        }
    }
}

impl Pending {
    pub(super) fn frame_arrived(&mut self, render_ms: f32) {
        self.last_frame = Instant::now();
        self.recent.push_back((self.last_frame, render_ms));
        self.forget_frames_before(self.last_frame);
    }

    fn forget_frames_before(&mut self, now: Instant) {
        while self
            .recent
            .front()
            .is_some_and(|(t, _)| now.duration_since(*t) > Duration::from_secs(1))
        {
            self.recent.pop_front();
        }
    }

    /// Frames drawn in the last second and the engine's time for them.
    fn frames(&mut self) -> Value {
        self.forget_frames_before(Instant::now());
        let ms: Vec<f32> = self.recent.iter().map(|(_, ms)| *ms).collect();
        let avg = ms.iter().fold(0.0, |a, b| a + b) / ms.len().max(1) as f32;
        let max = ms.iter().copied().fold(0.0, f32::max);
        json!({ "fps": ms.len(), "render_avg_ms": avg, "render_max_ms": max })
    }

    /// Answer the `screen` requests whose `Draw` the screen's map frame
    /// answers.
    pub(super) fn answer_screens(&mut self, shown: &Screen) {
        let (ready, waiting): (Vec<_>, _) = std::mem::take(&mut self.screens)
            .into_iter()
            .partition(|(_, draw, _)| *draw <= shown.drawn);
        self.screens = waiting;
        if ready.is_empty() {
            return;
        }
        let buffer = &shown.to_buffer();
        for (format, _, reply) in ready {
            let area = buffer.area;
            let mut out = json!({
                "cols": area.width,
                "rows": area.height,
                "labels": labels(buffer, shown.map.as_deref()),
            });
            match format {
                Format::Text => out["text"] = screen::text(buffer).into(),
                Format::Png => match screen::png(buffer) {
                    Ok(png) => {
                        out["width"] = (usize::from(area.width) * screen::CELL_W).into();
                        out["height"] = (usize::from(area.height) * screen::CELL_H).into();
                        out["png"] = base64::engine::general_purpose::STANDARD.encode(png).into();
                    }
                    Err(e) => {
                        let _ = reply.send(Err(format!("screen: {e}")));
                        continue;
                    }
                },
            }
            let _ = reply.send(Ok(out));
        }
    }
}

/// The names the engine wrote into `frame` that still show on screen
/// (no window or readout painted over them).
fn labels(buffer: &Buffer, frame: Option<&MapFrame>) -> Vec<Value> {
    let Some(frame) = frame else {
        return Vec::new();
    };
    frame
        .labels
        .iter()
        .filter(|l| {
            let shown = buffer
                .cell((l.col, l.row))
                .and_then(|c| c.symbol().chars().next());
            shown.is_some() && shown == l.text.chars().next()
        })
        .map(|l| {
            json!({
                "text": l.text,
                "col": l.col,
                "row": l.row,
                "lon": round(l.ll.lon, 6),
                "lat": round(l.ll.lat, 6),
            })
        })
        .collect()
}

fn round(x: f64, places: i32) -> f64 {
    let k = 10f64.powi(places);
    (x * k).round() / k
}

impl App {
    pub(super) fn handle_control(&mut self, req: ControlRequest) {
        let ControlRequest {
            method,
            params,
            reply,
        } = req;
        let params = match self.lua.ctl_check(&method, params) {
            Ok(params) => params,
            Err(e) => {
                let _ = reply.send(Err(e));
                return;
            }
        };
        let reply = if params.get("wait") == Some(&Value::Bool(true)) {
            let (tx, handler) = mpsc::channel();
            self.control.settles.push(Settle { handler, reply });
            tx
        } else {
            reply
        };
        let answer = match method.as_str() {
            "methods" => Ok(self.lua.ctl_methods()),
            "state" => Ok(self.control_state()),
            "stats" => {
                let mut stats = self.lua.stats();
                stats["frames"] = self.control.frames();
                Ok(stats)
            }
            "command" => serde_json::from_value::<UserCommand>(params)
                .map(|cmd| {
                    self.dispatch(cmd);
                    Value::Bool(true)
                })
                .map_err(|e| e.to_string()),
            "lua" => self
                .lua
                .ctl_eval(params["code"].as_str().unwrap_or_default()),
            "wait" => {
                let ms = |key, default| params.get(key).and_then(Value::as_u64).unwrap_or(default);
                self.control.waits.push(Wait {
                    quiet: Duration::from_millis(ms("quiet_ms", QUIET_MS)),
                    deadline: Instant::now()
                        + Duration::from_millis(ms("timeout_ms", WAIT_TIMEOUT_MS)),
                    reply,
                    result: Value::Null,
                });
                return;
            }
            "screen" => {
                let format = match params.get("format").and_then(Value::as_str) {
                    Some("png") => Format::Png,
                    _ => Format::Text,
                };
                // The map in the answer has every tile it can get.
                let draw = self.send_draw(DrawMode::Wait {
                    max_ms: WAIT_TIMEOUT_MS as u32,
                });
                self.control.screens.push((format, draw, reply));
                return;
            }
            _ => match self.lua.ctl_call(&method, &params, reply) {
                Ok(()) => return,
                Err(reply) => {
                    let _ = reply.send(Err(format!("unknown method {method:?}")));
                    return;
                }
            },
        };
        let _ = reply.send(answer);
    }

    /// Answer each `wait` whose view has settled or whose time ran out.
    ///
    /// Settled: the camera rests (no easing, no flight, no follower),
    /// the latest frame was drawn from it, and that frame missed no
    /// tiles, or no frame has come for the wait's quiet time.
    pub(super) fn answer_waits(&mut self) {
        let now = Instant::now();
        for settle in std::mem::take(&mut self.control.settles) {
            match settle.handler.try_recv() {
                Ok(Ok(result)) => self.control.waits.push(Wait {
                    quiet: Duration::from_millis(QUIET_MS),
                    deadline: now + Duration::from_millis(WAIT_TIMEOUT_MS),
                    reply: settle.reply,
                    result,
                }),
                Ok(Err(e)) => {
                    let _ = settle.reply.send(Err(e));
                }
                Err(TryRecvError::Disconnected) => {
                    let _ = settle.reply.send(Err(
                        "the handler dropped the request without replying".into(),
                    ));
                }
                Err(TryRecvError::Empty) => self.control.settles.push(settle),
            }
        }
        if self.control.waits.is_empty() {
            return;
        }
        let drawn = self.drawn_current_view();
        let easing = self.map_state.easing()
            || self.map_state.holding()
            || self.map_state.driver() != Driver::User;
        let missing = self.map_frame.as_ref().map_or(0, |f| f.missing);
        let quiet_for = now.duration_since(self.control.last_frame);
        let waits = std::mem::take(&mut self.control.waits);
        for wait in waits {
            if drawn && !easing && (missing == 0 || quiet_for >= wait.quiet) {
                let mut state = self.control_state();
                if let (Value::Object(state), Value::Object(result)) = (&mut state, wait.result) {
                    for (k, v) in result {
                        state.entry(k).or_insert(v);
                    }
                }
                let _ = wait.reply.send(Ok(state));
            } else if now >= wait.deadline {
                let _ = wait.reply.send(Err(format!(
                    "wait: not settled in time (easing {easing}, current view drawn {drawn}, \
                     {missing} tiles missing)"
                )));
            } else {
                self.control.waits.push(wait);
            }
        }
    }

    /// Whether the latest frame was drawn with the camera as it is now.
    fn drawn_current_view(&self) -> bool {
        let Some(frame) = &self.map_frame else {
            return false;
        };
        let vp = self.map_state.viewport();
        frame.center == vp.center
            && frame.zoom == vp.zoom
            && frame.view3d == vp.view3d
            && (vp.view3d.is_some() || frame.heading == vp.heading)
    }

    fn control_state(&self) -> Value {
        let vp = self.map_state.viewport();
        let heading = vp
            .view3d
            .map_or(vp.heading, |v| v.heading)
            .rem_euclid(360.0);
        json!({
            "lon": round(vp.center.lon, 6),
            "lat": round(vp.center.lat, 6),
            "zoom": round(vp.zoom, 3),
            "heading": round(heading, 2) % 360.0,
            "pitch": round(vp.view3d.map_or(0.0, |v| v.user_pitch()), 2),
            "mode": if self.map_state.mode_3d() { "3d" } else { "2d" },
            "easing": self.map_state.easing(),
            "driver": match self.map_state.driver() {
                Driver::User => "user",
                Driver::Flight => "flight",
                Driver::Follow => "follow",
            },
            "drawn": self.drawn_current_view(),
            "missing": self.map_frame.as_ref().map_or(0, |f| f.missing),
            "cols": vp.width / 2,
            "rows": vp.height / 4,
        })
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::mpsc::{self, Receiver};

    use ttymap_engine::geo::LonLat;
    use ttymap_engine::map::render::frame::{FrameLabel, MapCell};
    use ttymap_engine::map::{CameraChange, MapAction};

    use super::super::tests::{app_with, terminal};
    use super::*;
    use crate::engine_handle::EngineHandle;
    use ttymap_engine::ipc::EngineCommand;
    use ttymap_engine::theme::Indexed;

    #[test]
    fn frames_counts_the_last_second_and_its_render_time() {
        let mut pending = Pending::default();
        assert_eq!(
            pending.frames(),
            json!({ "fps": 0, "render_avg_ms": 0.0, "render_max_ms": 0.0 })
        );
        pending
            .recent
            .push_back((Instant::now() - Duration::from_secs(2), 50.0));
        pending.frame_arrived(2.0);
        pending.frame_arrived(4.0);
        assert_eq!(
            pending.frames(),
            json!({ "fps": 2, "render_avg_ms": 3.0, "render_max_ms": 4.0 })
        );
    }

    const HANDLERS: &str = r#"
        local ctl = ttymap.ctl
        ctl.handle("echo", { doc = "Echo x.", params = { x = "number?" } },
            function(params, reply) reply({ got = params.x }) end)
        ctl.handle("refuse", { doc = "" }, function(_, reply) reply(nil, "not today") end)
        ctl.handle("raise", { doc = "" }, function() error("boom") end)
        ctl.handle("later", { doc = "", params = { wait = "boolean?" } },
            function(_, reply) held = reply end)
        ctl.handle("drop", { doc = "", params = { wait = "boolean?" } }, function() end)
    "#;

    fn app() -> App {
        let (tx, _rx) = mpsc::channel();
        app_with(HANDLERS, EngineHandle::detached(tx))
    }

    fn ask(app: &mut App, method: &str, params: Value) -> Receiver<ControlReply> {
        let (reply, answer) = mpsc::channel();
        app.handle_control(ControlRequest {
            method: method.into(),
            params,
            reply,
        });
        answer
    }

    #[test]
    fn methods_go_to_the_built_ins_then_to_the_lua_handlers() {
        let mut app = app();
        let state = ask(&mut app, "state", json!({}))
            .try_recv()
            .unwrap()
            .unwrap();
        assert_eq!(state["zoom"], json!(3.0));
        assert_eq!(state["mode"], json!("2d"));
        assert_eq!(state["drawn"], json!(true));

        let echo = ask(&mut app, "echo", json!({ "x": 5 })).try_recv().unwrap();
        assert_eq!(echo, Ok(json!({ "got": 5 })));
        let refuse = ask(&mut app, "refuse", json!({})).try_recv().unwrap();
        assert_eq!(refuse, Err("not today".into()));
        let raise = ask(&mut app, "raise", json!({})).try_recv().unwrap();
        assert!(raise.unwrap_err().contains("boom"));
        let nope = ask(&mut app, "nope", json!({})).try_recv().unwrap();
        assert_eq!(nope, Err("unknown method \"nope\"".into()));
        let bad = ask(&mut app, "echo", json!({ "x": "5" }))
            .try_recv()
            .unwrap();
        assert_eq!(bad, Err("x must be a number".into()));
        let bad = ask(&mut app, "screen", json!({ "format": 1 }))
            .try_recv()
            .unwrap();
        assert_eq!(bad, Err(r#"format must be "text" or "png""#.into()));

        let methods = ask(&mut app, "methods", Value::Null)
            .try_recv()
            .unwrap()
            .unwrap();
        let echo = methods
            .as_array()
            .unwrap()
            .iter()
            .find(|m| m["name"] == "echo")
            .unwrap();
        assert_eq!(
            echo,
            &json!({ "name": "echo", "doc": "Echo x.", "params": { "x": "number?" } })
        );
        assert!(
            methods
                .as_array()
                .unwrap()
                .iter()
                .any(|m| m["name"] == "state")
        );

        let later = ask(&mut app, "later", json!({}));
        assert!(later.try_recv().is_err());
        app.lua.ctl_eval("held(42)").unwrap();
        assert_eq!(later.try_recv().unwrap(), Ok(json!(42)));

        let dropped = ask(&mut app, "drop", json!({}));
        app.lua.ctl_eval("collectgarbage()").unwrap();
        assert!(
            dropped.recv().is_err(),
            "a dropped reply closes the channel"
        );
    }

    #[test]
    fn stats_charges_each_handler_to_the_code_that_registered_it() {
        let mut app = app();
        for x in 0..3 {
            ask(&mut app, "echo", json!({ "x": x }))
                .try_recv()
                .unwrap()
                .unwrap();
        }
        let methods = ask(&mut app, "methods", Value::Null)
            .try_recv()
            .unwrap()
            .unwrap();
        assert!(
            methods
                .as_array()
                .unwrap()
                .iter()
                .any(|m| m["name"] == "stats")
        );
        app.control.frame_arrived(2.5);
        let stats = ask(&mut app, "stats", Value::Null)
            .try_recv()
            .unwrap()
            .unwrap();
        assert_eq!(stats["budget_ms"], json!(16.0));
        assert_eq!(stats["frames"]["fps"], json!(1), "{stats}");
        assert_eq!(stats["frames"]["render_max_ms"], json!(2.5));
        let plugins = stats["plugins"].as_array().unwrap();
        let handlers = plugins.iter().find(|p| p["name"] == "-c").unwrap();
        assert_eq!(handlers["parts"]["ctl"]["calls"], json!(3));
    }

    fn set_camera(app: &mut App, change: CameraChange) {
        app.map_state.process_action(&MapAction::SetCamera(change));
    }

    #[test]
    fn state_rounds_its_floats() {
        let mut app = app();
        set_camera(
            &mut app,
            CameraChange {
                lon: Some(139.76712345678),
                lat: Some(35.68123456789),
                zoom: Some(12.3456789),
                heading: Some(30.123456),
                ..Default::default()
            },
        );
        app.map_state.step(100.0);
        let state = ask(&mut app, "state", json!({}))
            .try_recv()
            .unwrap()
            .unwrap();
        assert_eq!(
            [
                &state["lon"],
                &state["lat"],
                &state["zoom"],
                &state["heading"]
            ],
            [
                &json!(139.767123),
                &json!(35.681235),
                &json!(12.346),
                &json!(30.12)
            ]
        );
    }

    fn draw_current_view(app: &mut App) {
        let vp = app.map_state.viewport();
        let frame = MapFrame {
            center: vp.center,
            zoom: vp.zoom,
            heading: vp.heading,
            view3d: vp.view3d,
            ..(**app.map_frame.as_ref().unwrap()).clone()
        };
        app.map_frame = Some(Arc::new(frame));
    }

    #[test]
    fn wait_holds_while_the_camera_moves_or_its_view_is_not_drawn() {
        let mut app = app();
        set_camera(
            &mut app,
            CameraChange {
                view3d: Some(true),
                ..Default::default()
            },
        );
        assert!(app.map_state.easing());
        draw_current_view(&mut app);
        let wait = ask(&mut app, "wait", json!({ "quiet_ms": 0 }));
        app.answer_waits();
        assert!(wait.try_recv().is_err(), "answered while easing");

        app.map_state.step(100.0);
        assert!(!app.map_state.easing());
        app.answer_waits();
        assert!(
            wait.try_recv().is_err(),
            "answered before the view was drawn"
        );

        draw_current_view(&mut app);
        app.answer_waits();
        assert_eq!(wait.try_recv().unwrap().unwrap()["mode"], json!("3d"));
    }

    #[test]
    fn a_request_with_wait_answers_once_its_handler_replied_and_the_view_settled() {
        let mut app = app();
        set_camera(
            &mut app,
            CameraChange {
                view3d: Some(true),
                ..Default::default()
            },
        );
        let answer = ask(&mut app, "later", json!({ "wait": true }));
        app.answer_waits();
        assert!(answer.try_recv().is_err(), "answered before the handler");

        app.lua
            .ctl_eval(r#"held({ found = "here", mode = "flight" })"#)
            .unwrap();
        app.answer_waits();
        assert!(answer.try_recv().is_err(), "answered while easing");

        app.map_state.step(100.0);
        draw_current_view(&mut app);
        app.answer_waits();
        let state = answer.try_recv().unwrap().unwrap();
        assert_eq!(
            (&state["found"], &state["mode"], &state["drawn"]),
            (&json!("here"), &json!("3d"), &json!(true))
        );

        let refused = ask(&mut app, "later", json!({ "wait": true }));
        app.lua.ctl_eval(r#"held(nil, "no")"#).unwrap();
        app.answer_waits();
        assert_eq!(refused.try_recv().unwrap(), Err("no".into()));

        let dropped = ask(&mut app, "drop", json!({ "wait": true }));
        app.lua.ctl_eval("collectgarbage()").unwrap();
        app.answer_waits();
        assert!(
            dropped
                .try_recv()
                .unwrap()
                .unwrap_err()
                .contains("without replying")
        );
    }

    #[test]
    fn wait_answers_once_the_view_has_every_tile_or_has_been_quiet() {
        let mut app = app();
        let settled = ask(&mut app, "wait", json!({}));
        app.answer_waits();
        assert_eq!(settled.try_recv().unwrap().unwrap()["missing"], json!(0));

        let frame = MapFrame {
            missing: 2,
            ..(**app.map_frame.as_ref().unwrap()).clone()
        };
        app.map_frame = Some(Arc::new(frame));
        app.control.frame_arrived(0.0);
        let loading = ask(&mut app, "wait", json!({}));
        let quiet = ask(&mut app, "wait", json!({ "quiet_ms": 0 }));
        let late = ask(&mut app, "wait", json!({ "timeout_ms": 0 }));
        app.answer_waits();
        assert!(loading.try_recv().is_err());
        assert_eq!(quiet.try_recv().unwrap().unwrap()["missing"], json!(2));
        assert!(
            late.try_recv()
                .unwrap()
                .unwrap_err()
                .contains("2 tiles missing")
        );
    }

    fn labelled_app() -> (App, Receiver<EngineCommand>) {
        let (tx, _rx) = mpsc::channel();
        let (engine, commands) = EngineHandle::capturing(tx);
        let mut app = app_with(HANDLERS, engine);
        let mut frame = (**app.map_frame.as_ref().unwrap()).clone();
        for (i, ch) in "Tokyo".chars().enumerate() {
            frame.cells[10 * 80 + 30 + i] = MapCell {
                ch,
                fg: Indexed(15),
                bg: Indexed(0),
            };
        }
        let label = |text: &str, col, row| FrameLabel {
            street: None,
            text: text.into(),
            col,
            row,
            ll: LonLat {
                lon: 139.76712345678,
                lat: 35.68,
            },
            kind: "city".into(),
            color: Indexed(15),
        };
        // "Ginza" was painted over: its cells hold the map's dots.
        frame.labels = vec![label("Tokyo", 30, 10), label("Ginza", 40, 12)];
        app.map_frame = Some(Arc::new(frame));
        (app, commands)
    }

    /// The frame of the waiting `Draw` a `screen` sent comes back.
    fn draw_the_screens_view(app: &mut App, commands: &Receiver<EngineCommand>) {
        let draw = commands
            .try_iter()
            .find_map(|c| match c {
                EngineCommand::Draw {
                    id,
                    mode: DrawMode::Wait { .. },
                    ..
                } => Some(id),
                _ => None,
            })
            .expect("a waiting Draw");
        let frame = (**app.map_frame.as_ref().unwrap()).clone();
        app.accept_frame(frame, draw);
    }

    #[test]
    fn screen_lists_the_names_still_on_screen_with_the_text() {
        let (mut app, commands) = labelled_app();
        let answer = ask(&mut app, "screen", json!({}));
        app.paint(&mut terminal()).unwrap();
        assert!(
            answer.try_recv().is_err(),
            "answered once the frame of its Draw is painted"
        );
        draw_the_screens_view(&mut app, &commands);
        assert!(answer.try_recv().is_err(), "answered at the next paint");
        app.paint(&mut terminal()).unwrap();
        let screen = answer.try_recv().unwrap().unwrap();
        assert_eq!(
            (screen["cols"].clone(), screen["rows"].clone()),
            (json!(80), json!(24))
        );
        assert_eq!(
            screen["labels"],
            json!([{ "text": "Tokyo", "col": 30, "row": 10, "lon": 139.767123, "lat": 35.68 }])
        );
        let text = screen["text"].as_str().unwrap();
        assert_eq!(text.lines().count(), 24);
        assert!(text.lines().nth(10).unwrap().contains("Tokyo"));
    }

    #[test]
    fn screen_png_is_a_decodable_picture_of_the_whole_screen() {
        let (mut app, commands) = labelled_app();
        let answer = ask(&mut app, "screen", json!({ "format": "png" }));
        draw_the_screens_view(&mut app, &commands);
        app.paint(&mut terminal()).unwrap();
        let screen = answer.try_recv().unwrap().unwrap();
        assert_eq!(
            (screen["width"].clone(), screen["height"].clone()),
            (json!(1280), json!(768))
        );
        assert_eq!(screen["labels"].as_array().unwrap().len(), 1);
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(screen["png"].as_str().unwrap())
            .unwrap();
        let reader = png::Decoder::new(std::io::Cursor::new(bytes))
            .read_info()
            .unwrap();
        assert_eq!((reader.info().width, reader.info().height), (1280, 768));
    }

    #[test]
    fn wait_and_state_see_a_flight() {
        let mut app = app();
        app.lua
            .ctl_eval("local _ = ttymap.map.fly({ lon = 20 }, { duration = 1 })")
            .unwrap();
        app.apply_lua_ops();
        let wait = ask(&mut app, "wait", json!({ "quiet_ms": 0 }));
        for _ in 0..9 {
            app.advance_camera(0.1);
            draw_current_view(&mut app);
            app.answer_waits();
            assert!(wait.try_recv().is_err(), "answered during the flight");
            let state = ask(&mut app, "state", json!({}))
                .try_recv()
                .unwrap()
                .unwrap();
            assert_eq!(
                (&state["easing"], &state["driver"]),
                (&json!(true), &json!("flight"))
            );
        }
        app.advance_camera(0.2);
        draw_current_view(&mut app);
        app.answer_waits();
        let state = wait.try_recv().unwrap().unwrap();
        assert_eq!(
            (&state["lon"], &state["easing"], &state["driver"]),
            (&json!(20.0), &json!(false), &json!("user"))
        );
    }

    fn ctl_app() -> App {
        let (tx, _rx) = mpsc::channel();
        super::super::tests::app_with_libs(
            r#"require("ttymap.ctl").setup()"#,
            EngineHandle::detached(tx),
        )
    }

    #[test]
    fn goto_with_wait_answers_where_the_flight_landed() {
        let mut app = ctl_app();
        let answer = ask(
            &mut app,
            "goto",
            json!({ "lon": 10, "lat": 20, "zoom": 5, "wait": true }),
        );
        app.apply_lua_ops();
        assert!(app.map_state.easing());
        let mut steps = 0;
        loop {
            app.advance_camera(0.1);
            draw_current_view(&mut app);
            app.answer_waits();
            steps += 1;
            if let Ok(state) = answer.try_recv() {
                let state = state.unwrap();
                assert_eq!(
                    (
                        &state["lon"],
                        &state["lat"],
                        &state["zoom"],
                        &state["easing"]
                    ),
                    (&json!(10.0), &json!(20.0), &json!(5.0), &json!(false))
                );
                break;
            }
            assert!(!app.map_state.easing() || steps < 100, "never answered");
        }
        assert!(steps > 5, "answered after {steps} steps");
    }

    #[test]
    fn a_camera_move_interrupted_by_a_key_answers_with_an_error() {
        let mut app = ctl_app();
        let answer = ask(&mut app, "camera", json!({ "zoom": 8 }));
        app.apply_lua_ops();
        app.advance_camera(0.1);
        assert!(answer.try_recv().is_err());
        app.dispatch(UserCommand::Map(MapAction::PanLeft));
        assert_eq!(answer.try_recv().unwrap(), Err("flight interrupted".into()));
    }
}
