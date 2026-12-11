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
-- There is no sandbox: a plugin runs with the user's permissions.

local spec = require "ttymap.pack.spec"
local lock = require "ttymap.pack.lock"
local runner = require "ttymap.pack.runner"

local M = {}

local started = false

-- Messages and installs wait for the first tick: a notification posted
-- before the first map frame expires unseen (#457).
local ticked = false
local queued = {}
local missing = {}
local locked = nil
local subscription = nil
local hooks

local function on_first_tick()
    subscription:remove()
    ticked = true
    for _, q in ipairs(queued) do ttymap.notify(q.msg, { level = q.level }) end
    queued = {}
    if #missing > 0 then runner.start("install", missing, hooks, locked) end
end

local function wait_for_first_tick()
    subscription = subscription or ttymap.api.frame.on_tick(on_first_tick)
end

local function notify(msg, level)
    if ticked then
        ttymap.notify(msg, { level = level })
    else
        queued[#queued + 1] = { msg = msg, level = level }
        wait_for_first_tick()
    end
end

local function warn(msg, detail)
    ttymap.log:warn("pack: " .. msg .. (detail and (": " .. detail) or ""))
    notify(msg, "warn")
end

-- Run a package's `config` and plugins. Never throws.
local function load_package(p)
    p.loaded = true
    local lua = p.dir .. (p.root and ("/" .. p.root) or "") .. "/lua/"
    -- Appended, so a package cannot replace a user or bundled file.
    package.path = package.path .. ";" .. lua .. "?.lua;" .. lua .. "?/init.lua"

    if p.config then
        local ok, err = pcall(p.config)
        if not ok then
            warn(p.name .. ": config failed", tostring(err))
            return
        end
    end
    for _, name in ipairs(p.plugins) do
        local module = "plugin." .. name
        if package.loaded[module] ~= nil then
            warn(p.name .. ": plugin " .. name .. " is already loaded")
        else
            local file = package.searchpath(module, package.path)
            if file and file:sub(1, #lua) ~= lua then
                warn(p.name .. ": plugin " .. name .. " is replaced by another file", file)
            end
            local ok, err = pcall(require, module)
            if not ok then
                warn(p.name .. ": plugin " .. name .. " failed", tostring(err))
            end
        end
    end
end

hooks = { load = load_package, notify = notify }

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

local function parse_all(list)
    local positions = entries_of(list)
    if not positions then
        warn("pack: setup expects a list of plugins")
        return {}
    end
    local packages, seen = {}, {}
    for _, i in ipairs(positions) do
        local p, err = spec.parse(list[i])
        if not p then
            warn("pack: entry " .. i .. ": " .. err)
        elseif seen[p.id] then
            warn(p.name .. ": declared twice, using the first")
        else
            seen[p.id] = true
            p.dir = ttymap.data_dir .. "/pack/" .. p.id
            p.loaded = false
            packages[#packages + 1] = p
        end
    end
    return packages
end

local function add_command(label, kind, packages)
    ttymap.register_palette_command({
        label = label,
        invoke = function() runner.start(kind, packages, hooks) end,
    })
end

local function setup(list)
    local packages = parse_all(list)
    add_command("Restore plugins", "restore", packages)
    add_command("Update plugins", "update", packages)

    local err
    locked, err = lock.read()
    if not locked then warn("pack: cannot read pack-lock.json", err) end

    for _, p in ipairs(packages) do
        local head = runner.head(p.dir)
        if head then
            if locked and not lock.matches(locked[p.id], p, head) then
                warn(p.name .. ": differs from the lockfile, run Restore plugins")
            end
            load_package(p)
        elseif locked then
            missing[#missing + 1] = p
        end
    end
    if #missing > 0 then wait_for_first_tick() end
end

-- setup(list) — see the top of this file. Never throws; does nothing
-- where the plugin API is absent (`ttymap snap`).
function M.setup(list)
    if not (ttymap.register_palette_command and ttymap.data_dir) then return end
    if started then
        warn("pack: setup called twice, ignoring the second call")
        return
    end
    started = true
    local ok, err = pcall(setup, list)
    if not ok then warn("pack: setup failed", tostring(err)) end
end

return M
