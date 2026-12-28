-- help — keybinding cheatsheet shown as a centred popup.
--
-- Starts with the keys of the window that had focus when it opened
-- (`ttymap.window.focused()`). The rest is built at render time from
-- `ttymap.keymap.list()`, so registration order doesn't matter. What is
-- new in this version (`ttymap.whats_new`) is a third column where the
-- window is wide enough; else it goes below two columns, its items side
-- by side as far as they fit; else everything is one column. Under the
-- windows, what the plugins of the ttymap org do and where to find them.

local fmt = require "ttymap.fmt"
local whats_new = require "ttymap.whats_new"
local window = require "ttymap.window"

local URL_USAGE = "https://kohei-wada.github.io/ttymap/docs/usage.html"
local URL_MAPSCII = "https://github.com/rastapasta/mapscii"
local URL_PLUGINS = "https://github.com/ttymap"
local URL_HOME = "https://github.com/Kohei-Wada/ttymap"
local URL_RELEASE = "https://github.com/Kohei-Wada/ttymap/releases/tag/v"

local GAP = 6 -- cells between columns
local PAD = 2 -- blank cells inside the border, left and right

-- Built-in actions in the order the map column shows them. Actions with
-- a `label` share one row while all are bound with as many keys each.
local MAP = {
    { label = "Pan", "pan_left", "pan_down", "pan_up", "pan_right" },
    { label = "Pan left / right (fast)", "pan_left_fast", "pan_right_fast" },
    { label = "Pan up / down (half)", "pan_up_half", "pan_down_half" },
    { label = "Zoom in / out", "zoom_in", "zoom_out" },
    { "zoom_to_world" },
    { key = "gg", label = "Zoom to world" },
    { "reset_position" },
    { "toggle_3d" },
    { label = "Rotate left / right", "rotate_left", "rotate_right" },
    { label = "Pitch up / down (3D)", "pitch_up", "pitch_down" },
    { "north_up" },
    { "toggle_windows" },
    { "quit" },
}

local MOUSE = {
    { key = "Drag / Scroll", label = "Pan / zoom" },
    { key = "Right / C-Left drag", label = "Turn, tilt in 3D" },
}

local ARROWS = "Left Down Up Right"

local MORE = {
    title = "Get more plugins",
    text = {
        { "Drive a car, ride a dragon, see the wind.", "body" },
        { "Browse them, and add one in init.lua:", "body" },
        { URL_PLUGINS, "link" },
    },
}

local w = nil -- popup handle while open; nil while closed

local function pad(s, width) return s .. string.rep(" ", width - fmt.width(s)) end

local function keys_of(row) return table.concat(row.keys, ", ") end

-- The keys of `rows` on one row: their first keys, then their second keys, ...
local function shared_keys(rows)
    local parts = {}
    for i = 1, #rows[1].keys do
        local keys = {}
        for j, row in ipairs(rows) do
            keys[j] = row.keys[i]
        end
        local s = table.concat(keys, " ")
        parts[i] = s == ARROWS and "arrows" or s
    end
    return table.concat(parts, ", ")
end

local function shareable(rows, n)
    if n < 2 or #rows ~= n then return false end
    for _, row in ipairs(rows) do
        if #row.keys ~= #rows[1].keys then return false end
    end
    return true
end

-- The window that had focus when help opened.
local focused = { name = "", keys = {} }

