-- tps dials — while flying, round dials bottom right in place of the info
-- window, the compass and the line bottom left: speed, height over the
-- ground, attitude and the compass turned by the aircraft's heading.
-- Needles move every frame, the numbers under them four times a second.
-- Where the row does not fit, the attitude dial goes first; where three
-- do not fit either, `draw` returns false and the flight draws its line.

local chrome = require("ttymap.chrome")
local dial = require("ttymap.dial")

local M = {}

local W, H = dial.WIDTH, dial.HEIGHT
-- Rows up from the bottom, as the compass: the scale bar has the last row.
local ROW = 1
local MIN_ROWS = 20
-- Cells kept free at the row's left for the line drawn there.
local RESERVE = 26
local SWEEP0, SWEEP = -135, 270
-- Seconds between updates of the numbers, the needles' settling time and
-- how long a changed note stays.
local EVERY, SETTLE, NOTE_FOR = 0.25, 0.15, 3
local NEEDLE, SIGN, SKY = "label_city", "accent", "water"

local function log_frac(v, lo, hi)
    v = math.max(lo, math.min(hi, v))
    return (math.log(v) - math.log(lo)) / (math.log(hi) - math.log(lo))
end

-- A dial over 270 degrees: `frac` of the sweep for the needle, ticks as
-- `{ frac, len }`.
local function sweep(frac, ticks)
    local d = dial.new()
    d:ring(SWEEP0, SWEEP0 + SWEEP)
    for _, t in ipairs(ticks) do
        d:tick(SWEEP0 + SWEEP * t[1], t[2])
    end
    d:needle(SWEEP0 + SWEEP * frac, NEEDLE, { solo = true })
    return d
end

