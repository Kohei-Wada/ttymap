-- ttymap.pack — plugins that live in their own git repositories.
--
-- Declare them in init.lua; one that is not installed yet is fetched in
-- the background and loaded without a restart:
--
--   require("ttymap.pack").setup({
--       "owner/repo",
--       {
--           "owner/repo",
--           version = "v1.0.0",      -- tag, branch or commit (default: remote HEAD)
--           dir = "/home/me/src/repo", -- or load your own copy in place, unfetched
--           opts = { greeting = "hi" }, -- handed to the plugin's setup
--           main = "hello",          -- only where the plugin cannot be found
--           enabled = false,         -- neither fetched nor loaded
--       },
--   })
--
-- A repository holds one plugin, found as lazy.nvim finds a plugin's main
-- module: the one in its `lua/plugin/` whose name matches the
-- repository's (`ttymap-geo-quiz` holds `geo_quiz`), else the only one
-- there. Once found it is loaded as require "plugin.<name>"; a module
-- that returns a table with `setup` gets it called once, with `opts` or
-- `{}`. `config = function(opts) end` replaces that call: it runs once
-- the plugin is required, and starts it itself. ttymap's own repository
-- alone still names its plugins, `plugins = { ... }`, with `opts` keyed by
-- plugin name.
--
-- A `ttymap-version` file beside the package's `lua/` holds the oldest
-- ttymap it runs on, such as `0.14.0`; on an older one it is not loaded.
--
-- The palette gets `Restore plugins` (match the lockfile) and
-- `Update plugins` (resolve every version again).
--
-- ttymap's own plugins come this way too: `add_defaults` declares the
-- repositories in `ttymap.pack.defaults` that init.lua did not.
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

-- Content of the lockfiles by `lock.name`, false for an unreadable one.
local locked = {}

-- Installs start at the first map frame. Messages show at once: the
-- notify lib paints before that frame too.
local missing = {}
local subscription = nil ---@type ttymap.Handle?
local hooks

local function on_first_tick()
    ---@cast subscription -nil
    subscription:remove()
    if #missing > 0 then runner.start("install", missing, hooks, locked) end
end

local function wait_for_first_tick() subscription = subscription or ttymap.on_tick(on_first_tick) end

local function notify(msg, level) ttymap.notify(msg, { level = level }) end

-- What shows operations, from `M.show_with`.
local view = nil

-- What an operation says is in the view while that is open.
local function tell(msg, level)
    if view and view.is_open() then return end
    notify(msg, level)
end

local function warn(msg, detail)
    ttymap.log.warn("pack: " .. msg .. (detail and (": " .. detail) or ""))
    local first = detail and detail:match("^[^\n]*")
    notify(first and (msg .. ": " .. runner.clean(first)) or msg, "warn")
end

