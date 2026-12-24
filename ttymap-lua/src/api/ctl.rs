//! `ttymap.ctl` — the control socket's (`--listen`) method table.
//!
//! `ttymap.ctl.handle(method, { doc = "...", params = { lon = "number?" } }, fn(params, reply))`
//! adds a method; a name already in the table, built in or not, is an
//! error. A param's type is `number`, `integer`, `string`, `boolean`,
//! `any` or a choice of strings (`"2d"|"3d"`), and a trailing `?` makes
//! it optional. [`CtlHandlers::check`] holds every request to its
//! method's params before anyone sees it.
//!
//! The host calls the handler with the params as a Lua table and a
//! `reply` function, which the handler calls exactly once, now or from
//! a later callback: `reply(result)` answers with a JSON-encodable
//! value, `reply(nil, err)` with an error. A handler that raises
//! answers with the error.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::mpsc::Sender;

use mlua::{Function, Lua, RegistryKey, Table};
use serde_json::{Map, Value, json};
use ttymap_tui::app_event::ControlReply;

use super::json::{json_to_lua, lua_to_json};
use crate::plugin_stats::{Charge, Part, PluginStats};

/// A method's name, doc, and params with their types.
type Spec = (
    &'static str,
    &'static str,
    &'static [(&'static str, &'static str)],
);

/// The methods the App answers itself.
const BUILT_IN: &[Spec] = &[
    (
        "command",
        "Run a UserCommand, e.g. {\"type\":\"Map\",\"args\":\"PanLeft\"}.",
        &[("type", "string"), ("args", "any?")],
    ),
    (
        "lua",
        "Run Lua in the app and answer with what it returns (needs --listen-lua).",
        &[("code", "string")],
    ),
    ("methods", "Every method with its doc and params.", &[]),
    (
        "screen",
        "What is on screen: its text, or a base64 PNG, and the place names still shown.",
        &[("format", "\"text\"|\"png\"?")],
    ),
    (
        "stats",
        "Lua time per frame: the tick, each on_tick subscriber, and each plugin with what it drew; \
         and the frames drawn in the last second with the engine's time for them.",
        &[],
    ),
    (
        "state",
        "The camera, who drives it (user, flight or follow), the size in cells, and whether \
         the view is still moving or loading.",
        &[],
    ),
    (
        "wait",
        "Answer once the camera rests (no flight or follower drives it) and its frame has every \
         tile, or no frame has come for quiet_ms.",
        &[("quiet_ms", "integer?"), ("timeout_ms", "integer?")],
    ),
];

enum Ty {
    Number,
    Integer,
    String,
    Boolean,
    Any,
    OneOf(Vec<String>),
}

struct Param {
    ty: Ty,
    optional: bool,
    spec: String,
}

impl Param {
    fn parse(spec: &str) -> Result<Self, String> {
        let (body, optional) = match spec.strip_suffix('?') {
            Some(body) => (body, true),
            None => (spec, false),
        };
        let ty = match body {
            "number" => Ty::Number,
            "integer" => Ty::Integer,
            "string" => Ty::String,
            "boolean" => Ty::Boolean,
            "any" => Ty::Any,
            _ if body.starts_with('"') => Ty::OneOf(
                body.split('|')
                    .map(|s| {
                        s.strip_prefix('"')
                            .and_then(|s| s.strip_suffix('"'))
                            .filter(|s| !s.contains('"'))
                            .map(str::to_owned)
                    })
                    .collect::<Option<_>>()
                    .ok_or_else(|| format!("bad type {spec:?}"))?,
            ),
            _ => return Err(format!("unknown type {spec:?}")),
        };
        Ok(Self {
            ty,
            optional,
            spec: spec.to_owned(),
        })
    }

    fn accepts(&self, v: &Value) -> bool {
        match &self.ty {
            Ty::Number => v.is_number(),
            Ty::Integer => v.is_i64() || v.is_u64(),
            Ty::String => v.is_string(),
            Ty::Boolean => v.is_boolean(),
            Ty::Any => true,
            Ty::OneOf(choices) => v.as_str().is_some_and(|s| choices.iter().any(|c| c == s)),
        }
    }

    fn expected(&self) -> String {
        match &self.ty {
            Ty::Number => "a number".into(),
            Ty::Integer => "an integer".into(),
            Ty::String => "a string".into(),
            Ty::Boolean => "true or false".into(),
            Ty::Any => "anything".into(),
            Ty::OneOf(choices) => choices
                .iter()
                .map(|c| format!("{c:?}"))
                .collect::<Vec<_>>()
                .join(" or "),
        }
    }
}

struct Method {
    doc: String,
    params: BTreeMap<String, Param>,
    /// None for a method the App answers itself.
    handler: Option<RegistryKey>,
    charge: Option<Charge>,
}

