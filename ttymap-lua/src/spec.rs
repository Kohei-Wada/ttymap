//! A plugin's spec files for `ttymap test`: `describe` and `it` collect
//! the tests, and each test runs as a coroutine that yields what it
//! asks of ttymap through `ttymap.test` to the caller, which owns the
//! App and answers it.

use std::path::Path;

use mlua::{Function, Lua, MultiValue, Table, Thread, ThreadStatus, Value};
use ttymap_engine::shared::http::FetchError;
use ttymap_shared::key::{KeyCode, KeyEvent, KeyModifiers, parse_key_binding};

use crate::LuaHandle;

/// What a running test asks of ttymap.
#[derive(Debug, PartialEq)]
pub enum Ask {
    /// Press these keys, each followed by one frame.
    Keys(Vec<KeyEvent>),
    /// Let go of these keys, each followed by one frame.
    Release(Vec<KeyEvent>),
    /// Run `frames` frames, each `dt` seconds apart.
    Step { frames: u32, dt: f64 },
    /// The screen's text, for the next [`SpecRun::resume`].
    Screen,
}

/// Where a test stands after a resume.
#[derive(Debug, PartialEq)]
pub enum Turn {
    Ask(Ask),
    /// Passed, or failed and why.
    Done(Result<(), String>),
}

