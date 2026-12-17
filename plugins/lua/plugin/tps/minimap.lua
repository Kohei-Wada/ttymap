-- The minimap: a small flat map of the coast, rivers and large roads
-- bottom left while flying, the aircraft at its centre and its heading up.

local M = {}

-- Cells inside the frame, and the map's zoom.
local COLS, ROWS, ZOOM = 31, 13, 9

-- The cell on the box's edge `deg` clockwise from its top, seen from its centre.
local function edge(c0, r0, w, h, deg)
    local cx, cy = c0 + (w - 1) / 2, r0 + (h - 1) / 2
    -- A cell is twice as tall as it is wide.
    local dx, dy = math.sin(math.rad(deg)), -math.cos(math.rad(deg)) / 2
    local t = math.min((w - 1) / 2 / math.max(math.abs(dx), 1e-9), (h - 1) / 2 / math.max(math.abs(dy), 1e-9))
    return math.floor(cx + dx * t + 0.5), math.floor(cy + dy * t + 0.5)
end

function M.draw(frame, f)
    if not f or not frame.inset then return end
    local w, h = COLS + 2, ROWS + 2
    local ah = frame:area_height()
    if frame:area_width() < w + 2 or ah < h + 6 then return end
    frame:inset({ lon = f.lon, lat = f.lat, zoom = ZOOM, heading = f.heading, cols = COLS, rows = ROWS })
    -- Above the line bottom left and the attribution under it.
    local r0 = ah - 2 - h
    if not frame:draw_inset(1, r0 + 1) then return end
    frame:text_at(0, r0, "╭" .. string.rep("─", w - 2) .. "╮", "muted")
    for r = r0 + 1, r0 + h - 2 do
        frame:text_at(0, r, "│", "muted")
        frame:text_at(w - 1, r, "│", "muted")
    end
    frame:text_at(0, r0 + h - 1, "╰" .. string.rep("─", w - 2) .. "╯", "muted")
    frame:text_at(math.floor(w / 2), r0 + math.floor(h / 2), "▲", "accent", { reverse = true })
    local nc, nr = edge(0, r0, w, h, -f.heading)
    frame:text_at(nc, nr, "N", "body")
end

return M