pub struct CtlHandlers {
    lua: RefCell<Option<Lua>>,
    plugins: RefCell<Option<Rc<PluginStats>>>,
    methods: RefCell<BTreeMap<String, Method>>,
}

impl Default for CtlHandlers {
    fn default() -> Self {
        let methods = BUILT_IN
            .iter()
            .map(|(name, doc, params)| {
                let params = params
                    .iter()
                    .map(|(p, spec)| (p.to_string(), Param::parse(spec).expect("built-in spec")))
                    .collect();
                (
                    name.to_string(),
                    Method {
                        doc: doc.to_string(),
                        params,
                        handler: None,
                        charge: None,
                    },
                )
            })
            .collect();
        Self {
            lua: RefCell::default(),
            plugins: RefCell::default(),
            methods: RefCell::new(methods),
        }
    }
}

impl CtlHandlers {
    /// `params` as `method` takes them, an absent one as `{}`, or why
    /// the request can't be run.
    pub fn check(&self, method: &str, params: Value) -> Result<Value, String> {
        let methods = self.methods.borrow();
        let spec = methods
            .get(method)
            .ok_or_else(|| format!("unknown method {method:?}"))?;
        let params = match params {
            Value::Null => Map::new(),
            Value::Object(map) => map,
            _ => return Err("params must be an object".into()),
        };
        for (name, value) in &params {
            let param = spec
                .params
                .get(name)
                .ok_or_else(|| format!("unknown param {name:?}"))?;
            if !value.is_null() && !param.accepts(value) {
                return Err(format!("{name} must be {}", param.expected()));
            }
        }
        if let Some((name, _)) = spec
            .params
            .iter()
            .find(|(name, p)| !p.optional && params.get(*name).is_none_or(Value::is_null))
        {
            return Err(format!("{name} is missing"));
        }
        Ok(Value::Object(params))
    }

    /// Every method, built in or from Lua, by name: `{ name, doc, params }`.
    pub fn methods(&self) -> Value {
        self.methods
            .borrow()
            .iter()
            .map(|(name, m)| {
                let params: Map<String, Value> = m
                    .params
                    .iter()
                    .map(|(p, param)| (p.clone(), param.spec.clone().into()))
                    .collect();
                json!({ "name": name, "doc": m.doc, "params": params })
            })
            .collect()
    }

    /// Run `method`'s Lua handler. Returns the reply unused when it has none.
    pub fn call(
        &self,
        method: &str,
        params: &Value,
        reply: Sender<ControlReply>,
    ) -> Result<(), Sender<ControlReply>> {
        let lua = self.lua.borrow().clone();
        let Some(lua) = lua else { return Err(reply) };
        let (handler, charge) = match self.methods.borrow().get(method) {
            Some(Method {
                handler: Some(key),
                charge,
                ..
            }) => (lua.registry_value::<Function>(key), charge.clone()),
            _ => return Err(reply),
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
            match charge {
                Some(charge) => charge.run(|| handler.call::<()>((params, reply_fn))),
                None => handler.call::<()>((params, reply_fn)),
            }
        })();
        if let Err(e) = result
            && let Some(tx) = slot.borrow_mut().take()
        {
            let _ = tx.send(Err(e.to_string()));
        }
        Ok(())
    }

    pub(crate) fn lua(&self) -> Option<Lua> {
        self.lua.borrow().clone()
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

    fn add(&self, lua: &Lua, name: String, spec: Table, f: Function) -> mlua::Result<()> {
        let err = |msg: &str| mlua::Error::runtime(format!("ctl.handle({name:?}): {msg}"));
        if self.methods.borrow().contains_key(&name) {
            return Err(err("a method by that name is already registered"));
        }
        super::args::check_keys(&spec, &format!("ctl.handle({name:?})"), &["doc", "params"])?;
        let doc = spec
            .get::<Option<String>>("doc")?
            .ok_or_else(|| err("spec.doc must be a string"))?;
        let mut params = BTreeMap::new();
        if let Some(table) = spec.get::<Option<Table>>("params")? {
            for pair in table.pairs::<mlua::Value, mlua::Value>() {
                let (p, ty) = pair?;
                let (Some(p), Some(ty)) = (p.as_string(), ty.as_string()) else {
                    return Err(err("spec.params must map names to type strings"));
                };
                let (p, ty) = (p.to_str()?.to_string(), ty.to_str()?.to_string());
                let param = Param::parse(&ty).map_err(|e| err(&format!("params.{p}: {e}")))?;
                params.insert(p, param);
            }
        }
        let charge = self
            .plugins
            .borrow()
            .as_ref()
            .map(|p| p.charge_for(p.caller(lua, Some(&f)), Part::Ctl));
        let handler = Some(lua.create_registry_value(f)?);
        self.methods.borrow_mut().insert(
            name,
            Method {
                doc,
                params,
                handler,
                charge,
            },
        );
        Ok(())
    }
}

