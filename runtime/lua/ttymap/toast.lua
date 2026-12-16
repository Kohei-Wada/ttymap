-- ttymap.toast — popup-style renderer for the host's "notify" bus
-- event. Lib (not plugin): infrastructure consumed by every plugin
-- that calls `ttymap.notify(msg)`, and the knobs (TTL, ring cap,
-- text width) belong on the caller's `setup({...})` rather than as
-- baked locals.
--
-- Producers (Lua `ttymap.notify(msg, opts)` or any Rust caller via
-- `LuaHandle::notify`) publish `Event::Notify { message, level }`
-- on the bus. `setup()` subscribes via `ttymap.on_event("notify", ...)`,
-- buffers entries with their post time, and paints bottom-right as one
-- bordered popup per message for `ttl_secs` after arrival, also before the
-- first map frame. Newest at the bottom; a blank row between popups
-- separates them visually. At most three show; "+N more" counts the rest.
--
-- All popups render in `body` regardless of `level` — severity
-- gets conveyed by the message text (plugin authors free to prefix
-- "warn:" / "error:" / icons themselves). Theme-coloured severity
-- mapping was tried and dropped: `accent_alt` is cyan in DARK and
-- red in BRIGHT, which inverts the warn/error semantic across
-- themes. `level` stays in the event payload so future subscribers
-- (audit log, sound, etc) can still filter by it.
--
-- The ring lives entirely here — Rust side has no notify state at
-- all, just the generic event bus.

local M = {}

-- Wall-clock seconds. `os.time()` ticks even while the host idles,
-- which is what we need for "expire after N seconds even if the
-- user does nothing" — process CPU time (`os.clock`) does not.
local function now_s()
    return os.time()
end

local dwidth = require("ttymap.fmt").width

local started = false

local MAX_SHOWN = 3

-- `setup(opts)` — wire the renderer up. Idempotent: a second call
-- logs a warn and returns the same module table without
-- double-subscribing. Defaults match the previous bundled plugin's
-- baked constants.
--
-- Options:
--   ttl_secs       (number, default 4)  — popup lifetime in wall
--                                          seconds (1 s resolution
--                                          is fine).
--   ring_cap       (number, default 32) — max in-flight entries;
--                                          excess head-evicts.
--   max_text_width (number, default 60) — display-width clamp on
--                                          the message text so the
--                                          popup can't dominate the
--                                          map.
function M.setup(opts)
    if started then
        ttymap.log.warn("ttymap.notify: setup() called twice; ignoring second call")
        return M
    end
    opts = opts or {}
    if opts.ttl_s ~= nil then
        error("ttymap.toast.setup: ttl_s is now ttl_secs", 2)
    end
    started = true

    local ttl_secs = opts.ttl_secs or 4
    local ring_cap = opts.ring_cap or 32
    local max_text_width = opts.max_text_width or 60

    -- One line, at most `max_text_width` columns.
    local function clip(s)
        s = s:gsub("%c", " ")
        if dwidth(s) <= max_text_width then return s end
        local _, fits = dwidth(s, max_text_width - 3)
        return s:sub(1, fits) .. "..."
    end

    local entries = {}

    ttymap.on_event("notify", function(e)
        table.insert(entries, {
            message = clip(e.message),
            level = e.level,
            posted_at = now_s(),
        })
        if #entries > ring_cap then
            table.remove(entries, 1)
        end
    end)

    ttymap.on_tick(function(frame)
        if #entries == 0 then return end

        -- Prune expired entries from the head.
        local now = now_s()
        while #entries > 0 and now - entries[1].posted_at >= ttl_secs do
            table.remove(entries, 1)
        end
        if #entries == 0 then return end

        -- One popup per entry, newest at the bottom. 1-row gap between
        -- popups so borders don't visually run together. The bottom
        -- nine rows stay free for the scale bar, the compass and a gap.
        local row = 9
        local front = { front = true }
        for i = #entries, 1, -1 do
            if #entries - i == MAX_SHOWN then
                frame:text_anchored("bottom-right", row, "+" .. i .. " more", "body", front)
                break
            end
            local inner = " " .. entries[i].message .. " "
            local border = string.rep("─", (dwidth(inner)))
            frame:text_anchored("bottom-right", row + 2, "╭" .. border .. "╮", "body", front)
            frame:text_anchored("bottom-right", row + 1, "│" .. inner .. "│",  "body", front)
            frame:text_anchored("bottom-right", row,     "╰" .. border .. "╯", "body", front)
            row = row + 4
        end
    end, { before_map = true })

    return M
end

return M
