//! `ttymap.api.window.open(spec)` / `ttymap.api.palette.open(spec)`
//! -> `OpsCloseHandle` — Lua-facing handle to one compositor stack
//! entry: `close()` (idempotent) and `show()`.
//!
//! The handle holds a reserved [`CardId`] and a clone of the
//! Lua subsystem's shared [`OpsBuffer`]. `close()` enqueues an
//! [`Op::Close`] keyed by the id; the App drains the buffer per
//! iteration and pops the matching component via
//! [`ttymap_tui::compositor::Compositor::close_by_id`].

use std::sync::Arc;
use std::sync::atomic::Ordering;

use mlua::UserData;

use crate::host::LuaHostShared;

use ttymap_tui::compositor::CardId;
use ttymap_tui::compositor::op::{Op, OpsBuffer};

/// Lua-facing handle returned by `ttymap.api.window.open(...)` and
/// `ttymap.api.palette.open(...)`. Idempotent `:close()` — pushing
/// two `Op::Close(id)` for the same id is harmless (the second
/// `close_by_id` call is a no-op once the component is already off
/// the stack). `:show()` brings the windows back when they are hidden,
/// with this one focused, and returns whether they were.
pub struct OpsCloseHandle {
    id: CardId,
    ops: OpsBuffer,
    shared: Arc<LuaHostShared>,
}

impl OpsCloseHandle {
    /// Build a handle to the component with the supplied `id`.
    pub fn new(id: CardId, ops: OpsBuffer, shared: Arc<LuaHostShared>) -> Self {
        Self { id, ops, shared }
    }
}

impl UserData for OpsCloseHandle {
    fn add_methods<M: mlua::UserDataMethods<Self>>(methods: &mut M) {
        methods.add_method("close", |_, this, _: ()| {
            this.ops.borrow_mut().push(Op::Close(this.id));
            Ok(())
        });
        methods.add_method("show", |_, this, _: ()| {
            let hidden = this.shared.windows_hidden.load(Ordering::Relaxed);
            if hidden {
                this.ops.borrow_mut().push(Op::Show(this.id));
            }
            Ok(hidden)
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ttymap_tui::compositor::op::new_ops_buffer;

    #[test]
    fn close_enqueues_op_close_idempotent() {
        let ops = new_ops_buffer();
        let id = CardId::next();
        let lua = mlua::Lua::new();
        let ud = lua
            .create_userdata(OpsCloseHandle::new(id, ops.clone(), LuaHostShared::empty()))
            .unwrap();
        lua.load("local h = ...; h:close(); h:close()")
            .call::<()>(ud)
            .unwrap();
        let drained: Vec<Op> = std::mem::take(&mut *ops.borrow_mut());
        assert_eq!(drained.len(), 2, "two close() calls -> two ops queued");
        for op in drained {
            match op {
                Op::Close(got) => assert_eq!(got, id),
                other => panic!("expected Op::Close, got {:?}", other),
            }
        }
    }
}
