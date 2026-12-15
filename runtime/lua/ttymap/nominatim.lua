-- ttymap.nominatim — Nominatim geocoding REST client: URL builders and
-- the forward search's result parser, for `ttymap.place_search` and
-- `plugin.info`.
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
    local url = string.format("%s/search?q=%s&format=json&limit=%d&namedetails=1",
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

local function fold(s)
    return (s:match("^%s*(.-)%s*$"):gsub("[A-Z]", function(c) return string.char(c:byte() + 32) end))
end
M.fold = fold

-- Whether `item` has a name, in any language, containing `q` (folded).
local function named(item, q)
    if type(item.name) == "string" and fold(item.name):find(q, 1, true) then return true end
    if type(item.namedetails) ~= "table" then return false end
    for _, n in pairs(item.namedetails) do
        if type(n) == "string" and fold(n):find(q, 1, true) then return true end
    end
    return false
end

-- An exact name means Nominatim already found the place: London, Ontario must not pass Greater London.
local function name_first(found, query)
    local q = fold(query)
    if q == "" then return found end
    for _, c in ipairs(found) do
        if c.place == q then return found end
    end
    local hits, rest = {}, {}
    for _, c in ipairs(found) do
        table.insert(c.place:find(q, 1, true) and hits or rest, c)
    end
    for _, c in ipairs(rest) do table.insert(hits, c) end
    return hits
end

--- Candidates `{ name, lon, lat }` from a search payload; with `query`,
--- those whose place name contains it come first unless one is named it
--- exactly. Also returns whether any hit has a name, in any language
--- (`namedetails`), containing `query`.
function M.parse(payload, query)
    local out, fits = {}, false
    if type(payload) ~= "table" then return out, fits end
    local q = query and fold(query)
    for _, item in ipairs(payload) do
        if type(item) == "table"
            and type(item.display_name) == "string"
            and type(item.lat) == "string"
            and type(item.lon) == "string" then
            local lat = tonumber(item.lat)
            local lon = tonumber(item.lon)
            if lat and lon then
                fits = fits or (q ~= nil and q ~= "" and named(item, q))
                table.insert(out, {
                    name = item.display_name,
                    lon = lon,
                    lat = lat,
                    place = fold(type(item.name) == "string" and item.name or ""),
                })
            end
        end
    end
    if query then out = name_first(out, query) end
    for _, c in ipairs(out) do c.place = nil end
    return out, fits
end

return M
