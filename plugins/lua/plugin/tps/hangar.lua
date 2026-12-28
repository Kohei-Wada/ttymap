-- plugin.tps.hangar — the aircraft the flight can fly: those named in its
-- `aircraft` option, then those other plugins bring, each checked once.

local M = {}

local function corners(segments)
    local pts = {}
    for _, s in ipairs(segments) do
        pts[#pts + 1] = { s[1], s[2], s[3] }
        pts[#pts + 1] = { s[4], s[5], s[6] }
    end
    return pts
end

-- Metres from wingtip to wingtip.
local function span(pts)
    local lo, hi = 0, 0
    for _, c in ipairs(pts) do
        lo, hi = math.min(lo, c[1]), math.max(hi, c[1])
    end
    return hi - lo
end

-- What an aircraft must have, and of which type.
local REQUIRED = {
    name = "string",
    shape = "table",
    chase = "table",
    eye = "table",
    start = "function",
    keys = "table",
    step = "function",
    pose = "function",
    hud = "function",
}
local OPTIONAL = {
    note = "function",
    attitude = "boolean",
    height = "boolean",
    title = "string",
    exhaust = "table",
    level = "boolean",
    flies = "boolean",
}

local function check(a)
    if type(a) ~= "table" then return "returns " .. type(a) .. ", not an aircraft table" end
    for field, kind in pairs(REQUIRED) do
        if type(a[field]) ~= kind then return "its " .. field .. " is not a " .. kind end
    end
    for field, kind in pairs(OPTIONAL) do
        if a[field] ~= nil and type(a[field]) ~= kind then return "its " .. field .. " is not a " .. kind end
    end
    if a.far and type(a.span) ~= "number" then return "its far drawing needs a span" end
    local ex = a.exhaust
    if
        ex and not (type(ex.nozzles) == "table" and type(ex.min_speed) == "number" and type(ex.max_speed) == "number")
    then
        return "its exhaust needs nozzles, a min_speed and a max_speed"
    end
end

function M.new()
    return {
        -- Modules already warned about, so a broken one warns once.
        warned = {},
        -- The aircraft `module` returns, as the flight uses it.
        entries = setmetatable({}, { __mode = "k" }),
        -- Modules of the aircraft other plugins bring, in the order brought.
        brought = {},
    }
end

local function warn(h, module, why)
    if h.warned[module] then return end
    h.warned[module] = true
    ttymap.notify("Flight: " .. module .. ": " .. why, { level = "warn" })
end

-- An aircraft's id, the last part of its module's name.
local function id_of(module) return module:match("([^.]+)$") end

-- The aircraft `module` returns, as the flight uses it, or nil.
local function entry(h, config, module)
    local ok, a = pcall(require, module)
    local why = ok and check(a) or not ok and tostring(a)
    if why then return warn(h, module, why) end
    local e = h.entries[a]
    if not e then
        e = { aircraft = a, id = id_of(module), corners = corners(a.shape) }
        e.span = span(e.corners)
        h.entries[a] = e
    end
    e.color = config.colors[e.id] or a.color or "accent_alt"
    -- A color from the settings is the whole aircraft's.
    e.face_colors = not config.colors[e.id] and a.face_colors or nil
    return e
end

-- The aircraft in the config, in its order, then those brought; each
-- module once, and of two with one id the first.
function M.fleet(h, config)
    local list, seen, ids, out = {}, {}, {}, {}
    for _, id in ipairs(config.leave_out) do
        out[id] = true
    end
    local function add(module, own)
        if seen[module] or not own and out[id_of(module)] then return end
        seen[module] = true
        local taken = ids[id_of(module)]
        if taken then return warn(h, module, "its id is " .. taken .. "'s too") end
        local e = entry(h, config, module)
        if e then
            ids[e.id] = module
            list[#list + 1] = e
        end
    end
    for _, module in ipairs(config.aircraft) do
        add(module, true)
    end
    for _, module in ipairs(h.brought) do
        add(module, false)
    end
    return list
end

function M.find(h, config, id)
    for _, e in ipairs(M.fleet(h, config)) do
        if e.id == id then return e end
    end
end

-- The aircraft `f` flies: the config's default, else `last`, the id of
-- the one last flown in this session.
function M.default(h, config, last)
    if config.default then
        local e = M.find(h, config, config.default)
        if e then return e end
        warn(h, "default", "no aircraft " .. tostring(config.default))
    end
    return last and M.find(h, config, last) or M.find(h, config, "airliner") or M.fleet(h, config)[1]
end

function M.bring(h, module)
    for _, m in ipairs(h.brought) do
        if m == module then return end
    end
    h.brought[#h.brought + 1] = module
end

return M
