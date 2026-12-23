-- find — `/` finds a place among the names the map shows, as Vim's `/`
-- searches the text on screen: no network, flat or 3D. The candidates
-- are the frame's `map:labels()`, read each frame while the palette is
-- open, filtered as you type by name only, each in its map color beside
-- what it is; the selected name is shown reversed on
-- the map, as Vim shows a match, and Enter flies there. The world
-- search is `plugin.search`.

local geo = require("ttymap.geo")

local WORLD_ID = "search"

local state = {
    labels = {}, -- the frame's names: { text, lon, lat, col, row, kind, color, street }
    -- the frame's camera, for the hints
    ---@type ttymap.Camera?
    center = nil,
    query = "",
    found = {}, -- the names that match, best first
    selected = nil,
}
local tick = nil

local function fold(s)
    return (s:gsub("[A-Z]", function(c) return string.char(c:byte() + 32) end))
end

-- A house number with the street it is likely on (#758): "1600 · near Pennsylvania Avenue".
local function title(l)
    if l.street then return l.text .. " · near " .. l.street end
    return l.text
end

local function world_key()
    for _, row in ipairs(ttymap.keymap.list()) do
        if row.id == WORLD_ID then return row.keys[1] end
    end
end

-- Ground metres and compass point from the centre to `l`.
local function hint(l)
    local c = state.center
    if not c then return "" end
    local dx = (l.lon - c.lon) * 111320 * math.cos(math.rad(c.lat))
    local dy = (l.lat - c.lat) * 110540
    local d = math.sqrt(dx * dx + dy * dy)
    local dir = geo.compass(math.deg(math.atan(dx, dy)))
    if d < 1000 then return string.format("%d m %s", math.floor(d / 10 + 0.5) * 10, dir) end
    return string.format("%.1f km %s", d / 1000, dir)
end

local function match()
    local q = fold(state.query)
    local found, within = {}, {}
    for _, l in ipairs(state.labels) do
        local name = fold(l.text)
        local at = name:find(q, 1, true) or l.street and fold(l.text .. " " .. l.street):find(q, 1, true)
        local dx, dy = l.lon - state.center.lon, l.lat - state.center.lat
        if at then
            table.insert(found, { l = l, first = at == 1, d = dx * dx + dy * dy })
        elseif (utf8.len(name) or 0) >= 2 and q:sub(1, #name) == name then
            table.insert(within, { l = l, first = false, d = -#name })
        end
    end
    -- 新宿駅 when the map writes the station 新宿: names the query starts with.
    if #found == 0 then found = within end
    table.sort(found, function(a, b)
        if a.first ~= b.first then return a.first end
        return a.d < b.d
    end)
    state.found = {}
    for i, f in ipairs(found) do
        state.found[i] = f.l
    end
end

local function close()
    if tick then
        tick:remove()
        tick = nil
    end
    state.labels, state.found, state.selected = {}, {}, nil
end

local function on_tick(frame)
    state.labels = frame:labels()
    state.center = frame:camera()
    match()
    local l = state.selected and state.found[state.selected]
    if not l then return end
    frame:text_at(l.col, l.row, l.text, "highlight", { reverse = true })
end

local function open()
    close()
    state.query = ""
    tick = ttymap.on_tick(on_tick)
    ttymap.palette.open({
        prompt = "/",

        filter = function(query)
            state.query = query
            if state.center then match() end
        end,

        items = function()
            local out = {}
            for i, l in ipairs(state.found) do
                out[i] = { label = title(l), hint = hint(l), color = l.color, kind = l.kind }
            end
            if #out == 0 and state.query ~= "" then
                local key = world_key()
                out[1] = {
                    label = "no match in view; "
                        .. (key and key .. " searches the world" or "the world search is in :"),
                    hint = "",
                }
            end
            return out
        end,

        select = function(idx) state.selected = idx end,

        execute = function(idx)
            local l = state.found[idx]
            close()
            if l then ttymap.map.fly { lon = l.lon, lat = l.lat } end
        end,

        cancel = close,
    })
end

ttymap.register_palette_command({ id = "find", label = "Find a place in view", key = "/", invoke = open })
