-- compass — bottom-right always-on chrome: a round dial above the scale
-- bar, in 2D and 3D. The ring and the tick for the camera's forward
-- direction stay put; the needle points north and turns with the
-- camera, with an N at its tip. A line under the dial names the
-- heading (`NE  30°`).
--
-- Hidden on a map area under MIN_ROWS rows, where the dial would run
-- into the info readouts in the top-right.
--
-- The needle and its N take the color `needle`: a color name or an
-- xterm-256 index, set from init.lua with
-- `require("plugin.compass").needle = 196`.

local M = { needle = "label_city" }

local W, H = 13, 6 -- the dial in cells, drawn on a W*2 x H*4 dot grid
local ROW = 1      -- rows up from the bottom: the scale bar has the last row
local MIN_ROWS = 20 -- info's 12 rows, the dial and its label, the scale bar

local DOT_BITS = { { 0x01, 0x08 }, { 0x02, 0x10 }, { 0x04, 0x20 }, { 0x40, 0x80 } }
local NAMES = { "N", "NE", "E", "SE", "S", "SW", "W", "NW" }

local function grid()
    local g = {}
    for r = 1, H do
        g[r] = {}
        for c = 1, W do g[r][c] = 0 end
    end
    return g
end

local function dot(g, x, y)
    local cx, cy = math.floor(x + 0.5), math.floor(y + 0.5)
    if cx < 0 or cy < 0 or cx >= W * 2 or cy >= H * 4 then return end
    local r, c = cy // 4 + 1, cx // 2 + 1
    g[r][c] = g[r][c] | DOT_BITS[cy % 4 + 1][cx % 2 + 1]
end

-- The dial's rows of characters, and per cell whether it is drawn in
-- the needle's colour.
local function dial(heading)
    local ring, needle = grid(), grid()

    -- A braille dot is about as wide as it is tall, so a circle in dots
    -- looks round on screen.
    local ox, oy = W - 0.5, H * 2 - 0.5
    local rx, ry = W - 1.5, H * 2 - 1.5
    for i = 0, 71 do
        local a = i / 72 * 2 * math.pi
        dot(ring, ox + rx * math.sin(a), oy - ry * math.cos(a))
    end
    -- The camera's forward: a fixed tick inside the ring at the top.
    for t = 0, 1 do dot(ring, ox, oy - ry + 2 + t) end

    -- The needle is drawn in dots, so it turns far more smoothly than
    -- a letter could; its tail stays in the ring's colour.
    local a = math.rad(-heading)
    local sx, sy = math.sin(a), -math.cos(a)
    local len = math.min(rx, ry) - 3
    for i = 0, 40 do
        local t = i / 40 * len
        dot(needle, ox + sx * t, oy + sy * t)
    end
    for i = 1, 12 do
        local t = i / 12 * len * 0.45
        dot(ring, ox - sx * t, oy - sy * t)
    end

    local text, north = {}, {}
    for r = 1, H do
        text[r], north[r] = {}, {}
        for c = 1, W do
            local bits = ring[r][c] | needle[r][c]
            text[r][c] = bits == 0 and " " or utf8.char(0x2800 + bits)
            north[r][c] = needle[r][c] ~= 0
        end
    end
    -- N just past the needle's tip, where the ring is.
    local nc = math.floor(ox / 2 + sx * (rx - 1) / 2) + 1
    local nr = math.floor(oy / 4 + sy * (ry - 2) / 4) + 1
    nc = math.max(1, math.min(W, nc))
    nr = math.max(1, math.min(H, nr))
    text[nr][nc], north[nr][nc] = "N", true
    return text, north
end

local function label(heading)
    local deg = math.floor(heading % 360 + 0.5) % 360
    local name = NAMES[math.floor(deg / 45 + 0.5) % 8 + 1]
    local s = string.format("%-2s %3d°", name, deg)
    local pad = (W - utf8.len(s)) // 2
    return string.rep(" ", pad) .. s .. string.rep(" ", W - pad - utf8.len(s))
end

-- `text_anchored` draws one colour per call and right-aligns, so a row
-- is drawn whole, then each north run is redrawn from its start to the
-- row's end in the needle's colour and what follows it back in the body
-- colour.
local function draw_row(frame, rows_in, cells, north)
    frame:text_anchored("bottom-right", rows_in, table.concat(cells), "body")
    local c = 1
    while c <= W do
        if north[c] then
            local e = c
            while e < W and north[e + 1] do e = e + 1 end
            frame:text_anchored("bottom-right", rows_in, table.concat(cells, "", c), M.needle)
            if e < W then
                frame:text_anchored("bottom-right", rows_in, table.concat(cells, "", e + 1), "body")
            end
            c = e + 1
        else
            c = c + 1
        end
    end
end

ttymap.on_tick(function(frame)
    if not frame:show_ui() then return end
    if frame:area_height() < MIN_ROWS or frame:area_width() < W then return end

    local heading = frame:camera().heading
    local text, north = dial(heading)
    frame:text_anchored("bottom-right", ROW, label(heading), "muted")
    for r = 1, H do
        draw_row(frame, ROW + H + 1 - r, text[r], north[r])
    end
end)

return M
