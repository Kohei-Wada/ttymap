-- areas — keep the area on the screen for use without the network.
--
-- Palette "Save this area": the window gives the tiles and about how
-- many MB, and asks for a name (the place's, from Nominatim, to change);
-- Enter starts, `x` stops. An area over the tile server's limits for one
-- download takes several: Enter again starts the next. Palette "Saved
-- areas" lists them: Enter goes there, `u` goes on with a partial area
-- or refreshes a whole one, `r` renames, `d d` deletes.
-- The tiles are kept by `ttymap.areas` outside the cache, whose limit
-- never removes them.

local window = require "ttymap.window"

local NOMINATIM_URL = "https://nominatim.openstreetmap.org/reverse"

local w, tick = nil, nil
local areas, selected = {}, 1
local confirm = nil -- id waiting for the second `d`
local want_bounds = false
-- The area being saved: { name, bounds, id?, refresh?, plan, fresh,
-- job (the name lookup), dl (the download), part }.
local pending = nil
local rename = nil -- { id, text }

local function trim(s) return s:match("^%s*(.-)%s*$") or "" end

local function reload()
    areas = ttymap.areas.list()
    selected = math.max(1, math.min(selected, #areas))
end

-- What the frame shows, in degrees; in 3D the ground around the
-- camera as far as the screen is wide.
local function bounds_of(frame)
    local cw, ch = frame:area_width(), frame:area_height()
    local cam = frame:camera()
    local corners = { { 0, 0 }, { cw - 1, 0 }, { 0, ch - 1 }, { cw - 1, ch - 1 } }
    local b = { west = 180, south = 90, east = -180, north = -90 }
    for _, c in ipairs(corners) do
        local lon, lat = frame:unproject(c[1], c[2])
        if not lon then
            local m = (frame:meters_per_cell() or 50) * cw / 2
            local dlat = m / 111320
            local dlon = dlat / math.cos(math.rad(cam.lat))
            return { west = cam.lon - dlon, south = cam.lat - dlat, east = cam.lon + dlon, north = cam.lat + dlat }
        end
        b.west, b.east = math.min(b.west, lon), math.max(b.east, lon)
        b.south, b.north = math.min(b.south, lat), math.max(b.north, lat)
    end
    return b
end

local function place_name(body)
    local p = ttymap.json.parse(body)
    local a = type(p) == "table" and p.address
    return a and (a.city or a.town or a.village or a.county or a.state)
end

local function start_pending(b, zoom)
    local lon, lat = (b.west + b.east) / 2, (b.south + b.north) / 2
    local plan = ttymap.areas.plan(b)
    pending = {
        name = string.format("%.3f, %.3f", lat, lon),
        fresh = true,
        bounds = b,
        plan = plan,
        part = 1,
    }
    if plan.too_large then return end
    pending.job = ttymap.http.fetch(
        string.format(
            "%s?lat=%f&lon=%f&format=json&zoom=%d",
            NOMINATIM_URL,
            lat,
            lon,
            math.max(8, math.min(14, math.floor(zoom)))
        )
    )
end

local function start_download()
    ---@cast pending -nil
    local ok, dl, id = pcall(ttymap.areas.save, {
        name = trim(pending.name),
        bounds = pending.bounds,
        id = pending.id,
        refresh = pending.refresh,
    })
    if not ok then
        ttymap.notify(tostring(dl))
        return
    end
    pending.dl, pending.id = dl, id
end

local function on_tick(frame)
    if want_bounds then
        want_bounds = false
        start_pending(bounds_of(frame), frame:camera().zoom)
    end
    if pending and pending.job then
        local body, err = pending.job:try_take()
        if body or err then
            pending.job = nil
            local name = body and place_name(body)
            if name and pending.fresh then pending.name = name end
        end
    end
    if pending and pending.dl then
        local p = pending.dl:progress()
        pending.progress = p
        if p.state ~= "running" then
            pending.dl = nil
            if p.state == "done" then
                ttymap.notify(("Saved %s"):format(pending.name))
                pending = nil
            elseif p.state == "part_done" then
                pending.part = pending.part + 1
            end
            reload()
        end
    end
end

------------------------------------------------------------
-- Window
------------------------------------------------------------
local function line(text, style) return { { text = text, style = style or "muted" } } end

local function parts_line(plan)
    if plan.parts <= 1 then return nil end
    local limit = plan.by_bytes and ("%d MB"):format(plan.max_mb) or ("%d tiles"):format(plan.max_tiles)
    return line(("  %d downloads: at most %s each"):format(plan.parts, limit))
end

-- `n` to two figures, with thousands separated: 2143269 → "2,100,000".
local function about(n)
    local unit = 10 ^ math.max(0, math.floor(math.log(n, 10)) - 1)
    local s = ("%d"):format(math.floor(n / unit + 0.5) * unit)
    return (s:reverse():gsub("(%d%d%d)", "%1,"):reverse():gsub("^,", ""))
end

local function pending_items(width)
    ---@cast pending -nil
    local p, plan = pending.progress, pending.plan
    local typing = not (pending.dl or p or pending.id or plan.too_large)
    local items = {
        { { { text = "› " .. pending.name .. (typing and "▏" or ""), style = "accent" } } },
    }
    local function add(...)
        local rows = {}
        for _, row in ipairs({ ... }) do
            rows[#rows + 1] = row
        end
        items[#items + 1] = rows
    end
    if pending.dl or p then
        local q = p or { done = 0, total = plan.tiles, mb = 0 }
        local of = plan.parts > 1 and ("download %d of %d   "):format(pending.part, plan.parts) or ""
        local row = window.bar(q.done, q.total, math.max(10, width - 14))
        row[#row + 1] = { text = (" %d/%d"):format(q.done, q.total), style = "muted" }
        add(row)
        if pending.dl then
            add(line(("  %s%.1f MB   x stop   Esc hide"):format(of, q.mb)))
        elseif p.state == "part_done" then
            add(line("  " .. p.message), line(("  Enter starts download %d   Esc later"):format(pending.part)))
        else
            local again = p.state == "cancelled" and "Enter goes on" or "Enter tries again"
            add(line("  " .. (p.message ~= "" and p.message or p.state)), line("  " .. again .. "   Esc close"))
        end
        return items
    end
    if plan.too_large then
        add(
            line(("  too large to save: about %s tiles"):format(about(plan.tiles))),
            line("  zoom in and try again   Esc cancel")
        )
        return items
    end
    local rows = { line(("  %d tiles, about %.0f MB"):format(plan.tiles, plan.mb)) }
    rows[#rows + 1] = parts_line(plan)
    rows[#rows + 1] = line("  Enter start   Esc cancel")
    items[#items + 1] = rows
    return items
end

local KEYS = "  Enter go  u update  r rename  d d delete  Esc close"

local function area_item(a, here)
    if rename and rename.id == a.id then
        return { line("› " .. rename.text .. "▏", "accent"), line("  Enter rename   Esc cancel") }
    end
    local state = a.busy and "downloading" or (a.complete and "" or "partial")
    local note = confirm == a.id and "  d again to delete"
        or ("  %.1f MB  %s  %s"):format(a.mb, os.date("%Y-%m-%d", a.updated), state)
    local item = { { { text = a.name, style = "accent" }, { text = note, style = "muted" } } }
    if here and not pending then item[2] = line(KEYS) end
    return item
end

local function build_items(width)
    local items = {}
    if pending then
        for _, it in ipairs(pending_items(width)) do
            items[#items + 1] = it
        end
    end
    for i, a in ipairs(areas) do
        items[#items + 1] = area_item(a, i == selected)
    end
    return items
end

local function close()
    if w then w:close() end
    if tick then tick:remove() end
    if pending and pending.dl then ttymap.notify(("Still saving %s"):format(pending.name)) end
    w, tick, confirm, rename = nil, nil, nil, nil
    if not (pending and pending.dl) then pending = nil end
end

local function go(a)
    local b = a.bounds
    local span = math.max(b.east - b.west, (b.north - b.south) / math.cos(math.rad((b.north + b.south) / 2)))
    ttymap.map.fly({
        lon = (b.west + b.east) / 2,
        lat = (b.south + b.north) / 2,
        zoom = math.max(2, math.min(16, math.log(360 / span, 2) + 1)),
    })
end

local function edit_key(text, key)
    if key.code == "Backspace" then
        local at = utf8.offset(text, -1)
        return at and text:sub(1, at - 1) or text
    elseif key.ctrl and key.char == "u" then
        return ""
    elseif key.code == "Char" and not key.ctrl and not key.alt then
        return text .. key.char
    end
    return text
end

local function handle_key(key)
    local char = key.code == "Char" and not key.ctrl and not key.alt and key.char
    if rename then
        if key.code == "Esc" then
            rename = nil
        elseif key.code == "Enter" then
            local err = ttymap.areas.rename(rename.id, trim(rename.text))
            if err then ttymap.notify(err) end
            rename = nil
            reload()
        else
            rename.text = edit_key(rename.text, key)
        end
        return nil
    end
    if pending then
        if pending.dl then
            if char == "x" then pending.dl:cancel() end
            if key.code == "Esc" then close() end
            return nil
        end
        if key.code == "Esc" then
            pending = nil
        elseif pending.plan.too_large then
            return nil
        elseif key.code == "Enter" then
            if trim(pending.name) ~= "" then start_download() end
        elseif not (pending.progress or pending.id) then
            pending.name = edit_key(pending.fresh and "" or pending.name, key)
            pending.fresh = false
        end
        return nil
    end
    local a = areas[selected]
    if confirm then
        if char == "d" and a and confirm == a.id then
            local err = ttymap.areas.delete(a.id)
            if err then ttymap.notify(err) end
            reload()
        end
        confirm = nil
    elseif window.up_pressed(key) then
        selected = window.cycle(selected, #areas, -1)
    elseif window.down_pressed(key) then
        selected = window.cycle(selected, #areas, 1)
    elseif key.code == "Enter" then
        if a then go(a) end
    elseif char == "u" and a and a.busy then
        ttymap.notify(("%s is downloading"):format(a.name))
    elseif char == "u" and a then
        pending = {
            name = a.name,
            bounds = a.bounds,
            id = a.id,
            refresh = a.complete,
            part = 1,
            plan = ttymap.areas.plan(a.bounds, a.id, a.complete),
        }
    elseif char == "r" and a then
        rename = { id = a.id, text = a.name }
    elseif char == "d" and a then
        confirm = a.id
    elseif window.is_close_key(key) then
        close()
    else
        return { ignore = true }
    end
    return nil
end

local function open()
    reload()
    if w then
        w:show()
        return
    end
    tick = tick or ttymap.on_tick(on_tick)
    w = ttymap.window.open({
        name = "areas",
        width = 64,
        keys = {
            { key = "Enter", label = "go there / start" },
            { key = "u", label = "go on with a partial area, refresh a whole one" },
            { key = "r", label = "rename" },
            { key = "d d", label = "delete" },
            { key = "x", label = "stop the download" },
            { key = "q / Esc", label = "close" },
        },
        render = function() return { line("No saved areas yet"), line(": Save this area") } end,
        items = build_items,
        selected = function()
            local n = pending and #pending_items(40) or 0
            return n + selected
        end,
        handle_key = handle_key,
    })
end

ttymap.register_palette_command({
    id = "save_area",
    label = "Save this area",
    invoke = function()
        if pending and pending.dl then
            open()
            return
        end
        want_bounds = true
        open()
    end,
})
ttymap.register_palette_command({ id = "saved_areas", label = "Saved areas", invoke = open })
