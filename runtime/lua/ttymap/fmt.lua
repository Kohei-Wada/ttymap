-- ttymap.fmt — formatting helpers shared across bundled plugins.
--
-- Resolved from the runtime path like every `ttymap.<name>` lib
-- (`install_builtin_searcher` in ttymap-lua/src/vm.rs). Bundled and
-- user plugins alike do `local fmt = require "ttymap.fmt"`.

local M = {}

--- Format a distance in metres as a short human-readable string.
--- < 1 km → integer metres ("823m"); ≥ 1 km → one-decimal kilometres
--- ("1.2km").
function M.distance(meters)
    if meters < 1000 then return string.format("%dm", math.floor(meters + 0.5)) end
    return string.format("%.1fkm", meters / 1000)
end

-- Code points two columns wide / of no width, as `{ first, last }`.
local WIDE = {
    { 0x1100, 0x115F },
    { 0x2E80, 0x303E },
    { 0x3041, 0xA4CF },
    { 0xAC00, 0xD7A3 },
    { 0xF900, 0xFAFF },
    { 0xFE30, 0xFE6F },
    { 0xFF00, 0xFF60 },
    { 0xFFE0, 0xFFE6 },
    { 0x1F300, 0x1FAFF },
    { 0x20000, 0x3FFFD },
}
local ZERO = {
    { 0x0300, 0x036F },
    { 0x200B, 0x200F },
    { 0x3099, 0x309A },
    { 0xFE00, 0xFE0F },
}

local function within(ranges, c)
    for _, r in ipairs(ranges) do
        if c >= r[1] and c <= r[2] then return true end
    end
    return false
end

local function char_width(c) return within(ZERO, c) and 0 or within(WIDE, c) and 2 or 1 end

--- Columns `s` takes in a terminal, and how many of its bytes fit in
--- `max` columns. Malformed UTF-8 counts bytes.
function M.width(s, max)
    if not utf8.len(s) then return #s, math.min(#s, max or #s) end
    local w, fits = 0, 0
    for at, c in utf8.codes(s) do
        w = w + char_width(c)
        if not max or w <= max then fits = at + #utf8.char(c) - 1 end
    end
    return w, fits
end

--- `s` broken into lines of at most `cols` columns: at a space where
--- the line has one, else between characters (CJK has no spaces), and
--- at each newline. With `max_lines`, the last line kept ends in "..."
--- when text is left over.
function M.wrap(s, cols, max_lines)
    s = s:gsub("[%c]", function(c) return c == "\n" and "\n" or " " end)
    if not utf8.len(s) then s = s:gsub("[\128-\255]", "?") end
    local lines = {}
    for para in (s .. "\n"):gmatch("(.-)\n") do
        local line, w, space = {}, 0, nil
        for _, c in utf8.codes(para) do
            local cw = char_width(c)
            if w + cw > cols and #line > 0 then
                local rest = {}
                if c == 32 then
                    space = nil
                elseif space then
                    for i = space + 1, #line do
                        rest[#rest + 1] = line[i]
                    end
                    for i = #line, space, -1 do
                        line[i] = nil
                    end
                end
                lines[#lines + 1] = table.concat(line):gsub(" +$", "")
                line, w, space = rest, M.width(table.concat(rest)), nil
                if c == 32 and #line == 0 then goto continue end
            end
            line[#line + 1] = utf8.char(c)
            w = w + cw
            if c == 32 then space = #line end
            ::continue::
        end
        lines[#lines + 1] = table.concat(line):gsub(" +$", "")
    end
    if max_lines and #lines > max_lines then
        local last = lines[max_lines]
        local _, fits = M.width(last, cols - 3)
        lines[max_lines] = last:sub(1, fits) .. "..."
        for i = #lines, max_lines + 1, -1 do
            lines[i] = nil
        end
    end
    return lines
end

return M
