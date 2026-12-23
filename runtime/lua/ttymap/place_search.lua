-- ttymap.place_search — a place name to candidates `{ name, lon, lat }`,
-- for `plugin.search` and `ttymap.ctl`'s `goto`.
--
-- Nominatim answers first. Only when none of its hits has a name, in any
-- language, containing the query is Photon (https://photon.komoot.io,
-- free, fair use) asked too, and its hits so named, or at the house
-- number and street in the query, go first (#675): from the
-- world view Nominatim gives 新宿駅 as Hefei, while Photon alone would
-- give the Eiffel Tower in Virginia (#567, #623). A Japanese query with
-- a number is also sent to GSI's address search (国土地理院), which
-- finds 大阪市北区梅田3-1-1 where neither of the others does (#721);
-- its hits come after Photon's. A hit both services give is listed once.
--
--   local job = require("ttymap.place_search").start(query, ttymap.map.camera())
--   local found, err = job:try_take()  -- nil, nil while it is still fetching

local nominatim = require("ttymap.nominatim")
local geo = require("ttymap.geo")

local M = {}

local PHOTON_URL = "https://photon.komoot.io/api/"
local GSI_URL = "https://msearch.gsi.go.jp/address-search/AddressSearch"
local LIMIT = 10
-- Photon refuses any other language.
local PHOTON_LANGUAGES = { de = true, en = true, fr = true }

--- The map's label language (`ttymap.opt.render.language`), or nil when
--- it is unset or "local".
function M.language()
    local render = type(ttymap.opt) == "table" and ttymap.opt.render
    local language = type(render) == "table" and render.language
    if type(language) ~= "string" or language == "" or language == "local" then return nil end
    return language
end

local function str(v) return type(v) == "string" and v ~= "" and v or nil end

--- `query` with full-width digits and dashes made ASCII: "１－９－１" is "1-9-1".
function M.normalize(query)
    return (
        query
            :gsub("\239\188([\144-\153])", function(b) return string.char(b:byte() - 96) end)
            :gsub("\239\188\141", "-")
            :gsub("\226\136\146", "-")
    )
end

--- Whether `query` looks like a Japanese address: kana or kanji and a digit.
function M.japanese_address(query)
    return query:find("%d") ~= nil and query:find("[\227-\233][\128-\191][\128-\191]") ~= nil
end

function M.gsi_url(query) return GSI_URL .. "?q=" .. ttymap.http.url_encode(query) end

--- GSI's hits as candidates, named by their address.
function M.parse_gsi(payload)
    local out = {}
    if type(payload) ~= "table" then return out end
    for _, f in ipairs(payload) do
        local p = type(f) == "table" and f.properties
        local xy = type(f) == "table" and type(f.geometry) == "table" and f.geometry.coordinates
        if type(p) == "table" and str(p.title) and type(xy) == "table" and tonumber(xy[1]) and tonumber(xy[2]) then
            out[#out + 1] = { name = p.title, lon = tonumber(xy[1]), lat = tonumber(xy[2]), type = "address" }
        end
    end
    return out
end

--- Photon's search for `query`, named in `language` when Photon has it.
function M.photon_url(query, language)
    local url = string.format("%s?q=%s&limit=%d", PHOTON_URL, ttymap.http.url_encode(query), LIMIT)
    local base = language and language:match("^%a+")
    if base and PHOTON_LANGUAGES[base:lower()] then url = url .. "&lang=" .. base:lower() end
    return url
end

-- Photon's `extent` (west, north, east, south) as `{ west, south,
-- east, north }`, or nil; a point has none.
local function box(x)
    if type(x) ~= "table" then return nil end
    local w, n, e, s = tonumber(x[1]), tonumber(x[2]), tonumber(x[3]), tonumber(x[4])
    if w and n and e and s then return { w, s, e, n } end
end

-- Whether Photon's hit `p` is at an address in `q` (folded), split into
-- `words`: its house number is one of them, and its street is in `q`,
-- or `q` less its numbers is in its street ("Pennsylvania Avenue
-- Northwest"). A Japanese block number comes as the street; a number
-- says little alone, so then its ward or town must be in `q` too.
local function at_address(p, q, words)
    local number, street = str(p.housenumber), str(p.street)
    if not number or not street or not words[nominatim.fold(number)] then return false end
    street = nominatim.fold(street)
    if words[street] then
        for _, k in ipairs({ "locality", "district", "city" }) do
            if str(p[k]) and q:find(nominatim.fold(p[k]), 1, true) then return true end
        end
        return false
    end
    local kept = {}
    for w in q:gmatch("[^%s,]+") do
        if not w:find("%d") then kept[#kept + 1] = w end
    end
    local rest = table.concat(kept, " ")
    return q:find(street, 1, true) ~= nil or (rest ~= "" and street:find(rest, 1, true) ~= nil)
end

--- Photon's hits whose name contains `query`, or that are at an
--- address in it, as candidates, with the `box` and `kind` ("natural",
--- "country", "state") the world search zooms by.
function M.parse_photon(payload, query)
    local out = {}
    if type(payload) ~= "table" or type(payload.features) ~= "table" then return out end
    local q = nominatim.fold(query)
    local words = {}
    for w in q:gmatch("%w+") do
        words[w] = true
    end
    for _, f in ipairs(payload.features) do
        local p = type(f) == "table" and f.properties
        local xy = type(f) == "table" and type(f.geometry) == "table" and f.geometry.coordinates
        if type(p) == "table" and type(xy) == "table" and tonumber(xy[1]) and tonumber(xy[2]) then
            local named = str(p.name) and nominatim.fold(p.name):find(q, 1, true)
            local address = not named and at_address(p, q, words)
            if named or address then
                local parts = {}
                local function add(v)
                    if v and v ~= parts[#parts] then parts[#parts + 1] = v end
                end
                add(str(p.name))
                local said = str(p.name) and nominatim.fold(p.name) or ""
                if address and words[nominatim.fold(p.street)] then
                    add((str(p.locality) or "") .. p.street .. "-" .. p.housenumber)
                elseif
                    address
                    and not (
                        said:find(nominatim.fold(p.street), 1, true)
                        and said:find(nominatim.fold(p.housenumber), 1, true)
                    )
                then
                    add(p.housenumber)
                    add(p.street)
                end
                for _, k in ipairs({ "city", "state", "country" }) do
                    add(str(p[k]))
                end
                out[#out + 1] = {
                    name = table.concat(parts, ", "),
                    lon = tonumber(xy[1]),
                    lat = tonumber(xy[2]),
                    fit = named and (nominatim.fold(p.name) == q and 2 or 1) or 1,
                    box = box(p.extent),
                    osm = nominatim.osm(p.osm_type, p.osm_id),
                    kind = p.osm_key == "natural" and "natural"
                        or (p.type == "country" or p.type == "state") and p.type
                        or nil,
                }
                local c = out[#out]
                c.type, c.color = nominatim.place_type(p.osm_key, p.osm_value, p.type)
            end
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

local function inside(h, w, s, e, n) return h.lon >= w and h.lon <= e and h.lat >= s and h.lat <= n end

--- `found` reordered toward `view`: first any hit outside its box
--- FAMOUS more important than every hit inside named as well or worse;
--- then, among the hits that fit the query alike, those inside nearest
--- first (by doubling distance), each fit keeping the places in the
--- list it had and the rest their order. Unchanged when the view shows
--- the world.
function M.near_first(found, view)
    local w, s, e, n = nominatim.viewbox(view)
    if not w then return found end
    local best = {} -- fit -> the most important hit inside named so well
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
        for _, i in ipairs(at) do
            group[#group + 1] = { h = rest[i], i = i }
        end
        table.sort(group, function(a, b)
            local da, db = near[a.h], near[b.h]
            if (da ~= nil) ~= (db ~= nil) then return da ~= nil end
            if da and da ~= db then return da < db end
            return a.i < b.i
        end)
        for k, i in ipairs(at) do
            out[skip + i] = group[k].h
        end
    end
    return out
end

local function finish(found, view)
    local out = M.near_first(found, view)
    for _, c in ipairs(out) do
        c.fit, c.importance, c.osm = nil, nil, nil
    end
    return out
end

--- Start a search for `query`, ranked toward `view` (a camera table,
--- optional), named in the map's language. The job's `try_take()`
--- returns the candidates once all the answers it needs are in, or nil and
--- an error; after that, nil.
function M.start(query, view)
    query = M.normalize(query)
    local language = M.language()
    local job = ttymap.http.fetch(nominatim.url(query, view, language))
    local gsi = M.japanese_address(query) and ttymap.http.fetch(M.gsi_url(query))
    local found, photon, photon_hits, gsi_hits, done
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
                if not fits then photon = ttymap.http.fetch(M.photon_url(query, language)) end
            end
            if photon and not photon_hits then
                local body, err = photon:try_take()
                if not body and not err then return nil end
                photon_hits = body and M.parse_photon(ttymap.json.parse(body), query) or {}
            end
            if gsi and not gsi_hits then
                local body, err = gsi:try_take()
                if not body and not err then return nil end
                gsi_hits = body and M.parse_gsi(ttymap.json.parse(body)) or {}
            end
            local out, seen = {}, {}
            for _, hits in ipairs({ photon_hits or {}, gsi_hits or {}, found }) do
                for _, c in ipairs(hits) do
                    if not (c.osm and seen[c.osm]) then
                        if c.osm then seen[c.osm] = true end
                        out[#out + 1] = c
                    end
                end
            end
            done = true
            return finish(out, view)
        end,
    }
end

return M