-- The sections, `{ title, rows = { { key, label }, ... } }` or
-- `{ title, text = { { line, style }, ... } }`, of the left column and of the right one.
local function build_sections()
    local list = ttymap.keymap.list()
    local builtin = {}
    local windows = {
        { key = "Tab/S-Tab", label = "Cycle focus" },
        { key = ":", label = "Command palette" },
    }
    for _, row in ipairs(list) do
        if #row.keys > 0 and row.label ~= "" then
            if row.builtin then
                builtin[row.id] = row
            else
                windows[#windows + 1] = { key = keys_of(row), label = row.label }
            end
        end
    end

    local map = {}
    for _, entry in ipairs(MAP) do
        if entry.key then
            map[#map + 1] = entry
        else
            local rows = {}
            for _, id in ipairs(entry) do
                rows[#rows + 1] = builtin[id]
                builtin[id] = nil
            end
            if shareable(rows, #entry) then
                map[#map + 1] = { key = shared_keys(rows), label = entry.label }
            else
                for _, row in ipairs(rows) do
                    map[#map + 1] = { key = keys_of(row), label = row.label }
                end
            end
        end
    end
    for _, row in ipairs(list) do
        if builtin[row.id] then map[#map + 1] = { key = keys_of(row), label = row.label } end
    end
    for _, row in ipairs(MOUSE) do
        map[#map + 1] = row
    end

    local left = {}
    if #focused.keys > 0 then left[1] = { title = focused.name, rows = focused.keys } end
    left[#left + 1] = { title = "windows", rows = windows }
    left[#left + 1] = MORE
    return left, { { title = "map", rows = map } }
end

-- The lines of a column, `{ spans, cells }` each, and its width in cells.
local function column(sections)
    local keyw, width = 0, 0
    for _, section in ipairs(sections) do
        for _, row in ipairs(section.rows or {}) do
            keyw = math.max(keyw, fmt.width(row.key))
        end
    end
    local lines = {}
    for i, section in ipairs(sections) do
        if i > 1 then lines[#lines + 1] = { {}, 0 } end
        local cells = fmt.width(section.title)
        width = math.max(width, cells)
        lines[#lines + 1] = { { { text = section.title, style = "accent" } }, cells }
        for _, text in ipairs(section.text or {}) do
            cells = fmt.width(text[1])
            width = math.max(width, cells)
            lines[#lines + 1] = { { { text = text[1], style = text[2] } }, cells }
        end
        for _, row in ipairs(section.rows or {}) do
            cells = keyw + 1 + fmt.width(row.label)
            width = math.max(width, cells)
            lines[#lines + 1] = {
                {
                    { text = pad(row.key, keyw), style = "accent" },
                    { text = " " .. row.label, style = "body" },
                },
                cells,
            }
        end
    end
    return lines, width
end

local BLANK = { {}, 0 }

local function line(text, style) return { { { text = text, style = style } }, fmt.width(text) } end

-- An item of what is new: its name in the accent color, then the line
-- that explains it.
local function item_lines(item) return { line(item[1], "accent"), line(item[2], "body") } end

-- What is new in this version as `{ head, items, link, width }`: the
-- lines of its title, of each item and of the release link, and the
-- widest item; nil without lines for this version.
local function news()
    local items, version = whats_new.get(ttymap.version)
    if not items then return nil end
    local n = { head = line("What's new in " .. version, "accent"), items = {}, width = 0 }
    n.link = line(URL_RELEASE .. version, "link")
    for i, item in ipairs(items) do
        n.items[i] = item_lines(item)
        for _, l in ipairs(n.items[i]) do
            n.width = math.max(n.width, l[2])
        end
    end
    return n
end

-- `{ lines, width }` side by side: the lines of the rows.
local function side_by_side(cols)
    local rows = 0
    for _, c in ipairs(cols) do
        rows = math.max(rows, #c[1])
    end
    local out = {}
    for i = 1, rows do
        local spans = {}
        for j, c in ipairs(cols) do
            local l = c[1][i] or BLANK
            for _, span in ipairs(l[1]) do
                spans[#spans + 1] = span
            end
            if j < #cols then spans[#spans + 1] = { text = string.rep(" ", c[2] - l[2] + GAP), style = "body" } end
        end
        out[i] = { spans, 0 }
    end
    return out
end

-- The window's width for `cols` side by side.
local function span(cols)
    local cells = PAD + PAD
    for j, c in ipairs(cols) do
        cells = cells + c[2] + (j > 1 and GAP or 0)
    end
    return cells
end

-- What is new as lines, its items `k` side by side.
local function news_lines(n, k)
    local out = { n.head, BLANK }
    for i = 1, #n.items, k do
        if i > 1 then out[#out + 1] = BLANK end
        local cols = {}
        for j = i, math.min(i + k - 1, #n.items) do
            cols[#cols + 1] = { n.items[j], n.width }
        end
        for _, l in ipairs(side_by_side(cols)) do
            out[#out + 1] = l
        end
    end
    out[#out + 1] = BLANK
    out[#out + 1] = n.link
    return out
end

local function news_width(n) return math.max(n.head[2], n.link[2], n.width) end

-- The left and right columns, `{ lines, width }` each.
local function columns()
    local left, right = build_sections()
    local llines, lw = column(left)
    local rlines, rw = column(right)
    return { llines, lw }, { rlines, rw }
end

local function wanted_width()
    local l, r = columns()
    local n = news()
    if n then return span({ l, r, { news_lines(n, 1), news_width(n) } }) end
    return span({ l, r })
end

local function build_lines(width)
    local l, r = columns()
    local n = news()
    local lines = {}
    local function add(ls)
        for _, ln in ipairs(ls) do
            local spans = #ln[1] > 0 and { { text = string.rep(" ", PAD), style = "body" } } or {}
            for _, s in ipairs(ln[1]) do
                spans[#spans + 1] = s
            end
            lines[#lines + 1] = spans
        end
    end

    add({ BLANK })
    local third = n and { news_lines(n, 1), news_width(n) }
    if third and span({ l, r, third }) <= width then
        add(side_by_side({ l, r, third }))
    elseif span({ l, r }) <= width and (not n or span({ third }) <= width) then
        add(side_by_side({ l, r }))
        if n then
            local k = 1
            while k < #n.items and span({ { {}, (k + 1) * n.width + k * GAP } }) <= width do
                k = k + 1
            end
            add({ BLANK })
            add(news_lines(n, k))
        end
    else
        add(l[1])
        if third then
            add({ BLANK })
            add(third[1])
        end
        add({ BLANK })
        add(r[1])
    end
    add({ BLANK, line("ttymap v" .. ttymap.version, "accent") })
    for _, link in ipairs({
        { "How to use", URL_USAGE },
        { "Inspired by", URL_MAPSCII },
        { "Bugs and PRs", URL_HOME },
    }) do
        add({ { { { text = pad(link[1], 15), style = "body" }, { text = link[2], style = "link" } }, 0 } })
    end
    add({ BLANK })
    return lines
end

local function close()
    if w then
        w:close()
        w = nil
    end
end

local function open()
    if w then return end
    -- `plugin.turn_hint` stops saying how to open help once it has been.
    if ttymap.storage then ttymap.storage.open("help"):set("opened", true) end
    focused = ttymap.window.focused()
    w = ttymap.window.open({
        name = "help",
        place = "center",
        width = wanted_width(),
        keys = {
            { key = "↑↓ PgUp PgDn", label = "scroll" },
            { key = "q / Esc", label = "close" },
        },
        render = build_lines,
        handle_key = function(key)
            if window.is_close_key(key) then
                close()
                return nil
            end
            -- Everything else (j/k pan, : palette …) falls through
            -- to the base layer. The bridge intercepts ↑ ↓ PgUp
            -- PgDn Home End C-n C-p for built-in section scroll
            -- because help has no selection logic of its own.
            return { ignore = true }
        end,
    })
end

local function toggle()
    if not w then
        open()
    elseif not w:show() then
        close()
    end
end

ttymap.register_palette_command({ id = "help", label = "Toggle help", key = "?", invoke = toggle })
