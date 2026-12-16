-- ttymap.place_search — a place name to candidates `{ name, lon, lat }`,
-- for `plugin.search` and `ttymap.ctl`'s `goto`.
--
-- Nominatim answers first. Only when none of its hits has a name, in any
-- language, containing the query is Photon (https://photon.komoot.io,
-- free, fair use) asked too, and its hits so named go first: from the
-- world view Nominatim gives 新宿駅 as Hefei, while Photon alone would
-- give the Eiffel Tower in Virginia (#567, #623).
--
--   local job = require("ttymap.place_search").start(query, ttymap.map.camera())
--   local found, err = job:try_take()  -- nil, nil while it is still fetching

local nominatim = require("ttymap.nominatim")
local geo = require("ttymap.geo")

local M = {}

local PHOTON_URL = "https://photon.komoot.io/api/"
local LIMIT = 10

function M.photon_url(query)
    return string.format("%s?q=%s&limit=%d", PHOTON_URL, ttymap.http.url_encode(query), LIMIT)
end

-- Photon's `extent` (west, north, east, south) as `{ west, south,
-- east, north }`, or nil; a point has none.
local function box(x)
    if type(x) ~= "table" then return nil end
    local w, n, e, s = tonumber(x[1]), tonumber(x[2]), tonumber(x[3]), tonumber(x[4])
    if w and n and e and s then return { w, s, e, n } end
end

--- Photon's hits whose name contains `query`, as candidates, with the
--- `box` and `kind` ("natural", "country", "state") the world search
--- zooms by.
function M.parse_photon(payload, query)
    local out = {}
    if type(payload) ~= "table" or type(payload.features) ~= "table" then return out end
    local q = nominatim.fold(query)
    for _, f in ipairs(payload.features) do
        local p = type(f) == "table" and f.properties
        local xy = type(f) == "table" and type(f.geometry) == "table" and f.geometry.coordinates
        if type(p) == "table" and type(p.name) == "string" and type(xy) == "table"
            and tonumber(xy[1]) and tonumber(xy[2])
            and nominatim.fold(p.name):find(q, 1, true) then
            local parts = {}
            for _, k in ipairs({ "name", "city", "state", "country" }) do
                local v = p[k]
                if type(v) == "string" and v ~= "" and v ~= parts[#parts] then
                    parts[#parts + 1] = v
                end
            end
            out[#out + 1] = {
                name = table.concat(parts, ", "),
                lon = tonumber(xy[1]),
                lat = tonumber(xy[2]),
                fit = nominatim.fold(p.name) == q and 2 or 1,
                box = box(p.extent),
                kind = p.osm_key == "natural" and "natural"
                    or (p.type == "country" or p.type == "state") and p.type or nil,
            }
            local c = out[#out]
            c.type, c.color = nominatim.place_type(p.osm_key, p.osm_value, p.type)
        end
    end
    return out
end

-- How much more important than every near hit named as well or worse a
-- far one must be to go first: Mount Fuji (0.61) over a New York
-- restaurant of that name (0), Greater London (0.89) over New London
-- (0.57), but not Springfield, Massachusetts (0.61) over Springfield,
-- New Jersey (0.42), from New York.
local FAMOUS = 0.25

local function inside(h, w, s, e, n)
    return h.lon >= w and h.lon <= e and h.lat >= s and h.lat <= n
end

--- `found` reordered toward `view`: first any hit outside its box
--- FAMOUS more important than every hit inside named as well or worse;
--- then, among the hits that fit the query alike, those inside nearest
--- first (by doubling distance), each fit keeping the places in the
--- list it had and the rest their order. Unchanged when the view shows
--- the world.
function M.near_first(found, view)
    local w, s, e, n = nominatim.viewbox(view)
    if not w then return found end
    local best = {}  -- fit -> the most important hit inside named so well
    for _, h in ipairs(found) do
        if inside(h, w, s, e, n) then
            local f = h.fit or 0
            best[f] = math.max(best[f] or 0, h.importance or 0)
        end
    end
    local famous, rest = {}, {}
    for _, h in ipairs(found) do
        local rival
        for f, imp in pairs(best) do
            if f <= (h.fit or 0) then rival = math.max(rival or 0, imp) end
        end
        if not inside(h, w, s, e, n) and rival and (h.importance or 0) >= rival + FAMOUS then
            famous[#famous + 1] = h
        else
            rest[#rest + 1] = h
        end
    end
    local slots, near = {}, {}
    for i, h in ipairs(rest) do
        local f = h.fit or 0
        slots[f] = slots[f] or {}
        table.insert(slots[f], i)
        if inside(h, w, s, e, n) then
            local km = geo.distance(view, h) / 1000
            -- Doubling bands: 26 km passes 194 km, 200 m within 6 km keeps the service's order.
            near[h] = math.floor(math.log(km + 1, 2))
        end
    end
    local out, skip = famous, #famous
    for _, at in pairs(slots) do
        local group = {}
        for _, i in ipairs(at) do group[#group + 1] = { h = rest[i], i = i } end
        table.sort(group, function(a, b)
            local da, db = near[a.h], near[b.h]
            if (da ~= nil) ~= (db ~= nil) then return da ~= nil end
            if da and da ~= db then return da < db end
            return a.i < b.i
        end)
        for k, i in ipairs(at) do out[skip + i] = group[k].h end
    end
    return out
end

local function finish(found, view)
    local out = M.near_first(found, view)
    for _, c in ipairs(out) do c.fit, c.importance = nil, nil end
    return out
end

--- Start a search for `query`, ranked toward `view` (a camera table,
--- optional). The job's `try_take()` returns the candidates once both
--- answers it needs are in, or nil and an error; after that, nil.
function M.start(query, view)
    local job = ttymap.http.fetch(nominatim.url(query, view))
    local found, photon, done
    local function deliver(out)
        done = true
        return out
    end
    return {
        try_take = function()
            if done then return nil end
            if not found then
                local body, err = job:try_take()
                if err then return nil, "Nominatim fetch failed (" .. err .. ")" end
                if not body then return nil end
                local payload = ttymap.json.parse(body)
                if not payload then return nil, "Nominatim response unparseable" end
                local fits
                found, fits = nominatim.parse(payload, query)
                if fits then return deliver(finish(found, view)) end
                photon = ttymap.http.fetch(M.photon_url(query))
            end
            local body, err = photon:try_take()
            if err then return deliver(finish(found, view)) end
            if not body then return nil end
            local out = M.parse_photon(ttymap.json.parse(body), query)
            for _, c in ipairs(found) do out[#out + 1] = c end
            return deliver(finish(out, view))
        end,
    }
end

return M
