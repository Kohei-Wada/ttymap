-- scalebar — bottom-right always-on chrome showing a distance scale
-- on the map's last row. In 3D it is the scale of the ground at the
-- camera's pivot, the screen's center.
--
-- Mirrors `geo::scale_bar` from the Rust impl: pick a nice round
-- distance whose width is closest to ~1/5 of the screen, then render
-- a Unicode bar of that many cells with a metric label. It yields to
-- the bottom-left attribution when the two would meet.

local fmt = require "ttymap.fmt"

local NICE_DISTANCES = {
    50, 100, 200, 500,
    1000, 2000, 5000,
    10000, 20000, 50000,
    100000, 200000, 500000,
    1000000, 2000000, 5000000,
}

local function pick_distance(target_meters)
    local best = NICE_DISTANCES[1]
    local best_err = math.abs(best - target_meters)
    for i = 2, #NICE_DISTANCES do
        local d = NICE_DISTANCES[i]
        local err = math.abs(d - target_meters)
        if err < best_err then
            best, best_err = d, err
        end
    end
    return best
end

local function clamp(v, lo, hi)
    if v < lo then return lo end
    if v > hi then return hi end
    return v
end

ttymap.api.frame.on_tick(function(map)
    if not map:show_ui() then return end

    local width = map:area_width()
    if width == 0 then return end

    local mpc = map:meters_per_cell()
    local target_cells = math.max(width / 5, 4)
    local target_meters = target_cells * mpc
    local distance = pick_distance(target_meters)
    local cells = math.floor(distance / mpc + 0.5)
    cells = clamp(cells, 2, math.floor(width / 3))
    if cells < 2 then return end

    local bar = "├" .. string.rep("─", cells - 2) .. "┤ " .. fmt.distance(distance) .. " "
    local left = map:anchored_width("bottom-left", 0)
    if left > 0 and left + 1 + utf8.len(bar) > width then return end
    map:text_anchored("bottom-right", 0, bar, "body")
end)
