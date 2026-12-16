//! Namespaces (`ttymap.http`, `ttymap.map`, …): plain tables of
//! functions, called with a dot. Only things that hold state — a job, a
//! store, a handle, the per-frame `frame` — take a colon.

use std::rc::Rc;

use mlua::{FromLuaMulti, IntoLuaMulti, Lua, MultiValue, Table, Value};

/// Make each `(old, new)` name of `table`, known to Lua as `name`, an
/// error that names its new place, as `ttymap.api` does.
pub(crate) fn moved(
    lua: &Lua,
    table: &Table,
    name: &str,
    names: &[(&str, &str)],
) -> mlua::Result<()> {
    let to = lua.create_table_from(names.iter().copied())?;
    let setup: mlua::Function = lua
        .load(
            r#"
local t, name, to = ...
setmetatable(t, { __index = function(_, key)
    if to[key] then
        error(name .. "." .. key .. " is now " .. to[key] .. " (see docs/migrating.md)", 2)
    end
end })
"#,
        )
        .set_name("=ttymap.moved")
        .into_function()?;
    setup.call((table.clone(), name, to))
}

pub(crate) struct Namespace {
    table: Table,
    name: Rc<str>,
}

impl Namespace {
    /// A new namespace known to Lua as `name`, e.g. `ttymap.http`.
    pub(crate) fn new(lua: &Lua, name: &str) -> mlua::Result<Self> {
        Ok(Self::of(lua.create_table()?, name))
    }

    /// A namespace named `name` holding the functions `add` names over
    /// `this`, as its table.
    pub(crate) fn build<T: 'static>(
        lua: &Lua,
        name: &str,
        this: T,
        add: impl FnOnce(&mut Methods<'_, T>),
    ) -> mlua::Result<Table> {
        let ns = Self::new(lua, name)?;
        ns.methods(lua, this, add)?;
        Ok(ns.table)
    }

    /// `table`, known to Lua as `name`, as a namespace.
    pub(crate) fn of(table: Table, name: &str) -> Self {
        Self {
            table,
            name: name.into(),
        }
    }

    /// Make every function already in the table refuse a colon call.
    pub(crate) fn guard(self, lua: &Lua) -> mlua::Result<Table> {
        let functions = self
            .table
            .pairs::<String, Value>()
            .filter_map(|pair| match pair {
                Ok((key, Value::Function(f))) => Some(Ok((key, f))),
                Ok(_) => None,
                Err(e) => Some(Err(e)),
            })
            .collect::<mlua::Result<Vec<_>>>()?;
        for (key, f) in functions {
            self.add(lua, &key, move |_, args: MultiValue| {
                f.call::<MultiValue>(args)
            })?;
        }
        Ok(self.table)
    }

    /// Add `key`, called as `name.key(...)`. Called as `name:key(...)`
    /// it would get the namespace first, which is an error that names
    /// the dot.
    pub(crate) fn add<A, R, F>(&self, lua: &Lua, key: &str, f: F) -> mlua::Result<()>
    where
        A: FromLuaMulti,
        R: IntoLuaMulti,
        F: Fn(&Lua, A) -> mlua::Result<R> + 'static,
    {
        let me = self.table.to_pointer() as usize;
        let full = format!("{}.{key}", self.name);
        let function = lua.create_function(move |lua, args: MultiValue| {
            if let Some(Value::Table(t)) = args.front()
                && t.to_pointer() as usize == me
            {
                return Err(mlua::Error::runtime(format!(
                    "use {full}(...) with a dot, not a colon"
                )));
            }
            f(lua, A::from_lua_multi(args, lua)?)
        })?;
        self.table.set(key, function)
    }

    /// Add the functions `add` names, each of which also gets `this`.
    pub(crate) fn methods<T: 'static>(
        &self,
        lua: &Lua,
        this: T,
        add: impl FnOnce(&mut Methods<'_, T>),
    ) -> mlua::Result<()> {
        let mut methods = Methods {
            lua,
            ns: self,
            this: Rc::new(this),
            result: Ok(()),
        };
        add(&mut methods);
        methods.result
    }
}

/// What [`Namespace::methods`] hands out: `add_method` reads as it does
/// on a userdata, so a namespace keeps its functions' shape.
pub(crate) struct Methods<'a, T> {
    lua: &'a Lua,
    ns: &'a Namespace,
    this: Rc<T>,
    result: mlua::Result<()>,
}

impl<T: 'static> Methods<'_, T> {
    pub(crate) fn add_method<A, R, F>(&mut self, key: &str, f: F)
    where
        A: FromLuaMulti,
        R: IntoLuaMulti,
        F: Fn(&Lua, &T, A) -> mlua::Result<R> + 'static,
    {
        if self.result.is_err() {
            return;
        }
        let this = Rc::clone(&self.this);
        self.result = self
            .ns
            .add(self.lua, key, move |lua, args| f(lua, &this, args));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_colon_call_names_the_dot() {
        let lua = Lua::new();
        let ns = Namespace::new(&lua, "ttymap.json").unwrap();
        ns.add(&lua, "echo", |_, s: String| Ok(s)).unwrap();
        lua.globals().set("json", ns.table.clone()).unwrap();
        let s: String = lua.load(r#"return json.echo("x")"#).eval().unwrap();
        assert_eq!(s, "x");
        let err = lua
            .load(r#"return json:echo("x")"#)
            .eval::<String>()
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("use ttymap.json.echo(...) with a dot, not a colon"),
            "{err}"
        );
    }

    #[test]
    fn a_guarded_table_refuses_a_colon_call() {
        let lua = Lua::new();
        let t: Table = lua
            .load("{ open = function(spec) return spec.name end, n = 1 }")
            .eval()
            .unwrap();
        let t = Namespace::of(t, "ttymap.window").guard(&lua).unwrap();
        lua.globals().set("window", t).unwrap();
        let s: String = lua.load("return window.open{ name = 'x' }").eval().unwrap();
        assert_eq!(s, "x");
        let err = lua
            .load("return window:open{ name = 'x' }")
            .eval::<String>()
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("use ttymap.window.open(...) with a dot"),
            "{err}"
        );
    }
}
