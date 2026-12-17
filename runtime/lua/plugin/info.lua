-- info (Lua port) — top-right always-on chrome showing centre /
-- cursor / zoom / pan speed + bearing / solar time / distance from
-- the user's IP-located home / reverse-geocoded place name.
--
-- The home is looked up only with `setup{ locate = true }`; otherwise the
-- line shows one that `here` or another plugin already looked up.
--
-- The place line is off unless `setup{ place = true }`: Nominatim's
-- usage policy discourages periodic requests from apps. When on, it
-- asks `/reverse` at most every 5 s, only when the centre moved since
-- the last answer or failure, and after a failure waits 1 min, doubling
-- up to 1 h.
--
-- Pan speed and bearing are derived from the haversine distance and
-- initial bearing between the centre at the start of the current
-- 1 s window and the centre now. `os.time()` gives integer-second
-- resolution which is plenty for a glance — the display is read at
-- human cadence, not frame cadence.
--
-- Solar time is `UTC + lon / 15h`, normalised to 0–24h. Pure mean
-- solar time — no time zones, no DST, just where the sun is in the
-- sky at this longitude.

local chrome = require "ttymap.chrome"
local fmt = require "ttymap.fmt"
local geo = require "ttymap.geo"
local loc = require "ttymap.location"
local nominatim = require "ttymap.nominatim"
local options = require "ttymap.options"

local INTERVAL_SEC = 5
local BACKOFF_MIN_SEC = 60
local BACKOFF_MAX_SEC = 3600
local CACHE_MAX = 100

local DEFAULTS = { place = false, locate = false }
local opts = DEFAULTS

