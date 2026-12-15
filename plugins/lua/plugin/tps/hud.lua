-- tps.hud — the cockpit's head-up display: an aim mark where the nose
-- points, its wings tilted with the bank, the speed left of it and the
-- height right of it.
--
-- It is laid out on the screen in tangents of the angle off the
-- camera's axis (x right, y up, the same scale both ways), then drawn
-- into the 3D view as lines and points `DEPTH` metres ahead of the eye,
-- so the marks land in the frame they were computed for.

local flight = require("plugin.tps.flight")

local M = {}

M.DEPTH = 1500
-- xterm cyan: the accent yellow is the roads', green the forest's.
M.COLOR = 51
-- In columns from the mark's center on a screen `WIDE` columns across;
-- wider screens scale them up, narrower ones keep them.
local WIDE = 200
local RING, WING_IN, WING_OUT, TEXT, CHEVRON = 1.5, 2.5, 7, 10, 1.5
local RING_SIDES = 8

local function line(items, pts) items[#items + 1] = { kind = "line", pts = pts } end
local function text(items, x, y, s) items[#items + 1] = { kind = "text", x = x, y = y, text = s } end

-- How much larger than at `WIDE` columns the marks are drawn.
function M.scale(cols) return math.max(1, (cols or WIDE) / WIDE) end

-- Rows kept clear above the mark when it holds at the top edge: its
-- upper chevron, half a row a column, and two more.
function M.top_rows(cols) return 2 + math.ceil(CHEVRON / 2 * M.scale(cols)) end

-- What to draw for pose `p` from a camera looking `look` degrees down
-- along the nose's heading. `view.col` is the tangent one column spans,
-- `view.cols` the screen's width, `view.top` the highest tangent the
-- mark may take (nil: no limit).
-- `left` and `right` are lines of text beside the mark, top down.
-- Returns the items, the mark's tangent and whether it holds at the top.
function M.layout(p, look, view, left, right)
    local u = view.col * M.scale(view.cols)
    local y = math.tan(math.rad(p.pitch + look))
    local held = view.top ~= nil and y > view.top
    if held then y = view.top end
    local items = {}
    local c, s = math.cos(math.rad(p.roll)), math.sin(math.rad(p.roll))
    for _, side in ipairs({ -1, 1 }) do
        line(items, {
            { side * WING_IN * c * u, y - side * WING_IN * s * u },
            { side * WING_OUT * c * u, y - side * WING_OUT * s * u },
        })
    end
    if held then
        for k = 0, 1 do
            local tip = y + CHEVRON * (1 - k) * u
            line(items, { { -RING * u, tip - RING * u }, { 0, tip }, { RING * u, tip - RING * u } })
        end
    else
        local ring = {}
        for k = 0, RING_SIDES do
            local a = 2 * math.pi * k / RING_SIDES
            ring[#ring + 1] = { RING * math.cos(a) * u, y + RING * math.sin(a) * u }
        end
        line(items, ring)
    end
    -- Blanks out to the wing tips and one outside clear what the map
    -- wrote beside the text. A row is two columns high.
    local gap = string.rep(" ", math.floor((TEXT - WING_OUT) * u / view.col))
    for i, s in ipairs(left or {}) do
        text(items, -TEXT * u - (utf8.len(s) + 1) * view.col, y - 2 * (i - 1) * view.col, " " .. s .. gap)
    end
    for i, s in ipairs(right or {}) do
        text(items, TEXT * u - #gap * view.col, y - 2 * (i - 1) * view.col, gap .. s .. " ")
    end
    return items, y, held
end

-- East, north and up metres from the eye of the point at tangent `x`,
-- `y`, `DEPTH` metres along the axis of a camera facing `heading`,
-- looking `look` degrees down.
function M.offset(heading, look, x, y)
    local h, l = math.rad(heading), math.rad(look)
    local sh, ch, sl, cl = math.sin(h), math.cos(h), math.sin(l), math.cos(l)
    return M.DEPTH * (sh * cl + x * ch + y * sh * sl),
        M.DEPTH * (ch * cl - x * sh + y * ch * sl),
        M.DEPTH * (-sl + y * cl)
end

-- Draw `items` from `eye` ({ lon, lat, alt } above the sea), `col` the
-- tangent one column spans. `ground` gives the metres above the sea of
-- the ground at a place, the height marks stand on.
function M.draw(map, items, eye, heading, look, col, color, ground)
    local function at(x, y)
        local e, n, up = M.offset(heading, look, x, y)
        local lon, lat = flight.move(eye.lon, eye.lat, math.deg(math.atan(e, n)), math.sqrt(e * e + n * n))
        local alt = eye.alt + up
        return lon, lat, alt - ground(lon, lat)
    end
    for _, it in ipairs(items) do
        if it.kind == "line" then
            local pts = {}
            for i, q in ipairs(it.pts) do
                local lon, lat, alt = at(q[1], q[2])
                pts[i] = { lon, lat, alt }
            end
            map:polyline(pts, color)
        else
            -- A label starts a column right of its point.
            local lon, lat, alt = at(it.x - col, it.y)
            map:label(lon, lat, it.text, color, { alt = alt })
        end
    end
end

-- The tangent per column and the highest tangent the mark may take, on
-- the frame on screen: its axis is where the frame draws a point ahead
-- of its eye along it.
function M.view(map)
    local eye, cam = map:eye(), map:camera()
    if not eye or cam.mode ~= "3d" then return nil end
    local cols = map:area_width()
    local col = 2 * math.tan(math.rad(eye.fov / 2)) / cols
    local look = 90 - cam.pitch
    local e, n, up = M.offset(cam.heading, look, 0, 0)
    local lon, lat = flight.move(eye.lon, eye.lat, cam.heading, math.sqrt(e * e + n * n))
    local _, row = map:project(lon, lat, { alt = eye.alt + up - (map:elevation(lon, lat) or 0) })
    if not row then return { col = col, cols = cols } end
    return { col = col, cols = cols, top = (row - M.top_rows(cols)) * 2 * col }
end

return M
