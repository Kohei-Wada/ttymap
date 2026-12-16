-- ttymap.geo — geographic / great-circle math helpers shared by
-- plugins that need to reason about distance or bearing on the
-- WGS-84 sphere.
--
-- All angles are degrees on input and degrees on output; internal
-- conversion to radians stays inside each function. Longitude is
-- antimeridian-aware everywhere — a 179 → -179 step reads as the
-- short way round, not the 40 000 km long way.

local M = {}

M.EARTH_RADIUS_M = 6378137.0   -- WGS-84 equatorial radius

local COMPASS = { "N", "NE", "E", "SE", "S", "SW", "W", "NW" }

local function deg2rad(d)
    return d * math.pi / 180
end

-- The short way round from lon1 to lon2, in radians.
local function dlon(lon1, lon2)
    local d = lon2 - lon1
    if d > 180 then d = d - 360
    elseif d < -180 then d = d + 360 end
    return deg2rad(d)
end

--- Great-circle distance in metres between two points `{lon=, lat=}`.
function M.distance(a, b)
    local rlat1 = deg2rad(a.lat)
    local rlat2 = deg2rad(b.lat)
    local dlat = rlat2 - rlat1
    local h = math.sin(dlat / 2) ^ 2
        + math.cos(rlat1) * math.cos(rlat2) * math.sin(dlon(a.lon, b.lon) / 2) ^ 2
    return 2 * M.EARTH_RADIUS_M * math.asin(math.min(1, math.sqrt(h)))
end

--- Initial great-circle bearing from `a` toward `b` (`{lon=, lat=}`),
--- in degrees clockwise from north, `0..360`. Nil when the two points
--- coincide, where there is no direction.
function M.bearing(a, b)
    local rlat1 = deg2rad(a.lat)
    local rlat2 = deg2rad(b.lat)
    local d = dlon(a.lon, b.lon)
    local y = math.sin(d) * math.cos(rlat2)
    local x = math.cos(rlat1) * math.sin(rlat2)
        - math.sin(rlat1) * math.cos(rlat2) * math.cos(d)
    if math.abs(x) < 1e-12 and math.abs(y) < 1e-12 then return nil end
    return (math.atan(y, x) * 180 / math.pi + 360) % 360
end

--- `lon` brought into `-180..180`.
function M.wrap_lon(lon)
    return (lon + 180) % 360 - 180
end

--- The point `metres` from `p` (`{lon=, lat=}`) along the great circle
--- that leaves it at `bearing` degrees clockwise from north.
function M.destination(p, bearing, metres)
    local d = metres / M.EARTH_RADIUS_M
    local b = deg2rad(bearing)
    local lat1, lon1 = deg2rad(p.lat), deg2rad(p.lon)
    local lat2 = math.asin(math.sin(lat1) * math.cos(d) + math.cos(lat1) * math.sin(d) * math.cos(b))
    local lon2 = lon1 + math.atan(math.sin(b) * math.sin(d) * math.cos(lat1),
        math.cos(d) - math.sin(lat1) * math.sin(lat2))
    return { lon = M.wrap_lon(math.deg(lon2)), lat = math.deg(lat2) }
end

--- The nearest of the 8 compass points (N, NE, … NW) to `deg`.
function M.compass(deg)
    return COMPASS[math.floor((deg % 360 + 22.5) / 45) % 8 + 1]
end


local MOVED = {
    haversine_m = "geo.distance(a, b), points lon first",
    bearing_label = "geo.compass(geo.bearing(a, b)), points lon first",
}
return setmetatable(M, { __index = function(_, key)
    if MOVED[key] then
        error("ttymap.geo." .. key .. " is now " .. MOVED[key] .. " (see docs/migrating.md)", 2)
    end
end })
