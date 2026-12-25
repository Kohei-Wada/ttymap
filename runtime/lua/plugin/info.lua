-- info (Lua port) — top-right always-on chrome showing centre /
-- cursor / zoom / pan speed + bearing / solar time / distance from
-- the user's IP-located home / the street and the name of the place at
-- the centre, from the map's own tiles (`setup{ street = false }` and
-- `setup{ place = false }` drop them; `setup{ number_first = true }` writes
-- the house number before the street).
--
-- The home is looked up only with `setup{ locate = true }`; otherwise the
-- line shows one that `here` or another plugin already looked up.
--
-- Pan speed and bearing are derived from the haversine distance and
-- initial bearing between the centre at the start of the current
-- 1 s window and the centre now. A flight (a goto, a search hit) is a
-- jump, not a pan: it reads idle and starts a new window once it lands. Whole seconds of
-- `ttymap.now()` are plenty for a glance — the display is read at
-- human cadence, not frame cadence.
--
-- Solar time is `UTC + lon / 15h`, normalised to 0–24h. Pure mean
-- solar time — no time zones, no DST, just where the sun is in the
-- sky at this longitude.

local chrome = require "ttymap.chrome"
local fmt = require "ttymap.fmt"
local geo = require "ttymap.geo"
local loc = require "ttymap.location"
local options = require "ttymap.options"

local DEFAULTS = { street = true, place = true, locate = false, number_first = false }
local opts = DEFAULTS

