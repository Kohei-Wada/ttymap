-- tps — fly an aircraft over the 3D map, with the camera chasing it.
--
-- `f` flies the default aircraft where the map is centred, in 3D, and
-- stops whatever flies. `:` *Fly* lists the aircraft that fly: Enter
-- flies one, switches to it in flight, or stops the one flying. While one flies,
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
local dials = require("plugin.tps.dials")
local flame = require("plugin.tps.flame")
local splash = require("plugin.tps.splash")
local hangar = require("plugin.tps.hangar")
local camera = require("plugin.tps.camera")
local plane = require("plugin.tps.plane")

-- Seconds to wait for the ground under the start to load.
local GROUND_WAIT = 3
-- Below this many dots across, an aircraft with a `far` drawing draws it.
local FAR_DOTS = 14

-- A step over this many times the aircraft's top speed is a jump, not a speed.
local JUMP = 2
-- A frame this long, and this many times the one before, is a pause the aircraft did not move through.
local PAUSE, PAUSE_RATIO = 0.5, 4

-- Seconds without a wheel notch that end a swipe; a swipe steps the camera once.
local WHEEL_GAP = 0.25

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

local known = hangar.new()

local function fleet() return hangar.fleet(known, config) end

local function find(id) return hangar.find(known, config, id) end

-- The id of the aircraft last flown in this session.
local last = nil

local function default() return hangar.default(known, config, last) end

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

-- The top speed of aircraft `a` at `alt` metres, in m/s.
local function top(a, alt)
    local h = a.handling
    if type(h) == "table" and type(h.max_speed) == "number" and h.max_speed > 0 then return plane.top(h, alt) end
    return dials.top_kmh(a) / 3.6
end

-- The speed from pose `before` to `p` in `dt`; the last one where the
-- aircraft was put somewhere else or the frame was a pause.
local function speed(s, before, p, dt, prev)
    if not before or dt <= 0 then return 0 end
    local held = prev and prev.speed or 0
    if prev and dt > PAUSE and dt > PAUSE_RATIO * prev.dt then return held end
    local v = metres(before, p) / dt
    if v > JUMP * top(s.kind.aircraft, math.max(before.alt, p.alt)) then return held end
    return v
end

-- What other plugins see of the aircraft at pose `p`, `dt` seconds after
-- the last; `new` in the first step of an aircraft started or switched to.
local function report(s, p, dt, new)
    local e = s.kind
    local prev = not new and s.flight or nil
    local before = prev or s.started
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
        speed = speed(s, before, p, dt, prev),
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
    if s.cockpit or s.camera.inside then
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
            shadow = true,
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

local function hud(s, frame, dt)
    local a = s.kind.aircraft
    local view = s.cockpit and (a.eye_name or "cockpit") or string.format("cam %d m", a.chase[s.chase])
    if config.dials and frame:show_ui() and dials.draw(s.dials, frame, a, s.craft, s.flight, view, dt) then return end
    frame:text_anchored("bottom-left", 1, a.hud(s.craft) .. "  " .. view, "accent")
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
    camera.look(s.camera, s.clock, dt, look_back)
    local p = a.pose(s.craft)
    local view = camera.chase(s.camera, s.kind, s.craft, s.cockpit, s.chase, frame, p, dt)
    place(s, frame, p)
    s.follower:set(view)
    s.flight = report(s, p, dt, new)
    -- No flame without the aircraft it comes from.
    if config.afterburner and a.exhaust and not s.cockpit and not s.camera.inside then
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
        take(
            id,
            label,
            { action },
            function() camera.press(s.camera, axis, sign) end,
            function() camera.release(s.camera, axis, sign) end
        )
    end
    look_key("tps_look_left", "Flight: look left", "rotate_left", "turn", -1)
    look_key("tps_look_right", "Flight: look right", "rotate_right", "turn", 1)
    look_key("tps_look_up", "Flight: look up", "pitch_up", "tilt", 1)
    look_key("tps_look_down", "Flight: look down", "pitch_down", "tilt", -1)
    if not s.kind.aircraft.look then
        bind("tps_look_back", { "v" }, "Flight: look behind the aircraft", function() camera.behind(s.camera) end)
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
    camera.drag(s.camera, s.clock, m.turn, m.tilt)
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
        wheeled = -math.huge,
        camera = camera.new(),
        dials = dials.new(),
        flame = flame.new(),
        splash = splash.new(),
    }
    s.follower = ttymap.map.follow({
        on_cancel = function() stop("yielded to the map", true) end,
        on_mouse = function(m) mouse(s, m) end,
        release = RELEASE,
    })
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
function M.bring(module) hangar.bring(known, module) end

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
        id = "tps_fly",
        label = "Fly",
        invoke = function()
            local all = {}
            for _, e in ipairs(fleet()) do
                if e.aircraft.flies ~= false then all[#all + 1] = e end
            end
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
        id = "tps_look_back_toggle",
        label = "Flight: look back",
        invoke = function()
            look_back = not look_back
            ttymap.notify("Flight: look back " .. (look_back and "on" or "off"))
        end,
    })
end

return M
