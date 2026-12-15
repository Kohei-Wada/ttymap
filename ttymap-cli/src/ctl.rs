//! `ttymap ctl` — drive a running `ttymap --listen` over its socket.
//!
//! Each subcommand sends one request (`{"id","method","params"}`) and
//! prints the reply's `result` as JSON on stdout; an `error` goes to
//! stderr with exit status 1. Camera moves ask the app to answer once
//! the view has settled (`wait: true`), unless `--no-wait`.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::Duration;

use base64::Engine;
use clap::{Args, Subcommand};
use serde_json::{Value, json};

/// `$TTYMAP_LISTEN`, else `$XDG_RUNTIME_DIR/ttymap.sock`: the path
/// `--listen` binds when given no explicit value.
pub fn default_socket_path() -> Option<PathBuf> {
    let var = |name| std::env::var_os(name).filter(|v| !v.is_empty());
    var("TTYMAP_LISTEN")
        .map(PathBuf::from)
        .or_else(|| var("XDG_RUNTIME_DIR").map(|dir| PathBuf::from(dir).join("ttymap.sock")))
}

#[derive(Args)]
pub struct CtlArgs {
    /// Socket of the running ttymap (default: $TTYMAP_LISTEN, else
    /// $XDG_RUNTIME_DIR/ttymap.sock).
    #[arg(long, global = true)]
    socket: Option<PathBuf>,

    /// Seconds to wait for each reply.
    #[arg(long, default_value = "120", value_parser = parse_timeout, global = true)]
    timeout: Duration,

    #[command(subcommand)]
    cmd: CtlCommand,
}

#[derive(Args)]
struct Move {
    /// Seconds the flight takes.
    #[arg(long)]
    duration: Option<f64>,
    /// Return when the flight ends, without waiting for tiles.
    #[arg(long)]
    no_wait: bool,
}

#[derive(Subcommand)]
enum CtlCommand {
    /// Camera, size, and whether the view is still moving or loading.
    State,
    /// Lua time per frame: the tick, each on_tick subscriber, and each
    /// plugin with what it drew.
    Stats,
    /// Fly to `LON LAT`, or to a place name looked up with Nominatim, and
    /// Photon when Nominatim names nothing like it (the reply's `found`
    /// says which place it took).
    Goto {
        #[arg(required = true, num_args = 1.., allow_negative_numbers = true)]
        place: Vec<String>,
        /// Zoom to reach.
        #[arg(long)]
        zoom: Option<f64>,
        /// Heading to face, degrees clockwise from north.
        #[arg(long, allow_negative_numbers = true)]
        heading: Option<f64>,
        /// 3D pitch in degrees (0 looks straight down).
        #[arg(long)]
        pitch: Option<f64>,
        /// Flat map or 3D view.
        #[arg(long, value_parser = ["2d", "3d"])]
        mode: Option<String>,
        #[command(flatten)]
        mv: Move,
    },
    /// Switch to the flat map or the 3D view.
    View {
        #[arg(value_parser = ["2d", "3d"])]
        mode: String,
        #[command(flatten)]
        mv: Move,
    },
    /// Turn by DEG degrees, clockwise; any amount (360 is a full turn).
    Turn {
        #[arg(allow_negative_numbers = true)]
        deg: f64,
        #[command(flatten)]
        mv: Move,
    },
    /// Tilt the 3D camera to DEG (0 looks straight down).
    Pitch {
        deg: f64,
        #[command(flatten)]
        mv: Move,
    },
    /// Zoom to Z.
    Zoom {
        z: f64,
        #[command(flatten)]
        mv: Move,
    },
    /// Wait until the camera rests and its frame has every tile, or no
    /// frame has come for QUIET_MS.
    Wait {
        /// Settle once no frame has come for this long (default 2000).
        #[arg(long)]
        quiet_ms: Option<u64>,
        /// Give up after this long (default 30000).
        #[arg(long)]
        timeout_ms: Option<u64>,
    },
    /// What is on screen: its text, or with `--png` a picture of it.
    Screen {
        /// Print the whole reply as JSON: the text and the place names
        /// on screen with their cell and lon/lat.
        #[arg(long)]
        json: bool,
        /// Write the screen as a PNG to `-o PATH` (`-o -` for stdout).
        #[arg(long, requires = "output")]
        png: bool,
        #[arg(short, long, value_name = "PATH", requires = "png")]
        output: Option<PathBuf>,
    },
    /// Show TEXT as a caption near the bottom of the map, in place of the
    /// one before; long text wraps to two lines.
    Say {
        #[arg(required_unless_present = "clear", conflicts_with = "clear")]
        text: Vec<String>,
        /// Seconds until it goes (default: until the next `say`).
        #[arg(long = "for", value_name = "SECONDS")]
        seconds: Option<f64>,
        /// Take the caption away.
        #[arg(long)]
        clear: bool,
    },
    /// Run a UserCommand, e.g. '{"type":"Map","args":"PanLeft"}'.
    Send { command: String },
    /// The methods the app answers, with their params.
    Methods {
        /// Print the reply as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Run Lua in the app and print what it returns (needs `ttymap --listen-lua`).
    Lua { code: String },
    /// Call any method with JSON params.
    Call {
        method: String,
        #[arg(default_value = "{}")]
        params: String,
    },
}

fn parse_timeout(s: &str) -> Result<Duration, String> {
    let secs: f64 = s.parse().map_err(|e| format!("{e}"))?;
    Duration::try_from_secs_f64(secs)
        .ok()
        .filter(|d| !d.is_zero())
        .ok_or_else(|| "must be a positive number of seconds".into())
}

struct Conn {
    reader: BufReader<UnixStream>,
    next_id: u64,
}

impl Conn {
    fn open(path: &Path, timeout: Duration) -> Result<Self, String> {
        let stream =
            UnixStream::connect(path).map_err(|e| format!("connect {}: {e}", path.display()))?;
        stream
            .set_read_timeout(Some(timeout))
            .map_err(|e| e.to_string())?;
        Ok(Self {
            reader: BufReader::new(stream),
            next_id: 1,
        })
    }

