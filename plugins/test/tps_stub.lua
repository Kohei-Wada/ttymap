-- Stand-ins for the flight's tests: each function sets the globals its
-- part of the tests reads, in the ttymap a test runs in.
local M = {}

function M.prelude()
    flight = require "plugin.tps.plane"
    AIRLINER = require("plugin.tps.aircraft.airliner").handling
    FIGHTER = require("plugin.tps.aircraft.fighter").handling
    SHUTTLE = require("plugin.tps.aircraft.shuttle").handling
    near = function(a, b, eps) assert(math.abs(a - b) < (eps or 1e-6), a .. " ~= " .. b) end
    -- Metres north and east of where it started.
    function offset(p, lon, lat)
        local north = math.rad(p.lat - lat) * 6378137
        local east = math.rad(p.lon - lon) * 6378137 * math.cos(math.rad(lat))
        return north, east
    end
    function fly(p, seconds, ground)
        local pushed = false
        for _ = 1, math.floor(seconds * 10 + 0.5) do
            pushed = flight.step(p, 0.1, ground) or pushed
        end
        return pushed
    end
end

function M.iss()
    -- `beside_iss(t, free)`: the ISS at `t` on a fixed TLE, and a shuttle
    -- there flying as it does over the ground, in orbit unless `free`; `apart(p, t)`: metres between
    -- the shuttle and the ISS at `t`.
    ISS = ttymap.sgp4.parse_tle([[ISS (ZARYA)
1 25544U 98067A   26331.91134031  .00003140  00000+0  63767-4 0  9997
2 25544  51.6314 209.8520 0007387  72.3375 287.8420 15.49635013597133]])
    -- An hour after the TLE's epoch.
    T = 1795816339 + 3600
    local A, E2 = 6378137, (2 - 1 / 298.257223563) / 298.257223563
    function xyz(lon, lat, alt)
        local l, f = math.rad(lon), math.rad(lat)
        local n = A / math.sqrt(1 - E2 * math.sin(f) ^ 2)
        return {
            (n + alt) * math.cos(f) * math.cos(l),
            (n + alt) * math.cos(f) * math.sin(l),
            (n * (1 - E2) + alt) * math.sin(f),
        }
    end
    function iss(t)
        local q = ttymap.sgp4.propagate(ISS, t)
        return xyz(q.lon, q.lat, q.alt), q
    end
    function beside_iss(t, free)
        local a, b = iss(t - 0.5), iss(t + 0.5)
        local _, q = iss(t)
        local l, f = math.rad(q.lon), math.rad(q.lat)
        local v = { b[1] - a[1], b[2] - a[2], b[3] - a[3] }
        local ve = -math.sin(l) * v[1] + math.cos(l) * v[2]
        local vn = -math.sin(f) * math.cos(l) * v[1] - math.sin(f) * math.sin(l) * v[2] + math.cos(f) * v[3]
        local vu = math.cos(f) * math.cos(l) * v[1] + math.cos(f) * math.sin(l) * v[2] + math.sin(f) * v[3]
        local flat = math.sqrt(ve * ve + vn * vn)
        local p =
            flight.new(SHUTTLE, q.lon, q.lat, q.alt, math.deg(math.atan(ve, vn)), math.sqrt(flat * flat + vu * vu))
        p.pitch = math.deg(math.atan(vu, flat))
        p.pitch_in = p.pitch
        if not free then assert(flight.toggle(p) == nil) end
        return p
    end
    function apart(p, t)
        local a, b = xyz(p.lon, p.lat, p.alt), iss(t)
        return math.sqrt((a[1] - b[1]) ^ 2 + (a[2] - b[2]) ^ 2 + (a[3] - b[3]) ^ 2)
    end
end

