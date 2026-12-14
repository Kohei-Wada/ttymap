-- ttymap.user_config — Lua-side user init.lua loader.
--
-- The bundled `runtime/init.lua` calls `.load()` partway through
-- so the user's `~/.config/ttymap/init.lua` runs in the shared VM
-- with full API access (`ttymap.opt`, `ttymap.keymap`, `require` of
-- bundled / user plugins, etc.). Plugins that `ttymap.pack` fetches
-- load after it.
--
-- The host (Rust) does NOT resolve the user config path; this
-- module owns that responsibility, so the entry-point is
-- end-to-end Lua. XDG-style resolution: `$XDG_CONFIG_HOME/ttymap/init.lua`
-- if that env var is set, else `$HOME/.config/ttymap/init.lua`.
-- A user on macOS who wants `~/Library/Application Support` instead
-- can replace this lib (drop a copy at `~/.config/ttymap/lua/ttymap/user_config.lua`,
-- which takes priority via runtime-path layering).
--
-- Missing file = silent no-op. A Lua error stops the file where it
-- happened, goes to the host log, and shows as a notification naming
-- the file and line, so a broken user init.lua doesn't crash the host.

local M = {}

-- The directory `load()` reads `init.lua` from, or nil.
function M.config_dir()
    local xdg = os.getenv("XDG_CONFIG_HOME")
    if xdg and xdg ~= "" then
        return xdg .. "/ttymap"
    end
    local home = os.getenv("HOME")
    if home and home ~= "" then
        return home .. "/.config/ttymap"
    end
    return nil
end

local plain_require = require

-- `require` names no line of its own; this one names its caller's.
local function require_here(name)
    local result = table.pack(pcall(plain_require, name))
    if result[1] then return table.unpack(result, 2, result.n) end
    local err = result[2]
    if type(err) == "string" and not err:match("^[^\n]-:%d+:") then
        error(err, 2)
    end
    error(err, 0)
end

-- The first line of `err`, with paths shown from the config dir. For
-- a module that did not compile, its own error, which names its file
-- and line.
local function brief(err)
    local text = tostring(err)
    local line = text:match("^[^\n]*error loading module [^\n]*\n%s*([^\n]+)")
        or text:match("^[^\n]*")
    local dir = M.config_dir()
    if dir then line = line:gsub((dir .. "/"):gsub("%p", "%%%0"), "") end
    return (line:gsub(":$", ""))
end

-- Log `err`, which stopped the file at `path`, and notify it. The
-- bundled init.lua reports its errors here too.
function M.report(path, err)
    ttymap.log:warn("init.lua: " .. path .. " failed: " .. tostring(err))
    ttymap.notify(brief(err), { level = "error" })
end

-- Require `name` and hand the module to `use` if given. An error is
-- reported and skipped, so the rest of the bundled init.lua still runs.
function M.try(name, use)
    local ok, err = pcall(function()
        local module = plain_require(name)
        if use then use(module) end
    end)
    if not ok then M.report(package.searchpath(name, package.path) or name, err) end
end

function M.load()
    local dir = M.config_dir()
    if not dir then return end
    local path = dir .. "/init.lua"
    local f = io.open(path, "r")
    if not f then
        return  -- no user config, that's fine
    end
    local text, err = f:read("a")
    f:close()
    local chunk
    if text then
        -- Named "init.lua": Lua cuts a long path from the front of its messages.
        chunk, err = load(text, "@init.lua")
    end
    local ok = false
    if chunk then
        require = require_here
        ok, err = pcall(chunk)
        if require == require_here then require = plain_require end
    end
    if not ok then M.report(path, err) end
end

return M
