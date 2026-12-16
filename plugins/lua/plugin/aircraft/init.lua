-- aircraft (Lua port) — live ADS-B markers + side panel.
--
-- Top-level orchestrator: state, lifecycle (open/close/toggle),
-- per-frame `on_tick` driving fetch + paint, palette command, options. The
-- OpenSky REST client lives in `aircraft.opensky`; the formatting +
-- marker helpers live in `aircraft.display`.

local opensky = require("plugin.aircraft.opensky")
local display = require("plugin.aircraft.display")
local window  = require("ttymap.window")
local options = require("ttymap.options")
local ICAO, LON, LAT = opensky.ICAO, opensky.LON, opensky.LAT

local state = {
    aircraft       = {},  -- OpenSky state vectors (see aircraft.opensky)
    selected       = 1,   -- 1-based index
    job            = nil, -- pending fetch
    last_fetch_sec = 0,   -- wall-clock second of last fetch start
    initial_done   = false, -- whether the first fetch after open landed
    failing        = false, -- last fetch failed (warn once per streak)
    selected_icao  = nil, -- icao24 of the selected plane (pins selection
                          -- across refreshes; index alone points elsewhere)
    cur_col        = nil, -- last cursor cell (for hover-select movement gate)
    cur_row        = nil,
}
local w = nil       -- window handle while open; nil while closed
local tick_handle = nil  -- on_tick subscription while open; nil while closed
local markers = nil -- kept marker set while open; nil while closed
local mark_items = {} -- reused by every refresh: thousands of tables
local alt_opts = { alt = 0 }

-- Empty-state placeholder. Used by the bridge while `count()`
-- below is 0 (= no fetch result yet).
local function build_lines()
    return {
        { { text = "Loading...",          style = "muted" } },
        { { text = "(fetching OpenSky…)", style = "muted" } },
    }
end

