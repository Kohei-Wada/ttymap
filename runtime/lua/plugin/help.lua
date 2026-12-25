-- help — keybinding cheatsheet shown as a centred popup.
--
-- Starts with the keys of the window that had focus when it opened
-- (`ttymap.window.focused()`). The rest is built at render time from
-- `ttymap.keymap.list()`, so registration order doesn't matter. Two
-- columns side by side where the window is wide enough, else one.

local fmt = require "ttymap.fmt"
local whats_new = require "ttymap.whats_new"
local window = require "ttymap.window"

local URL_USAGE = "https://kohei-wada.github.io/ttymap/docs/usage.html"
local URL_MAPSCII = "https://github.com/rastapasta/mapscii"
local URL_PLUGINS = "https://github.com/ttymap"
local URL_HOME = "https://github.com/Kohei-Wada/ttymap"
local URL_RELEASE = "https://github.com/Kohei-Wada/ttymap/releases/tag/v"

local GAP = 3 -- cells between the two columns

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
-- `{ title, text = { line, ... } }`, of the left column and of the right one.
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
    local news, version = whats_new.get(ttymap.version)
    if news then left[#left + 1] = { title = "What's new in " .. version, text = news } end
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
            cells = fmt.width(text)
            width = math.max(width, cells)
            lines[#lines + 1] = { { { text = text, style = "body" } }, cells }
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

local function columns()
    local left, right = build_sections()
    local llines, lw = column(left)
    local rlines, rw = column(right)
    return llines, lw, rlines, rw
end

local function two_column_width()
    local _, lw, _, rw = columns()
    return 1 + lw + GAP + rw + 1
end

local function build_lines(width)
    local llines, lw, rlines, rw = columns()
    local lines = {}
    local function add(...)
        local line = { { text = " ", style = "body" } }
        for _, spans in ipairs({ ... }) do
            for _, span in ipairs(spans) do
                line[#line + 1] = span
            end
        end
        lines[#lines + 1] = line
    end

    if 1 + lw + GAP + rw + 1 <= width then
        for i = 1, math.max(#llines, #rlines) do
            local l, r = llines[i] or { {}, 0 }, rlines[i] or { {}, 0 }
            add(l[1], { { text = string.rep(" ", lw - l[2] + GAP), style = "body" } }, r[1])
        end
    else
        for _, l in ipairs(llines) do
            add(l[1])
        end
        add({})
        for _, r in ipairs(rlines) do
            add(r[1])
        end
    end
    add({})
    add({ { text = "ttymap v" .. ttymap.version, style = "accent" } })
    local links = {
        { "How to use", URL_USAGE },
        { "Inspired by", URL_MAPSCII },
        { "More plugins", URL_PLUGINS },
        { "Bugs and PRs", URL_HOME },
    }
    local news, version = whats_new.get(ttymap.version)
    if news then table.insert(links, 1, { "What's new", URL_RELEASE .. version }) end
    for _, link in ipairs(links) do
        add({ { text = pad(link[1], 15), style = "body" }, { text = link[2], style = "link" } })
    end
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
        width = two_column_width(),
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
