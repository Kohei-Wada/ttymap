-- plugins — a window that shows which plugins are loaded and where
-- they came from: ttymap itself, files beside the user's init.lua, and
-- the packages of `ttymap.pack`. One row per source; Enter opens it.
-- Each shows the Lua time it takes per frame, once there are frames.
--
-- Palette "Plugins" opens and closes the window. In it, `u` updates
-- every package and `R` restores them.

local pack = require "ttymap.pack"
local defaults = require "ttymap.pack.defaults"
local window = require "ttymap.window"
local user_config = require "ttymap.user_config"

local STATES = {
    waiting = "waiting",
    working = "fetching",
    differs = "differs from the lockfile",
}

local w = nil -- window handle while open
local opened = {} -- ids of the opened sources
local rows = {} -- what each item is: { id, line }, line 0 being the source's
local cursor = nil ---@type { id: string, line: integer }? the selected one of `rows`
local selected = 1
local last = nil -- last item of the selected source, if opened

------------------------------------------------------------
-- Text
------------------------------------------------------------

-- Columns a character takes, rather too many than too few.
local function char_columns(c) return (c < 0x1100 or ("…▸▾✗"):find(utf8.char(c), 1, true)) and 1 or 2 end

local function columns(text)
    if not utf8.len(text) then return #text end
    local n = 0
    for _, c in utf8.codes(text) do
        n = n + char_columns(c)
    end
    return n
end

-- `text` in at most `width` columns.
local function cut(text, width)
    if columns(text) <= width then return text end
    if width < 1 then return "" end
    if not utf8.len(text) or text:match("^ *$") then return text:sub(1, width) end
    local used, fits = 1, 0
    for at, c in utf8.codes(text) do
        used = used + char_columns(c)
        if used > width then break end
        fits = at + #utf8.char(c) - 1
    end
    return text:sub(1, fits) .. "…"
end

local function pad(text, width)
    text = cut(text, width)
    return text .. string.rep(" ", width - columns(text))
end

