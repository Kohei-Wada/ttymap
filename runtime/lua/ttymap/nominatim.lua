-- ttymap.nominatim — Nominatim geocoding REST client: URL builders and
-- the forward search's result parser, for `plugin.search`, `ttymap.ctl`
-- and `plugin.info`.
--
-- Source: https://nominatim.openstreetmap.org — a free public endpoint
-- that asks callers to stay under 1 request a second.

local M = {}

local BASE_URL = "https://nominatim.openstreetmap.org"
local LIMIT = 10
-- #567: a 0.06° box ranks 新宿駅 below its ward office; 3° around London gives Hefei.
local MIN_SPAN = 1.4
local WORLD_SPAN = 180

-- [center - half, center + half], slid back inside [lo, hi].
local function span_within(center, half, lo, hi)
    local a, b = center - half, center + half
    if a < lo then
        return lo, math.min(hi, lo + 2 * half)
    elseif b > hi then
        return math.max(lo, hi - 2 * half), hi
    end
    return a, b
end

--- The box Nominatim should prefer for a camera `{ lon, lat, zoom }`:
--- `lon1, lat1, lon2, lat2`, or nil when the view shows most of the
--- world. About a 256-pixel view, at least MIN_SPAN degrees wide; a box
--- can't wrap, so near the antimeridian it stays on the camera's side.
function M.viewbox(view)
    if type(view) ~= "table" or not view.lon or not view.lat or not view.zoom then
        return nil
    end
    local span = math.max(MIN_SPAN, 360 / 2 ^ view.zoom)
    if span >= WORLD_SPAN then return nil end
    local lon = (view.lon + 180) % 360 - 180
    local lon1, lon2 = span_within(lon, span / 2, -180, 180)
    local lat1, lat2 = span_within(view.lat, span / 2, -90, 90)
    return lon1, lat1, lon2, lat2
end

--- Forward search for `query`, ranked toward `view` (a camera table,
--- optional) without leaving the rest of the world out.
function M.url(query, view)
    local url = string.format("%s/search?q=%s&format=json&limit=%d",
        BASE_URL, ttymap.http:url_encode(query), LIMIT)
    local lon1, lat1, lon2, lat2 = M.viewbox(view)
    if lon1 then
        url = url .. string.format("&viewbox=%.4f,%.4f,%.4f,%.4f", lon1, lat1, lon2, lat2)
    end
    return url
end

function M.reverse_url(lat, lon)
    return string.format("%s/reverse?lat=%f&lon=%f&format=json&zoom=10",
        BASE_URL, lat, lon)
end

function M.parse(payload)
    local out = {}
    if type(payload) ~= "table" then return out end
    for _, item in ipairs(payload) do
        if type(item) == "table"
            and type(item.display_name) == "string"
            and type(item.lat) == "string"
            and type(item.lon) == "string" then
            local lat = tonumber(item.lat)
            local lon = tonumber(item.lon)
            if lat and lon then
                table.insert(out, {
                    name = item.display_name,
                    lon = lon,
                    lat = lat,
                })
            end
        end
    end
    return out
end

return M
