//! `ttymap.api.ctl` — methods the control socket (`--listen`) can call.
//!
//! `ttymap.api.ctl.handle(method, fn(params, reply))` registers a
//! handler; a later call with the same name replaces it. The host
//! calls it with the request's params as a Lua table and a `reply`
//! function, which the handler calls exactly once, now or from a later
//! callback: `reply(result)` answers with a JSON-encodable value,
//! `reply(nil, err)` with an error. A handler that raises answers with
//! the error.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::mpsc::Sender;

use mlua::{Function, Lua, RegistryKey, Table};
use ttymap_tui::app_event::ControlReply;

use super::json::{json_to_lua, lua_to_json};

#[derive(Default)]
pub struct CtlHandlers {
    lua: RefCell<Option<Lua>>,
    handlers: RefCell<HashMap<String, RegistryKey>>,
}

impl CtlHandlers {
    /// Run `method`'s handler. Returns the reply unused when no handler has that name.
    pub fn call(
        &self,
        method: &str,
        params: &serde_json::Value,
        reply: Sender<ControlReply>,
    ) -> Result<(), Sender<ControlReply>> {
        let lua = self.lua.borrow().clone();
        let Some(lua) = lua else { return Err(reply) };
        let handler = match self.handlers.borrow().get(method) {
            Some(key) => lua.registry_value::<Function>(key),
            None => return Err(reply),
        };
        let slot = Rc::new(RefCell::new(Some(reply)));
        let result = (|| -> mlua::Result<()> {
            let handler = handler?;
            let params = json_to_lua(&lua, params)?;
            let reply_fn = {
                let slot = slot.clone();
                lua.create_function(move |_, (value, err): (mlua::Value, Option<String>)| {
                    let Some(tx) = slot.borrow_mut().take() else {
                        return Err(mlua::Error::runtime("ctl: reply called twice"));
                    };
                    let answer = match err {
                        Some(e) => Err(e),
                        None => lua_to_json(&value).map_err(|e| e.to_string()),
                    };
                    let _ = tx.send(answer);
                    Ok(())
                })?
            };
            handler.call::<()>((params, reply_fn))
        })();
        if let Err(e) = result
            && let Some(tx) = slot.borrow_mut().take()
        {
            let _ = tx.send(Err(e.to_string()));
        }
        Ok(())
    }

    /// Run a Lua chunk and answer with what it returns.
    pub fn eval(&self, code: &str) -> ControlReply {
        let lua = self.lua.borrow().clone();
        let lua = lua.ok_or("lua: no Lua runtime")?;
        let value: mlua::Value = lua
            .load(code)
            .set_name("=ctl")
            .eval()
            .map_err(|e| e.to_string())?;
        lua_to_json(&value).map_err(|e| e.to_string())
    }
}

pub(super) fn build_ctl_table(lua: &Lua, handlers: Rc<CtlHandlers>) -> mlua::Result<Table> {
    *handlers.lua.borrow_mut() = Some(lua.clone());
    let ctl = lua.create_table()?;
    ctl.set(
        "handle",
        lua.create_function(move |lua, (method, f): (String, Function)| {
            let key = lua.create_registry_value(f)?;
            handlers.handlers.borrow_mut().insert(method, key);
            Ok(())
        })?,
    )?;
    Ok(ctl)
}
