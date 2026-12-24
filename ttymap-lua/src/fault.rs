//! A Lua callback that raises: the host logs it every time and shows
//! it once per callback as an error notification naming the file and
//! line, so a broken plugin is seen without `--log`.

use std::cell::RefCell;
use std::collections::HashMap;
use std::collections::hash_map::Entry;

use mlua::{Function, Lua};
use ttymap_shared::event::{Event, Level};
use ttymap_tui::compositor::op::{Op, OpsBuffer};

struct Faults {
    ops: OpsBuffer,
    /// The callbacks already shown, by their Lua address; held, so a
    /// collected one's address is not taken by a new callback.
    shown: RefCell<HashMap<usize, Function>>,
    /// Every error raised, kept for `ttymap test` once [`keep`] asks.
    kept: RefCell<Option<Vec<String>>>,
}

/// Show callback errors raised in `lua` through `ops`.
pub(crate) fn install(lua: &Lua, ops: OpsBuffer) {
    lua.set_app_data(Faults {
        ops,
        shown: RefCell::default(),
        kept: RefCell::default(),
    });
}

/// Keep every callback error raised in `lua` from now, for [`take_kept`].
pub(crate) fn keep(lua: &Lua) {
    if let Some(faults) = lua.app_data_ref::<Faults>() {
        faults.kept.borrow_mut().get_or_insert_with(Vec::new);
    }
}

/// The callback errors kept since the last call.
pub(crate) fn take_kept(lua: &Lua) -> Vec<String> {
    lua.app_data_ref::<Faults>()
        .and_then(|f| f.kept.borrow_mut().as_mut().map(std::mem::take))
        .unwrap_or_default()
}

/// Log `err`, which `f` raised while `what` ran, and notify it the
/// first time `f` fails.
pub(crate) fn report(lua: &Lua, f: &Function, what: &str, err: &mlua::Error) {
    log::warn!("lua: {what} failed: {err}");
    let Some(faults) = lua.app_data_ref::<Faults>() else {
        return;
    };
    if let Some(kept) = faults.kept.borrow_mut().as_mut() {
        kept.push(brief(err));
    }
    if let Entry::Vacant(e) = faults.shown.borrow_mut().entry(f.to_pointer() as usize) {
        e.insert(f.clone());
        faults.ops.borrow_mut().push(Op::Publish(Event::Notify {
            message: brief(err),
            level: Level::Error,
        }));
    }
}

/// The first line of `err`, led by the file and line of the Lua code
/// that raised it: its own for `error()`, else the innermost Lua
/// frame of the traceback, where Lua called the API that failed.
pub(crate) fn brief(err: &mlua::Error) -> String {
    let mut cause = err;
    let mut at = None;
    while let mlua::Error::CallbackError {
        traceback,
        cause: inner,
    } = cause
    {
        at = at.or_else(|| lua_frame(traceback));
        cause = inner;
    }
    let text = cause.to_string();
    let line = text.lines().next().unwrap_or_default();
    let line = line.strip_prefix("runtime error: ").unwrap_or(line);
    match at {
        Some(at) if !has_location(line) => format!("{at}: {line}"),
        _ => line.to_string(),
    }
}

/// `file:line` of the first Lua (not `[C]`) frame in `traceback`.
fn lua_frame(traceback: &str) -> Option<String> {
    traceback
        .lines()
        .skip_while(|l| !l.starts_with("stack traceback:"))
        .skip(1)
        .map(str::trim)
        .filter(|l| !l.starts_with('['))
        .find_map(|l| {
            let mut parts = l.splitn(3, ':');
            let (file, line) = (parts.next()?, parts.next()?);
            (!file.is_empty() && line.parse::<u32>().is_ok()).then(|| format!("{file}:{line}"))
        })
}

/// Whether `line` starts with `file:line:`.
fn has_location(line: &str) -> bool {
    let mut parts = line.splitn(3, ':');
    matches!(
        (parts.next(), parts.next(), parts.next()),
        (Some(file), Some(n), Some(_)) if !file.is_empty() && !file.contains(' ') && n.parse::<u32>().is_ok()
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn failing(code: &str) -> (Lua, Function, mlua::Error) {
        let lua = Lua::new();
        lua.globals()
            .set(
                "api",
                lua.create_function(|_, ()| -> mlua::Result<()> {
                    Err(mlua::Error::runtime("api: lat must be within -90..90"))
                })
                .unwrap(),
            )
            .unwrap();
        let f: Function = lua.load(code).set_name("@plugin/foo.lua").eval().unwrap();
        let err = f.call::<()>(()).unwrap_err();
        (lua, f, err)
    }

    #[test]
    fn brief_names_the_file_and_line() {
        let (_, _, err) = failing("return function()\n  error('boom')\nend");
        assert_eq!(brief(&err), "plugin/foo.lua:2: boom");
        let (_, _, err) = failing("return function()\n\n  api()\nend");
        assert_eq!(
            brief(&err),
            "plugin/foo.lua:3: api: lat must be within -90..90"
        );
        let (_, _, err) = failing("return function()\n  local t = nil\n  return t.x\nend");
        assert!(
            brief(&err).starts_with("plugin/foo.lua:3: attempt to index"),
            "{}",
            brief(&err)
        );
    }

    #[test]
    fn a_callback_is_shown_once() {
        let (lua, f, err) = failing("return function() error('boom') end");
        let ops = ttymap_tui::compositor::op::new_ops_buffer();
        install(&lua, ops.clone());
        report(&lua, &f, "tick", &err);
        report(&lua, &f, "tick", &err);
        let g: Function = lua
            .load("return function() error('other') end")
            .set_name("@plugin/bar.lua")
            .eval()
            .unwrap();
        let err = g.call::<()>(()).unwrap_err();
        report(&lua, &g, "tick", &err);
        let messages: Vec<String> = ops
            .borrow_mut()
            .drain(..)
            .map(|op| match op {
                Op::Publish(Event::Notify { message, level }) => {
                    assert_eq!(level, Level::Error);
                    message
                }
                _ => panic!("expected a notification"),
            })
            .collect();
        assert_eq!(
            messages,
            ["plugin/foo.lua:1: boom", "plugin/bar.lua:1: other"]
        );
    }
}
