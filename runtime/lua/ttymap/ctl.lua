-- ttymap.ctl — camera moves and captions for the control socket
-- (`ttymap --listen`, `ttymap ctl ...`). `setup()` registers the
-- methods below; the bundled init.lua calls it. The camera handlers fly
-- with `ttymap.animation` and reply once the flight ends, with the
-- camera it reached.
--
--   camera { lon, lat, zoom, heading, turn, pitch, mode, duration }
--       Omitted fields keep their value. `turn` is degrees clockwise
--       from the current heading, any amount (360 is a full turn).
--   goto { lon, lat } or { query }, plus any `camera` field
--       Without `duration` the flight takes longer the farther it goes.
--       A query is looked up with Nominatim (`ttymap.nominatim`); the
--       reply's `found` says which place it took.
--   say { text, seconds }
--       Show `text` as the caption (`ttymap.caption`), replacing the
--       one before, for `seconds` or until the next; no or empty text
--       clears it. Replies at once.

local anim = require("ttymap.animation")
local caption = require("ttymap.caption")
local nominatim = require("ttymap.nominatim")

local M = {}

local CAMERA_DURATION = 1.0

local NUMBERS = { "lon", "lat", "zoom", "heading", "turn", "pitch", "duration" }

-- Why `params` can't be flown, or nil.
local function bad_camera(params)
    for _, k in ipairs(NUMBERS) do
        if params[k] ~= nil and type(params[k]) ~= "number" then
            return k .. " must be a number"
        end
    end
    if params.mode ~= nil and params.mode ~= "2d" and params.mode ~= "3d" then
        return 'mode must be "2d" or "3d"'
    end
end

local function fly(params, duration, reply, found)
    anim.fly_to({
        lon = params.lon,
        lat = params.lat,
        zoom = params.zoom,
        heading = params.heading,
        turn = params.turn,
        pitch = params.pitch,
        mode = params.mode,
    }, {
        duration = params.duration or duration,
        -- The last step shows in `camera()` only from the next tick on.
        on_done = function()
            local after
            after = ttymap.api.frame.on_tick(function()
                after:remove()
                local cam = ttymap.map:camera()
                cam.found = found
                reply(cam)
            end)
        end,
        on_cancel = function() reply(nil, "flight interrupted") end,
    })
end

function M.setup()
    ttymap.api.ctl.handle("camera", function(params, reply)
        params = params or {}
        local bad = bad_camera(params)
        if bad then
            reply(nil, "camera: " .. bad)
            return
        end
        fly(params, CAMERA_DURATION, reply)
    end)

    ttymap.api.ctl.handle("goto", function(params, reply)
        params = params or {}
        local bad = bad_camera(params)
        if bad then
            reply(nil, "goto: " .. bad)
            return
        end
        if params.lon and params.lat then
            fly(params, nil, reply)
            return
        end
        if type(params.query) ~= "string" or params.query == "" then
            reply(nil, "goto: give lon and lat, or a query")
            return
        end
        local job = ttymap.http:fetch(nominatim.url(params.query))
        local tick
        tick = ttymap.api.frame.on_tick(function()
            local body, err = job:try_take()
            if not body and not err then return end
            tick:remove()
            if err then
                reply(nil, "goto: Nominatim fetch failed (" .. err .. ")")
                return
            end
            local found = nominatim.parse(ttymap.json:parse(body))[1]
            if not found then
                reply(nil, "goto: no results for " .. params.query)
                return
            end
            params.lon, params.lat = found.lon, found.lat
            fly(params, nil, reply, found)
        end)
    end)

    ttymap.api.ctl.handle("say", function(params, reply)
        params = params or {}
        if params.text ~= nil and type(params.text) ~= "string" then
            reply(nil, "say: text must be a string")
            return
        end
        if params.seconds ~= nil and (type(params.seconds) ~= "number" or params.seconds <= 0) then
            reply(nil, "say: seconds must be a positive number")
            return
        end
        caption.show(params.text, params.seconds)
        reply({ text = params.text or "", seconds = params.seconds })
    end)
end

return M