local function problem(text) problems[#problems + 1] = runner.clean(text) end

local function patterns(lua) return lua .. "?.lua;" .. lua .. "?/init.lua" end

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

-- A ttymap checkout that holds the plugins of following package `p`:
-- its runtime layer and the plugins' lua directory, or nil.
local function find_checkout(p)
    if not p.root then return nil end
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
    if not p.bundled then return true end
    local data = ttymap.data_dir
    return data ~= nil and file:sub(1, #data) == data and file:find("^[/\\]", #data + 1) ~= nil
end

local function version_of(text)
    local a, b, c = tostring(text):match("^%s*v?(%d+)%.(%d+)%.(%d+)")
    return a and { tonumber(a), tonumber(b), tonumber(c) }
end

-- The ttymap that package `p` needs and the running one cannot give, or nil.
local function too_old(p)
    local f = io.open(p.lua:gsub("lua/$", "") .. "ttymap-version", "rb")
    if not f then return nil end
    local text = f:read("a") or ""
    f:close()
    local want, have = version_of(text), version_of(ttymap.version)
    if not have then return nil end
    if not want then
        warn(p.name .. ": ttymap-version is not a version", text)
        return nil
    end
    for i = 1, 3 do
        if have[i] ~= want[i] then return have[i] < want[i] and table.concat(want, ".") or nil end
    end
end

-- The module names in `lua/plugin/` of package `p`.
local function modules_of(p)
    local dir = p.lua .. "plugin/"
    local names = {}
    for _, entry in ipairs(ttymap.read_dir(dir) or {}) do
        local name = entry:match("^([%w_]+)%.lua$")
        if not name and entry:find("^[%w_]+$") then
            local f = io.open(dir .. entry .. "/init.lua", "rb")
            if f then
                f:close()
                name = entry
            end
        end
        names[#names + 1] = name
    end
    return names
end

-- The plugin of package `p`: `main`, the module named like the
-- repository, or the only one. nil and why when none of them is.
local function find_main(p)
    if p.main then return p.main end
    local names = modules_of(p)
    local repo = spec.normname(p.id:match("[^/]+$"))
    for _, name in ipairs(names) do
        if spec.normname(name) == repo then return name end
    end
    if #names == 1 then return names[1] end
    if #names == 0 then return nil, 'no plugin in lua/plugin/; set main = "name"' end
    return nil,
        ('lua/plugin/ holds %s, none named like the repository; set main = "name"'):format(table.concat(names, ", "))
end

local function opts_for(p, name)
    if p.keyed then return p.opts and p.opts[name] or {} end
    return p.opts or {}
end

-- Require a package's plugins, then run its `config` or their `setup`.
-- Never throws.
local function load_package(p)
    p.loaded = true
    local main, not_found
    if not p.keyed then
        main, not_found = find_main(p)
        p.plugins = { main }
    end
    local needed = too_old(p)
    if needed then
        local why = ("needs ttymap %s or newer, this is %s"):format(needed, ttymap.version)
        warn(p.name .. ": " .. why)
        p.load_error = why
        for _, name in ipairs(p.plugins or {}) do
            p.plugin_states[name] = "failed"
        end
        return
    end
    if not_found then
        warn(p.name .. ": " .. not_found)
        p.load_error = not_found
        return
    end
    if p.layer then
        insert_after_layer(p.layer, patterns(p.lua))
    else
        -- Appended, so a package cannot replace a user or bundled file.
        package.path = package.path .. ";" .. patterns(p.lua)
    end

    local setups = {}
    for _, name in ipairs(p.plugins) do
        local module = "plugin." .. name
        p.plugin_states[name] = "loaded"
        if package.loaded[module] == nil then
            local file = package.searchpath(module, package.path)
            if file and unexpected(p, file) then
                warn(p.name .. ": plugin " .. name .. " is replaced by another file", file)
            end
            local ok, result = pcall(require, module)
            if not ok then
                p.plugin_states[name] = "failed"
                warn(p.name .. ": plugin " .. name .. " failed", tostring(result))
            elseif type(result) == "table" and type(result.setup) == "function" then
                setups[#setups + 1] = { name = name, setup = result.setup }
            end
        elseif not p.bundled then
            warn(p.name .. ": plugin " .. name .. " is already loaded")
        end
    end

    if p.config then
        local ok, err = pcall(p.config, p.opts or {})
        if not ok then
            warn(p.name .. ": config failed", tostring(err))
            p.load_error = runner.clean("config failed: " .. tostring(err))
            for _, name in ipairs(p.plugins) do
                p.plugin_states[name] = "failed"
            end
        end
        return
    end
    for _, s in ipairs(setups) do
        local ok, err = pcall(s.setup, opts_for(p, s.name))
        if not ok then
            p.plugin_states[s.name] = "failed"
            warn(p.name .. ": plugin " .. s.name .. " setup failed", tostring(err))
        end
    end
end

-- A following package that is not fetched yet runs the copy from before.
local function fall_back(p)
    if not p.fallback or not runner.head(p.dir) then return end
    local why = ("using %s until %s can be fetched"):format(p.fallback, p.version)
    if not p.loaded then
        load_package(p)
        notify(p.name .. ": " .. why)
    end
    p.state, p.message = "differs", why
end

-- Seconds a following package waits for its fetch before it falls back.
local GRACE_S = 10

local function fall_back_later(p)
    local deadline, waiting
    waiting = ttymap.on_tick(function()
        deadline = deadline or ttymap.now() + GRACE_S
        if not p.loaded and ttymap.now() >= deadline then fall_back(p) end
        if p.loaded then waiting:remove() end
    end)
end

hooks = {
    load = load_package,
    failed = fall_back,
    notify = tell,
    started = function(op)
        if not view then return end
        -- A start that only moves a package on from a copy it has is quiet.
        if op.kind == "install" then
            local new = false
            for _, p in ipairs(op.packages) do
                new = new or not p.fallback
            end
            if not new then return end
        end
        view.open(op.kind)
    end,
}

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
    local at_lock = head and lockfile and lock.matches(lockfile[p.id], p, head) and (not p.pin or head == p.pin)
    if not lockfile then
        p.state, p.message = "failed", "cannot read " .. lock.name(p)
    end
    if lockfile and (not head or (p.follows and not at_lock)) then
        p.state = "waiting"
        missing[#missing + 1] = p
        wait_for_first_tick()
        if head and p.follows then
            local before = lockfile[p.id]
            p.fallback = before and before.version or head:sub(1, 12)
            fall_back_later(p)
        end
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
    if not p.enabled or (p.plugins and #p.plugins == 0) then return end
    p.state, p.plugin_states = "ok", {}
    listed[#listed + 1] = p
    if p.local_dir then
        p.lua = p.local_dir .. (p.root and ("/" .. p.root) or "") .. "/lua/"
        return load_package(p)
    end
    if p.follows then
        p.layer, p.lua = find_checkout(p)
    end
    if p.layer then
        load_package(p)
    else
        manage(p)
    end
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
-- where the plugin API is absent.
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

-- Declare the default repositories the user did not. The bundled
-- init.lua calls this last. Never throws.
function M.add_defaults()
    if not ttymap.register_palette_command then return end
    for _, d in ipairs(defaults) do
        if not declared[d.id] then
            local ok, err = pcall(function() add(assert(spec.parse(d.source))) end)
            if not ok then warn("pack: loading " .. d.source .. " failed", tostring(err)) end
        end
    end
end

-- show_with({ open = fn(kind), is_open = fn() -> bool }) — what shows
-- operations: opened at an update, a restore, or an install of a package
-- not there before. While it is open, an operation's messages are left
-- to it.
function M.show_with(v) view = v end

-- run("update" | "restore") — what the palette commands do.
function M.run(kind)
    if #packages > 0 then runner.start(kind, packages, hooks) end
end

local function describe(p)
    local plugins = {}
    for i, name in ipairs(p.plugins or {}) do
        plugins[i] = { name = name, state = p.plugin_states[name] or "waiting" }
    end
    local state, message = p.state, p.message
    if p.load_error and state ~= "failed" then
        state, message = "failed", p.load_error
    end
    local source = p.source
    local github = source:match("^https://github%.com/(.*)$")
    local seconds = p.took or (p.state == "working" and p.started and ttymap.now() - p.started) or nil
    local from, outcome, log, at = p.from, p.outcome, p.log, p.updated_at
    if outcome ~= "changed" and outcome ~= "installed" then
        local last = lock.read_updated()
        local e = last.packages[p.id]
        if e and e.commit == p.commit then
            from, outcome, log, at = e.from, "changed", e.log, last.at
        end
    end
    return {
        id = p.id,
        bundled = p.bundled,
        source = github and github:gsub("%.git$", "") or source,
        version = p.version,
        dir = p.local_dir,
        commit = p.commit,
        checkout = p.layer ~= nil,
        state = state,
        message = message,
        plugins = plugins,
        seconds = seconds,
        from = from,
        outcome = outcome,
        log = log,
        updated_at = at,
    }
end

-- list() -> { packages, problems } as they are now, for display. The
-- packages are in load order with the default ones last:
--
--   { id, bundled, source, version?, dir?, commit?, checkout, state, message?,
--     plugins = { { name, state }, ... } }
--
-- `bundled` marks a default one. A package's state is "waiting", "working",
-- "failed", "differs" (from the lockfile) or "ok"; a plugin's "loaded",
-- "failed" or "waiting". A repository's plugin is listed once it is found.
function M.list()
    local out, own = {}, {}
    for _, p in ipairs(listed) do
        if p.bundled then
            own[#own + 1] = p
        else
            out[#out + 1] = describe(p)
        end
    end
    for _, p in ipairs(own) do
        out[#out + 1] = describe(p)
    end
    return { packages = out, problems = table.move(problems, 1, #problems, 1, {}) }
end

-- progress() -> the operation running or the last one, or nil:
--
--   { kind, ids, done, total, failed, changed, changed_ids, restart, running, ended? }
--
-- `ids` are its packages', `done` counts those that arrived or failed,
-- `restart` says loaded code changed, `ended` is the `ttymap.now()` it
-- ended at, `changed_ids` the packages it installed or changed. `list()`
-- gives each package's `seconds` (fetching, or how long it took),
-- `outcome` ("installed", "changed" from commit `from`, or "same") and,
-- after an update, the `log` of new commits. A package the last update
-- that changed something changed, and that is still at that commit, is
-- "changed" after a restart too; `updated_at` is when, in `os.time()`.
function M.progress()
    local op = runner.current
    if not op then return nil end
    local ids, changed_ids = {}, {}
    for i, p in ipairs(op.packages) do
        ids[i] = p.id
        if p.outcome == "changed" or p.outcome == "installed" then changed_ids[#changed_ids + 1] = p.id end
    end
    return {
        kind = op.kind,
        ids = ids,
        done = op.done,
        total = #op.packages,
        failed = op.failed,
        changed = op.changed,
        changed_ids = changed_ids,
        restart = op.restart,
        running = op.running,
        ended = op.ended,
    }
end

return M