pub(super) fn build_ctl_table(
    lua: &Lua,
    handlers: Rc<CtlHandlers>,
    plugins: Rc<PluginStats>,
) -> mlua::Result<Table> {
    *handlers.lua.borrow_mut() = Some(lua.clone());
    *handlers.plugins.borrow_mut() = Some(plugins);
    let ctl = lua.create_table()?;
    ctl.set(
        "handle",
        lua.create_function(move |lua, (name, spec, f): (String, Table, Function)| {
            handlers.add(lua, name, spec, f)
        })?,
    )?;
    Ok(ctl)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn handlers(code: &str) -> (Lua, Rc<CtlHandlers>) {
        let lua = Lua::new();
        let handlers = Rc::new(CtlHandlers::default());
        let ctl = build_ctl_table(&lua, handlers.clone(), Rc::default()).unwrap();
        lua.globals().set("ctl", ctl).unwrap();
        lua.load(code).exec().unwrap();
        (lua, handlers)
    }

    const FLY: &str = r#"
        ctl.handle("fly", {
            doc = "Fly.",
            params = { lon = "number?", lat = "number", mode = '"2d"|"3d"?', n = "integer?", wait = "boolean?" },
        }, function(params, reply) reply(params) end)
    "#;

    #[test]
    fn check_holds_params_to_their_types() {
        let (_lua, h) = handlers(FLY);
        let ok = |params| h.check("fly", params);
        assert_eq!(ok(json!({ "lat": 1 })), Ok(json!({ "lat": 1 })));
        assert_eq!(
            ok(json!({ "lat": 1.5, "lon": null, "mode": "3d", "n": 2, "wait": true })),
            Ok(json!({ "lat": 1.5, "lon": null, "mode": "3d", "n": 2, "wait": true }))
        );
        assert_eq!(
            ok(json!({ "lat": "x" })),
            Err("lat must be a number".into())
        );
        assert_eq!(
            ok(json!({ "lat": 1, "mode": "4d" })),
            Err(r#"mode must be "2d" or "3d""#.into())
        );
        assert_eq!(
            ok(json!({ "lat": 1, "n": 1.5 })),
            Err("n must be an integer".into())
        );
        assert_eq!(
            ok(json!({ "lat": 1, "wait": 1 })),
            Err("wait must be true or false".into())
        );
        assert_eq!(ok(json!({})), Err("lat is missing".into()));
        assert_eq!(ok(json!({ "lat": null })), Err("lat is missing".into()));
        assert_eq!(
            ok(json!({ "lat": 1, "alt": 2 })),
            Err("unknown param \"alt\"".into())
        );
        assert_eq!(ok(json!([1])), Err("params must be an object".into()));
        assert_eq!(h.check("state", Value::Null), Ok(json!({})));
        assert_eq!(
            h.check("nope", Value::Null),
            Err("unknown method \"nope\"".into())
        );
    }

    #[test]
    fn a_name_is_registered_once() {
        let (lua, _h) = handlers(FLY);
        for name in ["fly", "state", "methods"] {
            let err = lua
                .load(format!(
                    r#"ctl.handle("{name}", {{ doc = "" }}, function() end)"#
                ))
                .exec()
                .unwrap_err()
                .to_string();
            assert!(err.contains("already registered"), "{name}: {err}");
        }
    }

    #[test]
    fn a_bad_spec_is_an_error() {
        let (lua, _h) = handlers("");
        for spec in [
            "{}",
            r#"{ doc = "", params = { x = "num" } }"#,
            r#"{ doc = "", params = { x = '"a"|b' } }"#,
            r#"{ doc = "", params = { "number" } }"#,
        ] {
            let code = format!(r#"ctl.handle("m", {spec}, function() end)"#);
            assert!(lua.load(&code).exec().is_err(), "{spec} was taken");
        }
    }

    #[test]
    fn methods_lists_the_built_ins_and_lua_handlers_alike() {
        let (_lua, h) = handlers(FLY);
        let methods = h.methods();
        let names: Vec<_> = methods
            .as_array()
            .unwrap()
            .iter()
            .map(|m| m["name"].as_str().unwrap())
            .collect();
        assert_eq!(
            names,
            [
                "command", "fly", "lua", "methods", "screen", "state", "stats", "wait"
            ]
        );
        assert_eq!(
            methods[1],
            json!({
                "name": "fly",
                "doc": "Fly.",
                "params": { "lat": "number", "lon": "number?", "mode": "\"2d\"|\"3d\"?", "n": "integer?", "wait": "boolean?" },
            })
        );
        assert_eq!(
            methods[4]["params"],
            json!({ "format": "\"text\"|\"png\"?" })
        );
    }
}
