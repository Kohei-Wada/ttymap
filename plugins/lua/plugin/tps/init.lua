-- tps — fly an aircraft over the 3D map, with the camera chasing it.
--
-- `f` flies the default aircraft where the map is centred, in 3D, and
-- stops whatever flies. `:` *Fly* lists the aircraft: Enter flies one,
-- switches to it in flight, or stops the one flying. While one flies,
-- its keys take the map's (`?` lists them), the zoom keys and the wheel
-- step the camera, and the map's turn and pitch keys and a drag look
-- around it, unless the aircraft takes them. Keys the flight does not
-- take, such as `0`, `n` or `3`, move the map, which hands the camera
-- back and stops the flight.
--
-- An aircraft is a module named in the `aircraft` option that returns
-- a table: its name, drawing, color and camera, and how it moves
-- (`start`, `keys`, `step`, `pose`, `hud`). `plugin.tps.plane` makes the
-- planes; docs/plugins.md has the whole contract and the options.
--
-- Other plugins read the flown aircraft with `current`, `on_step` and
-- `on_change` (docs/plugins.md, "For other plugins").

local options = require("ttymap.options")
local plane = require("plugin.tps.plane")
local dials = require("plugin.tps.dials")
local flame = require("plugin.tps.flame")
local splash = require("plugin.tps.splash")

-- Degrees the camera looks down at the aircraft.
local LOOK_DOWN = 15
-- Seconds the camera takes to swing behind the aircraft after a turn.
local SWING = 0.5
-- Seconds to wait for the ground under the start to load.
local GROUND_WAIT = 3
-- Below this many dots across, an aircraft with a `far` drawing draws it.
local FAR_DOTS = 14

-- Cells the chase camera keeps between the aircraft and the map's edges.
local MARGIN = 3
-- Seconds without a wheel notch that end a swipe; a swipe steps the camera once.
local WHEEL_GAP = 0.25
-- Seconds after the last drag before the look swings back behind the aircraft.
local LOOK_HOLD = 2
-- The map's turn and pitch keys swing the look round the aircraft and up
-- or down: `rate` degrees a second while held, LOOK_STEP degrees a press,
-- over the first LOOK_TAP seconds of a hold or eased over LOOK_EASE where
-- no releases come.
local LOOK_STEP, LOOK_TAP, LOOK_EASE = 5, 0.2, 0.1
local LOOK = { turn = { rate = 90 }, tilt = { rate = 50 } }
-- The chase camera looks 80 degrees down at most and LOOK_UP degrees up
-- at the aircraft at most: a little past level, where the sky fills the
-- view and the horizon stays at its foot. It stands as an eye, EYE_CLEAR m
-- over the ground at least (as high as the aircraft's own eye where that
-- is lower), and keeps the aircraft ROW of the way down.
local LOOK_UP, EYE_CLEAR, ROW = 5, 2, 0.75
-- While an aircraft throws up spray the chase camera eases, over WET_EASE
-- seconds, to WET_BACK times the aircraft's height over the water if the
-- chosen step is nearer, and
-- from there looks WET_DOWN degrees down more (less, as it is negative)
-- with the aircraft WET_ROW of the way down: the water behind it shows and
-- the horizon stays.
local WET_EASE, WET_DOWN, WET_ROW, WET_BACK = 0.6, -4, 0.45, 6
-- Seconds the chase camera takes to come in front of a building behind
-- the aircraft and to stand back again once it is passed, and the least
-- share of its distance it keeps.
local PULL_IN, PULL_OUT, MIN_PULL = 0.25, 0.5, 0.1
local function clamp_tilt(t) return math.max(LOOK_DOWN - 80, math.min(LOOK_DOWN + LOOK_UP, t)) end
-- High up the camera looks down at least DIP_MARGIN past the horizon's
-- dip, so the earth stays in view, up to FAR_DOWN, where far out the
-- earth shows under the aircraft.
local EARTH_R, DIP_MARGIN, FAR_DOWN = 6371000, 10, 86
local function base_look_down(height)
    local dip = math.deg(math.acos(EARTH_R / (EARTH_R + math.max(0, height))))
    return math.min(FAR_DOWN, math.max(LOOK_DOWN, dip + DIP_MARGIN))
end

local move = plane.move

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

