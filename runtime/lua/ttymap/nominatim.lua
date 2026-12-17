-- ttymap.nominatim — Nominatim geocoding REST client: URL builders and
-- the forward search's result parser, for `ttymap.place_search` and
-- `plugin.info`.
--
-- Source: https://nominatim.openstreetmap.org — a free public endpoint
-- that asks callers to stay under 1 request a second.

local geo = require("ttymap.geo")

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

-- Nominatim's `boundingbox` (south, north, west, east, as strings) as
-- `{ west, south, east, north }`, or nil.
local function box(b)
    if type(b) ~= "table" then return nil end
    local s, n, w, e = tonumber(b[1]), tonumber(b[2]), tonumber(b[3]), tonumber(b[4])
    if s and n and w and e then return { w, s, e, n } end
end

-- What the world search zooms by: "natural" for a natural feature (a
-- peak is a point), else "country" or "state" from `place_rank` (their
-- boxes take in far islands: Tokyo's reaches 20° N), else nil.
local function kind(item)
    if item.class == "natural" then return "natural" end
    local rank = tonumber(item.place_rank)
    if not rank then return nil end
    if rank <= 4 then return "country" end
    if rank <= 9 then return "state" end
end

local STATION = { station = true, halt = true, tram_stop = true }
local ROAD = {
    motorway = true, trunk = true, primary = true, secondary = true, tertiary = true,
    unclassified = true, residential = true, living_street = true, service = true,
}
local WATER = { water = true, bay = true, strait = true, sea = true, ocean = true }
-- The map's colors of the kinds `/` shows, by what this calls them.
local COLOR = {
    country = "accent",
    city = "label_city",
    town = "label_town",
    village = "label_town",
    hamlet = "label_place",
    suburb = "label_place",
    quarter = "label_place",
    neighbourhood = "label_place",
    island = "label_place",
    islet = "label_place",
    station = "label_station",
    road = "label_road",
}

--- What a hit is, in a word, from its OSM `key` and `value` and, for
--- an administrative boundary, the `level` the geocoder names it
--- ("city", "province"); and the map color of that kind of name when
--- there is one. Words as `/` writes them: "station", "road", "lake".
function M.place_type(key, value, level)
    if type(key) ~= "string" or type(value) ~= "string" then return nil end
    local word, color = value, nil
    if key == "boundary" and type(level) == "string" then
        word = level
    elseif key == "railway" and STATION[value] then
        word = "station"
    elseif key == "highway" and ROAD[value] then
        word = "road"
    elseif key == "aeroway" and value == "aerodrome" then
        word = "airport"
    end
    if key == "water" or (key == "natural" or key == "place") and WATER[value] then
        color = "label_water"
    end
    if word == "yes" or word == "administrative" then return nil end
    return (word:gsub("_", " ")), color or COLOR[word]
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
    local lon = geo.wrap_lon(view.lon)
    local lon1, lon2 = span_within(lon, span / 2, -180, 180)
    local lat1, lat2 = span_within(view.lat, span / 2, -90, 90)
    return lon1, lat1, lon2, lat2
end

--- Forward search for `query`, ranked toward `view` (a camera table,
--- optional) without leaving the rest of the world out, named in
--- `language` (a code like "en", optional).
function M.url(query, view, language)
    local url = string.format("%s/search?q=%s&format=json&limit=%d&namedetails=1",
        BASE_URL, ttymap.http.url_encode(query), LIMIT)
    if language then
        url = url .. "&accept-language=" .. ttymap.http.url_encode(language)
    end
    local lon1, lat1, lon2, lat2 = M.viewbox(view)
    if lon1 then
        url = url .. string.format("&viewbox=%.4f,%.4f,%.4f,%.4f", lon1, lat1, lon2, lat2)
    end
    return url
end

function M.reverse_url(lon, lat)
    return string.format("%s/reverse?lat=%f&lon=%f&format=json&zoom=10",
        BASE_URL, lat, lon)
end

--- The OSM object `type` ("node", "way", "relation", or Photon's "N",
--- "W", "R") and `id` name, as "n123", or nil: what tells the same hit
--- from two services apart.
function M.osm(type_, id)
    if type(type_) ~= "string" or type_ == "" or not tonumber(id) then return nil end
    return type_:sub(1, 1):lower() .. string.format("%d", tonumber(id))
end

-- "10 Downing Street, 10, Downing Street, …" without the number and
-- street its name already says (#721).
local function tidy(display)
    local parts = {}
    for p in (display .. ", "):gmatch("(.-), ") do parts[#parts + 1] = p end
    local name, number, street = parts[1], parts[2], parts[3]
    if not street or not number:find("^%d") or name == number then return display end
    if not name:find(number, 1, true) or not name:find(street, 1, true) then return display end
    table.remove(parts, 2)
    table.remove(parts, 2)
    return table.concat(parts, ", ")
end

local function fold(s)
    return (s:match("^%s*(.-)%s*$"):gsub("[A-Z]", function(c) return string.char(c:byte() + 32) end))
end
M.fold = fold

-- How well `item`'s names, in any language, fit `q` (folded): 2 when
-- one is `q`, 1 when one contains it, else 0.
local function fit(item, q)
    local best = 0
    local function try(n)
        if type(n) ~= "string" then return end
        local f = fold(n)
        if f == q then
            best = 2
        elseif best == 0 and f:find(q, 1, true) then
            best = 1
        end
    end
    try(item.name)
    if type(item.namedetails) == "table" then
        for _, n in pairs(item.namedetails) do try(n) end
    end
    return best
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

--- Candidates `{ name, lon, lat, type, color }` from a search payload
--- (`type` and `color` from `place_type`, nil when unknown); with `query`,
--- those whose place name contains it come first unless one is named it
--- exactly, each with how well its names fit `query` (`fit`: 2 one is
--- it, 1 one contains it, else 0) and Nominatim's `importance`. Also
--- returns whether any hit has a name, in any language (`namedetails`),
--- containing `query`.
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
                local level = (q and q ~= "") and fit(item, q) or 0
                fits = fits or level > 0
                table.insert(out, {
                    fit = level,
                    importance = tonumber(item.importance),
                    name = tidy(item.display_name),
                    lon = lon,
                    lat = lat,
                    place = fold(type(item.name) == "string" and item.name or ""),
                    box = box(item.boundingbox),
                    kind = kind(item),
                    osm = M.osm(item.osm_type, item.osm_id),
                })
                local c = out[#out]
                c.type, c.color = M.place_type(item.class, item.type, item.addresstype)
            end
        end
    end
    if query then out = name_first(out, query) end
    for _, c in ipairs(out) do c.place = nil end
    return out, fits
end

return M
