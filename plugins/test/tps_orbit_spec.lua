-- The flight (plugins/lua/plugin/tps): in orbit, against the stand-ins of tps_stub.
local stub = require "tps_stub"

describe("in orbit", function()
    it("in orbit the chase camera looks up to keep the target ahead in view", function()
        stub.prelude()
        stub.iss()
        stub.plugin()
        stub.plugin_iss()
        behind_iss(2000)
        for _ = 1, 30 do
            tick()
        end
        local off, half = iss_in_view()
        assert(off < -half, "nothing picked: over the top, " .. off)
        local pitch = cam.pitch
        pick(true)
        local last = cam.pitch
        for _ = 1, 30 do
            tick()
            assert(math.abs(cam.pitch - last) < 3, "no jump: " .. last .. " -> " .. cam.pitch)
            last = cam.pitch
        end
        off = iss_in_view()
        -- A fifth of the way down the view.
        near(off, -math.deg(math.atan(0.3 * 4 * 50, 200 / math.tan(math.rad(22.5)))), 0.5)
        assert(cam.pitch > pitch + 5, cam.pitch .. " " .. pitch)
        -- A look down is the pilot's: it lets go of the target.
        press(")")
        for _ = 1, 10 do
            tick()
        end
        assert(iss_in_view() < -half, "looked down")
        -- Too far up to bring in: it looks as before.
        local p = beside_iss(T + clock)
        tps.fly("shuttle", {
            lon = p.lon,
            lat = p.lat,
            alt = p.alt - 300,
            heading = p.heading,
            speed = p.speed,
            pitch = p.pitch,
            orbit = true,
        })
        for _ = 1, 60 do
            tick()
        end
        assert(iss_in_view() < -half, "over the top")
        near(cam.pitch, pitch, 0.5)
        -- Nothing picked, it looks as before.
        pick(false)
        for _ = 1, 60 do
            tick()
        end
        near(cam.pitch, pitch, 0.5)
    end)

    it("in orbit the chase camera does not look up for a target behind", function()
        stub.prelude()
        stub.iss()
        stub.plugin()
        stub.plugin_iss()
        behind_iss(-2000)
        for _ = 1, 30 do
            tick()
        end
        local pitch = cam.pitch
        pick(true)
        for _ = 1, 30 do
            tick()
        end
        near(cam.pitch, pitch, 0.1)
    end)

    it("another plugin starts a flight where how high and how fast it says", function()
        stub.prelude()
        stub.plugin()
        tps.setup({})
        tps.fly("shuttle", { lon = 140, lat = 36, alt = 420000, heading = 60, speed = 7350 })
        tick(0.1)
        local f = tps.current()
        assert(f.id == "shuttle")
        near(f.lat, 36, 0.01)
        near(f.alt, 420000, 10)
        near(f.heading, 60, 0.1)
        near(f.speed, 7350, 10)
        tps.fly("fighter", { lon = 139, lat = 35 })
        tick(0.1)
        f = tps.current()
        assert(f.id == "fighter")
        near(f.speed, 250, 1)
        assert(not pcall(tps.fly, "glider", { lon = 0, lat = 0 }))
    end)
end)