local state = {
    -- Pan-speed / bearing bookkeeping. We anchor at one position per
    -- integer second; when the second rolls over, we recompute both
    -- off the same anchor pair (so the bearing reflects exactly the
    -- direction the second's speed was earned in).
    speed_anchor_lat = nil,
    speed_anchor_lon = nil,
    speed_anchor_sec = nil,
    speed_mps = 0,
    bearing = nil, -- compass label N/NE/.../NW, nil when idle
    located = false,
}

local function format_speed(mps)
    if mps < 1 then return "idle" end
    if mps < 1000 then return string.format("%d m/s", math.floor(mps + 0.5)) end
    return string.format("%.1f km/s", mps / 1000)
end

-- Mean solar time at `lon` derived from `ttymap.clock()` —
-- 15° east of Greenwich is +1h, antimeridian is ±12h, normalised to
-- the 0–24h range. No DST, no time zones — this is "where is the
-- sun" not "what time is it on someone's wristwatch".
local function solar_time(lon)
    local h = ((ttymap.clock() // 1) / 3600 + lon / 15) % 24
    if h ~= h then return "--:--" end -- NaN: a clock set past the range of numbers
    if h < 0 then h = h + 24 end
    local hh = math.floor(h)
    local mm = math.floor((h - hh) * 60 + 0.5)
    if mm == 60 then
        mm = 0
        hh = (hh + 1) % 24
    end
    return string.format("%02d:%02d", hh, mm)
end

-- Update state.speed_mps + state.bearing once per integer second
-- based on the haversine distance and bearing between the second's
-- anchor and the current centre. Within a second the displayed values
-- stay put — fine for glanceable UI and avoids divide-by-zero on
-- sub-second deltas.
local function tick_speed(lat, lon)
    if ttymap.map.camera().driver == "flight" then
        state.speed_anchor_sec = nil
        state.speed_mps = 0
        state.bearing = nil
        return
    end
    local now = math.floor(ttymap.now())
    if state.speed_anchor_sec == nil then
        state.speed_anchor_lat = lat
        state.speed_anchor_lon = lon
        state.speed_anchor_sec = now
        return
    end
    local dt = now - state.speed_anchor_sec
    if dt <= 0 then return end
    local from = { lon = state.speed_anchor_lon, lat = state.speed_anchor_lat }
    local to = { lon = lon, lat = lat }
    local d = geo.distance(from, to)
    state.speed_mps = d / dt
    -- Bearing only meaningful when there's a real displacement.
    if d >= 1 then
        local deg = geo.bearing(from, to)
        state.bearing = deg and geo.compass(deg)
    else
        state.bearing = nil
    end
    state.speed_anchor_lat = lat
    state.speed_anchor_lon = lon
    state.speed_anchor_sec = now
end

-- Moving-average Lua tick cost from the previous frames. Over budget,
-- name the slowest subscriber so the culprit is visible without logs.
local function tick_cost_line()
    local stats = ttymap.frame.tick_stats()
    local total = stats.total.avg_ms
    if total <= stats.budget_ms then return string.format(" lua: %.1f ms ", total), "body" end
    local worst
    for _, sub in ipairs(stats.subscribers) do
        if not worst or sub.avg_ms > worst.avg_ms then worst = sub end
    end
    return string.format(
        " lua: %.1f ms > %d ms, slowest %s %.1f ms ",
        total,
        stats.budget_ms,
        worst.label,
        worst.avg_ms
    ),
        "accent_alt"
end

ttymap.on_tick(function(frame)
    if not frame:show_ui() then return end

    -- On the first tick, not at load, so the endpoint init.lua set is used.
    if opts.locate and not state.located then
        state.located = true
        loc.get(function() end)
    end

    local cam = frame:camera()
    local lon, lat = cam.lon, cam.lat
    local zoom = cam.zoom ---@type number?

    tick_speed(lat, lon)
    if chrome.held("info") then return end

    -- Layout grouped by topic, blank rows left as visual separators:
    --   rows 0-2   position  (center / cursor / zoom)
    --   row  4     motion    (speed + bearing)
    --   rows 6-8   environment (solar time / street / place name); the
    --              street's row stays when no street is near, so the rows
    --              below hold still while panning
    --   row  10    relation  (distance from user's home)
    --   row  12    cost      (Lua tick time, slowest plugin when over budget)
    frame:text_anchored("top-right", 0, string.format(" center: %.3f, %.3f ", lat, lon), "body")

    local clon, clat = frame:cursor()
    local cursor_line
    if clon and clat then
        cursor_line = string.format(" cursor: %.3f, %.3f ", clat, clon)
    else
        cursor_line = " cursor: unknown "
    end
    frame:text_anchored("top-right", 1, cursor_line, "body")

    -- An eye put off the ground draws no zoom of its own: show the flat
    -- map's zoom of the scale it sees at the center, none over the sky.
    local eye = frame:eye()
    if eye and eye.min_look_down < 0 then
        local mpc = frame:meters_per_cell()
        zoom = mpc and math.log(math.pi * geo.EARTH_RADIUS_M * math.cos(math.rad(lat)) / (64 * mpc), 2)
    end
    if zoom then frame:text_anchored("top-right", 2, string.format(" zoom: %.1f ", zoom), "body") end

    local speed_line
    if state.bearing then
        speed_line = string.format(" speed: %s %s ", format_speed(state.speed_mps), state.bearing)
    else
        speed_line = string.format(" speed: %s ", format_speed(state.speed_mps))
    end
    frame:text_anchored("top-right", 4, speed_line, "body")

    frame:text_anchored("top-right", 6, string.format(" solar: %s ", solar_time(lon)), "body")

    local street, number = frame:street()
    if opts.street and street then
        if number then street = opts.number_first and number .. " " .. street or street .. " " .. number end
        frame:text_anchored("top-right", 7, " street: " .. street .. " ", "body")
    end

    local place = opts.place and ttymap.world.place(lon, lat)
    if place then frame:text_anchored("top-right", 8, " place: " .. place .. " ", "body") end

    -- "from here" — distance from the user's IP-located home to the
    -- current centre, "unknown" until something looked it up.
    local here = loc.cached()
    local from_here_line
    if here then
        local d = geo.distance(here, { lon = lon, lat = lat })
        from_here_line = " from here: " .. fmt.distance(d) .. " "
    else
        from_here_line = " from here: unknown "
    end
    frame:text_anchored("top-right", 10, from_here_line, "body")

    frame:text_anchored("top-right", 12, tick_cost_line())
end)

local M = {}

function M.setup(o) opts = options.merge(DEFAULTS, o) end

return M