    fn call(&mut self, method: &str, params: Value) -> Result<Value, String> {
        let id = self.next_id;
        self.next_id += 1;
        let mut line = json!({ "id": id, "method": method, "params": params }).to_string();
        line.push('\n');
        self.reader
            .get_mut()
            .write_all(line.as_bytes())
            .map_err(|e| e.to_string())?;
        let mut answer = String::new();
        let read = self
            .reader
            .read_line(&mut answer)
            .map_err(|e| format!("{method}: no reply: {e}"))?;
        if read == 0 {
            return Err(format!(
                "{method}: ttymap closed the connection without a reply"
            ));
        }
        parse_reply(method, &answer)
    }

    fn fly(&mut self, method: &str, mut params: Value, mv: Move) -> Result<Value, String> {
        put(&mut params, "duration", mv.duration);
        params["wait"] = (!mv.no_wait).into();
        self.call(method, params)
    }
}

/// The `result` of a reply line, or its error as `METHOD: MESSAGE`.
fn parse_reply(method: &str, line: &str) -> Result<Value, String> {
    let mut answer: Value =
        serde_json::from_str(line).map_err(|e| format!("{method}: bad reply: {e}"))?;
    if let Some(err) = answer.get("error") {
        let msg = err.get("message").and_then(Value::as_str).unwrap_or("?");
        return Err(format!("{method}: {msg}"));
    }
    Ok(answer
        .get_mut("result")
        .map(Value::take)
        .unwrap_or_default())
}

fn put(params: &mut Value, key: &str, value: Option<impl Into<Value>>) {
    if let Some(v) = value {
        params[key] = v.into();
    }
}

/// The params `goto` sends for `place`: two numbers are `LON LAT`,
/// anything else a place name.
fn goto_params(place: &[String]) -> Value {
    if let [lon, lat] = place
        && let (Ok(lon), Ok(lat)) = (lon.parse::<f64>(), lat.parse::<f64>())
    {
        return json!({ "lon": lon, "lat": lat });
    }
    json!({ "query": place.join(" ") })
}

pub fn run(args: CtlArgs) -> Result<(), Box<dyn std::error::Error>> {
    let path = args
        .socket
        .or_else(default_socket_path)
        .ok_or("no --socket given and $XDG_RUNTIME_DIR is unset")?;
    let mut conn = Conn::open(&path, args.timeout)?;
    let result = match args.cmd {
        CtlCommand::State => conn.call("state", json!({}))?,
        CtlCommand::Stats => conn.call("stats", json!({}))?,
        CtlCommand::Goto {
            place,
            zoom,
            heading,
            pitch,
            mode,
            mv,
        } => {
            let mut params = goto_params(&place);
            put(&mut params, "zoom", zoom);
            put(&mut params, "heading", heading);
            put(&mut params, "pitch", pitch);
            put(&mut params, "mode", mode);
            conn.fly("goto", params, mv)?
        }
        CtlCommand::View { mode, mv } => conn.fly("camera", json!({ "mode": mode }), mv)?,
        CtlCommand::Turn { deg, mv } => conn.fly("camera", json!({ "turn": deg }), mv)?,
        CtlCommand::Pitch { deg, mv } => conn.fly("camera", json!({ "pitch": deg }), mv)?,
        CtlCommand::Zoom { z, mv } => conn.fly("camera", json!({ "zoom": z }), mv)?,
        CtlCommand::Wait {
            quiet_ms,
            timeout_ms,
        } => {
            let mut params = json!({});
            put(&mut params, "quiet_ms", quiet_ms);
            put(&mut params, "timeout_ms", timeout_ms);
            conn.call("wait", params)?
        }
        CtlCommand::Screen { json, png, output } => {
            let format = if png { "png" } else { "text" };
            let mut result = conn.call("screen", json!({ "format": format }))?;
            if let Some(path) = output {
                let png = result
                    .as_object_mut()
                    .and_then(|r| r.remove("png"))
                    .and_then(|v| v.as_str().map(str::to_owned))
                    .ok_or("screen: the reply has no png")?;
                let bytes = base64::engine::general_purpose::STANDARD
                    .decode(png)
                    .map_err(|e| format!("screen: bad png: {e}"))?;
                if path.as_os_str() == "-" {
                    return write_out(&mut std::io::stdout(), &bytes);
                }
                std::fs::write(&path, bytes)
                    .map_err(|e| format!("screen: write {}: {e}", path.display()))?;
                result["path"] = path.display().to_string().into();
            } else if !json {
                let text = result["text"].as_str().unwrap_or_default();
                return write_out(&mut std::io::stdout(), text.as_bytes());
            }
            result
        }
        CtlCommand::Say { text, seconds, .. } => {
            let mut params = json!({ "text": text.join(" ") });
            put(&mut params, "seconds", seconds);
            conn.call("say", params)?
        }
        CtlCommand::Send { command } => conn.call(
            "command",
            serde_json::from_str(&command).map_err(|e| format!("send: {e}"))?,
        )?,
        CtlCommand::Methods { json } => {
            let methods = conn.call("methods", json!({}))?;
            if !json {
                return write_out(&mut std::io::stdout(), list_methods(&methods).as_bytes());
            }
            methods
        }
        CtlCommand::Lua { code } => conn.call("lua", json!({ "code": code }))?,
        CtlCommand::Call { method, params } => conn.call(
            &method,
            serde_json::from_str(&params).map_err(|e| format!("call: params: {e}"))?,
        )?,
    };
    write_out(&mut std::io::stdout(), format!("{result}\n").as_bytes())
}

/// `methods`' reply as text: each method's name and params, then its doc.
fn list_methods(methods: &Value) -> String {
    let mut out = String::new();
    for m in methods.as_array().into_iter().flatten() {
        out += m["name"].as_str().unwrap_or("?");
        for (name, ty) in m["params"].as_object().into_iter().flatten() {
            out += &format!(" {name}:{}", ty.as_str().unwrap_or("?"));
        }
        out += &format!("\n    {}\n", m["doc"].as_str().unwrap_or_default());
    }
    out
}

/// Write `bytes`; a reader that went away early (`| head`) is not an error.
fn write_out(out: &mut impl Write, bytes: &[u8]) -> Result<(), Box<dyn std::error::Error>> {
    match out.write_all(bytes).and_then(|()| out.flush()) {
        Err(e) if e.kind() != std::io::ErrorKind::BrokenPipe => Err(e.into()),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reply_gives_its_result_or_its_error() {
        assert_eq!(
            parse_reply("state", r#"{"id":1,"result":{"zoom":3.0}}"#),
            Ok(json!({ "zoom": 3.0 }))
        );
        assert_eq!(
            parse_reply(
                "nope",
                r#"{"error":{"message":"unknown method \"nope\""},"id":1}"#
            ),
            Err("nope: unknown method \"nope\"".to_string())
        );
        assert!(parse_reply("state", "not json").is_err());
    }

    #[test]
    fn methods_lists_each_with_its_params_then_its_doc() {
        let methods = json!([
            { "name": "goto", "doc": "Fly there.", "params": { "lat": "number?", "mode": "\"2d\"|\"3d\"?" } },
            { "name": "state", "doc": "The camera.", "params": {} },
        ]);
        assert_eq!(
            list_methods(&methods),
            "goto lat:number? mode:\"2d\"|\"3d\"?\n    Fly there.\nstate\n    The camera.\n"
        );
    }

    #[test]
    fn goto_takes_two_numbers_as_lon_lat_and_anything_else_as_a_name() {
        let args = |s: &[&str]| s.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(
            goto_params(&args(&["139.76", "-35.5"])),
            json!({ "lon": 139.76, "lat": -35.5 })
        );
        assert_eq!(
            goto_params(&args(&["Tokyo", "Tower"])),
            json!({ "query": "Tokyo Tower" })
        );
        assert_eq!(
            goto_params(&args(&["7-Eleven"])),
            json!({ "query": "7-Eleven" })
        );
    }
}