local state = {
    place_name = nil,
    job = nil,
    last_query = nil,        -- "lat,lon" of the in-flight or last answered or failed fetch
    last_fetch_sec = 0,
    retry_at = 0,
    backoff = BACKOFF_MIN_SEC,
    places = {},             -- "lat,lon" → place name
    place_count = 0,
    -- Pan-speed / bearing bookkeeping. We anchor at one position per
    -- integer second; when the second rolls over, we recompute both
    -- off the same anchor pair (so the bearing reflects exactly the
    -- direction the second's speed was earned in).
    speed_anchor_lat = nil,
    speed_anchor_lon = nil,
    speed_anchor_sec = nil,
    speed_mps = 0,
    bearing = nil,           -- compass label N/NE/.../NW, nil when idle
    located = false,
}

local function format_place(payload)
    if not payload then return nil end
    local addr = payload.address
    local city
    if addr then
        city = addr.city or addr.town or addr.village
    end
    local country = addr and addr.country
    if city and country then
        return city .. ", " .. country
    elseif country then
        return country
    elseif city then
        return city
    elseif payload.display_name then
        return payload.display_name
    end
    return nil
end

local function format_speed(mps)
    if mps < 1 then return "idle" end
    if mps < 1000 then return string.format("%d m/s", math.floor(mps + 0.5)) end
    return string.format("%.1f km/s", mps / 1000)
end

-- Mean solar time at `lon` derived from the system UTC clock —
-- 15° east of Greenwich is +1h, antimeridian is ±12h, normalised to
-- the 0–24h range. No DST, no time zones — this is "where is the
-- sun" not "what time is it on someone's wristwatch".
local function solar_time(lon)
    local t = os.date("!*t", os.time())
    local utc_h = t.hour + t.min / 60 + t.sec / 3600
    local h = (utc_h + lon / 15) % 24
    if h < 0 then h = h + 24 end
    local hh = math.floor(h)
    local mm = math.floor((h - hh) * 60 + 0.5)
    if mm == 60 then mm = 0; hh = (hh + 1) % 24 end
    return string.format("%02d:%02d", hh, mm)
end

-- Update state.speed_mps + state.bearing once per integer second
-- based on the haversine distance and bearing between the second's
-- anchor and the current centre. Within a second the displayed values
-- stay put — fine for glanceable UI and avoids divide-by-zero on
-- sub-second deltas.
local function tick_speed(lat, lon)
    local now = os.time()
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
    if total <= stats.budget_ms then
        return string.format(" lua: %.1f ms ", total), "body"
    end
    local worst
    for _, sub in ipairs(stats.subscribers) do
        if not worst or sub.avg_ms > worst.avg_ms then worst = sub end
    end
    return string.format(" lua: %.1f ms > %d ms, slowest %s %.1f ms ",
        total, stats.budget_ms, worst.label, worst.avg_ms), "accent_alt"
end

local function refresh(lat, lon)
    -- Always-running plugin; only kick a new fetch when the centre
    -- moved, the throttle window has elapsed and no other request is
    -- in flight.
    if state.job then return end
    local query = string.format("%.4f,%.4f", lat, lon)
    if query == state.last_query then return end
    if state.places[query] then
        state.last_query = query
        state.place_name = state.places[query]
        return
    end
    local now = os.time()
    if now < state.retry_at or (now - state.last_fetch_sec) < INTERVAL_SEC then return end
    state.last_fetch_sec = now
    state.last_query = query
    state.job = ttymap.http.fetch(nominatim.reverse_url(lon, lat))
end

ttymap.on_tick(function(frame)
    if not frame:show_ui() then return end

    -- On the first tick, not at load, so the endpoint init.lua set is used.
    if opts.locate and not state.located then
        state.located = true
        loc.get(function() end)
    end

    -- Drain the in-flight reverse-geocode job, if any.
    if state.job then
        local body, err = state.job:try_take()
        if err then
            ttymap.log.warn("info: reverse geocode failed: " .. err)
            state.job = nil
            state.retry_at = os.time() + state.backoff
            state.backoff = math.min(state.backoff * 2, BACKOFF_MAX_SEC)
        elseif body then
            local payload = ttymap.json.parse(body)
            state.place_name = format_place(payload)
            state.job = nil
            state.backoff = BACKOFF_MIN_SEC
            if state.place_name then
                if state.place_count >= CACHE_MAX then
                    state.places, state.place_count = {}, 0
                end
                state.places[state.last_query] = state.place_name
                state.place_count = state.place_count + 1
            end
        end
    end

    local cam = frame:camera()
    local lon, lat = cam.lon, cam.lat
    local zoom = cam.zoom

    if opts.place then refresh(lat, lon) end
    tick_speed(lat, lon)
    if chrome.held("info") then return end

    -- Layout grouped by topic, blank rows left as visual separators:
    --   rows 0-2   position  (center / cursor / zoom)
    --   row  4     motion    (speed + bearing)
    --   rows 6-7   environment (solar time / place name)
    --   row  9     relation  (distance from user's home)
    --   row  11    cost      (Lua tick time, slowest plugin when over budget)
    frame:text_anchored("top-right", 0,
        string.format(" center: %.3f, %.3f ", lat, lon), "body")

    local clon, clat = frame:cursor()
    local cursor_line
    if clon and clat then
        cursor_line = string.format(" cursor: %.3f, %.3f ", clat, clon)
    else
        cursor_line = " cursor: unknown "
    end
    frame:text_anchored("top-right", 1, cursor_line, "body")

    frame:text_anchored("top-right", 2,
        string.format(" zoom: %.1f ", zoom), "body")

    local speed_line
    if state.bearing then
        speed_line = string.format(" speed: %s %s ",
            format_speed(state.speed_mps), state.bearing)
    else
        speed_line = string.format(" speed: %s ", format_speed(state.speed_mps))
    end
    frame:text_anchored("top-right", 4, speed_line, "body")

    frame:text_anchored("top-right", 6,
        string.format(" solar: %s ", solar_time(lon)), "body")

    if opts.place then
        frame:text_anchored("top-right", 7,
            " place: " .. (state.place_name or "unknown") .. " ", "body")
    end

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
    frame:text_anchored("top-right", 9, from_here_line, "body")

    frame:text_anchored("top-right", 11, tick_cost_line())
end)

local M = {}

function M.setup(o)
    opts = options.merge(DEFAULTS, o)
end

return M
