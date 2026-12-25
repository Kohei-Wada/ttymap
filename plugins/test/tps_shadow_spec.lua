-- The flight (plugins/lua/plugin/tps): its shadow on the water, against the stand-ins of tps_stub.
local stub = require "tps_stub"
local shadow = require "plugin.tps.shadow"

-- The flight over water, all of it on the map area.
local function water()
    stub.prelude()
    stub.plugin()
    tps.setup({})
    view.elevation = function() return 0 end
    view.water = function() return true end
    view.project = function() return 1, 1 end
end

-- How many shadows are drawn, and the last.
local function drawn()
    local n, last = 0, nil
    for _, s in ipairs(shadows) do
        if not s.removed then
            n, last = n + 1, s
        end
    end
    return n, last
end

-- Metres across a shadow, flat on the water.
local function across(s)
    local lo, hi = math.huge, -math.huge
    for _, f in ipairs(#s.faces > 0 and s.faces or s.segments) do
        for i = 1, #f, 3 do
            lo, hi = math.min(lo, f[i]), math.max(hi, f[i])
            assert(f[i + 2] == 0, "a corner off the water: " .. f[i + 2])
        end
    end
    return hi - lo
end

local FIGHTER_ACROSS = (function()
    local lo, hi = math.huge, -math.huge
    for _, f in ipairs(require("plugin.tps.aircraft.fighter").faces) do
        for i = 1, #f, 3 do
            lo, hi = math.min(lo, f[i]), math.max(hi, f[i])
        end
    end
    return hi - lo
end)()

local FACES = { { -10, 0, 0, 10, 0, 0, 0, 8, 0 } }
local SHAPE = { { -10, 0, 0, 10, 0, 0 }, { 0, -6, 0, 0, 8, 0 } }

local function pose(over)
    local p = { lon = 139.8, lat = 35.5, alt = 5, heading = 30, pitch = 0, roll = 0 }
    for k, v in pairs(over or {}) do
        p[k] = v
    end
    return p
end

describe("the shadow", function()
    it("lies flat on the water straight under the aircraft, as it heads", function()
        water()
        tps.fly("fighter", { lon = cam.lon, lat = cam.lat, alt = 6, heading = 40 })
        tick()
        local n, s = drawn()
        assert(n == 1, n)
        ---@cast s table
        assert(s.lon == model.lon and s.lat == model.lat and s.heading == model.heading, "under it, as it heads")
        assert(s.sea and s.alt > 0 and s.alt < 0.5 and s.unlit, "unlit, on the water: " .. s.alt)
        assert(#s.faces == #require("plugin.tps.aircraft.fighter").faces, "its faces")
        near(across(s), FIGHTER_ACROSS, 1e-6)
    end)

    it("narrows as the aircraft banks, and shortens as it pitches", function()
        water()
        tps.fly("fighter", { lon = cam.lon, lat = cam.lat, alt = 30, heading = 0 })
        for _ = 1, 30 do
            press("l")
            tick()
        end
        assert(model.roll > 45, "banked: " .. model.roll)
        local _, s = drawn()
        ---@cast s table
        assert(across(s) < FIGHTER_ACROSS * 0.8, "narrower: " .. across(s))
        shadow.step(shadow.new(), view, { faces = FACES }, 20, pose { pitch = 60 })
        _, s = drawn()
        near(s.faces[1][8], 8 * math.cos(math.rad(60)))
    end)

    it("is the lines of an aircraft without faces, the faces of one without lines", function()
        water()
        shadow.step(shadow.new(), view, { shape = SHAPE }, 20, pose())
        local _, s = drawn()
        ---@cast s table
        assert(#s.segments == 2 and #s.faces == 0, "lines")
        shadow.step(shadow.new(), view, { shape = {}, faces = FACES }, 20, pose())
        _, s = drawn()
        assert(#s.faces == 1, "faces")
        shadow.step(
            shadow.new(),
            view,
            { shape = {}, faces = { FACES[1], { 0, "x", 0, 1, 1, 0, 2, 2, 0 } } },
            20,
            pose()
        )
        _, s = drawn()
        assert(#s.faces == 1, "a face with an odd corner passed over")
    end)

    it("is black on the dark map and grey-blue on the bright one, as the style is now", function()
        water()
        tps.fly("airliner", { lon = cam.lon, lat = cam.lat, alt = 6, heading = 0 })
        tick()
        local _, s = drawn()
        ---@cast s table
        assert(s.color == "#05070d", s.color)
        ttymap.opt.render.style = "bright"
        tick()
        _, s = drawn()
        ttymap.opt.render.style = "dark"
        assert(s.color == "#a4b0c4", s.color)
    end)

    it("is not drawn over land, and goes when the aircraft leaves the water", function()
        water()
        tps.fly("fighter", { lon = cam.lon, lat = cam.lat, alt = 6, heading = 0 })
        tick()
        assert(drawn() == 1)
        view.water = function() return false end
        tick()
        assert(drawn() == 0, "over land")
    end)

    it("costs no model while none of it can be on the map area: high up, in orbit", function()
        water()
        view.project = function() end
        tps.fly("fighter", { lon = cam.lon, lat = cam.lat, alt = 100, heading = 0 })
        tick()
        tps.fly("shuttle", { lon = cam.lon, lat = cam.lat, alt = 400000, heading = 90, orbit = true })
        tick()
        assert(#shadows == 0, #shadows)
    end)

    it("comes in as soon as its far end does", function()
        water()
        -- Only what lies more than 5 m north of the aircraft is on the map area.
        view.project = function(_, _, lat) return lat > model.lat + 5 / 111320 and 1 or nil end
        tps.fly("fighter", { lon = cam.lon, lat = cam.lat, alt = 6, heading = 0 })
        tick()
        tick()
        assert(drawn() == 1, "its nose's end on the map area")
    end)

    it("lies under the spray, and is gone when the flight stops", function()
        water()
        choose("Fighter")
        tick()
        for _ = 1, 60 do
            press("k")
        end
        local low = math.huge
        for _ = 1, 20 do
            press("J")
            tick()
        end
        for _, sp in ipairs(splashes) do
            if not sp.removed then low = math.min(low, sp.alt) end
        end
        local n, s = drawn()
        assert(n == 1 and low < math.huge, "both: " .. n)
        ---@cast s table
        assert(s.alt < low, "under the foam: " .. s.alt .. " " .. low)
        choose("Fighter")
        assert(drawn() == 0, "left after the flight")
    end)

    it("lies under a drone hovering low", function()
        water()
        tps.fly("drone", { lon = cam.lon, lat = cam.lat, alt = 3, heading = 0 })
        tick()
        assert(drawn() == 1)
    end)
end)
