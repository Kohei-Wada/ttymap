-- search — the world search: Nominatim forward geocoding as a palette
-- provider, opened on `s` or the "Search the world" palette command.
-- `/` (`plugin.find`) searches only the names on screen. Keeps the id
-- `search`, so a key a user bound to it still opens this search.
--
-- Two halves:
--   * `ttymap.api.frame.on_tick` runs per-frame and drains the
--     in-flight HTTP job (the palette spec carries no `poll` field;
--     async drain belongs in the plugin's tick callback).
--   * `open()` calls `ttymap.api.palette.open(spec)` which pushes a
--     `PaletteComponent` onto the compositor. The palette closes
--     itself on Enter / Esc — `execute` + `cancel` both return to
--     the host's `apply_action`, which calls `win.close()`. No
--     plugin-side handle bookkeeping needed.
--
-- The search itself (Nominatim, and Photon when Nominatim names nothing
-- like the query) lives in `ttymap.place_search`.

local place_search = require("ttymap.place_search")
local anim = require("ttymap.animation")
local geo = require("ttymap.geo")

local DIRS = { "N", "NE", "E", "SE", "S", "SW", "W", "NW" }

local function merc(lat)
    return math.log(math.tan(math.pi / 4 + math.rad(math.max(-85, math.min(85, lat))) / 2))
end

-- Ground distance and direction on the map from `from` to `c`, as `/`
-- shows them.
local function hint(from, c)
    local d = geo.haversine_m(from.lat, from.lon, c.lat, c.lon)
    local dx = math.rad((c.lon - from.lon + 180) % 360 - 180)
    local dir = DIRS[math.floor((math.deg(math.atan(dx, merc(c.lat) - merc(from.lat))) + 22.5) % 360 / 45) + 1]
    if d < 1000 then return string.format("%d m %s", math.floor(d / 10 + 0.5) * 10, dir) end
    if d < 100000 then return string.format("%.1f km %s", d / 1000, dir) end
    return string.format("%d km %s", math.floor(d / 1000 + 0.5), dir)
end

local state = {
    job = nil,
    pending = false,
    last_query = "",
    candidates = {},  -- list of { name, lon, lat }
}
local tick_handle = nil  -- on_tick subscription while a fetch is in flight

local function drain(_map)
    if not state.job then return end
    local found, err = state.job:try_take()
    if found or err then
        if err then
            -- No `No results for "X"` after it: there may well be
            -- results, we just couldn't fetch or read them.
            ttymap.notify("search: " .. err, { level = "warn" })
            state.pending = false
            state.job = nil
        else
            state.candidates = found
            if #state.candidates == 0 and state.last_query ~= "" then
                ttymap.notify(string.format(
                    "No results for \"%s\"", state.last_query
                ))
            end
            state.pending = false
            state.job = nil
        end
        if tick_handle then
            tick_handle:remove()
            tick_handle = nil
        end
    end
end

-- Subscribe a tick drain only while a fetch is in flight; remove
-- once the job lands. The in-flight job outlives a palette
-- re-open: if the user dismisses + reopens mid-fetch, the
-- module-scoped `state.job` carries through and the still-live
-- `tick_handle` keeps draining.
local function ensure_tick()
    if not tick_handle then
        tick_handle = ttymap.api.frame.on_tick(drain)
    end
end

-- Street level: where a place with no extent lands, and the closest a
-- small one zooms.
local STREET_ZOOM = 16

local function merc_y(lat)
    local r = math.rad(math.max(-85.05, math.min(85.05, lat)))
    return (1 - math.log(math.tan(r) + 1 / math.cos(r)) / math.pi) / 2
end

-- The zoom at which `box` fills `share` of a map `cols` x `rows` cells
-- wide: a cell is 2 x 4 dots, the world 256 * 2^zoom dots wide.
local function fit_zoom(box, cols, rows, share)
    local w = (box[3] - box[1]) % 360 / 360
    local h = math.abs(merc_y(box[2]) - merc_y(box[4]))
    local z = math.huge
    if w > 0 then z = math.min(z, math.log(share * 2 * cols / (256 * w), 2)) end
    if h > 0 then z = math.min(z, math.log(share * 4 * rows / (256 * h), 2)) end
    return z
end

-- The closest a country or state zooms out: its box takes in far islands.
local MIN_ZOOM = { country = 4, state = 6 }
-- The closest a natural feature zooms in: a peak is a point, and at
-- street level, or even 12, 富士山 fills the screen with bare rock.
local MAX_ZOOM = { natural = 10 }

-- Whether `c` is in the view of `cam` on a map `cols` x `rows` cells,
-- or within half a screen of its edges.
local function beside(c, cam, cols, rows)
    local dots = 256 * 2 ^ cam.zoom
    local dx = ((c.lon - cam.lon + 180) % 360 - 180) / 360 * dots / 2
    local dy = (merc_y(c.lat) - merc_y(cam.lat)) * dots / 4
    return math.abs(dx) <= cols and math.abs(dy) <= rows
end

-- The zoom to arrive at `c` with from the camera `cam`: close enough to
-- see the place whole. A closer view stays only when the place is
-- beside it and would fit; elsewhere, the old zoom says nothing about it.
local function arrival_zoom(c, cam, cols, rows)
    local zoom = beside(c, cam, cols, rows) and cam.zoom or 0
    local most = MAX_ZOOM[c.kind] or STREET_ZOOM
    if not c.box then return math.max(zoom, most) end
    local least = MIN_ZOOM[c.kind] or 0
    local fit = math.max(math.min(fit_zoom(c.box, cols, rows, 0.8), most), least)
    if zoom > math.max(fit_zoom(c.box, cols, rows, 1), least) then return fit end
    return math.max(zoom, fit)
end

-- Fly to `c` on the next frame, which knows the map's size.
local function arrive(c)
    local handle
    handle = ttymap.api.frame.on_tick(function(map)
        handle:remove()
        local zoom = arrival_zoom(c, ttymap.map:camera(), map:area_width(), map:area_height())
        anim.fly_to{ lon = c.lon, lat = c.lat, zoom = zoom }
    end)
end

local function open()
    ttymap.api.palette.open({
        prompt = "world: ",
        -- Enter triggers the fetch; typing buffers silently. Keeps
        -- the upstream API quiet and gives the user a clear "submit"
        -- moment — no surprise requests while they're still typing.
        submit_mode = "on_enter",

        filter = function(query)
            local trimmed = query:match("^%s*(.-)%s*$") or ""
            if trimmed == "" then
                state.candidates = {}
                state.pending = false
                state.last_query = ""
                return
            end
            if trimmed == state.last_query
                and (state.pending or #state.candidates > 0) then
                return
            end
            state.last_query = trimmed
            state.candidates = {}
            state.job = place_search.start(trimmed, ttymap.map:camera())
            state.pending = true
            ensure_tick()
        end,

        items = function()
            local out, from = {}, ttymap.map:camera()
            for _, c in ipairs(state.candidates) do
                table.insert(out, { label = c.name, hint = hint(from, c) })
            end
            return out
        end,

        execute = function(idx)
            local c = state.candidates[idx]
            if c then arrive(c) end
        end,

        is_loading = function() return state.pending end,
    })
end

ttymap.register_palette_command({ id = "search", label = "Search the world", key = "s", invoke = open })
