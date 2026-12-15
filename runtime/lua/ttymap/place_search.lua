-- ttymap.place_search — a place name to candidates `{ name, lon, lat }`,
-- for `plugin.search` and `ttymap.ctl`'s `goto`.
--
-- Nominatim answers first. Only when none of its hits has a name, in any
-- language, containing the query is Photon (https://photon.komoot.io,
-- free, fair use) asked too, and its hits so named go first: from the
-- world view Nominatim gives 新宿駅 as Hefei, while Photon alone would
-- give the Eiffel Tower in Virginia (#567, #623).
--
--   local job = require("ttymap.place_search").start(query, ttymap.map:camera())
--   local found, err = job:try_take()  -- nil, nil while it is still fetching

local nominatim = require("ttymap.nominatim")

local M = {}

local PHOTON_URL = "https://photon.komoot.io/api/"
local LIMIT = 10

function M.photon_url(query)
    return string.format("%s?q=%s&limit=%d", PHOTON_URL, ttymap.http:url_encode(query), LIMIT)
end

--- Photon's hits whose name contains `query`, as candidates.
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
            out[#out + 1] = { name = table.concat(parts, ", "), lon = tonumber(xy[1]), lat = tonumber(xy[2]) }
        end
    end
    return out
end

--- Start a search for `query`, ranked toward `view` (a camera table,
--- optional). The job's `try_take()` returns the candidates once both
--- answers it needs are in, or nil and an error; after that, nil.
function M.start(query, view)
    local job = ttymap.http:fetch(nominatim.url(query, view))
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
                local payload = ttymap.json:parse(body)
                if not payload then return nil, "Nominatim response unparseable" end
                local fits
                found, fits = nominatim.parse(payload, query)
                if fits then return deliver(found) end
                photon = ttymap.http:fetch(M.photon_url(query))
            end
            local body, err = photon:try_take()
            if err then return deliver(found) end
            if not body then return nil end
            local out = M.parse_photon(ttymap.json:parse(body), query)
            for _, c in ipairs(found) do out[#out + 1] = c end
            return deliver(out)
        end,
    }
end

return M
