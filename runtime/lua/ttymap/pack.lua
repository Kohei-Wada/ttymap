-- ttymap.pack — plugins that live in their own git repositories.
--
-- Declare them in init.lua; one that is not installed yet is fetched in
-- the background and loaded without a restart:
--
--   require("ttymap.pack").setup({
--       {
--           "owner/repo",
--           version = "v1.0.0",      -- tag, branch or commit (default: remote HEAD)
--           plugins = { "hello" },   -- each is loaded as require "plugin.<name>"
--           config  = function() end -- optional; runs before the plugins load
--       },
--   })
--
-- The palette gets `Restore plugins` (match the lockfile) and
-- `Update plugins` (resolve every version again).
--
-- ttymap's own plugins come this way too: `add_defaults` declares
-- ttymap's repository at the running version, unless init.lua does, and
-- the repositories of its other default plugins at their tags.
--
-- There is no sandbox: a plugin runs with the user's permissions.

local defaults = require "ttymap.pack.defaults"
local spec = require "ttymap.pack.spec"
local lock = require "ttymap.pack.lock"
local runner = require "ttymap.pack.runner"

local M = {}

local started = false

-- What the palette commands act on, all packages in load order, the
-- entries that could not be read, and the ids declared so far.
local packages = {}
local listed = {}
local problems = {}
local declared = {}

-- ttymap's own package, once declared.
local own = nil

-- Content of the lockfiles by `lock.name`, false for an unreadable one.
local locked = {}

-- Installs start at the first map frame. Messages show at once: the
-- notify lib paints before that frame too.
local missing = {}
local subscription = nil
local hooks

local function on_first_tick()
    subscription:remove()
    if #missing > 0 then runner.start("install", missing, hooks, locked) end
end

local function wait_for_first_tick()
    subscription = subscription or ttymap.api.frame.on_tick(on_first_tick)
end

local function notify(msg, level)
    ttymap.notify(msg, { level = level })
end

local function warn(msg, detail)
    ttymap.log:warn("pack: " .. msg .. (detail and (": " .. detail) or ""))
    notify(msg, "warn")
end