-- A log scale from `lo` to `hi`, a long tick at each power of ten and a
-- short one at each 3 between.
local function gauge(v, lo, hi)
    local ticks = {}
    local t = lo
    while t <= hi do
        ticks[#ticks + 1] = { log_frac(t, lo, hi), 3 }
        if t * 3 < hi then ticks[#ticks + 1] = { log_frac(t * 3, lo, hi), 1 } end
        t = t * 10
    end
    return sweep(log_frac(v, lo, hi), ticks)
end

-- km/h at the end of the speed dial for an aircraft that names no top speed.
local NO_TOP = 1000

--- The top speed of aircraft `a` in km/h: a plane's `max_speed`, the
--- fastest of a drone's `speeds`, else NO_TOP.
function M.top_kmh(a)
    local h = a.handling
    if type(h) == "table" and type(h.max_speed) == "number" and h.max_speed > 0 then return h.max_speed * 3.6 end
    local top = 0
    if type(a.speeds) == "table" then
        for _, s in ipairs(a.speeds) do
            if type(s.h) == "number" then top = math.max(top, s.h) end
        end
    end
    return top > 0 and top * 3.6 or NO_TOP
end

--- Where `kmh` sits on the speed dial ending at `top`, 0 to 1: still at
--- the start, the top speed and over at the end.
function M.speed_frac(kmh, top) return math.max(0, math.min(1, kmh / top)) end

-- A tick at each quarter of the top speed, long at still, half and top.
local SPEED_TICKS = { { 0, 3 }, { 0.25, 1 }, { 0.5, 3 }, { 0.75, 1 }, { 1, 3 } }

local function attitude(roll, pitch)
    local d = dial.new()
    d:ring()
    d:horizon(roll, pitch, "body", SKY)
    -- The aircraft: two short wings and a dot, alone in their cells.
    for _, x in ipairs({ -6, -5, -4, 4, 5, 6 }) do
        d:dot(d.ox + x, d.oy, SIGN, true)
    end
    d:dot(d.ox, d.oy, SIGN, true)
    return d
end

function M.new() return { shown_at = -math.huge, note_at = -math.huge } end

local function ease(st, key, v, dt)
    if st[key] == nil or dt <= 0 then
        st[key] = st[key] or v
    else
        st[key] = st[key] + (v - st[key]) * (1 - math.exp(-math.min(dt, 0.2) / SETTLE))
    end
    return st[key]
end

local function join(a, b)
    if a == "" or not a then return b or "" end
    if b == "" or not b then return a end
    return a .. "  " .. b
end

-- The line bottom left: an aircraft with a `note` shows it and the
-- camera for a few seconds after either changes, and keeps the note's
-- second line; one without keeps its `hud` line, the camera after it as
-- the note. The kept line changes as often as the numbers.
local function line(st, a, craft, view, now)
    local said, kept
    if a.note then
        said, kept = a.note(craft)
    else
        kept = a.hud(craft)
    end
    local note = join(said, view)
    if note ~= st.note then
        st.note, st.note_at = note, now
    end
    if now - (st.kept_at or -math.huge) >= EVERY then
        st.kept, st.kept_at = kept or "", now
    end
    return st.kept, now - st.note_at < NOTE_FOR and note or ""
end

--- Draw the dials for `flight` (as `on_step` gives it) of aircraft `a`,
--- the camera described by `view`; false where they do not fit.
function M.draw(st, frame, a, craft, flight, view, dt)
    local aw, ah = frame:area_width(), frame:area_height()
    local now = ttymap.now()
    local kept, note = line(st, a, craft, view, now)
    local room = aw - math.max(RESERVE, utf8.len(kept) + 2)
    local names = { "speed", "attitude", "compass" }
    if a.height ~= false then table.insert(names, 2, "height") end
    if a.attitude == false or #names * (W + 1) - 1 > room then table.remove(names, #names - 1) end
    if ah < MIN_ROWS or #names * (W + 1) - 1 > room then return false end
    chrome.hold("info")
    chrome.hold("compass")

    local ground = ttymap.world.elevation(flight.lon, flight.lat)
    if ground then st.ground = ground end
    local kmh = ease(st, "kmh", flight.speed * 3.6, dt)
    local high = ease(st, "high", flight.alt - (st.ground or 0), dt)
    if now - st.shown_at >= EVERY then
        st.shown_at = now
        st.shown = {
            speed = kmh >= 100000 and string.format("%5d km/s", math.floor(kmh / 3600 + 0.5))
                or string.format("%5d km/h", math.floor(kmh + 0.5)),
            height = high >= 100000000 and string.format("%d km", math.floor(high / 1000 + 0.5))
                or high >= 100000 and string.format("%5d km high", math.floor(high / 1000 + 0.5))
                or string.format("%5d m high", math.floor(high + 0.5)),
            attitude = string.format(
                "%s%2d° %+3d°",
                flight.roll > 0.5 and "R" or flight.roll < -0.5 and "L" or " ",
                math.floor(math.abs(flight.roll) + 0.5),
                math.floor(flight.pitch + 0.5)
            ),
            compass = dial.compass_label(flight.heading),
        }
    end
    local dials = {
        speed = function() return sweep(M.speed_frac(kmh, M.top_kmh(a)), SPEED_TICKS) end,
        height = function() return gauge(math.max(1, high), 1, 10000000) end,
        attitude = function() return attitude(flight.roll, flight.pitch) end,
        compass = function() return dial.compass(flight.heading, dial.compass_needle or NEEDLE) end,
    }
    local top = ah - 2 - H
    for i, name in ipairs(names) do
        local col = aw - (#names - i + 1) * (W + 1) + 1
        dial.draw_at(frame, col, top, dials[name]():cells())
        local read = name == "speed" or name == "height"
        frame:text_at(col, top + H, dial.centre(st.shown[name]), read and "body" or "muted")
    end
    local place = ttymap.world.place(flight.lon, flight.lat)
    if place then frame:text_anchored("bottom-right", ROW + H + 1, " " .. place .. " ", "body") end
    local left = join(kept, note)
    local fits = aw - #names * (W + 1)
    if utf8.len(left) > fits then left = left:sub(1, utf8.offset(left, fits + 1) - 1) end
    if left ~= "" then frame:text_anchored("bottom-left", 1, left, "accent") end
    return true
end

return M
