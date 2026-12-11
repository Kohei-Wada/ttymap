-- plugins — a window that shows which plugins are loaded and where
-- they came from: ttymap itself, files beside the user's init.lua, and
-- the packages of `ttymap.pack`.
--
-- Palette "Plugins" opens and closes it. In it, `u` updates every
-- package and `R` restores them.

local pack = require "ttymap.pack"
local sidebar = require "ttymap.sidebar"
local user_config = require "ttymap.user_config"

local STATES = {
    waiting = "waiting",
    working = "fetching",
    differs = "differs from the lockfile",
}

local w = nil  -- window handle while open

local function slashes(path)
    return (path:gsub("\\", "/"))
end

local function in_layer(file, dir)
    local lua = slashes(dir):gsub("/+$", "") .. "/lua/"
    return file:sub(1, #lua) == lua
end

-- Where the loaded plugin `name` lives: "user", "ttymap" or "other".
local function origin_of(name)
    local file = package.searchpath("plugin." .. name, package.path)
    if not file then return "other" end
    file = slashes(file)
    local config = user_config.config_dir and user_config.config_dir()
    if config and in_layer(file, config) then return "user" end
    for _, dir in ipairs(ttymap.runtime_path or {}) do
        if in_layer(file, dir) then return "ttymap" end
    end
    return "other"
end

-- By name: asking the disk on every frame would be slow.
local origins = {}

-- loaded() -> names by origin, each sorted.
local function loaded()
    local out = { user = {}, ttymap = {}, other = {} }
    for module in pairs(package.loaded) do
        local name = module:match("^plugin%.([^.]+)$")
        if name then
            origins[name] = origins[name] or origin_of(name)
            table.insert(out[origins[name]], name)
        end
    end
    for _, names in pairs(out) do table.sort(names) end
    return out
end

local function build_lines()
    local lines = {}
    local function head(title, version, commit)
        local line = { { text = title, style = "accent" } }
        for _, text in ipairs({ version or false, commit or false }) do
            if text then
                line[#line + 1] = { text = "  " .. text, style = "muted" }
            end
        end
        lines[#lines + 1] = line
    end
    local function add(text, style)
        lines[#lines + 1] = { { text = "  " .. text, style = style or "body" } }
    end
    local function add_names(names)
        if #names > 0 then add(table.concat(names, ", ")) end
    end

    local here = loaded()
    local list = pack.list()

    head("ttymap", "v" .. ttymap.version)
    add_names(here.ttymap)

    if #here.user > 0 then
        head("init.lua")
        add_names(here.user)
    end

    for _, p in ipairs(list.packages) do
        head(p.source, p.version, p.checkout and "checkout" or p.commit and p.commit:sub(1, 7))
        if p.state == "failed" then
            add(p.message or "failed", "highlight")
        elseif STATES[p.state] then
            add(STATES[p.state], "highlight")
        end
        local names = {}
        for _, plugin in ipairs(p.plugins) do
            -- The user's own copy is in the block above.
            if origins[plugin.name] ~= "user" then
                names[#names + 1] = plugin.name
                    .. (plugin.state == "failed" and " (failed)" or "")
            end
        end
        add_names(names)
    end

    if #list.problems > 0 then
        head("setup")
        for _, problem in ipairs(list.problems) do add(problem, "highlight") end
    end
    return lines
end

local function close()
    if w then w:close() end
    w = nil
end

local function handle_key(key)
    local char = key.code == "Char" and not key.ctrl and not key.alt and key.char
    if sidebar.is_close_key(key) then
        close()
    elseif char == "u" then
        pack.run("update")
    elseif char == "R" then
        pack.run("restore")
    else
        return { ignore = true }
    end
    return nil
end

local function toggle()
    if w then
        if not w:show() then close() end
        return
    end
    w = ttymap.api.card.open({
        name = "plugins",
        footer_hints = {
            { key = "↑↓ PgUp PgDn", label = "scroll" },
            { key = "u",            label = "update every package" },
            { key = "R",            label = "restore every package" },
            { key = "q / Esc",      label = "close" },
        },
        render = build_lines,
        handle_key = handle_key,
    })
end

ttymap.register_palette_command({ label = "Plugins", invoke = toggle })
