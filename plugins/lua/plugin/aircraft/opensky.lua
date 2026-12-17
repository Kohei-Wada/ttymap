-- aircraft.opensky — OpenSky Network REST API client.
--
-- Source: https://opensky-network.org/api/states/all
-- Anonymous credit cost: 1 per call when a bbox is supplied (this
-- module always supplies one — the user's view ± `BBOX_HALF_DEG`),
-- 4 without. Refresh cadence (`INTERVAL_SEC`) matches the original
-- Rust plugin so OpenSky's per-IP daily budget lasts.
--
-- A plane is its state vector as decoded, not copied into a table of
-- its own: a refresh brings thousands. Index it with the constants
-- below (Lua arrays are 1-indexed; OpenSky's docs are 0-indexed).

-- The plugin's options; see `setup` in aircraft/init.lua.
local cfg = {}

local M = {
    ICAO      = 1,   -- icao24 hex id (stable key)
    CALLSIGN  = 2,   -- space-padded
    TIME_POS  = 4,   -- unix time of the position
    LON       = 6,
    LAT       = 7,
    ALT       = 8,   -- baro_altitude (m)
    ON_GROUND = 9,
    VELOCITY  = 10,  -- ground speed (m/s)
    HEADING   = 11,  -- true_track (deg)
    VRATE     = 12,  -- vertical_rate (m/s, +up)
    GEO_ALT   = 14,  -- geo_altitude (m)
}
local ICAO, LON, LAT = M.ICAO, M.LON, M.LAT

function M.configure(options) cfg = options end

local BASE_URL       = "https://opensky-network.org/api/states/all"
local TOKEN_URL      =
    "https://auth.opensky-network.org/auth/realms/opensky-network/protocol/openid-connect/token"
local BBOX_HALF_DEG  = 5.0   -- half-side of the bbox sent per fetch

-- OAuth2 client-credentials state. Anonymous
-- when credentials are unset; otherwise we hold a Bearer token and
-- refresh it ~1 min before its `expires_in` (≈30 min) lapses.
local auth = {
    token      = nil,
    expires_at = 0,    -- os.time() past which `token` is treated as stale
    job        = nil,  -- in-flight token POST
    notified   = false,-- one-shot "authenticated" toast (per program run)
}

-- Refresh cadence. OpenSky's state resolution is 5 s authenticated /
-- 10 s anonymous, so polling faster just re-fetches identical data.
-- Authenticated → 5 s, anonymous → 12 s; the `interval_secs` option
-- overrides. (At ~2 credits/call, 5 s burns ~24/min, so the 4000/day
-- authed budget lasts ~2.5 h of continuous viewing.)
function M.interval_secs()
    if cfg.interval_secs then return cfg.interval_secs end
    if auth.token then return 5 end
    return 12
end

local function clamp(v, lo, hi)
    if v < lo then return lo end
    if v > hi then return hi end
    return v
end

-- bbox URL around (lon, lat). Latitude clamps to [-90, 90],
-- longitude to [-180, 180]; OpenSky doesn't accept antimeridian-
-- wrapping bboxes so this just stops at the edge.
function M.url(lon, lat)
    local half = cfg.bbox_half_deg or BBOX_HALF_DEG
    local lamin = clamp(lat - half, -90.0, 90.0)
    local lamax = clamp(lat + half, -90.0, 90.0)
    local lomin = clamp(lon - half, -180.0, 180.0)
    local lomax = clamp(lon + half, -180.0, 180.0)
    return string.format(
        "%s?lamin=%f&lomin=%f&lamax=%f&lomax=%f",
        BASE_URL, lamin, lomin, lamax, lomax
    )
end

-- True when OAuth2 credentials are configured.
local function configured()
    return cfg.client_id and cfg.client_secret and true or false
end

-- Advance the token state machine. Call once per tick. No-op when
-- unconfigured (anonymous). Drains an in-flight token POST, then kicks
-- a refresh when the current token is missing/stale and none is in
-- flight. On failure it backs off ~60s so bad credentials don't hammer
-- the token endpoint every frame.
function M.poll_auth()
    if not configured() then return end

    if auth.job then
        local body, err = auth.job:try_take()
        if body or err then
            auth.job = nil
            local payload = body and ttymap.json.parse(body)
            if payload and payload.access_token then
                auth.token = payload.access_token
                local ttl = tonumber(payload.expires_in) or 1800
                auth.expires_at = os.time() + ttl - 60
                -- Tell the user which source is live, once per run.
                if not auth.notified then
                    auth.notified = true
                    ttymap.notify("aircraft: reading via OpenSky API (authenticated)")
                end
            else
                auth.token = nil
                auth.expires_at = os.time() + 60
                ttymap.notify(
                    "aircraft: OpenSky token fetch failed ("
                        .. (err or "check credentials") .. ")",
                    { level = "warn" }
                )
            end
        end
    end

    if not auth.job and os.time() >= auth.expires_at then
        auth.job = ttymap.http.fetch(TOKEN_URL, {
            method = "POST",
            form   = {
                grant_type    = "client_credentials",
                client_id     = cfg.client_id,
                client_secret = cfg.client_secret,
            },
        })
    end
end

-- Fetch state vectors around (lon, lat), decoded off the frame. Adds
-- the Bearer header once a token is in hand; falls back to an
-- anonymous GET while unconfigured or before the first token lands.
function M.fetch_states(lon, lat)
    local opts = { json = true }
    if configured() and auth.token then
        opts.headers = { Authorization = "Bearer " .. auth.token }
    end
    return ttymap.http.fetch(M.url(lon, lat), opts)
end

-- Build the display list: cap to the nearest `max_count`
-- aircraft to the map centre `(lon, lat)` (equirectangular ranking,
-- longitude scaled by cos(lat)), then sort by icao24 so the row order
-- is *stable* across refreshes — the same plane keeps its row instead
-- of the whole table reshuffling every fetch.
function M.limit_to_center(list, lon, lat)
    local max = cfg.max_count
    if max and #list > max then
        local cos_lat = math.cos(math.rad(lat))
        local function d2(a)
            local dlon = a[LON] - lon
            if dlon > 180 then dlon = dlon - 360 elseif dlon < -180 then dlon = dlon + 360 end
            dlon = dlon * cos_lat
            local dlat = a[LAT] - lat
            return dlon * dlon + dlat * dlat
        end
        table.sort(list, function(a, b) return d2(a) < d2(b) end)
        local nearest = {}
        for i = 1, max do nearest[i] = list[i] end
        list = nearest
    end
    -- Sorting the ids with the built-in comparison and putting the rows
    -- back by id is several times faster than a Lua comparator.
    local ids, by_id = {}, {}
    for i = 1, #list do
        local a = list[i]
        local id = a[ICAO] or ""
        if by_id[id] then
            table.sort(list, function(x, y) return (x[ICAO] or "") < (y[ICAO] or "") end)
            return list
        end
        ids[i], by_id[id] = id, a
    end
    table.sort(ids)
    for i = 1, #ids do list[i] = by_id[ids[i]] end
    return list
end

-- The rows with a position (fresh tracks have none before their first
-- position lock), compacted in place.
function M.parse(payload)
    local states = payload and payload.states
    if not states then return {} end
    local n, i = 0, 1
    while states[i] ~= nil do
        local s = states[i]
        if type(s[LON]) == "number" and type(s[LAT]) == "number" then
            n = n + 1
            states[n] = s
        end
        i = i + 1
    end
    for k = n + 1, i - 1 do states[k] = nil end
    return states
end

return M