const COLLECT: &str = r#"
local chunk = ...
local tests, prefix = {}, {}
function describe(name, fn)
    prefix[#prefix + 1] = name
    fn()
    prefix[#prefix] = nil
end
function it(name, fn)
    prefix[#prefix + 1] = name
    tests[#tests + 1] = { name = table.concat(prefix, " "), fn = fn }
    prefix[#prefix] = nil
end
chunk()
return tests
"#;

/// One test running.
pub struct SpecRun {
    lua: Lua,
    thread: Thread,
}

impl LuaHandle {
    /// The names of the tests in `file`, read as chunk `name`.
    pub fn spec_names(&self, file: &Path, name: &str) -> Result<Vec<String>, String> {
        let lua = self.lua().ok_or("no Lua runtime")?;
        collect(&lua, file, name)?
            .into_iter()
            .map(|t| t.get::<String>("name").map_err(|e| e.to_string()))
            .collect()
    }

    /// Start test `index` of `file`; nothing of it runs before the first
    /// [`SpecRun::resume`].
    pub fn start_spec(&self, file: &Path, name: &str, index: usize) -> Result<SpecRun, String> {
        let lua = self.lua().ok_or("no Lua runtime")?;
        let test = collect(&lua, file, name)?
            .into_iter()
            .nth(index)
            .ok_or_else(|| format!("{name} has no test {}", index + 1))?;
        let thread = test
            .get::<Function>("fn")
            .and_then(|f| lua.create_thread(f))
            .map_err(|e| e.to_string())?;
        crate::fault::keep(&lua);
        Ok(SpecRun { lua, thread })
    }
}

fn collect(lua: &Lua, file: &Path, name: &str) -> Result<Vec<Table>, String> {
    let source = std::fs::read(file).map_err(|e| format!("{}: {e}", file.display()))?;
    let chunk = lua
        .load(source)
        .set_name(format!("@{name}"))
        .into_function()
        .map_err(|e| crate::fault::brief(&e))?;
    let tests: Table = lua
        .load(COLLECT)
        .set_name("=ttymap test")
        .call(chunk)
        .map_err(|e| crate::fault::brief(&e))?;
    tests
        .sequence_values::<Table>()
        .collect::<mlua::Result<_>>()
        .map_err(|e| e.to_string())
}

impl SpecRun {
    /// Run the test until it asks something or ends. `screen` answers an
    /// [`Ask::Screen`]. An error a callback raised, or a request no saved
    /// answer matched, since the last resume ends the test.
    pub fn resume(&mut self, screen: Option<String>) -> Turn {
        let mut args = MultiValue::new();
        if let Some(text) = screen {
            match self.lua.create_string(text) {
                Ok(s) => args.push_back(Value::String(s)),
                Err(e) => return Turn::Done(Err(e.to_string())),
            }
        }
        loop {
            if let Err(why) = self.check() {
                return Turn::Done(Err(why));
            }
            let values = match self.thread.resume::<MultiValue>(args) {
                Ok(values) => values,
                Err(e) => return Turn::Done(Err(why(&e))),
            };
            if self.thread.status() != ThreadStatus::Resumable {
                return Turn::Done(self.check());
            }
            args = MultiValue::new();
            match self.ask(values) {
                Ok(Some(ask)) => return Turn::Ask(ask),
                Ok(None) => {}
                Err(why) => return Turn::Done(Err(why)),
            }
        }
    }

    fn check(&self) -> Result<(), String> {
        let mut why = crate::fault::take_kept(&self.lua);
        if let Some(saved) = crate::api::http::saved() {
            why.extend(
                saved
                    .take_unanswered()
                    .into_iter()
                    .map(|url| format!("no saved answer for {url}")),
            );
        }
        // A callback that fails every frame is told once.
        let mut seen = std::collections::HashSet::new();
        why.retain(|w| seen.insert(w.clone()));
        if why.is_empty() {
            Ok(())
        } else {
            Err(why.join("\n"))
        }
    }

    /// What a yield asks; `None` for what is answered here.
    fn ask(&self, values: MultiValue) -> Result<Option<Ask>, String> {
        let module: Option<Table> = self
            .lua
            .globals()
            .get::<Table>("package")
            .and_then(|p| p.get::<Table>("loaded"))
            .and_then(|l| l.get("ttymap.test"))
            .ok();
        let mut values = values.into_iter();
        let from_test =
            matches!((values.next(), &module), (Some(Value::Table(t)), Some(m)) if t == *m);
        if !from_test {
            return Err("the test yielded outside ttymap.test".into());
        }
        let op = values
            .next()
            .and_then(|v| v.as_string().map(|s| s.to_string_lossy()));
        let rest: Vec<Value> = values.collect();
        match op.as_deref() {
            Some("keys") => Ok(Some(Ask::Keys(keys_in(&rest)))),
            Some("release") => Ok(Some(Ask::Release(keys_in(&rest)))),
            Some("ground") => {
                let metres = match rest.first() {
                    Some(Value::Integer(n)) => *n as f64,
                    Some(Value::Number(n)) => *n,
                    _ => return Err("ttymap.test.ground: metres is a finite number".into()),
                };
                self.lua
                    .set_app_data(crate::api::world::Ground(metres as f32));
                Ok(None)
            }
            Some("step") => {
                let frames = rest.first().and_then(Value::as_integer).unwrap_or(1);
                let dt = match rest.get(1) {
                    Some(Value::Integer(n)) => *n as f64,
                    Some(Value::Number(n)) => *n,
                    _ => 1.0 / 60.0,
                };
                Ok(Some(Ask::Step {
                    frames: u32::try_from(frames).map_err(|e| format!("ttymap.test.step: {e}"))?,
                    dt,
                }))
            }
            Some("screen") => Ok(Some(Ask::Screen)),
            Some("http") => {
                let part = rest
                    .first()
                    .and_then(|v| v.as_string().map(|s| s.to_string_lossy()))
                    .unwrap_or_default();
                let answer = match rest.get(1) {
                    Some(Value::String(body)) => Ok(body.as_bytes().to_vec()),
                    Some(Value::Integer(status)) => Err(FetchError::Http(
                        u16::try_from(*status).map_err(|e| format!("ttymap.test.http: {e}"))?,
                    )),
                    _ => return Err("ttymap.test.http: answer is a body or an HTTP status".into()),
                };
                crate::api::http::answer_from_saved().add(part, answer);
                Ok(None)
            }
            other => Err(format!("ttymap.test: nothing is called {other:?}")),
        }
    }
}

/// Why a test stopped: an `error` or `assert` message whole, else the
/// first line led by where Lua called the API that failed.
fn why(err: &mlua::Error) -> String {
    match err {
        mlua::Error::RuntimeError(text) => {
            let text = text.split("\nstack traceback:").next().unwrap_or_default();
            text.to_string()
        }
        _ => crate::fault::brief(err),
    }
}

fn keys_in(values: &[Value]) -> Vec<KeyEvent> {
    values
        .iter()
        .filter_map(|v| v.as_string().map(|s| s.to_string_lossy()))
        .flat_map(|s| keys_of(&s))
        .collect()
}

/// `s` as a key name, or as text typed a letter at a time.
fn keys_of(s: &str) -> Vec<KeyEvent> {
    match parse_key_binding(s) {
        Some(k) => vec![KeyEvent::new(k.code, k.modifiers)],
        None => s
            .chars()
            .map(|c| KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE))
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_name_is_one_key_and_other_text_is_typed() {
        assert_eq!(
            keys_of("C-j"),
            vec![KeyEvent::new(KeyCode::Char('j'), KeyModifiers::CONTROL)]
        );
        assert_eq!(
            keys_of("Enter"),
            vec![KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)]
        );
        assert_eq!(
            keys_of("Go"),
            vec![
                KeyEvent::new(KeyCode::Char('G'), KeyModifiers::NONE),
                KeyEvent::new(KeyCode::Char('o'), KeyModifiers::NONE),
            ]
        );
    }
}