local DEFAULTS = {
    -- The id of the aircraft `f` flies; false: the one flown last.
    default = false,
    aircraft = {
        "plugin.tps.aircraft.airliner",
        "plugin.tps.aircraft.fighter",
        "plugin.tps.aircraft.drone",
        "plugin.tps.aircraft.shuttle",
    },
    -- Colors by aircraft id over the aircraft's own.
    colors = {},
    -- Ids of aircraft other plugins bring that are left out of the fleet.
    leave_out = {},
    -- Round dials bottom right while flying; false: the line bottom left.
    dials = true,
    -- Swing the look back behind the aircraft LOOK_HOLD seconds after the last look; false: hold it.
    look_back = true,
    -- The flame behind an aircraft with an `exhaust`; false: none.
    afterburner = true,
}
local config = DEFAULTS

-- Modules already warned about, so a broken one warns once.
local warned = {}

local function warn(module, why)
    if warned[module] then return end
    warned[module] = true
    ttymap.notify("Flight: " .. module .. ": " .. why, { level = "warn" })
end

-- An aircraft's id, the last part of its module's name.
local function id_of(module) return module:match("([^.]+)$") end

-- The aircraft `module` returns, as the flight uses it, or nil.
local entries = setmetatable({}, { __mode = "k" })
local function entry(module)
    local ok, a = pcall(require, module)
    local why = ok and check(a) or not ok and tostring(a)
    if why then return warn(module, why) end
    local e = entries[a]
    if not e then
        e = { aircraft = a, id = id_of(module), corners = corners(a.shape) }
        e.span = span(e.corners)
        entries[a] = e
    end
    e.color = config.colors[e.id] or a.color or "accent_alt"
    -- A color from the settings is the whole aircraft's.
    e.face_colors = not config.colors[e.id] and a.face_colors or nil
    return e
end

-- Modules of the aircraft other plugins bring, in the order brought.
local brought = {}