local function problem(text)
    problems[#problems + 1] = runner.clean(text)
end

local function patterns(lua)
    return lua .. "?.lua;" .. lua .. "?/init.lua"
end

-- Put `extra` in package.path right after runtime layer `layer`.
local function insert_after_layer(layer, extra)
    local path = ";" .. package.path .. ";"
    for _, sep in ipairs({ "/", "\\" }) do
        local entry = ";" .. layer .. sep .. "lua/?/init.lua;"
        local _, last = path:find(entry, 1, true)
        if last then
            package.path = path:sub(2, last) .. extra .. path:sub(last, -2)
            return
        end
    end
    package.path = extra .. ";" .. package.path
end

-- Put `extra` in package.path before the entries of `lua`, or last.
local function insert_before(lua, extra)
    local at = (";" .. package.path):find(";" .. lua, 1, true)
    if at then
        package.path = package.path:sub(1, at - 1) .. extra .. ";" .. package.path:sub(at)
    else
        package.path = package.path .. ";" .. extra
    end
end

-- A ttymap checkout that holds the plugins of following package `p`:
-- its runtime layer and the plugins' lua directory, or nil.
local function find_checkout(p)
    for _, dir in ipairs(ttymap.runtime_path or {}) do
        local layer = dir:gsub("[/\\]+$", "")
        local parent = layer == "runtime" and "." or layer:match("^(.*)[/\\]runtime$")
        local lua = parent and (parent .. "/" .. p.root .. "/lua/")
        local complete = lua ~= nil
        for _, name in ipairs(complete and p.plugins or {}) do
            complete = complete and package.searchpath("plugin." .. name, patterns(lua)) ~= nil
        end
        if complete then return layer, lua end
    end
end

-- Is another `file` in place of package `p`'s plugin worth a warning?
-- ttymap's own may be replaced, but not by a copy from an older install.
local function unexpected(p, file)
    if file:sub(1, #p.lua) == p.lua then return false end
    if not (p.bundled or p.default) then return true end
    local data = ttymap.data_dir
    return data ~= nil
        and file:sub(1, #data) == data
        and file:find("^[/\\]", #data + 1) ~= nil
end

-- Run a package's `config` and plugins. Never throws.
local function load_package(p)
    p.loaded = true
    if p.layer then
        insert_after_layer(p.layer, patterns(p.lua))
    elseif p.default and own and own.lua and not own.layer then
        -- Ahead of an older fetched ttymap that still holds the plugin,
        -- and still behind every user and bundled file.
        insert_before(own.lua, patterns(p.lua))
    else
        -- Appended, so a package cannot replace a user or bundled file.
        package.path = package.path .. ";" .. patterns(p.lua)
    end

    if p.config then
        local ok, err = pcall(p.config)
        if not ok then
            warn(p.name .. ": config failed", tostring(err))
            p.load_error = runner.clean("config failed: " .. tostring(err))
            for _, name in ipairs(p.plugins) do p.plugin_states[name] = "failed" end
            return
        end
    end
    for _, name in ipairs(p.plugins) do
        local module = "plugin." .. name
        p.plugin_states[name] = "loaded"
        if package.loaded[module] == nil then
            local file = package.searchpath(module, package.path)
            if file and unexpected(p, file) then
                warn(p.name .. ": plugin " .. name .. " is replaced by another file", file)
            end
            local ok, err = pcall(require, module)
            if not ok then
                p.plugin_states[name] = "failed"
                warn(p.name .. ": plugin " .. name .. " failed", tostring(err))
            end
        elseif not (p.bundled or p.default) then
            warn(p.name .. ": plugin " .. name .. " is already loaded")
        end
    end
end

-- A following package whose update failed runs its old code after all.
local function load_old_code(p)
    if p.follows and not p.loaded and runner.head(p.dir) then
        load_package(p)
    end
end

hooks = { load = load_package, failed = load_old_code, notify = notify }

-- The entries of `list` in order, or nil when it is not a list. A
-- declaration passed on its own would otherwise lose its `version`.
local function entries_of(list)
    if type(list) ~= "table" then return nil end
    local positions = {}
    for key in pairs(list) do
        if math.type(key) ~= "integer" then return nil end
        positions[#positions + 1] = key
    end
    table.sort(positions)
    return positions
end

local function add_command(label, kind)
    ttymap.register_palette_command({
        label = label,
        invoke = function() M.run(kind) end,
    })
end

local function read_lockfile(p)
    local name = lock.name(p)
    if locked[name] == nil then
        local content, err = lock.read(lock.path(p))
        if not content then warn("pack: cannot read " .. name, err) end
        locked[name] = content or false
    end
    return locked[name]
end

-- Load package `p` from its checkout in the data directory, or queue it.
local function manage(p)
    if not ttymap.data_dir then
        p.state, p.message = "failed", "no data directory"
        return
    end
    p.dir = ttymap.data_dir .. "/pack/" .. p.id
    p.lua = p.dir .. (p.root and ("/" .. p.root) or "") .. "/lua/"

    if #packages == 0 then
        add_command("Restore plugins", "restore")
        add_command("Update plugins", "update")
    end
    packages[#packages + 1] = p

    local head = runner.head(p.dir)
    p.commit = head
    local lockfile = read_lockfile(p)
    local at_lock = head and lockfile and lock.matches(lockfile[p.id], p, head)
    if not lockfile then
        p.state, p.message = "failed", "cannot read " .. lock.name(p)
    end
    if lockfile and (not head or (p.follows and not at_lock)) then
        p.state = "waiting"
        missing[#missing + 1] = p
        wait_for_first_tick()
    elseif head then
        if lockfile and not at_lock then
            p.state = "differs"
            warn(p.name .. ": differs from the lockfile, run Restore plugins")
        end
        load_package(p)
    end
end

local function add(p)
    declared[p.id] = true
    p.loaded = false
    if p.bundled then own = p end
    if p.bundled and #p.plugins == 0 then return end
    p.state, p.plugin_states = "ok", {}
    listed[#listed + 1] = p
    if p.bundled and p.follows then p.layer, p.lua = find_checkout(p) end
    if p.layer then load_package(p) else manage(p) end
end

local function setup(list)
    local positions = entries_of(list)
    if not positions then
        warn("pack: setup expects a list of plugins")
        problem("setup expects a list of plugins")
        return
    end
    for _, i in ipairs(positions) do
        local p, err = spec.parse(list[i])
        if not p then
            warn("pack: entry " .. i .. ": " .. err)
            problem("entry " .. i .. ": " .. err)
        elseif declared[p.id] then
            warn(p.name .. ": declared twice, using the first")
            problem(("entry %d: %s: declared twice, using the first"):format(i, p.name))
        else
            add(p)
        end
    end
end

-- setup(list) — see the top of this file. Never throws; does nothing
-- where the plugin API is absent (`ttymap snap`).
function M.setup(list)
    if not ttymap.register_palette_command then return end
    if started then
        warn("pack: setup called twice, ignoring the second call")
        problem("setup called twice, ignoring the second call")
        return
    end
    started = true
    local ok, err = pcall(setup, list)
    if not ok then
        warn("pack: setup failed", tostring(err))
        problem("setup failed: " .. tostring(err))
    end
end

-- Declare ttymap's own plugins, unless the user already did, and those
-- of its other default packages that it asks for and the user did not
-- declare. These follow ttymap too: their tag is in `defaults`. The
-- bundled init.lua calls this last. Never throws.
function M.add_defaults()
    if not ttymap.register_palette_command then return end
    local ok, err = pcall(function()
        local p = own or assert(spec.parse(defaults.source))
        for _, entry in ipairs(p.others) do
            local other = assert(spec.parse(entry))
            if not declared[other.id] then
                other.follows, other.default = true, true
                add(other)
            end
        end
        if not declared[p.id] then add(p) end
    end)
    if not ok then warn("pack: loading ttymap's plugins failed", tostring(err)) end
end

-- run("update" | "restore") — what the palette commands do.
function M.run(kind)
    if #packages > 0 then runner.start(kind, packages, hooks) end
end

local function describe(p)
    local plugins = {}
    for i, name in ipairs(p.plugins) do
        plugins[i] = { name = name, state = p.plugin_states[name] or "waiting" }
    end
    local state, message = p.state, p.message
    if p.load_error and state ~= "failed" then
        state, message = "failed", p.load_error
    end
    local source = p.source
    local github = source:match("^https://github%.com/(.*)$")
    return {
        id = p.id,
        bundled = p.bundled,
        source = github and github:gsub("%.git$", "") or source,
        version = p.version,
        commit = p.commit,
        checkout = p.layer ~= nil,
        state = state,
        message = message,
        plugins = plugins,
    }
end

-- list() -> { packages, problems } as they are now, for display. The
-- packages are in load order with ttymap's own last:
--
--   { id, bundled, source, version?, commit?, checkout, state, message?,
--     plugins = { { name, state }, ... } }
--
-- `bundled` marks ttymap's own. A package's state is "waiting", "working",
-- "failed", "differs" (from the lockfile) or "ok"; a plugin's "loaded",
-- "failed" or "waiting".
function M.list()
    local out, own = {}, nil
    for _, p in ipairs(listed) do
        if p.bundled then own = p else out[#out + 1] = describe(p) end
    end
    if own then out[#out + 1] = describe(own) end
    return { packages = out, problems = table.move(problems, 1, #problems, 1, {}) }
end

return M