local function wrap(text, width)
    local out, line = {}, nil
    for word in text:gmatch("%S+") do
        local longer = line and (line .. " " .. word)
        if longer and columns(longer) > width then
            out[#out + 1] = line
            longer = nil
        end
        line = longer or word
    end
    out[#out + 1] = line
    return out
end

------------------------------------------------------------
-- Sources
------------------------------------------------------------

local function slashes(path) return (path:gsub("\\", "/")) end

local function in_layer(file, dir)
    local lua = slashes(dir):gsub("/+$", "") .. "/lua/"
    return file:sub(1, #lua) == lua
end

-- Where the loaded plugin `name` lives: "user", "ttymap" or "other".
local function origin_of(name)
    local file = package.searchpath("plugin." .. name, package.path)
    if not file then return "other" end
    file = slashes(file)
    -- Not the same directory on macOS.
    for _, dir in pairs({ user_config.config_dir and user_config.config_dir(), ttymap.config_dir }) do
        if dir and in_layer(file, dir) then return "user" end
    end
    for _, dir in ipairs(ttymap.runtime_path or {}) do
        if in_layer(file, dir) then return "ttymap" end
    end
    return "other"
end

-- By name: asking the disk on every frame would be slow.
local origins = {}

-- loaded() -> plugins by origin, each sorted by name.
local function loaded()
    local out = { user = {}, ttymap = {}, other = {} }
    for module in pairs(package.loaded) do
        local name = module:match("^plugin%.([^.]+)$")
        if name then
            origins[name] = origins[name] or origin_of(name)
            table.insert(out[origins[name]], { name = name, state = "loaded" })
        end
    end
    for _, plugins in pairs(out) do
        table.sort(plugins, function(a, b) return a.name < b.name end)
    end
    return out
end

-- The last `n` segments of a package's id, or all of them.
local function tail(id, n)
    local segments = {}
    for segment in id:gmatch("[^/]+") do
        segments[#segments + 1] = segment
    end
    return table.concat(segments, "/", math.max(1, #segments - n + 1)), n >= #segments
end

-- The repository of package `p`, with as much before it as it takes to
-- tell it from the other packages.
local function short_name(p, packages)
    local n = 0
    local name, whole, taken
    repeat
        n, taken = n + 1, false
        name, whole = tail(p.id, n)
        for _, other in ipairs(packages) do
            taken = taken or (other.id ~= p.id and not other.bundled and tail(other.id, n) == name)
        end
    until whole or not taken
    return name
end

local function from_package(p, packages)
    local plugins = {}
    for _, plugin in ipairs(p.plugins) do
        -- The user's own copy is listed under init.lua.
        if origins[plugin.name] ~= "user" then plugins[#plugins + 1] = plugin end
    end
    local failed = p.state == "failed"
    local message = failed and (p.message or "failed") or nil
    local about = p.source
    if failed and p.version then about = about .. " " .. p.version end
    local commit = p.checkout and "checkout" or p.commit and p.commit:sub(1, 7)
    if commit then about = about .. " " .. commit end
    return {
        id = p.id,
        name = p.id == defaults[1].id and "ttymap extras" or short_name(p, packages),
        version = p.version,
        failed = failed,
        status = message and (message:match("^(.-): ") or message) or STATES[p.state],
        about = about,
        message = message,
        plugins = plugins,
    }
end

local function cost(ms) return ms and ("  %.2f ms"):format(ms) or "" end

-- Milliseconds of Lua per frame by plugin name.
local function costs()
    local out = {}
    for _, p in ipairs(ttymap.frame.tick_stats({ plugins = true }).plugins) do
        if p.frames > 0 then out[p.name] = p.mean_ms end
    end
    return out
end

local function add_costs(list)
    local ms = costs()
    for _, source in ipairs(list) do
        for _, plugin in ipairs(source.plugins) do
            plugin.ms = ms[plugin.name]
            if plugin.ms then source.ms = (source.ms or 0) + plugin.ms end
        end
    end
    return list
end

-- The rows of the window. `setup` problems come first, to be seen.
local function sources()
    local here, list = loaded(), pack.list()
    local out = {}
    for i, problem in ipairs(list.problems) do
        out[#out + 1] = {
            id = "problem " .. i,
            name = "setup",
            problem = true,
            failed = true,
            status = problem,
            message = problem,
            plugins = {},
        }
    end
    out[#out + 1] = {
        id = "built-in",
        name = "ttymap built-in",
        version = "v" .. ttymap.version,
        plugins = here.ttymap,
    }
    for _, p in ipairs(list.packages) do
        if p.bundled then out[#out + 1] = from_package(p, list.packages) end
    end
    if #here.user > 0 then out[#out + 1] = { id = "init.lua", name = "init.lua", plugins = here.user } end
    for _, p in ipairs(list.packages) do
        if not p.bundled then out[#out + 1] = from_package(p, list.packages) end
    end
    return add_costs(out)
end

------------------------------------------------------------
-- Window
------------------------------------------------------------

-- How wide the columns of a window `width` columns wide are.
local function layout(list, width)
    local out = {
        width = width,
        margin = width >= 50 and 2 or 0,
        gap = width >= 40 and "  " or " ",
        name = 0,
        version = 0,
        digits = 0,
        cost = 0,
    }
    for _, source in ipairs(list) do
        out.name = math.max(out.name, columns(source.name))
        if not source.failed then
            out.version = math.max(out.version, columns(source.version or ""))
            out.digits = math.max(out.digits, #tostring(#source.plugins))
        end
        out.cost = math.max(out.cost, #cost(source.ms))
    end
    local count = out.digits + #" plugins"
    local room = width - out.margin - #"> " - 2 * #out.gap - count - out.cost
    out.name = math.min(out.name, math.max(15, room - math.min(out.version, 8)))
    out.version = math.min(out.version, math.max(8, room - out.name))
    return out
end

-- A list item that never wraps.
local function row(cols, spans)
    local out, room = {}, cols.width
    table.insert(spans, 1, { text = string.rep(" ", cols.margin) })
    for _, span in ipairs(spans) do
        local text = cut(span.text, room)
        out[#out + 1] = { text = text, style = span.style }
        room = room - columns(text)
    end
    return out
end

local function source_row(source, cols)
    local mark = source.failed and "✗" or opened[source.id] and "▾" or "▸"
    local spans = {
        { text = mark, style = "accent" },
        { text = " " },
        { text = source.problem and source.name or pad(source.name, cols.name), style = "accent" },
        { text = cols.gap },
    }
    if not source.failed then
        spans[#spans + 1] = { text = cut(source.version or "", cols.version), style = "muted" }
        spans[#spans + 1] = {
            text = string.rep(" ", cols.version - columns(spans[#spans].text)) .. cols.gap,
        }
    end
    local count = ("%%%dd plugin%%s"):format(cols.digits)
    spans[#spans + 1] = source.status and { text = source.status }
        or {
            text = count:format(#source.plugins, #source.plugins == 1 and "" or "s"),
            style = "muted",
        }
    spans[#spans + 1] = { text = cost(source.ms), style = "muted" }
    return row(cols, spans)
end

local function details(source, cols)
    local out = {}
    local indent = string.rep(" ", cols.margin + 4)
    local function add(text, style)
        for _, line in ipairs(wrap(text, cols.width - #indent)) do
            out[#out + 1] = { { text = indent .. line, style = style } }
        end
    end
    if source.about then add(source.about, "muted") end
    if source.message then add(source.message) end
    local name_width = 0
    for _, plugin in ipairs(source.plugins) do
        name_width = math.max(name_width, columns(plugin.name))
    end
    for _, plugin in ipairs(source.plugins) do
        local line = { { text = indent .. plugin.name } }
        if plugin.state ~= "loaded" then
            line[2] = {
                text = plugin.state == "failed" and "  failed" or "  not loaded",
                style = "accent",
            }
        elseif plugin.ms then
            line[1].text = indent .. pad(plugin.name, name_width)
            line[2] = { text = cost(plugin.ms), style = "muted" }
        end
        out[#out + 1] = line
    end
    return out
end

local function build_items(width)
    local list = sources()
    local cols = layout(list, width)
    local items, at = {}, nil
    rows, last = {}, nil
    for _, source in ipairs(list) do
        local lines = opened[source.id] and details(source, cols) or {}
        table.insert(lines, 1, source_row(source, cols))
        local mine = cursor and cursor.id == source.id and cursor
        if mine then at = #items + math.min(mine.line, #lines - 1) + 1 end
        for line, item in ipairs(lines) do
            items[#items + 1] = item
            rows[#rows + 1] = { id = source.id, line = line - 1 }
        end
        if mine and mine.line == 0 and #lines > 1 then last = #items end
    end
    selected = at or math.min(selected, #rows)
    cursor = rows[selected]
    return items
end

local function move(dir, only_sources)
    repeat
        selected = window.cycle(selected, #rows, dir)
    until not only_sources or rows[selected].line == 0
    cursor = rows[selected]
end

local function close()
    if w then w:close() end
    w = nil
end

local function handle_key(key)
    local char = key.code == "Char" and not key.ctrl and not key.alt and key.char
    if window.up_pressed(key) then
        move(-1, key.ctrl)
    elseif window.down_pressed(key) then
        move(1, key.ctrl)
    elseif key.code == "Enter" then
        ---@cast cursor -nil built-in is always a row
        opened[cursor.id] = not opened[cursor.id] or nil
        cursor = { id = cursor.id, line = 0 }
    elseif window.is_close_key(key) then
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
    opened, cursor, selected = {}, nil, 1
    build_items(0)
    w = ttymap.window.open({
        name = "plugins",
        place = "center",
        keys = {
            { key = "C-n/C-p", label = "select" },
            { key = "Enter", label = "open or close" },
            { key = "↑↓", label = "line by line" },
            { key = "u", label = "update every package" },
            { key = "R", label = "restore every package" },
            { key = "q / Esc", label = "close" },
        },
        items = build_items,
        selected = function() return selected, last end,
        handle_key = handle_key,
    })
end

ttymap.register_palette_command({ label = "Plugins", invoke = toggle })
