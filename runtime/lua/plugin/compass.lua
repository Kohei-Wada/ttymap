-- compass — bottom-right chrome on the flat map: a round dial above the
-- scale bar; in 3D the minimap's N stands in for it. The ring and the
-- tick for the camera's forward direction stay put; the needle points
-- north and turns with the camera, with an N at its tip. A line under the dial names the
-- heading (`NE  30°`).
--
-- Hidden on a map area under MIN_ROWS rows, where the dial would run
-- into the info readouts in the top-right.
--
-- The needle and its N take the color `needle`: a color name or an
-- xterm-256 index, set from init.lua with
-- `require("plugin.compass").needle = 196`.

local chrome = require("ttymap.chrome")
local dial = require("ttymap.dial")

local M = { needle = "label_city" }

local W, H = dial.WIDTH, dial.HEIGHT
local ROW = 1      -- rows up from the bottom: the scale bar has the last row
local MIN_ROWS = 20 -- info's 12 rows, the dial and its label, the scale bar

ttymap.on_tick(function(frame)
    -- For the flight's compass dial.
    dial.compass_needle = M.needle
    if chrome.held("compass") then return end
    if not frame:show_ui() or frame:camera().mode == "3d" then return end
    if frame:area_height() < MIN_ROWS or frame:area_width() < W then return end

    local heading = frame:camera().heading
    local cells = dial.compass(heading, M.needle):cells()
    frame:text_anchored("bottom-right", ROW, dial.compass_label(heading), "muted")
    for r = 1, H do
        dial.draw_anchored(frame, "bottom-right", ROW + H + 1 - r, cells[r], "body")
    end
end)

return M
