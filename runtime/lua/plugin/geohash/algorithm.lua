-- xkcd #426 geohashing: https://geohashing.site/geohashing/The_Algorithm

local md5 = require "plugin.geohash.md5"

local M = {}

-- 30W rule start: the first date whose eastern hashes use the previous day's DJIA.
M.W30_START = "2008-05-27"

-- A graticule is a signed integer where -0 and 0 are distinct, so keep the sign separately.
function M.graticule_of(coord)
    return { deg = math.floor(math.abs(coord)), neg = coord < 0 }
end

function M.graticule_label(g)
    return (g.neg and "-" or "") .. g.deg
end

function M.is_west_of_30w(lon_g)
    return lon_g.neg and lon_g.deg >= 30
end

function M.shift_day(date, delta)
    local y, m, d = date:match("^(%d%d%d%d)-(%d%d)-(%d%d)$")
    local t = os.time({ year = tonumber(y), month = tonumber(m), day = tonumber(d) + delta, hour = 12 })
    return os.date("%Y-%m-%d", t)
end

function M.valid_date(date)
    if not date:match("^%d%d%d%d%-%d%d%-%d%d$") then return false end
    return M.shift_day(date, 0) == date
end

-- The date to ask for "latest DJIA opening on or before". East of 30W
-- (from W30_START on) that is the day before `date`.
function M.djia_date(date, lon_g)
    if M.is_west_of_30w(lon_g) or date < M.W30_START then
        return date
    end
    return M.shift_day(date, -1)
end

local function hex_fraction(hex)
    local f = 0
    for i = #hex, 1, -1 do
        f = (f + tonumber(hex:sub(i, i), 16)) / 16
    end
    return f
end

function M.offsets(date, djia)
    local hash = md5.hex(date .. "-" .. djia)
    return hex_fraction(hash:sub(1, 16)), hex_fraction(hash:sub(17, 32))
end

function M.compute(date, djia, lat_g, lon_g)
    local flat, flon = M.offsets(date, djia)
    local lat = lat_g.deg + flat
    local lon = lon_g.deg + flon
    return lat_g.neg and -lat or lat, lon_g.neg and -lon or lon
end

return M
