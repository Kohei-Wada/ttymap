-- satellite.satellites — multi-sat tracker.
--
-- Each `make(specs)` call wires up one tracker:
--   * subscribes a `ttymap.on_tick` callback that drives TLE
--     fetch + SGP4 propagation + map paint while the panel is open
--     (gated on the captured `w` card handle, same convention as
--     aircraft / wiki),
--   * returns an `open` / `close` / `toggle` trio the caller wires to a
--     palette command or keybind. The card owns per-sat visibility
--     keystrokes (`i` for ISS, `H` for Hubble, …) and C-n / C-p / Enter
--     focus navigation.
--
-- Two entry shapes (unchanged from the previous shape):
--
--   * **single** — one NORAD ID, one marker + label, one row showing
--     position + altitude. Use for ISS, Hubble, etc.
--   * **group** — a CelesTrak group endpoint (`stations`, `starlink`,
--     `science`, …). Returns N TLEs in one fetch; render as N markers
--     without labels (would clutter for thousands of sats) and a row
--     showing the live count. Uses `ttymap.sgp4.propagate_batch` so
--     N propagations cross the Lua/Rust boundary in one call.
--
-- One palette entry, one card, regardless of how many entries the
-- consumer configures. Visibility flags survive a panel toggle —
-- `make` runs once at plugin registration, so per-sat `visible` state
-- persists across open/close cycles. Toggling the panel does NOT
-- re-trigger TLE fetches; the disk-cached `fetch_cached` reuses the
-- prior body for an hour anyway, so this is a non-issue.

local window = require "ttymap.window"
local models = require "plugin.satellite.models"
local M = {}

local PAUSE_S = 1
-- CelesTrak updates GP data every 2 hours and asks that it be
-- downloaded once per update.
local TTL_S = 7200

local function single_url(norad_id)
    return string.format(
        "https://celestrak.org/NORAD/elements/gp.php?CATNR=%d&FORMAT=tle",
        norad_id)
end

local function group_url(group)
    return string.format(
        "https://celestrak.org/NORAD/elements/gp.php?GROUP=%s&FORMAT=tle",
        group)
end

local function format_position(pos)
    if not pos then return "(awaiting…)" end
    return string.format("%.1f°N, %.1f°E  %dkm",
        pos.lat, pos.lon,
        math.floor(pos.alt / 1000 + 0.5))
end

-- Degrees clockwise from north from `a` to `b`, and nose up as the
-- height changes along the way.
local function course(a, b)
    local p1, p2 = math.rad(a.lat), math.rad(b.lat)
    local dl = math.rad(b.lon - a.lon)
    local y = math.sin(dl) * math.cos(p2)
    local x = math.cos(p1) * math.sin(p2) - math.sin(p1) * math.cos(p2) * math.cos(dl)
    local ground = math.sqrt((p2 - p1) ^ 2 + (dl * math.cos(p1)) ^ 2) * 6378137
    return math.deg(math.atan(y, x)) % 360, math.deg(math.atan(b.alt - a.alt, math.max(ground, 1)))
end

--- First lon/lat that actually represents a position for `sat`, or
--- nil if there's nothing to jump to yet (no propagation, group
--- still fetching, all-`false` batch result, …).
local function focus_point(sat)
    if not sat or not sat.visible then return nil end
    if sat.kind == "single" then
        if sat.positions then
            return sat.positions.lon, sat.positions.lat
        end
    else
        if sat.positions then
            for _, p in ipairs(sat.positions) do
                if p then return p.lon, p.lat end
            end
        end
    end
    return nil
end

