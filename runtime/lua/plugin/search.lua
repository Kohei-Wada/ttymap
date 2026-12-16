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
-- The Nominatim REST client (URL builder + result parser) lives in
-- `ttymap.nominatim`.

local nominatim = require("ttymap.nominatim")
local anim = require("ttymap.animation")

local state = {
    job = nil,
    pending = false,
    last_query = "",
    candidates = {},  -- list of { name, lon, lat }
}
local tick_handle = nil  -- on_tick subscription while a fetch is in flight

local function drain(_map)
    if not state.job then return end
    local body, err = state.job:try_take()
    if body or err then
        local payload = body and ttymap.json:parse(body)
        if err then
            ttymap.notify("search: Nominatim fetch failed (" .. err .. ")",
                          { level = "warn" })
            state.pending = false
            state.job = nil
        elseif not payload then
            -- Short-circuit so we don't follow up with a
            -- misleading `No results for "X"` info popup —
            -- there may well be results, we just couldn't read
            -- the response.
            ttymap.notify("search: Nominatim response unparseable",
                          { level = "warn" })
            state.pending = false
            state.job = nil
        else
            state.candidates = nominatim.parse(payload, state.last_query)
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

-- The zoom to arrive at `c` with, from `zoom`: close enough to see the
-- place whole, and no farther out than now unless it would not fit.
local function arrival_zoom(c, zoom, cols, rows)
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
        local zoom = arrival_zoom(c, ttymap.map:camera().zoom, map:area_width(), map:area_height())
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
            state.job = ttymap.http:fetch(nominatim.url(trimmed, ttymap.map:camera()))
            state.pending = true
            ensure_tick()
        end,

        items = function()
            local out = {}
            for _, c in ipairs(state.candidates) do
                table.insert(out, { label = c.name, hint = "" })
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