function M.plugin()
    -- The plugin against stub map and keymap: the keys it binds while a
    -- flight runs, and where the follower puts the camera.
    -- The parts of the chrome the flight held in this tick.
    held = {}
    package.loaded["ttymap.chrome"] = {
        hold = function(part) held[part] = true end,
        held = function() return false end,
    }
    map_keys = {
        { id = "pan_left", keys = { "h", "Left" }, builtin = true },
        { id = "pan_right", keys = { "l", "Right" }, builtin = true },
        { id = "pan_up", keys = { "k", "Up" }, builtin = true },
        { id = "pan_down", keys = { "j", "Down" }, builtin = true },
        { id = "zoom_in", keys = { "a", "+" }, builtin = true },
        { id = "zoom_out", keys = { "z", "-" }, builtin = true },
        { id = "rotate_left", keys = { "<" }, builtin = true },
        { id = "rotate_right", keys = { ">" }, builtin = true },
        { id = "pitch_up", keys = { "(" }, builtin = true },
        { id = "pitch_down", keys = { ")" }, builtin = true },
        { id = "north_up", keys = { "n" }, builtin = true },
    }
    ttymap.keymap.list = function() return map_keys end
    bound = {}
    ttymap.register_keybind = function(spec)
        for _, k in ipairs(type(spec.key) == "table" and spec.key or { spec.key }) do
            assert(not bound[k], k .. " bound twice")
            bound[k] = spec
        end
        return {
            remove = function()
                for k, s in pairs(bound) do
                    if s == spec then bound[k] = nil end
                end
            end,
        }
    end
    commands = {}
    ttymap.register_palette_command = function(spec) commands[spec.label] = spec.invoke end
    ttymap.palette = { open = function(spec) palette = spec end }
    -- Open `:` Fly and press Enter on the row labelled `name`.
    function choose(name)
        commands["Fly"]()
        for i, row in ipairs(palette.items()) do
            if row.label == name then return palette.execute(i) end
        end
        error("no row " .. name)
    end
    ttymap.notify = function() end
    cam = { lon = 138.73, lat = 35.36, zoom = 12, heading = 0, pitch = 0, mode = "3d" }
    view = {
        camera = function() return cam end,
        elevation = function() return 1000 end,
        eye = function() return nil end,
        area_width = function() return 200 end,
        text_anchored = function() end,
        -- The line bottom left, as with `--no-ui`; the dials' tests turn the UI on.
        show_ui = function() return false end,
        -- Nothing is on the map area: no shadow is drawn unless a test says where.
        project = function() end,
    }
    -- The world answers as the stand-in frame does; nil where it has no answer.
    ttymap.world = setmetatable({}, {
        __index = function(_, k)
            return function(...)
                if view[k] then return view[k](view, ...) end
            end
        end,
    })
    ttymap.map = {
        camera = function() return cam end,
        follow = function(opts)
            follow_opts = opts
            return {
                set = function(_, t)
                    last_follow = t
                    for k, v in pairs(t) do
                        cam[k] = v
                    end
                end,
                active = function() return true end,
                stop = function() end,
            }
        end,
        add_model = function(spec)
            -- The afterburner, the splash's ages and the shadow are models of their own, by their colors.
            if spec.color == "#ff7a1a" then
                flame = spec
            elseif ({ ["#ffffff"] = 1, ["#dce9f7"] = 1, ["#a9c4ef"] = 1, river = 1 })[spec.color] then
                splashes[#splashes + 1] = spec
            elseif ({ ["#05070d"] = 1, ["#a4b0c4"] = 1 })[spec.color] then
                shadows[#shadows + 1] = spec
            else
                model = spec
            end
            return {
                set = function(_, t)
                    for k, v in pairs(t) do
                        spec[k] = v
                    end
                end,
                remove = function() spec.removed = true end,
            }
        end,
        set_camera = function(t) last_set = t end,
    }
    splashes, shadows = {}, {}
    local on_tick
    ttymap.on_tick = function(fn)
        on_tick = fn
        return { remove = function() on_tick = nil end }
    end
    clock = 0
    ttymap.now = function() return clock end
    function tick(dt)
        dt = dt or 0.1
        clock = clock + dt
        if on_tick then on_tick(view, dt) end
    end
    function press(key) bound[key].invoke() end
    function release(key)
        if bound[key] and bound[key].on_release then bound[key].on_release() end
    end
    releases = false
    ttymap.keymap.releases = function() return releases end
    -- Keys bound besides `f`, which is bound while nothing flies too.
    function flight_keys()
        local n = 0
        for k in pairs(bound) do
            if k ~= "f" then n = n + 1 end
        end
        return n
    end
    -- Metres from the chase camera to the aircraft, and degrees it looks down at it.
    function sight()
        local north = math.rad(model.lat - cam.lat) * 6378137
        local east = math.rad((model.lon - cam.lon + 180) % 360 - 180) * 6378137 * math.cos(math.rad(cam.lat))
        local flat = math.sqrt(north * north + east * east)
        local drop = cam.alt - model.alt
        return math.sqrt(flat * flat + drop * drop), math.deg(math.atan(drop, flat))
    end
    -- The chase camera's distance to the aircraft, to the metre.
    function distance() return math.floor(sight() + 0.5) end
    tps = require "plugin.tps"
end

function M.shuttle_up()
    -- `climb_shuttle(seconds)`: the shuttle flown from where it stands at
    -- full speed, nose up.
    function climb_shuttle(seconds, each)
        choose("Shuttle")
        tick()
        for _ = 1, 30 do
            press("k")
        end
        for _ = 1, math.floor(seconds / 0.2) do
            press("K")
            tick(0.2)
            if each then each() end
        end
    end
end

function M.look()
    function off() return (cam.heading - model.heading + 180) % 360 - 180 end
    function ticks(n)
        for _ = 1, n do
            tick()
        end
    end
end

function M.skim()
    -- `skim(name, ground, wet, key, seconds)`: `name`, with `key` held to
    -- the end of its speed range, pressed down with `J` onto ground `ground`
    -- m above sea that is water or not, for `seconds` at its floor, then let
    -- go for 5 s: the highest spray in metres over the water, the most
    -- faces at once, the farthest any came ahead of the aircraft and over
    -- it, the farthest behind it and the colors the spray took.
    function live()
        local n = 0
        for _, s in ipairs(splashes) do
            if not s.removed then n = n + 1 end
        end
        return n
    end
    function skim(name, ground, wet, key, seconds)
        view.elevation = function() return ground end
        view.water = function() return wet end
        splashes = {}
        choose(name)
        tick()
        for _ = 1, key and 60 or 0 do
            press(key)
        end
        local low, done = 0, nil
        local highest, most, ahead, over, behind, colors = 0, 0, -math.huge, -math.huge, 0, {}
        for _ = 1, 2000 do
            if not done then press("J") end
            tick()
            local f = tps.current()
            if f.alt < ground + flight.CLEARANCE + 1 then low = low + 0.1 end
            if not done and low >= seconds then done = clock end
            local now = 0
            local h = math.rad(f.heading)
            local fx, fy = math.sin(h), math.cos(h)
            for _, s in ipairs(splashes) do
                if not s.removed then
                    now = now + #(s.faces or {})
                    colors[s.color] = true
                    for _, c in ipairs(s.face_colors or {}) do
                        colors[c] = true
                    end
                    assert(s.unlit, "filled in its own color")
                    local north = math.rad(f.lat - s.lat) * 6378137
                    local east = math.rad(f.lon - s.lon) * 6378137 * math.cos(math.rad(s.lat))
                    for _, face in ipairs(s.faces or {}) do
                        for i = 1, #face, 3 do
                            local c = { face[i], face[i + 1], face[i + 2] }
                            local dx, dy = c[1] - east, c[2] - north
                            local along = dx * fx + dy * fy
                            ahead = math.max(ahead, along)
                            behind = math.max(behind, -along)
                            over = math.max(over, c[3] + s.alt - f.alt)
                            highest = math.max(highest, c[3] + s.alt - math.max(ground, 0))
                        end
                    end
                end
            end
            most = math.max(most, now)
            if done and clock - done > 5 then break end
        end
        assert(done, name .. " came down")
        for _, s in ipairs(splashes) do
            assert(s.removed, "nothing left once it fades")
        end
        local span = tps.current().span
        choose(name)
        return highest, most, ahead, over, span, behind, colors
    end
end

function M.lowest()
    -- `lowest(m)`: metres above the sea of the lowest point of the model
    -- `m`, in its pose, rolled and pitched as the 3D view draws it.
    function lowest(m)
        local sr, cr = math.sin(math.rad(m.roll or 0)), math.cos(math.rad(m.roll or 0))
        local sp, cp = math.sin(math.rad(m.pitch or 0)), math.cos(math.rad(m.pitch or 0))
        local least = math.huge
        local function at(x, y, z) least = math.min(least, y * sp + (-x * sr + z * cr) * cp) end
        for _, s in ipairs(m.segments) do
            at(s[1], s[2], s[3])
            at(s[4], s[5], s[6])
        end
        for _, f in ipairs(m.faces or {}) do
            for i = 1, #f, 3 do
                at(f[i], f[i + 1], f[i + 2])
            end
        end
        return m.alt + least
    end
end

function M.flame()
    -- Bring the fighter to `speed` m/s, with `key` held to the end of its range, and measure its flame.
    function flame_at(speed, key)
        for _ = 1, key and 60 or 0 do
            press(key)
        end
        for _ = 1, 50 do
            tick()
        end
        near(tps.current().speed, speed, 2)
        local longest = 0
        for _ = 1, 10 do
            tick()
            local s = flame.segments[1]
            longest = math.max(longest, s[2] - s[5])
        end
        return longest, #flame.faces / 12
    end
end

function M.drone()
    -- Metres north and east the drone moved since `from`.
    function moved(from)
        local north, east = offset(model, from.lon, from.lat)
        return north, east
    end
    function at() return { lon = model.lon, lat = model.lat, alt = model.alt, heading = model.heading } end
    function ticks(n)
        for _ = 1, n do
            tick()
        end
    end
end

function M.tower()
    -- A round tower `r` m across `north`, `east` m from the start, its roof
    -- `top` m above the sea, answering as frame:roof and frame:wall do.
    function tower(north, east, r, top)
        local lat0 = cam.lat + math.deg(north / 6378137)
        local lon0 = cam.lon + math.deg(east / (6378137 * math.cos(math.rad(cam.lat))))
        local function from(lon, lat)
            return math.rad(lon - lon0) * 6378137 * math.cos(math.rad(lat0)), math.rad(lat - lat0) * 6378137
        end
        view.roof = function(_, lon, lat)
            local x, y = from(lon, lat)
            return x * x + y * y < r * r and top or false
        end
        view.wall = function(_, lon, lat, alt, heading, dist, opts)
            if top <= alt then return false end
            local reach = r + (opts and opts.width or 0) / 2
            local x, y = from(lon, lat)
            local ux, uy = math.sin(math.rad(heading)), math.cos(math.rad(heading))
            local b, c = x * ux + y * uy, x * x + y * y - reach * reach
            if c <= 0 then return 0, top, math.deg(math.atan(x, y)) % 360 end
            if b > 0 or b * b < c then return false end
            local t = -b - math.sqrt(b * b - c)
            if t > dist then return false end
            return t, top, math.deg(math.atan(x + ux * t, y + uy * t)) % 360
        end
        return function()
            local x, y = from(model.lon, model.lat)
            return math.sqrt(x * x + y * y)
        end
    end
    function ticks(n)
        for _ = 1, n do
            tick()
        end
    end
end

function M.deck()
    -- `deck(top)`: a bridge deck everywhere, its top `top` m above the sea,
    -- answering as `ttymap.world.deck` does.
    function deck(top)
        view.deck = function(_, _, _, alt) return top <= (alt or math.huge) and top or false end
    end
end

function M.ramp()
    -- `ramp(top, slope)`: a deck under the aircraft, its top `top` m above
    -- the sea, climbing `slope` m a metre south of it, answering as
    -- `ttymap.world.deck` and `wall` do.
    function ramp(top, slope)
        local lat0 = model.lat
        local function height(lat) return top + slope * math.max(0, -math.rad(lat - lat0) * 6378137) end
        view.deck = function(_, _, lat, alt)
            local h = height(lat)
            return h <= (alt or math.huge) and h or false
        end
        view.wall = function(_, _, lat, alt, heading, dist, opts)
            local r = (opts and opts.width or 0) / 2
            local north = math.deg(math.cos(math.rad(heading)) / 6378137)
            for t = 0, dist + r, 0.05 do
                local h = height(lat + north * t)
                if h > alt and h < alt + 2 then
                    local at = math.max(0, t - r)
                    return at, height(lat + north * at), heading
                end
            end
            return false
        end
        return height
    end
end

function M.behind()
    -- `behind(top, roof)`: south of the aircraft from 0.4 m on, a deck whose
    -- top is `top` m above the sea, its side met 0.5 m on, or a roof `roof`
    -- m above the sea there, answering as `ttymap.world` does.
    function behind(top, roof)
        local lat0 = model.lat
        local function back(lat) return -math.rad(lat - lat0) * 6378137 end
        view.deck = function(_, _, lat, alt)
            return top and back(lat) >= 0.4 and top <= (alt or math.huge) and top or false
        end
        view.roof = function(_, _, lat) return roof and back(lat) >= 0.4 and roof or false end
        view.wall = function(_, _, lat, alt, heading, dist)
            if not top or math.cos(math.rad(heading)) > -0.9 or alt <= top - 2 or alt >= top then return false end
            local at = math.max(0, 0.5 - back(lat))
            return at <= dist and at, top, 0
        end
    end
end

function M.ui()
    -- A map `w` x `h` cells with the UI on, and `look(dt)`: one tick that
    -- keeps what it drew: `drawn` by `text_at`, `lines` by `text_anchored`.
    function ui(w, h)
        view.show_ui = function() return true end
        view.area_width = function() return w end
        view.area_height = function() return h end
        view.text_at = function(_, col, row, text, color)
            drawn[#drawn + 1] = { col = col, row = row, text = text, color = color }
        end
        view.text_anchored = function(_, anchor, rows_in, text, color)
            lines[anchor .. rows_in] = text
            line_colors[anchor .. rows_in] = color
        end
        rows = h
    end
    function look(dt)
        drawn, lines, line_colors, held = {}, {}, {}, {}
        tick(dt)
    end
    -- The numbers under the dials, left to right.
    function labels()
        local out = {}
        for _, d in ipairs(drawn) do
            if d.row == rows - 2 then out[#out + 1] = d.text end
        end
        return out
    end
end

function M.brought()
    -- Stand-ins for aircraft another plugin brings: `kart` and `other.kart`
    -- (the same id), each counting its loads in `loads`.
    loads = {}
    local function stand_in(module, name)
        package.preload[module] = function()
            loads[module] = (loads[module] or 0) + 1
            local a = {}
            for k, v in pairs(require("plugin.tps.aircraft.airliner")) do
                a[k] = v
            end
            a.name = name
            return a
        end
    end
    stand_in("kart", "Kart")
    stand_in("other.kart", "Other kart")
    said = {}
    ttymap.notify = function(msg) said[#said + 1] = msg end
    -- The rows of Fly, by name.
    function rows()
        commands["Fly"]()
        local out = {}
        for i, row in ipairs(palette.items()) do
            out[i] = row.label
        end
        return table.concat(out, ",")
    end
end

function M.kart()
    -- A stand-in for an aircraft of another plugin: the airliner, titled
    -- "Drive", without the height dial, its step saying `say` and ending
    -- when `stop` is set.
    local kart = {}
    for k, v in pairs(require("plugin.tps.aircraft.airliner")) do
        kart[k] = v
    end
    kart.name, kart.title, kart.height, kart.hint = "Kart", "Drive", false, "go"
    local step = kart.step
    kart.step = function(craft, ...)
        step(craft, ...)
        if stop_kart then craft.ended = stop_kart end
        local s = say
        say = nil
        return s
    end
    package.preload["kart"] = function() return kart end
    return kart
end

function M.plugin_iss()
    tps.setup({})
    os.time = function() return T + math.floor(clock) end -- luacheck: ignore 122
    local propagate = ttymap.sgp4.propagate
    ttymap.sgp4.propagate = function(tle, t) return propagate(tle, t or T + clock) end
    view.eye = function() return { fov = 45 } end
    view.area_height = function() return 50 end
    function behind_iss(back)
        local p = beside_iss(T - back / 7660)
        tps.fly("shuttle", {
            lon = p.lon - math.deg(7.2921158553e-5 * back / 7660),
            lat = p.lat,
            alt = p.alt,
            heading = p.heading,
            speed = p.speed,
            pitch = p.pitch,
            orbit = true,
        })
    end
    function pick(on)
        package.loaded["plugin.satellite"] = on and { target = function() return { name = "ISS", tle = ISS } end }
            or nil
    end
    -- Degrees under the middle of the view the ISS is, and how far that may be either way.
    function iss_in_view()
        local at, cam_at = iss(T + clock), xyz(cam.lon, cam.lat, cam.alt)
        local l, f = math.rad(cam.lon), math.rad(cam.lat)
        local d = { at[1] - cam_at[1], at[2] - cam_at[2], at[3] - cam_at[3] }
        local e = -math.sin(l) * d[1] + math.cos(l) * d[2]
        local n = -math.sin(f) * math.cos(l) * d[1] - math.sin(f) * math.sin(l) * d[2] + math.cos(f) * d[3]
        local u = math.cos(f) * math.cos(l) * d[1] + math.cos(f) * math.sin(l) * d[2] + math.sin(f) * d[3]
        local below = -math.deg(math.atan(u, math.sqrt(e * e + n * n)))
        local half = math.deg(math.atan(2 * 50, 200 / math.tan(math.rad(22.5))))
        return below - (90 - cam.pitch), half
    end
end

function M.fleet()
    local subs = {}
    ttymap.on_tick = function(fn)
        local h = { fn = fn }
        function h.remove() h.removed = true end
        subs[#subs + 1] = h
        return h
    end
    -- `on_tick` subscribers still on.
    function subscribers()
        local n = 0
        for _, h in ipairs(subs) do
            if not h.removed then n = n + 1 end
        end
        return n
    end
    function tick(dt)
        dt = dt or 0.1
        clock = clock + dt
        local snapshot = {}
        for i, h in ipairs(subs) do
            snapshot[i] = h
        end
        for _, h in ipairs(snapshot) do
            if not h.removed then h.fn(view, dt) end
        end
    end
    function ticks(n)
        for _ = 1, n do
            tick()
        end
    end
    -- No buildings unless a test puts some up.
    view.roof = function() return false end
    view.wall = function() return false end
    view.label = function() end
    models = {}
    local add_model = ttymap.map.add_model
    ttymap.map.add_model = function(spec)
        if spec.color == 214 then models[#models + 1] = spec end
        return add_model(spec)
    end
    handlers = {}
    local handle = ttymap.ctl.handle
    ttymap.ctl.handle = function(method, spec, fn)
        handle(method, spec, fn)
        handlers[method] = fn
    end
    tps.setup({})
    -- Call `method`; the returned table gets `result` or `err` once it replies.
    function call(method, params)
        local out = {}
        handlers[method](params or {}, function(r, e)
            out.replied = true
            out.result = r
            out.err = e
        end)
        return out
    end
    -- Call `method` and tick until it replies; raise on an error reply.
    function answer(method, params)
        local out = call(method, params)
        if not out.replied then tick() end
        assert(out.replied, method .. " did not reply")
        assert(not out.err, tostring(out.err))
        return out.result
    end
    function failed(method, params)
        local out = call(method, params)
        if not out.replied then tick() end
        assert(out.replied and out.err, method .. " did not fail")
        return out.err
    end
    function ids()
        local out = {}
        for i, a in ipairs(answer("aircraft").aircraft) do
            out[i] = a.id
        end
        return table.concat(out, " ")
    end
end

-- The ```lua block of `docs/<page>` whose text contains `marker`.
function M.doc_block(page, marker)
    local f = assert(io.open("../docs/" .. page))
    local text = f:read("a"):gsub("\r\n", "\n")
    f:close()
    for block in text:gmatch("```lua\n(.-)```") do
        if block:find(marker, 1, true) then return block end
    end
    error("no block with " .. marker)
end

-- The plugin in the docs, set up before the flight is loaded, with
-- `ttymap.pack` listing `tps` in state `state` (nil: not listed).
function M.kites(state)
    package.preload["kites.aircraft.red_kite"] = package.preload["kart"]
    local kites = load(M.doc_block("flight-api.md", "lua/plugin/kites.lua"))()
    pack_tps = state
    package.loaded["ttymap.pack"] = {
        list = function()
            local plugins = pack_tps and { { name = "tps", state = pack_tps } } or {}
            return { packages = { { state = "ok", plugins = plugins } }, problems = {} }
        end,
    }
    package.loaded["plugin.tps"] = nil
    kites.setup()
end

return M
