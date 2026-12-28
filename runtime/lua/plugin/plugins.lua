-- plugins — one window for the plugins, after lazy.nvim's: which are
-- loaded and where they came from (ttymap itself, files beside the
-- user's init.lua, the packages of `ttymap.pack`), and what an install,
-- update or restore is doing to them. One row per source, in sections
-- by state, those that need eyes first; Enter opens a row in place.
-- Each shows the Lua time it takes per frame, once there are frames.
--
-- Palette "Plugins" opens and closes the window; `u` in it updates every
-- package and `R` restores them. It opens by itself for those and for an
-- install at start; after an install that went well and that no key in
-- it touched, it closes again a moment later.

local pack = require "ttymap.pack"
local defaults = require "ttymap.pack.defaults"
local runner = require "ttymap.pack.runner"
local window = require "ttymap.window"
local user_config = require "ttymap.user_config"

-- Cells asked for inside the border, as help does; the screen trims it.
local WIDTH = 104
local HEIGHT = 200
-- Seconds an install that went well stays before the window closes.
local LINGER_S = 2
-- Commits shown under an updated package until it is opened.
local LOG_LINES = 3
local URL_PLUGINS = "https://github.com/ttymap"

local SECTIONS = { "Failed", "Working", "Updated", "Installed", "Loaded", "Not loaded" }

local w = nil -- window handle while open
local auto = false -- opened by an install at start, and no key acted on in it
local watching = nil ---@type ttymap.Handle? closes an `auto` window when it is done
local opened = {} -- ids of the opened sources
local rows = {} ---@type ({ id: string, line: integer }|false)[] each item: line 0 is a source's row, false no source
local cursor = nil ---@type { id: string, line: integer }? the selected one of `rows`
local selected = 1
local last = nil -- last item of the selected source, if opened
local tallest = 0 -- items since it opened: it only grows, so it does not jump about
local follow = false -- an operation started and no key moved the selection since

------------------------------------------------------------
-- Text
------------------------------------------------------------

-- Columns a character takes, rather too many than too few.
local function char_columns(c)
    return (c < 0x1100 or ("…▸▾✗◌●→━─"):find(utf8.char(c), 1, true)) and 1 or 2
end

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

-- The repository, with as much before it as tells it from the others.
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

local function short(commit) return commit and commit:sub(1, 7) or "?" end

-- The section of package `p` of `pack.list()`, and what its row says
-- there in place of its plugin count, if anything.
local function where(p)
    if p.state == "failed" then return "Failed", p.message or "failed" end
    local s = p.seconds and ("  %.1f s"):format(p.seconds) or ""
    if p.state == "waiting" then return "Working", "waiting" end
    if p.state == "working" then return "Working", "fetching" .. s end
    if p.outcome == "changed" and p.from then return "Updated", short(p.from) .. " → " .. short(p.commit) .. s end
    if p.outcome == "installed" then return "Installed", "installed" .. s end
    if p.state == "differs" then return "Loaded", p.message or "differs from the lockfile" end
    for _, plugin in ipairs(p.plugins) do
        if plugin.state == "loaded" then return "Loaded" end
    end
    return "Not loaded"
end

local function from_package(p, packages)
    local plugins = {}
    for _, plugin in ipairs(p.plugins) do
        -- The user's own copy is listed under init.lua.
        if origins[plugin.name] ~= "user" then plugins[#plugins + 1] = plugin end
    end
    local section, status = where(p)
    local failed = section == "Failed"
    -- The row says what failed; the line under it, why.
    local message = nil
    if failed and status then
        local what, why = status:match("^(.-): (.*)$")
        status, message = what or status, why
    end
    local about = p.source
    if failed and p.version then about = about .. " " .. p.version end
    local commit = p.checkout and "checkout" or p.commit and p.commit:sub(1, 7)
    if commit then about = about .. " " .. commit end
    return {
        id = p.id,
        name = p.id == defaults[1].id and "ttymap extras" or short_name(p, packages),
        version = p.version,
        section = section,
        failed = failed,
        status = status,
        about = about,
        message = message,
        fetched = not p.dir and not p.checkout,
        log = p.log,
        at = p.updated_at,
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
            section = "Failed",
            problem = true,
            failed = true,
            status = "",
            message = problem,
            plugins = {},
        }
    end
    out[#out + 1] = {
        id = "built-in",
        name = "ttymap built-in",
        version = "v" .. ttymap.version,
        section = "Loaded",
        plugins = here.ttymap,
    }
    for _, p in ipairs(list.packages) do
        if p.bundled then out[#out + 1] = from_package(p, list.packages) end
    end
    if #here.user > 0 then
        out[#out + 1] = { id = "init.lua", name = "init.lua", section = "Loaded", plugins = here.user }
    end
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
    if source.problem then
        return row(cols, { { text = "✗ ", style = "accent" }, { text = source.name, style = "accent" } })
    end
    local changed = source.section == "Updated"
    local mark = source.failed and "✗"
        or source.section == "Working" and "◌"
        or changed and "●"
        or opened[source.id] and "▾"
        or "▸"
    -- Apart from the selection's color, which is "highlight".
    local style = changed and "road" or "accent"
    local spans = {
        { text = mark, style = style },
        { text = " " },
        { text = source.problem and source.name or pad(source.name, cols.name), style = style },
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

-- Under a row, opened or not: why it failed, or the commits an update
-- brought, all of them once it is opened.
local function under(source, cols, all)
    local out, log = {}, source.log or {}
    local indent = string.rep(" ", cols.margin + 4)
    if source.message then
        for _, line in ipairs(wrap(source.message, cols.width - #indent)) do
            out[#out + 1] = row(cols, { { text = indent:sub(cols.margin + 1) .. line } })
        end
    end
    local shown = all and #log or math.min(#log, LOG_LINES)
    for i = 1, shown do
        local hash, subject = log[i]:match("^(%S+) ?(.*)$")
        out[#out + 1] = row(cols, {
            { text = indent:sub(cols.margin + 1) .. hash .. " ", style = "muted" },
            { text = subject },
        })
    end
    if shown < #log then out[#out + 1] = { { text = indent .. ("%d more"):format(#log - shown), style = "muted" } } end
    return out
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

local function span(text, style) return { text = text, style = style } end

-- Along the top: the actions with their keys, and how many repositories
-- are fetched, which the bar counts too.
local function header(list, cols)
    local n = 0
    for _, source in ipairs(list) do
        if source.fetched then n = n + 1 end
    end
    local count = n == 1 and "1 repository" or ("%d repositories"):format(n)
    local spans, used = {}, cols.margin + #count
    for _, action in ipairs({ { "Update", "u" }, { "Restore", "R" }, { "Help", "?" }, { "Close", "q" } }) do
        local cells = #action[1] + #action[2] + 6
        if used + cells > cols.width then break end
        spans[#spans + 1] = span(action[1] .. " ")
        spans[#spans + 1] = span("(" .. action[2] .. ")", "accent")
        spans[#spans + 1] = span("   ")
        used = used + cells
    end
    spans[#spans + 1] = span(string.rep(" ", cols.width - used), "muted")
    spans[#spans + 1] = span(count, "muted")
    return row(cols, spans)
end

local function ago(at)
    local s = math.max(0, math.floor(os.time() - at))
    if s < 60 then return "just now" end
    if s < 3600 then return ("%d min ago"):format(s // 60) end
    if s < 86400 then return ("%d h ago"):format(s // 3600) end
    return s < 2 * 86400 and "1 day ago" or ("%d days ago"):format(s // 86400)
end

-- Under it: the bar while something runs, then what came of it, and
-- whether to restart beside that or, where it does not fit, under it.
local function progress(op, list, cols)
    if not op then return nil end
    if op.running then
        local count = (" %d/%d"):format(op.done, op.total)
        local line = window.bar(op.done, op.total, cols.width - 2 * cols.margin - #count)
        line[#line + 1] = span(count, "muted")
        return { row(cols, line) }
    end
    local restart = op.restart and "   restart ttymap to load the changes" or ""
    local text
    if op.kind == "install" then
        text = ("%d installed, %d failed"):format(op.total - op.failed, op.failed)
    else
        local names = {}
        for _, id in ipairs(op.changed_ids) do
            for _, source in ipairs(list) do
                if source.id == id then names[#names + 1] = source.name end
            end
        end
        text = runner.summary(op.changed, op.failed, names, cols.width - 2 * cols.margin)
    end
    local room = cols.width - 2 * cols.margin
    if columns(text) + #restart <= room or not op.restart then
        return { row(cols, { span(text, "muted"), span(restart, "accent") }) }
    end
    return { row(cols, { span(text, "muted") }), row(cols, { span(restart:match("^ *(.*)$"), "accent") }) }
end

local function build_items(width)
    local list = sources()
    local cols = layout(list, width)
    local items, at = { header(list, cols) }, nil
    rows, last = { false }, nil
    local function other(item)
        items[#items + 1] = item
        rows[#rows + 1] = false
    end
    local op = pack.progress()
    for _, line in ipairs(progress(op, list, cols) or {}) do
        other(line)
    end
    if follow and op and not op.running then
        follow = false
        for _, source in ipairs(op.changed > 0 and list or {}) do
            if source.section == "Updated" then
                cursor = { id = source.id, line = 0 }
                break
            end
        end
    end
    for _, section in ipairs(SECTIONS) do
        local mine, newest = {}, nil
        for _, source in ipairs(list) do
            if source.section == section then
                mine[#mine + 1] = source
                newest = source.at and math.max(newest or source.at, source.at) or newest
            end
        end
        if #mine > 0 then
            other({})
            local title = { span(section, "accent"), span((" (%d)"):format(#mine), "muted") }
            if section == "Updated" and newest then title[#title + 1] = span("  " .. ago(newest), "muted") end
            other(row(cols, title))
        end
        for _, source in ipairs(mine) do
            local lines = under(source, cols, opened[source.id])
            table.insert(lines, 1, source_row(source, cols))
            if opened[source.id] then
                local more = details(source, cols)
                table.move(more, 1, #more, #lines + 1, lines)
            end
            local mine_now = cursor and cursor.id == source.id and cursor
            if mine_now then at = #items + math.min(mine_now.line, #lines - 1) + 1 end
            for line, item in ipairs(lines) do
                items[#items + 1] = item
                rows[#rows + 1] = { id = source.id, line = line - 1 }
            end
            if mine_now and mine_now.line == 0 and #lines > 1 then last = #items end
        end
    end
    while #items + 2 < tallest do
        other({})
    end
    other({})
    local more = { span("Find more plugins at ", "muted"), span(URL_PLUGINS, "link") }
    if cols.margin + columns(more[1].text .. URL_PLUGINS) > cols.width then table.remove(more, 1) end
    other(row(cols, more))
    tallest = #items
    -- The selection stays on its source as that moves between sections.
    if not at then
        at = 1
        while not rows[at] and at < #rows do
            at = at + 1
        end
        cursor = rows[at] or nil
    end
    selected = at
    return items
end

local function move(dir, only_sources)
    follow = false
    local from = selected
    repeat
        selected = window.cycle(selected, #rows, dir)
    until (rows[selected] and (not only_sources or rows[selected].line == 0)) or selected == from
    cursor = rows[selected] or nil
end

local function stop_watching()
    if watching then watching:remove() end
    watching = nil
end

local function close()
    if w then w:close() end
    w, auto = nil, false
    stop_watching()
end

local function handle_key(key)
    local char = key.code == "Char" and not key.ctrl and not key.alt and key.char
    if window.up_pressed(key) then
        move(-1, key.ctrl)
    elseif window.down_pressed(key) then
        move(1, key.ctrl)
    elseif key.code == "Enter" then
        cursor = cursor or rows[selected] or nil
        if cursor then
            opened[cursor.id] = not opened[cursor.id] or nil
            cursor = { id = cursor.id, line = 0 }
        end
    elseif window.is_close_key(key) then
        close()
        return nil
    elseif char == "u" then
        pack.run("update")
    elseif char == "R" then
        pack.run("restore")
    else
        return { ignore = true }
    end
    auto = false
    return nil
end

local function open()
    opened, cursor, selected, tallest = {}, nil, 1, 0
    build_items(0)
    w = ttymap.window.open({
        name = "plugins",
        place = "center",
        width = WIDTH,
        height = HEIGHT,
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

local function toggle()
    if w then
        if not w:show() then close() end
        return
    end
    open()
end

-- Closes a window an install opened, a moment after it went well.
local function close_when_done()
    stop_watching()
    watching = ttymap.on_tick(function()
        local op = pack.progress()
        if not auto or not op then return stop_watching() end
        if op.running then return end
        if op.failed > 0 then
            auto = false
        elseif ttymap.now() - op.ended >= LINGER_S then
            close()
        end
    end)
end

pack.show_with({
    open = function(kind)
        follow = true
        if not w then
            open()
            auto = kind == "install"
        end
        if auto then close_when_done() end
    end,
    is_open = function() return w ~= nil end,
})

ttymap.register_palette_command({ label = "Plugins", invoke = toggle })
