-- help — keybinding cheatsheet shown as a centred popup.
--
-- Starts with the keys of the window that had focus when it opened
-- (`ttymap.api.window.focused()`). The rest is built at render time from
-- `ttymap.keymap.list()`, so registration order doesn't matter.
-- Its own key goes on the map's last row once the first frame is drawn,
-- after `init.lua` may have rebound it.

local window = require "ttymap.window"

local URL_MAPSCII = "https://github.com/rastapasta/mapscii"
local URL_HOME = "https://github.com/Kohei-Wada/ttymap"

local w = nil  -- popup handle while open; nil while closed

-- Pad `s` on the right with spaces so column-aligned cheatsheet
-- rows line up under each other.
local function lpad_right(s, width)
    local n = utf8.len(s) or #s
    return s .. string.rep(" ", width - n)
end

local function text_line(t)
    return { { text = t, style = "body" } }
end

local function url_line(u)
    return {
        { text = " ",  style = "body" },
        { text = u,    style = "link" },
    }
end

local function blank_line()
    return { { text = "", style = "body" } }
end

local function key_line(key, label)
    return {
        { text = " ",                    style = "body" },
        { text = lpad_right(key, 20),    style = "accent" },
        { text = " " .. label,           style = "body" },
    }
end

local function head_line(t)
    return { { text = " " .. t, style = "accent" } }
end

-- The window that had focus when help opened.
local focused = { name = "", keys = {} }

local function build_lines()
    local lines = {}
    local function add(line) table.insert(lines, line) end

    if #focused.keys > 0 then
        add(head_line(focused.name))
        for _, entry in ipairs(focused.keys) do
            add(key_line(entry.key, entry.label))
        end
        add(blank_line())
    end

    add(head_line("windows"))
    add(key_line("Tab/S-Tab", "Cycle focus"))
    add(key_line(":", "Command palette"))
    local map_rows = {}
    for _, row in ipairs(ttymap.keymap.list()) do
        if #row.keys > 0 and row.label ~= "" then
            local line = key_line(table.concat(row.keys, ", "), row.label)
            if row.builtin then
                map_rows[#map_rows + 1] = line
            else
                add(line)
            end
        end
    end
    add(blank_line())

    add(head_line("map"))
    for _, line in ipairs(map_rows) do add(line) end
    add(key_line("gg", "Zoom to world"))
    add(key_line("Drag / Scroll", "Pan / zoom (mouse)"))
    add(key_line("Right / C-Left drag", "Turn, and tilt in 3D (mouse)"))
    add(blank_line())

    add(head_line("ttymap v" .. ttymap.version))
    add(text_line(" Inspired by and built on ideas from mapscii:"))
    add(url_line(URL_MAPSCII))
    add(text_line(" Bug reports and pull requests welcome:"))
    add(url_line(URL_HOME))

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
    focused = ttymap.api.window.focused()
    w = ttymap.api.window.open({
        name = "help",
        place = "center",
        keys = {
            { key = "↑↓ PgUp PgDn", label = "scroll" },
            { key = "q / Esc",      label = "close" },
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

local hint
hint = ttymap.api.frame.on_tick(function()
    hint:remove()
    for _, row in ipairs(ttymap.keymap.list()) do
        if row.id == "help" and #row.keys > 0 then
            ttymap.api.frame.set_hint(row.keys[1] .. " " .. row.label)
        end
    end
end)
