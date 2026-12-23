-- ttymap.caption — one caption centred near the bottom of the map, for
-- a tour to narrate (`ttymap ctl say`). A new caption replaces the old
-- one; it stays until `seconds` pass, if given, or until cleared.
--
--   caption.show(text, seconds?)   empty or nil text clears it
--   caption.clear()
--
-- At most MAX_LINES lines, each at most MAX_COLS columns and narrower
-- than the map less SIDE columns on either side, so the caption keeps
-- clear of the compass on the right. It sits above the scale bar and
-- attribution on the last row, and is drawn over windows too.

local fmt = require "ttymap.fmt"

local M = {}

local MAX_COLS = 72
local MAX_LINES = 2
local SIDE = 16
local MIN_COLS = 8

local text, expires
local tick
-- The box for `text` at `box_cols` columns, bottom row first.
local box, box_cols

local function now() return ttymap.now() end

local function cols_for(width) return math.min(MAX_COLS, math.max(width - 2 * SIDE, MIN_COLS)) end

local function build(cols)
    local lines, inner = fmt.wrap(text, cols, MAX_LINES), 0
    for _, l in ipairs(lines) do
        inner = math.max(inner, (fmt.width(l)))
    end
    local border = string.rep("─", inner + 2)
    local rows = { { "╰" .. border .. "╯", "body" } }
    for i = #lines, 1, -1 do
        local gap = inner - fmt.width(lines[i])
        local left = gap // 2
        local padded = string.rep(" ", left) .. lines[i] .. string.rep(" ", gap - left)
        rows[#rows + 1] = { "│ " .. padded .. " │", "highlight" }
    end
    rows[#rows + 1] = { "╭" .. border .. "╮", "body" }
    return rows
end

local FRONT = { front = true }

local function draw(frame)
    if not text then return end
    if expires and now() >= expires then
        M.clear()
        return
    end
    local width = frame:area_width()
    local cols = cols_for(width)
    if width < cols + 4 then return end
    if box_cols ~= cols then
        box, box_cols = build(cols), cols
    end
    for i, r in ipairs(box) do
        frame:text_anchored("bottom", i, r[1], r[2], FRONT)
    end
end

function M.show(s, seconds)
    if s == nil or s == "" then
        M.clear()
        return
    end
    text, box_cols = s, nil
    expires = seconds and now() + seconds or nil
    if not tick then tick = ttymap.on_tick(draw) end
end

function M.clear()
    text, expires = nil, nil
    if tick then
        tick:remove()
        tick = nil
    end
end

return M
