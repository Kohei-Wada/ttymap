-- minimap — bottom-left chrome in the 3D view: a small flat map of the
-- coast, rivers and large roads, heading up. While the flight plugin
-- flies an aircraft, the aircraft is at its centre and its heading up;
-- otherwise the camera's eye and the camera's heading. Never in 2D.
--
-- `M` (or the palette) shows and hides it in 3D; `setup{ shown = false }`
-- starts it hidden. Its N takes the compass needle's color.

local dial = require "ttymap.dial"
local options = require "ttymap.options"

local M = {}

-- Cells inside the frame, and the map's zoom.
local COLS, ROWS, ZOOM = 31, 13, 9

local DEFAULTS = { shown = true }
local shown = DEFAULTS.shown
-- The last frame was 3D.
local in_3d = false

-- The cell on the box's edge `deg` clockwise from its top, seen from its centre.
local function edge(c0, r0, w, h, deg)
    local cx, cy = c0 + (w - 1) / 2, r0 + (h - 1) / 2
    -- A cell is twice as tall as it is wide.
    local dx, dy = math.sin(math.rad(deg)), -math.cos(math.rad(deg)) / 2
    local t = math.min((w - 1) / 2 / math.max(math.abs(dx), 1e-9), (h - 1) / 2 / math.max(math.abs(dy), 1e-9))
    return math.floor(cx + dx * t + 0.5), math.floor(cy + dy * t + 0.5)
end

-- The aircraft flying, when the flight plugin is loaded.
local function flight()
    local tps = package.loaded["plugin.tps"]
    return type(tps) == "table" and type(tps.current) == "function" and tps.current() or nil
end

ttymap.on_tick(function(frame)
    local cam = frame:camera()
    in_3d = cam.mode == "3d"
    if not in_3d or not shown or not frame:show_ui() then return end
    local w, h = COLS + 2, ROWS + 2
    local ah = frame:area_height()
    if frame:area_width() < w + 2 or ah < h + 6 then return end

    local at, mark = flight(), "▲"
    if at == nil then
        local eye = frame:eye() or cam
        at, mark = { lon = eye.lon, lat = eye.lat, heading = cam.heading }, "●"
    end
    frame:inset({ lon = at.lon, lat = at.lat, zoom = ZOOM, heading = at.heading, cols = COLS, rows = ROWS })
    -- Above the line bottom left and the attribution under it.
    local r0 = ah - 2 - h
    if not frame:draw_inset(1, r0 + 1) then return end
    frame:text_at(0, r0, "╭" .. string.rep("─", w - 2) .. "╮", "muted")
    for r = r0 + 1, r0 + h - 2 do
        frame:text_at(0, r, "│", "muted")
        frame:text_at(w - 1, r, "│", "muted")
    end
    frame:text_at(0, r0 + h - 1, "╰" .. string.rep("─", w - 2) .. "╯", "muted")
    frame:text_at(math.floor(w / 2), r0 + math.floor(h / 2), mark, "accent", { reverse = true })
    local nc, nr = edge(0, r0, w, h, -at.heading)
    frame:text_at(nc, nr, "N", dial.compass_needle or "label_city")
end)

ttymap.register_palette_command({
    id = "minimap",
    key = "M",
    label = "Toggle minimap",
    invoke = function()
        if in_3d then shown = not shown end
    end,
})

function M.setup(o) shown = options.merge(DEFAULTS, o).shown end

return M
