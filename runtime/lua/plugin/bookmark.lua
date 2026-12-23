-- bookmark — one window to keep places and fly back to them.
--
-- `m` (or palette "Toggle bookmarks") opens the list. In it: Enter
-- flies there, `a` adds the place the map is showing, `r` renames,
-- `d` twice deletes. Names are typed in the window itself.
-- `require("plugin.bookmark").open(name)` goes to a place at once.
--
-- On-disk shape: one storage key `"data"` under namespace
-- `"bookmark"` holding `{ [name] = { lon, lat, zoom, mode, heading,
-- pitch, desc } }`: the fields of `ttymap.map.camera()` (pitch only
-- in 3D) plus a description. Bookmarks saved by 0.5.0 have
-- no mode, heading or pitch; flying there keeps the current ones. A
-- single key (rather than one file per bookmark) sidesteps the lack
-- of a key-enumeration API on `Store`.

local fmt = require "ttymap.fmt"
local geo = require "ttymap.geo"
local window = require "ttymap.window"

local STORE_NS = "bookmark"
local STORE_KEY = "data"
local NOMINATIM_URL = "https://nominatim.openstreetmap.org/reverse"
-- Nominatim ranks places from 4 (country) to 30 (building).
local RANK_CITY = 13

-- Resolved lazily: ttymap.storage is absent when no per-user data
-- dir is available (see api/storage.rs `new()`), in which case we
-- fall back to a session-only in-memory table.
local store = nil
local mem = {}

local function ensure_store()
    if store == nil and ttymap and ttymap.storage then store = ttymap.storage.open(STORE_NS) end
    return store
end

local function load()
    local s = ensure_store()
    if s then return s:get(STORE_KEY, {}) end
    return mem
end

local function save(all)
    local s = ensure_store()
    if s then
        s:set(STORE_KEY, all)
    else
        mem = all
    end
end

local w = nil -- window handle while open
local tick = nil -- on_tick handle while open
local all, names = {}, {}
local selected = 1
local confirm = nil -- name waiting for the second `d`
-- Text being typed: { text, fresh, warn, place | rename, job }.
-- `fresh` = the text is a suggestion, replaced by the first key;
-- `warn` = the name is in use and Enter replaces it.
---@class bookmark.Input
---@field text string
---@field fresh? boolean
---@field warn? boolean
---@field place? table
---@field rename? string
---@field job? ttymap.Job
local input = nil ---@type bookmark.Input?