-- Only the rows the window shows: the list can hold thousands.
local function build_items(_, first, n)
    local items = {}
    for i = first, first + n - 1 do
        items[#items + 1] = { display.fmt(state.aircraft[i]) }
    end
    return items
end

-- Centre the map on the currently selected aircraft. Called whenever
-- the selection changes (keyboard nav or hover) so the view follows
-- the list, wiki-plugin style.
local function fly_to_selected()
    local a = state.aircraft[state.selected]
    if a then
        state.selected_icao = a[ICAO]
        ttymap.map.fly{ lon = a[LON], lat = a[LAT] }
    end
end

local function marker_opts(a)
    alt_opts.alt = display.marker_alt(a)
    return alt_opts
end

-- Every plane's marker, kept by the host and drawn in every frame
-- until the next refresh replaces them. `color` is left to its
-- default (accent) and `alt` unset at 0, so the host reads less.
local function show_markers()
    local items, n = mark_items, #state.aircraft
    for i = 1, n do
        local a = state.aircraft[i]
        local item = items[i]
        if not item then
            item = {}
            items[i] = item
        end
        local alt = display.marker_alt(a)
        item.lon, item.lat, item.glyph = a[LON], a[LAT], display.marker_for(a)
        item.alt = alt ~= 0 and alt or nil
    end
    for i = n + 1, #items do items[i] = nil end
    if markers then
        markers:set(items)
    else
        markers = ttymap.map.add_marks(items)
    end
end

-- Per-frame work: drain the in-flight fetch, schedule the next one,
-- and paint the selected plane over its kept marker. Subscribed only
-- while the panel is open — when the panel closes the on_tick handle
-- is `:remove()`d so this callback is gone from the bus iteration
-- entirely (no per-frame fetch / paint cost when aircraft is hidden).
local function on_tick(frame)
    -- Advance the OpenSky OAuth token (no-op when unconfigured).
    opensky.poll_auth()
    -- Drain any in-flight fetch.
    if state.job then
        local payload, err = state.job:try_take()
        if err then
            state.job = nil
            if not state.failing then
                state.failing = true
                ttymap.notify("aircraft: OpenSky fetch failed (" .. err
                              .. "), retrying", { level = "warn" })
            end
        elseif payload then
            state.failing = false
            local cam = frame:camera()
            state.aircraft = opensky.limit_to_center(
                opensky.parse(payload), cam.lon, cam.lat
            )
            show_markers()
            -- Re-pin the selection to the same physical plane (by
            -- icao) in the refreshed list, so the highlight doesn't
            -- jump to whatever now sits at the old index.
            if state.selected_icao then
                for i, a in ipairs(state.aircraft) do
                    if a[ICAO] == state.selected_icao then
                        state.selected = i
                        break
                    end
                end
            end
            if state.selected > #state.aircraft then
                state.selected = math.max(1, #state.aircraft)
            end
            -- One info popup on the first successful fetch after
            -- opening the panel; subsequent refreshes stay quiet so
            -- the corner doesn't get spammed every interval.
            if not state.initial_done then
                state.initial_done = true
                ttymap.notify(string.format(
                    "aircraft: %d in view", #state.aircraft
                ))
            end
            state.job = nil
        end
    end
    -- Schedule the next fetch when the interval has elapsed.
    local now = os.time()
    if not state.job and (now - state.last_fetch_sec) >= opensky.interval_secs() then
        state.last_fetch_sec = now
        local cam = frame:camera()
        state.job = opensky.fetch_states(cam.lon, cam.lat)
    end
    -- Hover-select: when the mouse moves onto (within ~2 cells of) a
    -- marker, select that aircraft. Gated on cursor *movement* so
    -- keyboard selection (C-n/C-p) still works while the mouse is
    -- parked; leaves the selection untouched when the cursor is over
    -- empty space. Markers are matched where they are drawn, so in 3D
    -- a plane at altitude is found up in the sky.
    local ccol, crow = frame:cursor_cell()
    if ccol and (ccol ~= state.cur_col or crow ~= state.cur_row) then
        state.cur_col, state.cur_row = ccol, crow
        local best, best_d = nil, 3   -- chebyshev distance < 3 ⇒ within 2 cells
        for i, a in ipairs(state.aircraft) do
            local acol, arow = frame:project(a[LON], a[LAT], marker_opts(a))
            if acol then
                local d = math.max(math.abs(acol - ccol), math.abs(arow - crow))
                if d < best_d then best, best_d = i, d end
            end
        end
        -- Hover only *highlights* (and pins the selection across
        -- refreshes); it deliberately does NOT move the map —
        -- flying on every mouse twitch is disorienting. Keyboard
        -- nav / Enter still centre the view.
        if best and best ~= state.selected then
            state.selected = best
            state.selected_icao = state.aircraft[best][ICAO]
        end
    end
    local a = state.aircraft[state.selected]
    if a then
        frame:point(a[LON], a[LAT], display.marker_for(a), "accent_alt", marker_opts(a))
    end
end

local function close()
    if w then
        w:close()
        w = nil
        if tick_handle then
            tick_handle:remove()
            tick_handle = nil
        end
        if markers then
            markers:remove()
            markers = nil
        end
        -- Reset the first-fetch flag so the next open re-shows the
        -- "N in view" popup. Without this, reopening would silently
        -- reuse stale state.
        state.initial_done = false
    end
end

local function open()
    if w then return end
    tick_handle = ttymap.on_tick(on_tick)
    show_markers()
    w = ttymap.window.open({
        name = "aircraft",
        place = "right",
        keys = {
            { key = "C-n/C-p", label = "select" },
            { key = "Enter",   label = "jump" },
            { key = "q / Esc", label = "close" },
        },
        render   = build_lines,
        count    = function() return #state.aircraft end,
        items    = build_items,
        selected = function() return state.selected end,
        handle_key = function(key)
            local n = #state.aircraft
            if window.up_pressed(key) then
                state.selected = window.cycle(state.selected, n, -1)
                fly_to_selected()
                return nil
            end
            if window.down_pressed(key) then
                state.selected = window.cycle(state.selected, n, 1)
                fly_to_selected()
                return nil
            end
            if key.code == "Enter" then
                fly_to_selected()
                return nil
            end
            if window.is_close_key(key) then
                close()
                return nil
            end
            -- Anything else (j/k, hjkl, +/-, …) passes through to
            -- the base layer so map pan / zoom keep working while
            -- the section is focused.
            return { ignore = true }
        end,
    })
end

local function toggle()
    if not w then
        open()
    elseif not w:show() then
        close()
    end
end

-- docs/plugins.md lists them. OpenSky's anonymous access is capped at
-- 400 credits a day, an API client's at 4000.
local DEFAULTS = {
    client_id     = false,
    client_secret = false,
    max_count     = false,
    interval_secs = false,
    bbox_half_deg = 5,
}

local M = {}

function M.setup(opts)
    opensky.configure(options.merge(DEFAULTS, opts))
    ttymap.register_palette_command({
        label  = "Toggle aircraft",
        invoke = toggle,
    })
end

return M
