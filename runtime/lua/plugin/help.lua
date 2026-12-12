-- help — keybinding cheatsheet shown as a centred popup.
--
-- Starts with the keys of the window that had focus when it opened.
-- The rest is built lazily at render time from
-- `ttymap.help:palette_entries()` (sibling plugins' palette hints) and
-- `ttymap.help:keymap_entries()` (live keymap actions), so
-- registration order doesn't matter.
--
-- Pure-action plugin: no `on_tick` (static cheatsheet, no async
-- work, no map paint). Just a palette command + keybind that open
-- the popup window via `ttymap.api.card.open`.

local sidebar = require "ttymap.sidebar"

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
    for _, entry in ipairs(ttymap.help:palette_entries()) do
        add(key_line(entry.key, entry.label))
    end
    add(blank_line())

    add(head_line("map"))
    for _, entry in ipairs(ttymap.help:keymap_entries()) do
        add(key_line(entry.key, entry.label))
    end
    add(key_line("gg", "Zoom to world"))
    add(key_line("Drag / Scroll", "Pan / zoom (mouse)"))
    add(key_line("Right / C-Left drag", "Turn / tilt (3D, mouse)"))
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
    focused = ttymap.help:focused()
    w = ttymap.api.card.open({
        name = "help",
        place = "center",
        footer_hints = {
            { key = "↑↓ PgUp PgDn", label = "scroll" },
            { key = "q / Esc",      label = "close" },
        },
        render = build_lines,
        handle_key = function(key)
            if sidebar.is_close_key(key) then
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

ttymap.register_palette_command({ label = "Toggle help", hint = "?", invoke = toggle })
ttymap.register_keybind("?", toggle)
