-- plugin.tps.splash — water thrown up where an aircraft is pressed on its
-- floor over water at speed (its pose's `floor`), drawn filled in white
-- that takes no shade: a band of foam laid on the water from under the
-- aircraft back, solid where it starts and breaking up into patches and
-- dots as it lies and spreads; a plume low behind the aircraft, up to its
-- height at most; and the two arms of a V at the wake's edges. The band
-- stays where it was laid; the plume and the V go with the aircraft.

local M = {}

local AFTER = 1
local MIN_SPEED = 20
local FULL = 300
local LIFT = 0.5
-- From white where the spray is thickest over into the water's color.
local AGES = { "#ffffff", "#dce9f7", "#a9c4ef", "river" }
local M_PER_DEG = 6378137 * math.pi / 180
-- Seconds the foam lies on the water.
local FOAM_LIFE = 4
local FOAM_CAP = 1500
-- Pieces across the band, and marks along it within its reach.
local ACROSS, ALONG = 8, 45
-- The share of the band from the aircraft back that is solid white.
local SOLID = 0.2
local KELVIN = math.tan(math.rad(19.5))
-- Slices of the plume behind the aircraft, in spans back, and their heights.
local SLICES = { { 0.05, 1 }, { 0.2, 0.85 }, { 0.4, 0.6 }, { 0.65, 0.35 } }
local ARC = 12

local function hash(i)
    local x = math.sin(i * 12.9898) * 43758.5453
    return x - math.floor(x)
end

function M.new() return {} end

function M.clear(sp)
    if sp.model then sp.model:remove() end
    for k in pairs(sp) do
        sp[k] = nil
    end
end

local function local_xy(sp, lon, lat)
    return (lon - sp.lon) * M_PER_DEG * math.cos(math.rad(sp.lat)), (lat - sp.lat) * M_PER_DEG
end

-- How far back the band is drawn, past the chase camera.
local function reach(span) return math.max(span * 5, 180) end

-- How far the water reaches from `x, y` to the side `rx, ry`, of the
-- distances SHORE gives: the band stops at the shore.
local SHORE = { 6, 12, 24, 48 }
local function wet_to(sp, x, y, rx, ry)
    local c = math.cos(math.rad(sp.lat))
    local last = 0
    for _, d in ipairs(SHORE) do
        local lon = sp.lon + (x + rx * d) / (M_PER_DEG * c)
        local lat = sp.lat + (y + ry * d) / M_PER_DEG
        if not ttymap.world.water(lon, lat) then return last end
        last = d
    end
    return math.huge
end

-- Lay foam marks along the way from `x0, y0` to `x, y`.
local function lay(sp, x0, y0, x, y, h, span)
    local dx, dy = x - x0, y - y0
    local dist = math.sqrt(dx * dx + dy * dy)
    local gap = reach(span) / ALONG
    sp.foam_acc = sp.foam_acc + dist
    local f = sp.foam
    while sp.foam_acc >= gap do
        sp.foam_acc = sp.foam_acc - gap
        local k = sp.foam_acc / math.max(dist, 1e-6)
        f.i = f.i % FOAM_CAP + 1
        sp.n = sp.n + 1
        local mx, my = x - dx * k, y - dy * k
        local rx, ry = math.cos(h), -math.sin(h)
        f[f.i] = {
            x = mx,
            y = my,
            h = h,
            t = sp.clock,
            n = sp.n,
            right = wet_to(sp, mx, my, rx, ry),
            left = wet_to(sp, mx, my, -rx, -ry),
        }
    end
end

local function quad(out, i, cx, cy, ax, ay, bx, by)
    local g = out[math.max(1, math.min(#AGES, i))]
    g[#g + 1] = {
        cx - ax - bx,
        cy - ay - by,
        0,
        cx + ax - bx,
        cy + ay - by,
        0,
        cx + ax + bx,
        cy + ay + by,
        0,
        cx - ax + bx,
        cy - ay + by,
        0,
    }
end

-- Half the band's width `back` m behind the aircraft, before it ages: the
-- plume over it is no wider, so the two are one shape.
local function spread(span, back, k) return span * 0.12 + back * (0.12 + 0.1 * k) end

-- The band on the water, about the aircraft at `ax, ay`: a strip of faces a
-- mark, one face for each run of pieces of one color across it.
local function band(sp, ax, ay, h, span, k, out)
    local fx, fy = math.sin(h), math.cos(h)
    local far = reach(span)
    local gap = far / ALONG
    local f = sp.foam
    -- Newest first, up to the first that has faded.
    for n = 0, #f - 1 do
        local m = f[(f.i - 1 - n) % #f + 1]
        local age = sp.clock - m.t
        if age >= FOAM_LIFE then break end
        local bx, by = m.x - ax, m.y - ay
        local back = -(bx * fx + by * fy)
        if back > gap and back < far then
            local d = back / far
            local half = spread(span, back, k) + age * 1.5
            local w = 2 * half / ACROSS
            local mfx, mfy = math.sin(m.h), math.cos(m.h)
            local mrx, mry = mfy, -mfx
            local fade = 1 - age / FOAM_LIFE
            local thick = (d < SOLID and 1 or math.max(0, 1 - 1.1 * (d - SOLID))) * fade
            local solid = SOLID * (0.5 + hash(m.n * 7))
            if d < solid then
                -- Solid: its middle in one face, to the shore at most, ending raggedly.
                local core = half * (0.4 + 0.3 * hash(m.n * 11))
                local lo, hi = math.max(-core, -m.left), math.min(core, m.right)
                if hi > lo then
                    local mid, across = (lo + hi) / 2, (hi - lo) / 2
                    quad(out, 1, bx + mrx * mid, by + mry * mid, mfx * gap, mfy * gap, mrx * across, mry * across)
                end
            end
            for j = 1, ACROSS do
                local key = m.n * 13 + j
                local u = -half + (j - 0.5) * w
                local edge = math.abs(u) / half
                if
                    (d >= solid or edge > 0.6)
                    and u < m.right
                    and -u < m.left
                    and hash(key) < thick * (1 - math.max(0, edge - 0.5) * 1.6)
                then
                    -- Broken up: a patch of its own for each piece, longer along the way than
                    -- across, so that seen low it is a patch or a dot and not a strip.
                    local size = 1.2 - d
                    -- Far off, seen flat: narrower and longer, so it is a dot and not a strip.
                    local across = w * 0.4 * (0.5 + 0.5 * hash(key + 0.3)) * size * (1 - 0.6 * d)
                    local len = w * (1.2 + 1.2 * hash(key + 0.5)) * size * (1 + 2 * d)
                    local r, q = hash(key + 0.7) - 0.5, (hash(key + 0.9) - 0.5) * w * 0.5
                    local cx, cy = bx + mrx * (u + q) + mfx * r * gap, by + mry * (u + q) + mfy * r * gap
                    local c = math.floor(math.max(d, SOLID) * 3.5 + age * 0.6 + hash(key + 0.2) * 1.5) + 1
                    quad(out, c, cx, cy, mfx * len, mfy * len, mrx * across, mry * across)
                end
            end
        end
    end
end

-- The two arms of the V at the wake's edges, held to the aircraft as a
-- boat's are: patches of foam with gaps, fading out, on water only.
local function vee(sp, p, h, span, out)
    local c = M_PER_DEG * math.cos(math.rad(p.lat))
    local fx, fy = math.sin(h), math.cos(h)
    local rx, ry = fy, -fx
    local far = reach(span) * 0.6 * math.min(1, sp.on)
    local step = span * 0.15
    local wide = span * 0.03
    local beat = math.floor(sp.clock * 4)
    for i = 1, math.floor(far / step) do
        local back = i * step
        local d = back / (reach(span) * 0.6)
        for side = -1, 1, 2 do
            local key = i * 3.7 + side * 1.3 + beat * 0.11
            local u = side * (span * 0.15 + back * KELVIN)
            local cx, cy = -fx * back + rx * u, -fy * back + ry * u
            if hash(key) < 0.8 * (1 - d) and ttymap.world.water(p.lon + cx / c, p.lat + cy / M_PER_DEG) then
                local len = step * (0.15 + 0.25 * hash(key + 0.2))
                local ax, ay = (-fx + rx * side * KELVIN) * len, (-fy + ry * side * KELVIN) * len
                quad(out, math.floor(d * 2.5 + hash(key + 0.4)) + 1, cx, cy, ax, ay, rx * wide, ry * wide)
            end
        end
    end
end

local function blob(g, px, py, rx, ry, z, d)
    g[#g + 1] = {
        px - rx * d,
        py - ry * d,
        z - d,
        px + rx * d,
        py + ry * d,
        z - d,
        px + rx * d,
        py + ry * d,
        z + d,
        px - rx * d,
        py - ry * d,
        z + d,
    }
end

-- The plume: low ragged mounds across the way behind the aircraft, densest
-- at the water and thinning upwards and backwards into patches and drops.
-- `high` is how high the aircraft is over the water.
local function plume(sp, h, span, high, v, e, out)
    local fx, fy = math.sin(h), math.cos(h)
    local rx, ry = fy, -fx
    local k = math.min(v / FULL, 1)
    local top = math.min(high / 3, span * (0.08 + 0.06 * k)) * e
    local beat = math.floor(sp.clock * 10)
    for s, slice in ipairs(SLICES) do
        local back, tall = span * slice[1], top * slice[2]
        local wide = spread(span, back, k) * 0.9
        local cx, cy = -fx * back, -fy * back
        local ring = {}
        for i = 0, ARC do
            local a = math.pi * i / ARC
            local r = 0.85 + 0.25 * hash(beat * 97 + s * 31 + i)
            ring[#ring + 1] = cx + rx * math.cos(a) * wide * r
            ring[#ring + 1] = cy + ry * math.cos(a) * wide * r
            -- Full to its sides, which come down steep to the water and not to a thin point.
            ring[#ring + 1] = math.sin(a) ^ 0.4 * tall * 0.6 * r
        end
        -- One mound: the rings behind it would show only as outlined steps.
        if s == 1 then out[1][#out[1] + 1] = ring end
        for j = 1, 8 do
            local key = beat * 131 + s * 17 + j
            local u = (hash(key) * 2 - 1) * wide * 0.8
            local z = tall * (0.5 + 0.45 * hash(key + 0.5)) * (1 - 0.5 * math.abs(u) / wide)
            local d = j <= 4 and span * 0.025 or span * 0.012
            blob(
                out[math.min(#AGES, (s + 1) // 2 + (j <= 4 and 0 or 1))],
                cx + rx * u,
                cy + ry * u,
                rx,
                ry,
                math.min(z, top - d),
                d
            )
        end
    end
end

function M.step(sp, p, speed, span, dt)
    local pressed = p.floor and speed >= MIN_SPEED and ttymap.world.water(p.lon, p.lat)
    if not pressed and not sp.foam then return end
    if not sp.foam then
        sp.foam = { i = 0 }
        sp.foam_acc, sp.on = 0, 0
        sp.lon, sp.lat, sp.clock, sp.n, sp.till = p.lon, p.lat, 0, 0, -math.huge
        sp.surface = math.max(ttymap.world.elevation(p.lon, p.lat) or 0, 0)
    end
    sp.clock = sp.clock + dt
    local x, y = local_xy(sp, p.lon, p.lat)
    local h = math.rad(p.heading)
    if pressed then sp.till = sp.clock + AFTER end
    local over = ttymap.world.water(p.lon, p.lat)
    sp.e = over and (pressed and 1 or math.max(0, (sp.till - sp.clock) / AFTER)) or 0
    sp.on = sp.e > 0 and sp.on + dt or 0
    if sp.last_x and sp.e > 0 then lay(sp, sp.last_x, sp.last_y, x, y, h, span) end
    sp.last_x, sp.last_y = x, y
    local out = {}
    for i = 1, #AGES do
        out[i] = {}
    end
    band(sp, x, y, h, span, math.min(speed / FULL, 1), out)
    if sp.e > 0 then
        vee(sp, p, h, span, out)
        plume(sp, h, span, p.alt - sp.surface - LIFT, speed, sp.e, out)
    end
    -- One model, each face in its own color: fewer models to swap a frame.
    local faces, colors = {}, {}
    for i, group in ipairs(out) do
        for _, face in ipairs(group) do
            faces[#faces + 1] = face
            colors[#colors + 1] = AGES[i]
        end
    end
    if sp.model then sp.model:remove() end
    sp.model = nil
    local any = #faces > 0
    if any then
        local ok, model = pcall(ttymap.map.add_model, {
            segments = {},
            faces = faces,
            face_colors = colors,
            unlit = true,
            color = AGES[1],
            lon = p.lon,
            lat = p.lat,
            alt = sp.surface + LIFT,
            sea = true,
        })
        if ok then sp.model = model end
    end
    if not any and sp.e == 0 then return M.clear(sp) end
end

return M
