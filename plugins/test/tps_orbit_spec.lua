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
end)
