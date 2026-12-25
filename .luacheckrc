std = "lua54"
-- Writable: init.lua sets ttymap.opt, and ttymap.window and ttymap.ctl gain functions in Lua.
globals = { "ttymap" }
-- StyLua owns the layout; the lines it leaves long are comments.
max_line_length = false

files["runtime/lua/ttymap/_meta.lua"] = {
    -- Declarations for lua-language-server: bodies are empty and the classes are only named.
    ignore = { "212", "241" },
    globals = { "describe", "it" },
}
-- Swaps `require` while the user's init.lua runs.
files["runtime/lua/ttymap/user_config.lua"] = { globals = { "require" } }
-- Spec files run under `ttymap test`, which defines these.
files["plugins/test"] = { read_globals = { "describe", "it" } }
-- The flight's specs share their stand-ins in tps_stub.lua as globals.
files["plugins/test/tps_*.lua"] = { ignore = { "111", "112", "113" } }
