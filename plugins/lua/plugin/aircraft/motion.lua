-- aircraft.motion — where each plane is now, between OpenSky's fixes:
-- carried on from its last fix at its speed, heading and climb, and
-- eased onto each new fix instead of jumping to it.

local opensky = require("plugin.aircraft.opensky")

local ICAO, TIME_POS, LON, LAT = opensky.ICAO, opensky.TIME_POS, opensky.LON, opensky.LAT
local ALT, GEO_ALT, ON_GROUND = opensky.ALT, opensky.GEO_ALT, opensky.ON_GROUND
local VELOCITY, HEADING, VRATE = opensky.VELOCITY, opensky.HEADING, opensky.VRATE

local M = {}

local R = 6378137
-- Seconds a correction takes to fade out, starting and ending slow.
M.EASE = 3
-- Seconds past its fix a plane is carried on; a feed that stalls
-- leaves it there, and a fix older than this stays where it is.
M.MAX_AHEAD = 60
-- A correction this far off, in metres, is a new track: it jumps.
M.MAX_GAP = 5000
-- A turn seen between two fixes goes on for at most this many seconds,
-- at most this many degrees a second.
local TURN_FOR, MAX_TURN_RATE = 15, 4

local function num(v) return type(v) == "number" and v or nil end

-- Degrees from `a` to `b` the short way round, -180..180.
local function turn(a, b) return (b - a + 540) % 360 - 180 end

-- Where a track's fix has carried it `dt` seconds on, without its
-- correction: lon, lat, alt, heading. It turns as it was turning, for a
-- while, then flies straight.
local function carried(t, dt)
    if dt > M.MAX_AHEAD then dt = M.MAX_AHEAD end
    if dt < 0 then dt = 0 end
    local h0 = math.rad(t.heading)
    local turning = math.min(dt, TURN_FOR)
    local w = math.rad(t.turn)
    local h = h0 + w * turning
    local north, east
    if math.abs(w) > 1e-4 then
        local r = t.speed / w
        east, north = r * (math.cos(h0) - math.cos(h)), r * (math.sin(h) - math.sin(h0))
    else
        east, north = 0, 0
    end
    local straight = t.speed * (dt - (math.abs(w) > 1e-4 and turning or 0))
    east, north = east + straight * math.sin(h), north + straight * math.cos(h)
    local lat = t.lat + math.deg(north / R)
    local lon = t.lon + math.deg(east / (R * math.cos(math.rad(t.lat))))
    return lon, lat, math.max(0, t.alt + t.vrate * dt), math.deg(h)
end

-- Every track, by icao24. A track is plain numbers so that a frame
-- reads it without building tables.
M.tracks = {}

-- Fold a refresh in: each plane's fix at `now` (ttymap.now()) seconds,
-- `server` the feed's own time of the response. Planes it no longer
-- lists are dropped.
function M.update(list, now, server)
    local old, tracks = M.tracks, {}
    for i = 1, #list do
        local a = list[i]
        local id = a[ICAO]
        local alt = num(a[GEO_ALT]) or num(a[ALT]) or 0
        local age = (server and num(a[TIME_POS])) and (server - a[TIME_POS]) or 0
        local t = {
            lon = a[LON],
            lat = a[LAT],
            alt = alt,
            speed = num(a[VELOCITY]) or 0,
            heading = num(a[HEADING]) or 0,
            vrate = a[ON_GROUND] == true and 0 or (num(a[VRATE]) or 0),
            fixed = now - math.max(0, age),
            turn = 0,
            de = 0,
            dn = 0,
            dalt = 0,
            dhead = 0,
            since = now,
        }
        if age > M.MAX_AHEAD then
            t.speed, t.vrate = 0, 0
        end
        local was = id and old[id]
        if was then
            local gap = t.fixed - was.fixed
            if gap > 1 and gap < 60 then
                local rate = turn(was.heading, t.heading) / gap
                t.turn = math.max(-MAX_TURN_RATE, math.min(MAX_TURN_RATE, rate))
            elseif gap <= 1 then
                t.turn = was.turn
            end
            local lon0, lat0, alt0, head0 = M.at(was, now)
            local lon1, lat1, alt1, head1 = carried(t, now - t.fixed)
            local dn = math.rad(lat0 - lat1) * R
            local de = math.rad(lon0 - lon1) * R * math.cos(math.rad(lat1))
            if math.abs(dn) + math.abs(de) < M.MAX_GAP then
                t.de, t.dn, t.dalt, t.dhead = de, dn, alt0 - alt1, turn(head1, head0)
            end
        end
        if id then tracks[id] = t end
    end
    M.tracks = tracks
end

-- lon, lat, alt (metres above the sea) and heading of a track at `now`.
function M.at(t, now)
    local lon, lat, alt, head = carried(t, now - t.fixed)
    local s = (now - t.since) / M.EASE
    if s < 1 then
        local k = 1 - s * s * (3 - 2 * s)
        lat = lat + math.deg(t.dn * k / R)
        lon = lon + math.deg(t.de * k / (R * math.cos(math.rad(lat))))
        alt = alt + t.dalt * k
        head = head + t.dhead * k
    end
    return lon, lat, alt, head % 360
end

-- Nose up, degrees.
function M.pitch(t)
    if t.speed < 1 then return 0 end
    return math.deg(math.atan(t.vrate, t.speed))
end

return M
