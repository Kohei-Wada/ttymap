-- plugin.tps.flame — the afterburner of an aircraft that declares an
-- `exhaust`: a row of shock diamonds behind each nozzle, longer, wider
-- and of more diamonds the faster it flies, flickering. A model of its
-- own, added again only when its drawing changes.

local M = {}

-- Seconds between flicker frames.
local FLICKER = 0.08
-- Metres between a nozzle and its flame, so it floats off the aircraft.
local GAP = 1.6
local SIDES = 6
-- Colors along the plume, from the nozzle out, and of its axis.
local PLUME = { "#fff3c4", "#ffd34d", "#ffa22e", "#ff6a1a", "#d83a12" }
local AXIS = "#ff7a1a"

-- A fixed -1..1 for two integers, so each flicker frame has its own ragged edge.
local function wobble(a, b)
    local x = math.sin(a * 12.9898 + b * 78.233) * 43758.5453
    return (x - math.floor(x)) * 2 - 1
end

-- `count` diamonds over `len` metres behind each of `nozzles`
-- (`{ x, y, z, radius }`), each smaller and cooler than the one before.
local function draw(nozzles, len, frame, count, width)
    local segs, faces, colors = {}, {}, {}
    for ni, n in ipairs(nozzles) do
        local x, y, z, r0 = n[1], n[2], n[3], n[4]
        local at = y - GAP
        local step = len / count
        for d = 1, count do
            local l = step * (1 + 0.2 * wobble(frame, ni * 5 + d))
            local r = r0 * width * (1 - (d - 1) / (count + 1)) * (1 + 0.15 * wobble(frame + 9, d))
            local mid, back = at - l * 0.4, at - l
            local ring = {}
            for i = 0, SIDES - 1 do
                local t = i * 2 * math.pi / SIDES + frame * 0.4
                ring[#ring + 1] = { x + r * math.cos(t), mid, z + r * math.sin(t) }
            end
            for i = 1, SIDES do
                local p, q = ring[i], ring[i % SIDES + 1]
                faces[#faces + 1] = { x, at, z, p[1], p[2], p[3], q[1], q[2], q[3] }
                faces[#faces + 1] = { q[1], q[2], q[3], p[1], p[2], p[3], x, back, z }
                local c = PLUME[math.min(d + (i % 2), #PLUME)]
                colors[#colors + 1] = c
                colors[#colors + 1] = c
            end
            at = back
        end
        segs[#segs + 1] = { x, y - GAP, z, x, at, z }
    end
    return segs, faces, colors
end

function M.new() return { t = 0 } end

function M.clear(fl)
    if fl.model then fl.model:remove() end
    fl.model, fl.key = nil, nil
end

-- Draw the flame of `exhaust` at pose `p`, `dt` seconds on, for an
-- aircraft at `speed` m/s: nothing more at `exhaust.min_speed`, all of
-- it at `exhaust.max_speed`.
function M.step(fl, exhaust, p, speed, dt)
    fl.t = fl.t + dt
    local frame = math.floor(fl.t / FLICKER)
    local range = exhaust.max_speed - exhaust.min_speed
    local power = math.max(0, math.min((speed - exhaust.min_speed) / range, 1)) ^ 0.6
    local len = (1 + 15 * power) * (1 + 0.1 * wobble(frame, 3))
    len = math.floor(len * 2 + 0.5) / 2
    local count = 1 + math.floor(power * 4 + 0.5)
    local key = len .. ":" .. count .. ":" .. frame
    local pose = { lon = p.lon, lat = p.lat, alt = p.alt, heading = p.heading, pitch = p.pitch, roll = p.roll }
    if fl.model and key == fl.key then
        fl.model:set(pose)
        return
    end
    M.clear(fl)
    pose.segments, pose.faces, pose.face_colors = draw(exhaust.nozzles, len, frame, count, 0.35 + 0.35 * power)
    pose.color, pose.sea = AXIS, true
    local ok, model = pcall(ttymap.map.add_model, pose)
    if ok then
        fl.model, fl.key = model, key
    end
end

return M