local function reload(keep)
    all, names = load(), {}
    for name in pairs(all) do
        names[#names + 1] = name
    end
    table.sort(names)
    for i, name in ipairs(names) do
        if name == keep then selected = i end
    end
    selected = math.max(1, math.min(selected, #names))
end

-- Change what is on disk now: another ttymap may have saved since.
local function change(fn)
    all = load()
    fn()
    local ok, err = pcall(save, all)
    if not ok then ttymap.notify("Bookmarks not saved: " .. tostring(err)) end
end

-- The camera part of a bookmark.
local function camera_of(b)
    return {
        lon = b.lon,
        lat = b.lat,
        zoom = b.zoom,
        mode = b.mode,
        heading = b.heading,
        pitch = b.pitch,
    }
end

local function trim(s) return s:match("^%s*(.-)%s*$") or "" end

------------------------------------------------------------
-- Suggested name for a new bookmark
------------------------------------------------------------
local function place_name(body)
    local p = ttymap.json.parse(body)
    if type(p) ~= "table" then return nil end
    if p.name and p.name ~= "" and (p.place_rank or RANK_CITY) >= RANK_CITY then return p.name end
    local a = p.address
    return a and (a.city or a.town or a.village)
end

local function on_tick()
    if not (input and input.job) then return end
    local body, err = input.job:try_take()
    if not (body or err) then return end
    input.job = nil
    local name = body and place_name(body)
    if name and input.fresh then input.text = name end
end

------------------------------------------------------------
-- Typing a name
------------------------------------------------------------
local function start_add()
    local cam = ttymap.map.camera()
    local place = {
        lon = cam.lon,
        lat = cam.lat,
        zoom = cam.zoom,
        mode = cam.mode,
        heading = cam.heading,
    }
    if cam.mode == "3d" then place.pitch = cam.pitch end
    input = {
        text = string.format("%.3f, %.3f", cam.lat, cam.lon),
        fresh = true,
        place = place,
        job = ttymap.http.fetch(
            string.format(
                "%s?lat=%f&lon=%f&format=json&zoom=%d",
                NOMINATIM_URL,
                cam.lat,
                cam.lon,
                math.max(10, math.min(18, math.floor(cam.zoom + 0.5)))
            )
        ),
    }
end

-- commit, edit, type_key and input_item run only while a name is typed.
local function commit()
    ---@cast input -nil
    local name = trim(input.text)
    if name == "" then return end
    reload(names[selected])
    if all[name] and name ~= input.rename and not input.warn then
        input.warn, input.fresh = true, false
        return
    end
    local place, old = input.place or all[input.rename], input.rename
    input = nil
    if place then change(function()
        if old then all[old] = nil end
        all[name] = place
    end) end
    reload(name)
end

local function edit(text)
    ---@cast input -nil
    input.text, input.fresh, input.warn = text, false, nil
end

local function type_key(key)
    ---@cast input -nil
    if key.code == "Esc" then
        input = nil
    elseif key.code == "Enter" then
        commit()
    elseif key.code == "Backspace" then
        local at = utf8.offset(input.text, -1)
        if at then edit(input.text:sub(1, at - 1)) end
    elseif key.ctrl and key.char == "u" then
        edit("")
    elseif key.code == "Char" and not key.ctrl and not key.alt then
        edit((input.fresh and "" or input.text) .. key.char)
    end
end

------------------------------------------------------------
-- Window
------------------------------------------------------------
local function input_item()
    ---@cast input -nil
    local hint = input.warn and "  name in use: Enter replaces it" or "  Enter save   Esc cancel"
    return {
        { { text = "› " .. input.text .. "▏", style = "accent" } },
        { { text = hint, style = "muted" } },
    }
end

local function bookmark_item(name)
    if input and input.rename == name then return input_item() end
    local b = all[name]
    local note = "  d again to delete"
    if confirm ~= name then
        local cam = ttymap.map.camera()
        note = "  " .. fmt.distance(geo.distance(cam, b))
    end
    local item = {
        { { text = name, style = "accent" }, { text = note, style = "muted" } },
    }
    if b.desc then item[2] = { { text = "  " .. b.desc, style = "muted" } } end
    return item
end

local function build_items()
    local items = {}
    if input and input.place then items[1] = input_item() end
    for _, name in ipairs(names) do
        items[#items + 1] = bookmark_item(name)
    end
    return items
end

local function build_empty()
    return {
        { { text = "No bookmarks yet", style = "muted" } },
        { { text = "a  add this place", style = "muted" } },
    }
end

local function close()
    if w then w:close() end
    if tick then tick:remove() end
    w, tick, input, confirm = nil, nil, nil, nil
end

local function handle_key(key)
    if input then
        type_key(key)
        return nil
    end

    local name = names[selected]
    local char = key.code == "Char" and not key.ctrl and not key.alt and key.char

    if confirm then
        if char == "d" and confirm == name then
            change(function() all[name] = nil end)
            reload()
        end
        confirm = nil
    elseif window.up_pressed(key) then
        selected = window.cycle(selected, #names, -1)
    elseif window.down_pressed(key) then
        selected = window.cycle(selected, #names, 1)
    elseif key.code == "Enter" then
        local b = name and all[name]
        if b then ttymap.map.fly(camera_of(b)) end
    elseif char == "a" then
        start_add()
    elseif char == "r" then
        if name then input = { text = name, rename = name } end
    elseif char == "d" then
        confirm = name
    elseif window.is_close_key(key) or char == "m" then
        close()
    else
        return { ignore = true }
    end
    return nil
end

local function toggle()
    if w then
        if not w:show() then close() end
        return
    end
    reload()
    tick = ttymap.on_tick(on_tick)
    w = ttymap.window.open({
        name = "bookmarks",
        keys = {
            { key = "C-n/C-p", label = "select" },
            { key = "Enter", label = "fly there" },
            { key = "a", label = "add this place" },
            { key = "r", label = "rename" },
            { key = "d d", label = "delete" },
            { key = "q / m", label = "close" },
        },
        render = build_empty,
        items = build_items,
        selected = function() return input and input.place and 1 or selected end,
        handle_key = handle_key,
    })
end

ttymap.register_palette_command({ id = "bookmark", label = "Toggle bookmarks", key = "m", invoke = toggle })

local M = {}

-- Goes at once, not animated: at startup the map's camera is not known
-- yet. What the bookmark lacks keeps the map's value.
function M.open(name)
    local b = load()[name]
    if not b then
        ttymap.notify(('No bookmark named "%s"'):format(name))
    else
        ttymap.map.set_camera(camera_of(b))
    end
end

return M