-- The aircraft in the config, in its order, then those brought; each
-- module once, and of two with one id the first.
local function fleet()
    local list, seen, ids, out = {}, {}, {}, {}
    for _, id in ipairs(config.leave_out) do
        out[id] = true
    end
    local function add(module, own)
        if seen[module] or not own and out[id_of(module)] then return end
        seen[module] = true
        local taken = ids[id_of(module)]
        if taken then return warn(module, "its id is " .. taken .. "'s too") end
        local e = entry(module)
        if e then
            ids[e.id] = module
            list[#list + 1] = e
        end
    end
    for _, module in ipairs(config.aircraft) do
        add(module, true)
    end
    for _, module in ipairs(brought) do
        add(module, false)
    end
    return list
end

local function find(id)
    for _, e in ipairs(fleet()) do
        if e.id == id then return e end
    end
end

-- The id of the aircraft last flown in this session.
local last = nil

local function default()
    if config.default then
        local e = find(config.default)
        if e then return e end
        warn("default", "no aircraft " .. tostring(config.default))
    end
    return last and find(last) or find("airliner") or fleet()[1]
end

-- Let go of the aircraft's height, and come back within the map's zoom range.
local RELEASE = { alt = false, zoom = 16 }

local state = nil ---@type table?
local keys = {}
-- Whether the look swings back by itself; *Flight: look back* turns it.
local look_back = true

-- Other plugins' functions, by handle: each step of the flight, and each
-- start, switch and end.
local watchers = { step = {}, change = {} }

local function watch(list, fn)
    if type(fn) ~= "function" then error("expects a function, got " .. type(fn), 3) end
    local h = {}
    function h.remove() list[h] = nil end
    list[h] = fn
    return h
end

-- A watcher that raises is dropped, so it cannot stop the flight.
local function tell(list, ...)
    local all = {}
    for h, fn in pairs(list) do
        all[#all + 1] = { h, fn }
    end
    for _, w in ipairs(all) do
        if list[w[1]] then
            local ok, err = pcall(w[2], ...)
            if not ok then
                list[w[1]] = nil
                ttymap.notify("Flight: a watcher failed and was dropped: " .. tostring(err), { level = "error" })
            end
        end
    end
end

local function metres(a, b)
    local r = 6378137 + math.max(0, (a.alt + b.alt) / 2)
    local north = math.rad(b.lat - a.lat) * r
    local east = math.rad((b.lon - a.lon + 180) % 360 - 180) * r * math.cos(math.rad(a.lat))
    return math.sqrt(north * north + east * east + (b.alt - a.alt) ^ 2)
end

-- What other plugins see of the aircraft at pose `p`, `dt` seconds after the last.
local function report(s, p, dt)
    local e = s.kind
    local before = s.flight or s.started
    return {
        id = e.id,
        name = e.aircraft.name,
        span = e.span,
        lon = p.lon,
        lat = p.lat,
        alt = p.alt,
        heading = p.heading % 360,
        pitch = p.pitch,
        roll = p.roll,
        speed = before and dt > 0 and metres(before, p) / dt or 0,
        dt = dt,
    }
end

local function unbind()
    for _, k in ipairs(keys) do
        k:remove()
    end
    keys = {}
end

-- Notify `text` under the title of aircraft `a`, "Flight" if it has none.
local function say(a, text) ttymap.notify((a.title or "Flight") .. ": " .. text) end

-- `yielded` when another camera move ended the flight: the follower's
-- release has already set the camera, before that move.
local function stop(reason, yielded)
    if not state then return end
    local s = state
    state = nil
    unbind()
    s.tick:remove()
    if s.model then s.model:remove() end
    flame.clear(s.flame)
    splash.clear(s.splash)
    if s.follower:active() then s.follower:stop() end
    if not yielded then ttymap.map.set_camera(RELEASE) end
    say(s.kind.aircraft, reason or "off")
    tell(watchers.change, nil)
end

local function shape_for(frame, s, eye_m)
    local a = s.kind.aircraft
    local eye = frame:eye()
    if not a.far or not eye then return "shape" end
    local f = frame:area_width() / (2 * math.tan(math.rad(eye.fov / 2)))
    return a.span * f / eye_m * 2 < FAR_DOTS and "far" or "shape"
end

local function place(s, frame, p)
    if s.cockpit then
        if s.model then
            s.model:remove()
            s.model = nil
        end
        return
    end
    local want = shape_for(frame, s, s.kind.aircraft.chase[s.chase])
    if s.model and want ~= s.shape then
        s.model:remove()
        s.model = nil
    end
    if not s.model then
        s.shape = want
        local ok, model = pcall(ttymap.map.add_model, {
            segments = s.kind.aircraft[want],
            color = s.kind.color,
            sea = true,
            faces = want == "shape" and s.kind.aircraft.faces or nil,
            face_colors = want == "shape" and s.kind.aircraft.faces and s.kind.face_colors or nil,
            lon = p.lon,
            lat = p.lat,
            alt = p.alt,
            heading = p.heading,
            pitch = p.pitch,
            roll = p.roll,
        })
        s.model = ok and model
            or error(
                (config.colors[s.kind.id] and "opts.tps.colors." .. s.kind.id .. ": " or "")
                    .. tostring(model):gsub("^runtime error: ", ""),
                0
            )
    else
        s.model:set({ lon = p.lon, lat = p.lat, alt = p.alt, heading = p.heading, pitch = p.pitch, roll = p.roll })
    end
end

-- Degrees down the middle of the chase camera's view looks, standing
-- `back` m behind the aircraft along `heading` and `rise` m over it:
-- nearest `want` that keeps the turned aircraft `MARGIN` cells inside
-- the map's top and bottom; where it cannot, nearest `want` that cuts
-- off both its ends.
local function fit(frame, s, p, back, rise, heading, want)
    local eye = frame:eye()
    if not eye then return want end
    local f = frame:area_width() / math.tan(math.rad(eye.fov / 2))
    local half = math.deg(math.atan(2 * frame:area_height() - 4 * MARGIN, f))
    local sr, cr = math.sin(math.rad(p.roll)), math.cos(math.rad(p.roll))
    local sp, cp = math.sin(math.rad(p.pitch)), math.cos(math.rad(p.pitch))
    local d = math.rad(p.heading - heading)
    local sd, cd = math.sin(d), math.cos(d)
    local lo, hi = -math.huge, math.huge
    for _, c in ipairs(s.kind.corners) do
        local x = c[1] * cr + c[3] * sr
        local z = -c[1] * sr + c[3] * cr
        local y = c[2] * cp - z * sp
        z = c[2] * sp + z * cp
        y = -x * sd + y * cd
        local down = math.deg(math.atan(rise - z, back + y))
        lo, hi = math.max(lo, down - half), math.min(hi, down + half)
    end
    if lo > hi then
        lo, hi = hi, lo
    end
    return math.max(lo, math.min(want, hi))
end

-- Metres of the `run` wanted back along `bearing` from `lon, lat` at `alt`
-- that an eye can stand clear of the buildings, ROOM m short of a wall. A
-- deck is none: `stand` puts the eye over or under it.
local ROOM, DECK_CLEAR = 2, 0.5
local function room(lon, lat, alt, bearing, run, rise)
    local gone = 0
    for _ = 1, 8 do
        local slon, slat = move(lon, lat, bearing, gone)
        local line = alt + rise * gone / run
        local d, top = ttymap.world.wall(slon, slat, line, bearing, run - gone, { width = 2 * ROOM })
        if not d then return run end
        gone = gone + d
        local dlon, dlat = move(lon, lat, bearing, gone)
        local deck = ttymap.world.deck(dlon, dlat, top + DECK_CLEAR)
        if not deck or math.abs(deck - top) > DECK_CLEAR then return math.max(0, gone - ROOM) end
        gone = gone + 1
        if gone >= run then return run end
    end
    return math.max(0, gone - ROOM)
end

-- The tops of the decks at `lon, lat`, highest first.
local function decks(lon, lat)
    local tops, top = {}, ttymap.world.deck(lon, lat)
    while top and #tops < 4 do
        tops[#tops + 1] = top
        top = ttymap.world.deck(lon, lat, top - 0.01)
    end
    return tops
end

-- What an eye `back` m behind `at` along `heading` stands on and under,
-- followed from the aircraft in steps of at least STEP m, at most STEPS:
-- the floor is the ground, roof or deck nearest in height to the one
-- before, a deck only where its slab is not over that; the ceiling the
-- underside of a deck over the aircraft, nearest the one before while it
-- goes on. There, below the ceiling, whatever the eye at `alt` is over
-- is floor too.
local STEP, STEPS = 2, 16
local function stand(at, heading, back, alt)
    local fallback = ttymap.world.elevation(at.lon, at.lat) or 0
    local floor, ceiling = at.alt, nil
    local n = math.min(STEPS, math.ceil(back / STEP))
    local all
    for i = 0, n do
        local lon, lat = move(at.lon, at.lat, heading, n > 0 and -back * i / n or 0)
        local ground, roof, tops =
            ttymap.world.elevation(lon, lat) or fallback, ttymap.world.roof(lon, lat), decks(lon, lat)
        local best = ground
        if roof and math.abs(roof - floor) < math.abs(best - floor) then best = roof end
        for _, t in ipairs(tops) do
            if t - plane.DECK_DEPTH <= floor and math.abs(t - floor) < math.abs(best - floor) then best = t end
        end
        local over
        for _, t in ipairs(tops) do
            local u = t - plane.DECK_DEPTH
            if u > best then
                if i == 0 and u > at.alt and (not over or u < over) then over = u end
                if i > 0 and ceiling and (not over or math.abs(u - ceiling) < math.abs(over - ceiling)) then
                    over = u
                end
            end
        end
        floor, ceiling = best, over
        all = { ground, roof or ground, table.unpack(tops) }
    end
    ceiling = ceiling or math.huge
    for _, h in ipairs(all) do
        if h <= alt and h < ceiling then floor = math.max(floor, h) end
    end
    return floor, ceiling
end

-- What the camera turns round, at what distance, from which heading,
-- how many degrees down at it it wants to look, and how far down the
-- view it puts it. In the cockpit it
-- turns round the aircraft's eye at no distance, so it looks out from
-- there. An aircraft with `look` aims it; else it swings behind the
-- aircraft, looks down past the horizon high up, and the look keys turn
-- and tilt it, in the cockpit with the nose. A `level` aircraft's cockpit
-- looks level with its nose, the horizon in the middle of the view.
local function aim(s, p, dt)
    local a = s.kind.aircraft
    local at, dist = { lon = p.lon, lat = p.lat, alt = p.alt }, a.chase[s.chase]
    if s.cockpit then
        at.lon, at.lat = move(p.lon, p.lat, p.heading, a.eye[1])
        at.alt, dist = p.alt + a.eye[2], 0
    end
    if a.look then
        local heading, pitch = a.look(s.craft)
        return at, dist, heading, 90 - pitch, 0.5
    end
    if s.cockpit or not s.cam_heading then s.cam_heading = p.heading end
    local k = 1 - math.exp(-math.min(dt, 0.2) / SWING)
    local d = (p.heading - s.cam_heading + 180) % 360 - 180
    s.cam_heading = (s.cam_heading + d * k) % 360
    local base = base_look_down(p.alt - (ttymap.world.elevation(p.lon, p.lat) or 0))
    local down, row = base - s.tilt, ROW
    if s.cockpit and a.level then
        down, row = -s.tilt - p.pitch, 0.5
    elseif s.cockpit then
        down = down - p.pitch
        -- No aircraft to leave room for: looking down for the earth, the
        -- cockpit comes to put it in the middle.
        row = ROW + (0.5 - ROW) * (base - LOOK_DOWN) / (FAR_DOWN - LOOK_DOWN)
    else
        local w = s.wet or 0
        s.wet = w + ((s.splash.e or 0) - w) * (1 - math.exp(-math.min(dt, 0.2) / WET_EASE))
        local high = p.alt - math.max(ttymap.world.elevation(p.lon, p.lat) or 0, 0)
        down, row = down + WET_DOWN * s.wet, row + (WET_ROW - row) * s.wet
        dist = dist + (math.max(WET_BACK * high, dist) - dist) * s.wet
        -- No lower than LOOK_UP degrees under the aircraft.
        s.lift_most = math.max(0, down + LOOK_UP)
        down = down - math.min(s.lift, s.lift_most)
    end
    return at, dist, (s.cam_heading + s.turn) % 360, math.min(math.max(80, base), down), row
end

-- In orbit the chase camera stands lower and looks higher while the
-- picked satellite is ahead, within FOLLOW m and over AIM_ROW of the way
-- down the view: it keeps it there, unless the look keys turn the look
-- or tilt it down, or it would have to look more than LOOK_UP degrees up
-- at the aircraft.
local FOLLOW, AIM_ROW = 1000000, 0.2
local function lift(s, frame, lon, lat, alt, heading, down, dt)
    local want = 0
    local e, n, u
    if s.craft.moves == plane and s.turn == 0 and s.tilt >= 0 then
        e, n, u = plane.sight(s.craft, lon, lat, alt)
    end
    ---@cast n number set with e
    ---@cast u number set with e
    local eye = frame:eye()
    local h = math.rad(heading)
    if eye and e and e * math.sin(h) + n * math.cos(h) > 0 and math.sqrt(e * e + n * n + u * u) < FOLLOW then
        local f = frame:area_width() / math.tan(math.rad(eye.fov / 2))
        local top = down - math.deg(math.atan((0.5 - AIM_ROW) * 4 * frame:area_height(), f))
        local below = -math.deg(math.atan(u, math.sqrt(e * e + n * n)))
        want = math.max(0, s.lift + top - below)
        -- Where no look up brings it in, the line says where it is.
        if want > s.lift_most then want = 0 end
    end
    s.lift = s.lift + (want - s.lift) * (1 - math.exp(-math.min(dt, 0.2) / SWING))
end

-- The camera: it turns round what `aim` gives at its distance, comes in
-- front of a wall behind, swings round over the ground and roofs where
-- it would stand below them, and looks back at the aircraft from where
-- it ends up, the aircraft as far down the view as `aim` says, lower or
-- higher only as far as keeps all of it in view.
local function chase(s, frame, p, dt)
    local at, dist, heading, down, row = aim(s, p, dt)
    local run = dist * math.cos(math.rad(down))
    if run > 0 then
        local up = dist * math.sin(math.rad(down))
        local pull = math.max(MIN_PULL, room(at.lon, at.lat, at.alt, heading + 180, run, up) / run)
        -- In over PULL_IN seconds to keep out of a wall, back out over PULL_OUT.
        local tau = s.pull and pull < s.pull and PULL_IN or PULL_OUT
        s.pull = s.pull and s.pull + (1 - math.exp(-math.min(dt, 0.2) / tau)) * (pull - s.pull) or pull
        dist = dist * s.pull
    end
    local back, rise = dist * math.cos(math.rad(down)), dist * math.sin(math.rad(down))
    -- No higher over what the aircraft is on than its own eye needs.
    local clear = math.max(0, math.min(EYE_CLEAR, at.alt - stand(at, heading, 0, at.alt)))
    local lon, lat = move(at.lon, at.lat, heading, -back)
    local under, top = stand(at, heading, back, at.alt + rise)
    if at.alt + rise < under + clear then
        rise = math.min(dist, under + clear - at.alt)
        back = math.sqrt(dist * dist - rise * rise)
        lon, lat = move(at.lon, at.lat, heading, -back)
        under, top = stand(at, heading, back, at.alt + rise)
    end
    local eye_alt = math.min(math.max(at.alt + rise, under + clear), top - DECK_CLEAR)
    if dist > 0 then down = math.deg(math.atan(eye_alt - at.alt, back)) end
    local eye = frame:eye()
    if eye then
        local f = frame:area_width() / math.tan(math.rad(eye.fov / 2))
        down = down - math.deg(math.atan((row - 0.5) * 4 * frame:area_height(), f))
    end
    if not s.cockpit then
        down = fit(frame, s, p, back, eye_alt - p.alt, heading, down)
        lift(s, frame, lon, lat, eye_alt, heading, down, dt)
    end
    s.follower:set({
        lon = lon,
        lat = lat,
        alt = eye_alt,
        sea = true,
        eye = true,
        heading = heading,
        pitch = math.max(0, math.min(150, 90 - down)),
        mode = "3d",
    })
end

local function hud(s, frame, dt)
    local a = s.kind.aircraft
    local view = s.cockpit and (a.eye_name or "cockpit") or string.format("cam %d m", a.chase[s.chase])
    if config.dials and frame:show_ui() and dials.draw(s.dials, frame, a, s.craft, s.flight, view, dt) then return end
    frame:text_anchored("bottom-left", 1, a.hud(s.craft) .. "  " .. view, "accent")
end

-- A look key of `axis` and `sign` (+1 right, up) went down where releases come.
local function look_down(l, sign)
    if l.down[sign] then return end
    l.down[sign] = true
    l.sign, l.age = sign, 0
end

-- The other key takes over if it is down; a tap finishes its step.
local function look_up(l, sign)
    if not l.down[sign] then return end
    l.down[sign] = nil
    if l.down[-sign] then
        l.sign, l.age = -sign, LOOK_TAP
    end
end

-- Degrees `l` moves the look in `dt` seconds.
local function looked(l, rate, dt)
    local by = 0
    if l.sign ~= 0 then
        local before = l.age
        l.age = l.age + dt
        local slow = math.max(0, math.min(l.age, LOOK_TAP) - before)
        local fast = next(l.down) and math.max(0, l.age - math.max(before, LOOK_TAP)) or 0
        by = l.sign * (slow * LOOK_STEP / LOOK_TAP + fast * rate)
        if l.age >= LOOK_TAP and not next(l.down) then l.sign = 0 end
    end
    if l.queued ~= 0 then
        local q = l.queued * (1 - math.exp(-math.min(dt, 0.2) / LOOK_EASE))
        if math.abs(l.queued - q) < 0.05 then q = l.queued end
        l.queued = l.queued - q
        by = by + q
    end
    return by
end

local function look(s, dt)
    local looking = false
    for axis, spec in pairs(LOOK) do
        local l = s.look[axis]
        local by = looked(l, spec.rate, dt)
        if by ~= 0 or next(l.down) then
            looking = true
            if axis == "turn" then
                s.turn = (s.turn + by + 180) % 360 - 180
            else
                s.tilt = clamp_tilt(s.tilt + by)
            end
        end
    end
    if looking then
        s.dragged, s.back = s.clock, false
    end
end

local function tick(frame, dt)
    local s = state
    if not s then return end
    local a = s.kind.aircraft
    local new = not s.craft
    if new then
        local at = s.from
        if at then
            at.ground = ttymap.world.elevation(at.lon, at.lat) or 0
        else
            -- Wait for the 3D frame to know the ground here, a few seconds at most.
            s.wait = s.wait + dt
            local ground = frame:camera().mode == "3d" and ttymap.world.elevation(s.lon, s.lat)
            if not ground and s.wait < GROUND_WAIT then
                s.follower:set({ lon = s.lon, lat = s.lat, mode = "3d" })
                return
            end
            at = { lon = s.lon, lat = s.lat, heading = s.heading, ground = ground or 0 }
        end
        s.craft = a.start(at, s.old)
        s.from, s.old = nil, nil
        -- So the first step's speed is measured too.
        s.started = a.pose(s.craft)
    end
    local notice = a.step(s.craft, dt, ttymap.world.elevation, frame)
    if notice then say(a, notice) end
    if s.craft.ended then
        stop(s.craft.ended)
        return
    end
    s.clock = s.clock + dt
    look(s, dt)
    if s.back or look_back and s.clock - s.dragged > LOOK_HOLD then
        local k = math.exp(-math.min(dt, 0.2) / SWING)
        s.turn, s.tilt = s.turn * k, s.tilt * k
        if math.abs(s.turn) < 0.01 and math.abs(s.tilt) < 0.01 then
            s.turn, s.tilt, s.back = 0, 0, false
        end
    end
    local p = a.pose(s.craft)
    place(s, frame, p)
    chase(s, frame, p, dt)
    s.flight = report(s, p, dt)
    -- No flame without the aircraft it comes from.
    if config.afterburner and a.exhaust and not s.cockpit then
        flame.step(s.flame, a.exhaust, p, s.flight.speed, dt)
    else
        flame.clear(s.flame)
    end
    splash.step(s.splash, p, s.flight.speed, s.kind.span, dt)
    hud(s, frame, dt)
    if new then tell(watchers.change, s.flight) end
    tell(watchers.step, s.flight, frame)
end

local function bind(id, key, label, fn, on_release)
    keys[#keys + 1] = ttymap.register_keybind({
        id = id,
        key = key,
        label = label,
        invoke = fn,
        on_release = on_release,
    })
end

-- The keys of these built-in map actions, by action.
local function map_keys()
    local by_id = {}
    for _, row in ipairs(ttymap.keymap.list()) do
        if row.builtin then by_id[row.id] = row.keys end
    end
    return by_id
end

-- The camera ladder: 0 is the aircraft's own eye, 1.. the chase distances.
local function step_camera(s, by)
    local at = math.max(0, math.min(#s.kind.aircraft.chase, (s.cockpit and 0 or s.chase) + by))
    s.cockpit = at == 0
    if at > 0 then s.chase = at end
end

local function controls(s)
    local from_map = map_keys()
    local function take(id, label, actions, fn, on_release)
        local list = {}
        for _, action in ipairs(actions) do
            for _, key in ipairs(from_map[action] or {}) do
                list[#list + 1] = key
            end
        end
        if #list > 0 then bind(id, list, label, fn, on_release) end
    end
    local taken = {}
    for _, k in ipairs(s.kind.aircraft.keys) do
        for _, action in ipairs(k.map or {}) do
            taken[action] = true
        end
    end
    local function look_key(id, label, action, axis, sign)
        if taken[action] then return end
        local l = s.look[axis]
        take(id, label, { action }, function()
            if ttymap.keymap.releases() then
                look_down(l, sign)
            else
                l.queued = l.queued + sign * LOOK_STEP
            end
        end, function() look_up(l, sign) end)
    end
    look_key("tps_look_left", "Flight: look left", "rotate_left", "turn", -1)
    look_key("tps_look_right", "Flight: look right", "rotate_right", "turn", 1)
    look_key("tps_look_up", "Flight: look up", "pitch_up", "tilt", 1)
    look_key("tps_look_down", "Flight: look down", "pitch_down", "tilt", -1)
    if not s.kind.aircraft.look then
        bind("tps_look_back", { "v" }, "Flight: look behind the aircraft", function()
            for _, l in pairs(s.look) do
                l.queued = 0
            end
            s.back = true
        end)
    end
    for _, k in ipairs(s.kind.aircraft.keys) do
        local press = function()
            if s.craft then k.press(s.craft) end
        end
        local release = k.release and function()
            if s.craft then k.release(s.craft) end
        end
        if k.map then
            take(k.id, k.label, k.map, press, release)
        else
            bind(k.id, k.key, k.label, press, release)
        end
    end
    take("tps_closer", "Flight: camera closer, then cockpit", { "zoom_in" }, function() step_camera(s, -1) end)
    take("tps_farther", "Flight: camera farther", { "zoom_out" }, function() step_camera(s, 1) end)
end

-- The wheel steps the camera ladder once a swipe; a drag looks around,
-- or goes to an aircraft that aims its own camera.
local function mouse(s, m)
    if m.wheel then
        if s.clock - s.wheeled > WHEEL_GAP then step_camera(s, -m.wheel) end
        s.wheeled = s.clock
        return
    end
    local drag = s.kind.aircraft.drag
    if drag then
        if s.craft then drag(s.craft, m.turn, m.tilt) end
        return
    end
    s.dragged, s.back = s.clock, false
    s.turn = (s.turn + m.turn + 180) % 360 - 180
    s.tilt = clamp_tilt(s.tilt + m.tilt)
end

local function chase_start(a) return math.min(a.chase_start or 1, #a.chase) end

-- Fly the aircraft of entry `e` from where the map is centred.
local function start(e)
    if state then stop() end
    local cam = ttymap.map.camera()
    local s = {
        kind = e,
        wait = 0,
        chase = chase_start(e.aircraft),
        cockpit = false,
        lon = cam.lon,
        lat = cam.lat,
        heading = cam.heading,
        clock = 0,
        turn = 0,
        tilt = 0,
        lift = 0,
        lift_most = 0,
        dragged = -math.huge,
        wheeled = -math.huge,
        back = false,
        look = {},
        dials = dials.new(),
        flame = flame.new(),
        splash = splash.new(),
    }
    s.follower = ttymap.map.follow({
        on_cancel = function() stop("yielded to the map", true) end,
        on_mouse = function(m) mouse(s, m) end,
        release = RELEASE,
    })
    for axis in pairs(LOOK) do
        s.look[axis] = { sign = 0, age = 0, down = {}, queued = 0 }
    end
    state = s
    last = e.id
    s.tick = ttymap.on_tick(tick)
    controls(s)
    if e.aircraft.hint then say(e.aircraft, e.aircraft.hint) end
end

-- Fly on as entry `e` from where the aircraft is.
local function switch(e)
    local s = state
    ---@cast s -nil only called while flying
    local before = s.kind.aircraft
    if s.craft then
        local p = before.pose(s.craft)
        s.from = { lon = p.lon, lat = p.lat, alt = p.alt, heading = p.heading }
        s.old, s.craft = s.craft, nil
    end
    s.kind = e
    s.chase = chase_start(e.aircraft)
    last = e.id
    if s.model then
        s.model:remove()
        s.model = nil
    end
    flame.clear(s.flame)
    if e.aircraft.keys ~= before.keys then
        unbind()
        controls(s)
    end
    say(e.aircraft, e.aircraft.name)
end

-- The list's Enter: stop the aircraft of `e` if it flies, switch to it
-- if another flies, or start it.
local function choose(e)
    local flying = state and state.kind
    if flying and flying ~= e then
        switch(e)
    elseif flying then
        stop()
    else
        start(e)
    end
end

local M = {}

-- The aircraft flying, as `on_step` gives it, or nil.
function M.current() return state and state.flight end

-- `fn(flight, frame)` each frame the aircraft moves, from the flight's own
-- tick: `flight.dt` is the step it moved by.
function M.on_step(fn) return watch(watchers.step, fn) end

-- `fn(flight)` when a flight starts or switches aircraft, `fn(nil)` when it ends.
function M.on_change(fn) return watch(watchers.change, fn) end

-- Fly aircraft `id` from `at`: { lon, lat, alt, heading, speed, pitch,
-- orbit }, all but lon and lat optional.
function M.fly(id, at)
    local e = find(id)
    if not e then error("no aircraft " .. tostring(id), 2) end
    start(e)
    state.from = {
        lon = at.lon,
        lat = at.lat,
        alt = at.alt,
        heading = at.heading or 0,
        speed = at.speed,
        pitch = at.pitch,
        orbit = at.orbit,
    }
end

local fleet_on = false

--- Add aircraft module `module` to the fleet, after the user's, as
--- another plugin's own; loaded only when the fleet is listed.
function M.bring(module)
    for _, m in ipairs(brought) do
        if m == module then return end
    end
    brought[#brought + 1] = module
end

function M.setup(opts)
    config = options.merge(DEFAULTS, opts)
    look_back = config.look_back
    if not fleet_on then
        fleet_on = true
        require("plugin.tps.fleet").setup(find, M.current)
    end

    ttymap.register_keybind({
        id = "tps",
        key = "f",
        label = "Fly the default aircraft, or stop",
        invoke = function()
            if state then
                stop()
            else
                local e = default()
                if e then start(e) end
            end
        end,
    })

    ttymap.register_palette_command({
        label = "Fly",
        invoke = function()
            local all = fleet()
            local by_f = default()
            local rows = all
            ttymap.palette.open({
                prompt = "fly> ",
                filter = function(query)
                    query = query:lower()
                    rows = {}
                    for _, e in ipairs(all) do
                        if e.aircraft.name:lower():find(query, 1, true) then rows[#rows + 1] = e end
                    end
                end,
                items = function()
                    local out = {}
                    for i, e in ipairs(rows) do
                        local hint = state and state.kind == e and "flying" or e == by_f and "f" or ""
                        out[i] = { label = e.aircraft.name, hint = hint }
                    end
                    return out
                end,
                execute = function(idx)
                    if rows[idx] then choose(rows[idx]) end
                end,
            })
        end,
    })

    ttymap.register_palette_command({
        label = "Flight: look back",
        invoke = function()
            look_back = not look_back
            ttymap.notify("Flight: look back " .. (look_back and "on" or "off"))
        end,
    })
end

return M