--- Build a multi-satellite tracker plugin module.
---
--- @param specs table[] each entry has either:
---   norad_id   integer: single sat by NORAD catalog ID, or
---   group      string : CelesTrak group name (e.g. "starlink")
---   display    string : panel name + map label (e.g. "ISS", "Starlink")
---   color      string?: marker palette key (default "accent")
---   key        string?: single-char keybind to toggle visibility
---                       while the panel is focused. Optional; sats
---                       without a key stay always-visible.
---
--- @return table { open, close, toggle, target } — caller wires `toggle`
---   (or `open` / `close` individually) to a palette command /
---   keybind. The factory itself subscribes the per-frame callback
---   via `ttymap.on_tick`.
function M.make(specs)
    -- Per-entry runtime state. Lives for the program lifetime;
    -- visibility flags persist across panel toggles. TLE fetches are
    -- one-shot per sat (re-fetched only if `tles` is cleared, which
    -- nothing currently does — `fetch_cached` handles staleness).
    local sats = {}
    for _, spec in ipairs(specs) do
        table.insert(sats, {
            display = spec.display,
            kind = spec.group and "group" or "single",
            norad_id = spec.norad_id,
            group = spec.group,
            color = spec.color or "accent",
            key = spec.key,
            visible = true,    -- on by default; in-panel key toggles
            tles = nil,        -- single → single handle, group → array
            positions = nil,   -- single → one {lon,lat,...}, group → array
            fetch_job = nil,
        })
    end

    -- Map char → index for handle_key dispatch + window-local
    -- footer hint list (visible only while the panel is focused).
    local key_to_idx = {}
    local hints = {}
    for i, sat in ipairs(sats) do
        if sat.key then
            key_to_idx[sat.key] = i
            table.insert(hints, { sat.key, "toggle " .. sat.display })
        end
    end
    table.insert(hints, { "C-n/C-p", "focus" })
    table.insert(hints, { "Enter", "re-centre" })
    table.insert(hints, { "Esc/q", "close" })

    local selected = 1
    local initial_jump_done = false

    -- Helpers shared by render / paint / loop. Inlined as locals so
    -- they capture the same `sats` upvalue.

    local function waiting(sat)
        if sat.unknown then return "(no data)" end
        if sat.retry_at and not sat.fetch_job then return "(failed, retrying)" end
        return "(awaiting…)"
    end

    local function single_body(sat)
        if not sat.positions then return waiting(sat) end
        return format_position(sat.positions)
    end

    local function group_body(sat)
        if not sat.tles then return waiting(sat) end
        if not sat.positions then return "(propagating…)" end
        local count = 0
        for _, p in ipairs(sat.positions) do
            if p then count = count + 1 end
        end
        return string.format("%d sats", count)
    end

    -- Move focus to the next visible sat in `direction` (+1 / -1).
    -- Wraps. Skips invisible entries; no-op when nothing's visible.
    -- On a successful move, jumps the map to that sat's position
    -- (if known yet) — auto-jump is the whole point of the binding.
    local function move_selection(direction)
        local n = #sats
        if n == 0 then return end
        local idx = selected
        for _ = 1, n do
            idx = idx + direction
            if idx < 1 then
                idx = n
            elseif idx > n then
                idx = 1
            end
            if sats[idx].visible then
                selected = idx
                local lon, lat = focus_point(sats[idx])
                if lon then ttymap.map.fly{ lon = lon, lat = lat } end
                return
            end
        end
        -- All invisible: leave `selected` as-is.
    end

    -- One sat = one 1-line item. The bridge highlights the selected
    -- row natively; this builder just describes the row in default
    -- styling.
    local function build_items()
        local items = {}
        for _, sat in ipairs(sats) do
            local marker = sat.visible and "●" or "○"
            local body
            if not sat.visible then
                body = "(off)"
            elseif sat.kind == "group" then
                body = group_body(sat)
            else
                body = single_body(sat)
            end
            local key_hint = sat.key and ("[" .. sat.key .. "] ") or "    "
            local row = string.format("%s %s%-8s %s",
                marker, key_hint, sat.display, body)
            table.insert(items, { row })
        end
        return items
    end

    local w = nil           -- window handle while open; nil while closed
    local tick_handle = nil -- on_tick subscription while open

    local marks = nil
    local mark_items = {}

    -- In 3D each single satellite is a model with its name beside it.
    local function show_models(view, right)
        local n = 0
        for i, sat in ipairs(sats) do
            local p = sat.visible and sat.kind == "single" and sat.positions
            local scale = p and sat.course and models.place(view, models.shape_of(sat.norad_id).span, p.lon, p.lat, p.alt)
            if scale then
                local color = (i == selected) and "accent_alt" or sat.color
                local shape = models.shape_of(sat.norad_id)
                p.heading, p.pitch = sat.course[1], sat.course[2]
                models.show(i, shape, p, scale, color)
                local off = shape.span * scale / 2
                n = n + 1
                local it = mark_items[n] or {}
                mark_items[n] = it
                it.lat = p.lat + math.deg(off * math.cos(right) / 6378137)
                it.lon = p.lon + math.deg(off * math.sin(right) / (6378137 * math.cos(math.rad(p.lat))))
                it.alt, it.sea, it.label, it.color = p.alt, true, " " .. sat.display, color
            end
        end
        for k = n + 1, #mark_items do mark_items[k] = nil end
        models.sweep()
        if marks then
            marks:set(mark_items)
        else
            marks = ttymap.map.add_marks(mark_items)
        end
    end

    local function clear_models()
        models.clear()
        if marks then
            marks:remove()
            marks = nil
        end
    end

    local function paint_markers(frame)
        local cam = frame:camera()
        local eye = cam.mode == "3d" and frame:eye()
        if eye then
            show_models(models.view(eye, frame:area_width()), math.rad(cam.heading + 90))
        else
            clear_models()
        end
        -- Spatial dedup for group entries: at low zoom Starlink-class
        -- constellations pack hundreds of sats into a few pixels and
        -- the map turns into solid colour. Bucket positions into a
        -- degree-grid that scales with zoom so only one sat per visible
        -- cell renders. 5° at zoom 0 (~world view) → 0.005° at zoom 10.
        -- Same icon (`◉`) as single sats — by the time dedup runs,
        -- count is low enough that a real marker reads fine.
        local cell_deg = 5 / (2 ^ frame:camera().zoom)

        for i, sat in ipairs(sats) do
            if not sat.visible then goto continue end
            local color = (i == selected) and "accent_alt" or sat.color
            if sat.kind == "group" then
                if sat.positions then
                    local seen = {}
                    for _, p in ipairs(sat.positions) do
                        if p then
                            local kx = math.floor(p.lon / cell_deg)
                            local ky = math.floor(p.lat / cell_deg)
                            local k = kx .. ":" .. ky
                            if not seen[k] then
                                seen[k] = true
                                frame:point(p.lon, p.lat, "◉", color)
                            end
                        end
                    end
                end
            elseif not eye then
                if sat.positions then
                    frame:point(sat.positions.lon, sat.positions.lat, "◉", color)
                    frame:label(sat.positions.lon, sat.positions.lat, " " .. sat.display, color)
                end
            end
            ::continue::
        end
    end

    local function url_of(sat)
        return sat.kind == "group" and group_url(sat.group) or single_url(sat.norad_id)
    end

    -- Every satellite is looked up in the disk cache at once; those
    -- missing are asked of CelesTrak one at a time, so it never sees
    -- a burst.
    local asking, next_at = false, 0

    local function ask_next()
        for _, sat in ipairs(sats) do
            if sat.visible and not sat.tles and not sat.fetch_job and not sat.cache_checked then
                sat.fetch_job = ttymap.http.fetch_cached(url_of(sat), TTL_S, { cache_only = true })
            end
        end
        if asking or os.time() < next_at then return end
        for _, sat in ipairs(sats) do
            if sat.visible and not sat.tles and not sat.fetch_job and sat.cache_checked
                and os.time() >= (sat.retry_at or 0) then
                sat.fetch_job = ttymap.http.fetch_cached(url_of(sat), TTL_S)
                asking = true
                return
            end
        end
    end

    local function step(_map)
        for _, sat in ipairs(sats) do
            if sat.fetch_job then
                local body, err = sat.fetch_job:try_take()
                local asked = sat.cache_checked
                if (body or err) and asked then
                    asking = false
                    -- Real time, so a fast clock never shortens the gap; one
                    -- second more as os.time() counts whole seconds.
                    next_at = os.time() + PAUSE_S + 1
                end
                if err and not asked then
                    sat.fetch_job = nil
                    sat.cache_checked = true
                elseif err then
                    ttymap.notify(string.format(
                        "satellite: TLE fetch failed for %s (%s)",
                        sat.display or "satellite", err
                    ), { level = "warn" })
                    sat.fetch_job = nil
                    sat.unknown = err == "http 404"
                    sat.backoff = math.min((sat.backoff or 30) * 2, 3600)
                    -- CelesTrak asks for a pause of 15 minutes after a 500 or 503.
                    if err:match("^http 50") then sat.backoff = math.max(sat.backoff, 900) end
                    sat.retry_at = os.time() + sat.backoff
                    if not sat.unknown then next_at = os.time() + sat.backoff end
                elseif body then
                    sat.backoff = nil
                    if sat.kind == "group" then
                        sat.tles = ttymap.sgp4.parse_tles(body)
                    else
                        sat.tles = ttymap.sgp4.parse_tle(body)
                    end
                    if not sat.tles then
                        ttymap.notify(string.format(
                            "satellite: TLE parse failed for %s",
                            sat.display or "satellite"
                        ), { level = "warn" })
                    elseif sat.kind == "group" then
                        ttymap.notify(string.format(
                            "satellite: loaded %d TLEs (%s)",
                            #sat.tles, sat.display or sat.group or "?"
                        ))
                    else
                        ttymap.notify(string.format(
                            "satellite: loaded %s",
                            sat.display or "satellite"
                        ))
                    end
                    sat.fetch_job = nil
                end
            end

            -- Re-propagate every loop tick while visible. Pure-Rust
            -- SGP4 runs in microseconds; passing nil for the time
            -- arg uses sub-second wall-clock for smooth motion.
            -- `propagate_batch` keeps a few-thousand-sat group to
            -- one Lua/Rust crossing per frame.
            if sat.visible and sat.tles then
                if sat.kind == "group" then
                    sat.positions = ttymap.sgp4.propagate_batch(sat.tles)
                else
                    local pos = ttymap.sgp4.propagate(sat.tles)
                    if pos then sat.positions = pos end
                    -- Which way it flies, from where it is a few seconds on.
                    local t = os.time()
                    local a, b = ttymap.sgp4.propagate(sat.tles, t), ttymap.sgp4.propagate(sat.tles, t + 10)
                    if a and b then sat.course = { course(a, b) } end
                end
            end
        end

        ask_next()

        -- Auto-recentre on the first usable position after the panel
        -- opens, so the marker is immediately visible without forcing
        -- the user to navigate. `initial_jump_done` is reset on close
        -- so each (re)open re-centres.
        if not initial_jump_done then
            for _, sat in ipairs(sats) do
                local lon, lat = focus_point(sat)
                if lon then
                    initial_jump_done = true
                    ttymap.map.fly{ lon = lon, lat = lat }
                    break
                end
            end
        end
    end

    -- Per-frame work: drains TLE fetches, propagates SGP4 for visible
    -- sats, paints markers. Subscribed only while the panel is open
    -- (handle stored in `tick_handle`); removing the subscription on
    -- close stops SGP4 propagation entirely (was previously gated by
    -- `if not w then return` early-return inside the callback).
    local function on_tick(frame)
        step(frame)
        paint_markers(frame)
    end

    local function close()
        if w then
            w:close()
            w = nil
            clear_models()
            if tick_handle then
                tick_handle:remove()
                tick_handle = nil
            end
            initial_jump_done = false
        end
    end

    local function open()
        if w then return end
        local function selected_index()
            return selected
        end

        tick_handle = ttymap.on_tick(on_tick)
        w = ttymap.window.open({
            name = "satellite",
            keys = hints,
            items    = build_items,
            selected = selected_index,
            handle_key = function(key)
                local code = key.code
                local ch = key.char
                local ctrl = key.ctrl

                -- In-panel per-entry visibility toggle. Char keys
                -- come through as `code = "Char"` + `char = <c>`;
                -- match on `key.char`. `return nil` consumes so the
                -- event doesn't leak to the base layer (which uses
                -- `h` for pan-left etc.). Skip when ctrl is held so
                -- C-n / C-p reach the focus-navigation branch even
                -- if a sat is bound to `n` or `p`. Runs before
                -- `window.is_close_key` so a sat bound to `q` still
                -- toggles its visibility instead of closing.
                if code == "Char" and ch and not ctrl and key_to_idx[ch] then
                    local idx = key_to_idx[ch]
                    sats[idx].visible = not sats[idx].visible
                    return nil
                end

                if window.up_pressed(key) then
                    move_selection(-1)
                    return nil
                end
                if window.down_pressed(key) then
                    move_selection(1)
                    return nil
                end

                if code == "Enter" then
                    -- Re-centre on the focused sat — handy after the
                    -- user pans away to look at something else.
                    local lon, lat = focus_point(sats[selected])
                    if lon then ttymap.map.fly{ lon = lon, lat = lat } end
                    return nil
                end

                if window.is_close_key(key) then
                    close()
                    return nil
                end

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

    -- The picked satellite, once its TLE is in: { name, tle }.
    local function target()
        local sat = sats[selected]
        if sat and sat.visible and sat.kind == "single" and sat.tles then
            return { name = sat.display, tle = sat.tles }
        end
    end

    return {
        open = open,
        close = close,
        toggle = toggle,
        target = target,
    }
end

return M
