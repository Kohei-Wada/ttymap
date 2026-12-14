-- ttymap.nominatim — Nominatim geocoding REST client: URL builders and
-- the forward search's result parser, for `plugin.search`, `ttymap.ctl`
-- and `plugin.info`.
--
-- Source: https://nominatim.openstreetmap.org — a free public endpoint
-- that asks callers to stay under 1 request a second.

local M = {}

local BASE_URL = "https://nominatim.openstreetmap.org"
local LIMIT = 5

function M.url(query)
    return string.format("%s/search?q=%s&format=json&limit=%d",
        BASE_URL, ttymap.http:url_encode(query), LIMIT)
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
