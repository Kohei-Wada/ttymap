-- geohash — xkcd #426 daily destination inside a 1°×1° graticule.
--
-- DJIA openings come from Crox's keyless service, which answers with the
-- latest opening on or before the requested date (404 until published).

local algo    = require "plugin.geohash.algorithm"
local anim    = require "ttymap.animation"
local fmt     = require "ttymap.fmt"
local geo     = require "ttymap.geo"
local loc     = require "ttymap.location"
local sidebar = require "ttymap.sidebar"

local DJIA_URL = "http://geo.crox.net/djia/%s/%s/%s"
-- Only successful responses are cached, and a published opening never changes.
local DJIA_TTL_S = 10 * 365 * 86400
local DJIA_TIMEOUT_S = 20
local FLY_ZOOM = 8

local djia_memo = {}
local pending = nil
local current = nil
local card = nil
local tick_handle = nil

local function graticule_box(g_lat, g_lon)
    local function edges(g)
        local a = g.neg and -g.deg or g.deg
        local b = g.neg and a - 1 or a + 1
        return a, b
    end
    local la, lb = edges(g_lat)
    local oa, ob = edges(g_lon)
    return { { oa, la }, { ob, la }, { ob, lb }, { oa, lb }, { oa, la } }
end

local function card_lines()
    if pending then
        return {
            { { text = "geohash · " .. pending.date, style = "accent" } },
            { { text = "Fetching DJIA " .. pending.djia_date .. "…", style = "muted" } },
        }
    end
    local c = current
    if not c then return {} end
    local lines = {
        { { text = "geohash · " .. c.date, style = "accent" } },
        { { text = string.format("graticule  %s, %s",
            algo.graticule_label(c.g_lat), algo.graticule_label(c.g_lon)), style = "body" } },
        { { text = string.format("target     %.6f, %.6f", c.lat, c.lon), style = "body" } },
    }
    local ulat, ulon = loc.cached()
    if ulat then
        local dist = fmt.distance(geo.haversine_m(ulat, ulon, c.lat, c.lon))
        local bearing = geo.bearing_label(ulat, ulon, c.lat, c.lon) or ""
        table.insert(lines, { { text = string.format("from you   %s %s", dist, bearing), style = "body" } })
    end
    table.insert(lines, { { text = string.format("DJIA       %s (≤ %s%s)",
        c.djia, c.djia_date, c.djia_date ~= c.date and ", 30W rule" or ""), style = "muted" } })
    return lines
end

local function stop()
    pending = nil
    current = nil
    if tick_handle then
        tick_handle:remove()
        tick_handle = nil
    end
    if card then
        card:close()
        card = nil
    end
end

local function open_card()
    if card then
        card:show()
        return
    end
    card = ttymap.api.card.open({
        name = "geohash",
        footer_hints = {
            { key = "Enter",   label = "fly to" },
            { key = "q / Esc", label = "close" },
        },
        render = card_lines,
        handle_key = function(key)
            if key.code == "Enter" and current then
                anim.fly_to{ lon = current.lon, lat = current.lat, zoom = FLY_ZOOM }
                return nil
            end
            if sidebar.is_close_key(key) then
                stop()
                return nil
            end
            return { ignore = true }
        end,
    })
end

local function finish(djia)
    local p = pending
    pending = nil
    local lat, lon = algo.compute(p.date, djia, p.g_lat, p.g_lon)
    current = {
        date = p.date, djia = djia, djia_date = p.djia_date,
        g_lat = p.g_lat, g_lon = p.g_lon, lat = lat, lon = lon,
        box = graticule_box(p.g_lat, p.g_lon),
    }
    anim.fly_to{ lon = lon, lat = lat, zoom = FLY_ZOOM }
    ttymap.notify(string.format("geohash %s: %.6f, %.6f", p.date, lat, lon))
end

local function on_tick(map)
    if pending then
        local body, err
        if pending.job then body, err = pending.job:try_take() end
        if err then
            ttymap.notify("geohash: DJIA fetch failed (" .. err .. ")", { level = "warn" })
            stop()
            return
        elseif body then
            local djia = body:match("^%s*(%d+%.%d%d)%s*$")
            if djia then
                djia_memo[pending.djia_date] = djia
                finish(djia)
            else
                ttymap.notify("geohash: unexpected DJIA response", { level = "warn" })
                stop()
                return
            end
        elseif os.time() - pending.started > DJIA_TIMEOUT_S then
            ttymap.notify("geohash: no DJIA opening for " .. pending.djia_date
                .. " (not published yet, or offline)", { level = "warn" })
            stop()
            return
        end
    end
    if current then
        map:polyline(current.box, "muted")
        map:point(current.lon, current.lat, "◎", "accent_alt")
        map:label(current.lon, current.lat, current.date, "accent_alt")
    end
end

local function start(date, lat, lon)
    if pending and pending.job then pending.job:cancel() end
    local g_lat, g_lon = algo.graticule_of(lat), algo.graticule_of(lon)
    local djia_date = algo.djia_date(date, g_lon)
    pending = { date = date, djia_date = djia_date, g_lat = g_lat, g_lon = g_lon, started = os.time() }
    current = nil
    if not tick_handle then
        tick_handle = ttymap.api.frame.on_tick(on_tick)
    end
    open_card()
    local memo = djia_memo[djia_date]
    if memo then
        finish(memo)
        return
    end
    local y, m, d = djia_date:match("^(%d+)-(%d+)-(%d+)$")
    pending.job = ttymap.http:fetch_cached(string.format(DJIA_URL, y, m, d), DJIA_TTL_S)
end

local function today()
    return os.date("%Y-%m-%d")
end

ttymap.register_palette_command({
    label = "Geohash today (your graticule)",
    invoke = function()
        loc.get(function(lat, lon)
            if lat then start(today(), lat, lon) end
        end)
    end,
})

local prompt = { query = "" }

ttymap.register_palette_command({
    label = "Geohash in map-center graticule (date)",
    invoke = function()
        prompt.query = ""
        ttymap.api.palette.open({
            prompt = "date (YYYY-MM-DD, empty = today)> ",
            filter = function(query)
                prompt.query = query:match("^%s*(.-)%s*$") or ""
            end,
            items = function()
                local date = prompt.query == "" and today() or prompt.query
                local cam = ttymap.map:camera()
                local label = string.format("Geohash %s in %s, %s", date,
                    algo.graticule_label(algo.graticule_of(cam.lat)),
                    algo.graticule_label(algo.graticule_of(cam.lon)))
                if not algo.valid_date(date) then
                    return { { label = label, hint = "invalid date" } }
                end
                return { { label = label, hint = "Enter to run" } }
            end,
            execute = function()
                local date = prompt.query == "" and today() or prompt.query
                if not algo.valid_date(date) then
                    ttymap.notify("geohash: invalid date \"" .. date .. "\"", { level = "warn" })
                    return
                end
                local cam = ttymap.map:camera()
                start(date, cam.lat, cam.lon)
            end,
            is_loading = function() return false end,
        })
    end,
})
