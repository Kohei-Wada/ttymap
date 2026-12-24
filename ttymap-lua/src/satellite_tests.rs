//! The `satellite` plugin's 3D models, on fixed TLEs at a fixed time.

const PRELUDE: &str = r##"
ISS = [[ISS (ZARYA)
1 25544U 98067A   26331.91134031  .00003140  00000+0  63767-4 0  9997
2 25544  51.6314 209.8520 0007387  72.3375 287.8420 15.49635013597133]]
HST = [[HST
1 20580U 90037B   26331.56512569  .00003918  00000+0  11427-3 0  9996
2 20580  28.4743  42.5314 0002346 156.9534 203.1168 15.32431952813640]]
-- An hour after the ISS's TLE epoch.
T = 1795816339 + 3600
now = T
os.time = function() return now end
real = ttymap
function at(text, t) return real.sgp4.propagate(real.sgp4.parse_tle(text), t or now) end
function near(a, b, eps)
    assert(math.abs(a - b) < (eps or 1e-6), a .. " ~= " .. b)
end
added, ticks, points = {}, {}, 0
ttymap = {
    on_tick = function(fn)
        ticks[#ticks + 1] = fn
        return { remove = function() end }
    end,
    now = function() return now end,
    clock = function() return now end,
    notify = function() end,
    window = { open = function() return { close = function() end } end },
    map = {
        fly = function() end,
        add_model = function(spec)
            local m = { spec = spec, pose = { lon = spec.lon, lat = spec.lat, alt = spec.alt } }
            function m:set(p) for k, v in pairs(p) do self.pose[k] = v end end
            function m:remove() self.removed = true end
            added[#added + 1] = m
            return m
        end,
        add_marks = function(items)
            marks = { items = items }
            function marks:set(i) self.items = i end
            function marks:remove() self.removed = true end
            return marks
        end,
    },
    http = {
        fetch_cached = function(url)
            local body = url:find("25544") and ISS or HST
            return { try_take = function() return body end }
        end,
    },
    sgp4 = {
        parse_tle = real.sgp4.parse_tle,
        propagate = function(h, t) return real.sgp4.propagate(h, t or now) end,
    },
}
models = require "plugin.satellite.models"
eye = {}
frame3d = {
    camera = function() return { mode = "3d", heading = 0, zoom = 3 } end,
    eye = function() return eye end,
    area_width = function() return 200 end,
    point = function() points = points + 1 end,
    label = function() end,
}
frame2d = {
    camera = function() return { mode = "2d", heading = 0, zoom = 3 } end,
    eye = function() return nil end,
    point = function() points = points + 1 end,
    label = function() end,
}
function tick(frame)
    for _, fn in ipairs(ticks) do fn(frame) end
end
-- Metres between two places on the ground.
function apart(a, b)
    local north = math.rad(b.lat - a.lat) * 6378137
    local east = math.rad(b.lon - a.lon) * 6378137 * math.cos(math.rad(a.lat))
    return math.sqrt(north * north + east * east)
end
"##;

fn run(body: &str) {
    let vm = crate::test_support::Vm::new();
    super::vm::prepend_package_path(&vm.lua, &crate::test_support::fetched_plugins());
    vm.exec(PRELUDE);
    vm.exec(body);
}

#[test]
fn in_3d_each_satellite_is_a_model_where_sgp4_puts_it() {
    run(r#"
        require("plugin.satellite.satellites").make({
            { display = "ISS", norad_id = 25544 },
            { display = "Hubble", norad_id = 20580 },
        }).open()
        -- An eye a kilometre north of the ISS, at its height.
        local iss = at(ISS)
        eye = { lon = iss.lon, lat = iss.lat + 0.01, alt = iss.alt, fov = 45 }
        -- The first tick asks the cache, the second has the TLEs.
        tick(frame3d)
        tick(frame3d)
        -- Hubble is under the horizon from there.
        assert(#added == 1, #added)
        local m = added[1]
        assert(m.spec.segments == models.shapes.iss.segments and m.spec.faces == models.shapes.iss.faces)
        assert(m.spec.scale == 1 and m.spec.sea, "true size this near")
        near(m.spec.lon, iss.lon)
        near(m.spec.lat, iss.lat)
        near(m.spec.alt, iss.alt)
        assert(points == 0, "no 2D marker in 3D")
        assert(marks.items[1].label == " ISS" and marks.items[1].alt == iss.alt)
        -- It flies the way it goes in ten seconds.
        local ahead = at(ISS, T + 10)
        local d = apart(iss, ahead)
        local p = { lat = iss.lat, lon = iss.lon }
        local north = math.cos(math.rad(m.spec.heading)) * d / 6378137
        p.lat = p.lat + math.deg(north)
        p.lon = p.lon + math.deg(math.sin(math.rad(m.spec.heading)) * d / (6378137 * math.cos(math.rad(iss.lat))))
        assert(apart(p, ahead) < d * 0.01, "heading " .. m.spec.heading)

        -- A second on it has moved, the same model; the eye keeps by it.
        now = T + 1
        local later = at(ISS)
        eye = { lon = later.lon, lat = later.lat + 0.01, alt = later.alt, fov = 45 }
        tick(frame3d)
        assert(#added == 1 and not m.removed)
        local moved = apart(iss, m.pose)
        assert(moved > 6000 and moved < 8000, moved)

        -- Beside Hubble, Hubble is the generic shape and the ISS is gone.
        local hst = at(HST)
        eye = { lon = hst.lon, lat = hst.lat + 0.01, alt = hst.alt, fov = 45 }
        tick(frame3d)
        assert(m.removed and #added == 2, #added)
        assert(added[2].spec.segments == models.shapes.generic.segments)

        -- The flat map draws markers as before, and no models.
        tick(frame2d)
        assert(added[2].removed and marks.removed)
        assert(points == 2, points)
        "#);
}

#[test]
fn far_off_a_satellite_keeps_a_size_to_see() {
    run(r#"
        local width, fov = 200, 45
        local f = width / (2 * math.tan(math.rad(fov / 2)))
        local view = models.view({ lon = 0, lat = 0, alt = 400000, fov = fov }, width)
        local span = models.shapes.iss.span
        -- 1 km off it is its true size.
        assert(models.place(view, span, 0, 0.009, 400000) == 1)
        -- 1000 km off it is drawn bigger, about MIN_DOTS across.
        local scale = models.place(view, span, 0, 9, 400000)
        local dots = span * scale * 2 * f / 1000000
        assert(dots >= models.MIN_DOTS and dots < models.MIN_DOTS * 1.2, dots)
        -- Past both horizons, 6000 km off, it is not drawn.
        assert(models.place(view, span, 0, 54, 400000) == nil)
        "#);
}
