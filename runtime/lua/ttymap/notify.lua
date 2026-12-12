-- ttymap.notify — popup-style renderer for the host's "notify" bus
-- event. Lib (not plugin): infrastructure consumed by every plugin
-- that calls `ttymap.notify(msg)`, and the knobs (TTL, ring cap,
-- text width) belong on the caller's `setup({...})` rather than as
-- baked locals.
--
-- Producers (Lua `ttymap.notify(msg, opts)` or any Rust caller via
-- `LuaHandle::notify`) publish `Event::Notify { message, level }`
-- on the bus. `setup()` subscribes via `ttymap.on_event("notify", ...)`,
-- buffers entries with their post time, and paints bottom-right as one
-- bordered popup per message for `ttl_s` after arrival, also before the
-- first map frame. Newest at the bottom; a blank row between popups
-- separates them visually.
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

-- Code points two columns wide / of no width, as `{ first, last }`.
local WIDE = {
    { 0x1100, 0x115F }, { 0x2E80, 0x303E }, { 0x3041, 0xA4CF },
    { 0xAC00, 0xD7A3 }, { 0xF900, 0xFAFF }, { 0xFE30, 0xFE6F },
    { 0xFF00, 0xFF60 }, { 0xFFE0, 0xFFE6 }, { 0x1F300, 0x1FAFF },
    { 0x20000, 0x3FFFD },
}
local ZERO = {
    { 0x0300, 0x036F }, { 0x200B, 0x200F }, { 0x3099, 0x309A },
    { 0xFE00, 0xFE0F },
}

local function within(ranges, c)
    for _, r in ipairs(ranges) do
        if c >= r[1] and c <= r[2] then return true end
    end
    return false
end

-- Columns `s` takes, and how many of its bytes fit in `max` columns.
-- Malformed UTF-8 counts bytes.
local function dwidth(s, max)
    if not utf8.len(s) then return #s, math.min(#s, max or #s) end
    local w, fits = 0, 0
    for at, c in utf8.codes(s) do
        w = w + (within(ZERO, c) and 0 or within(WIDE, c) and 2 or 1)
        if not max or w <= max then fits = at + #utf8.char(c) - 1 end
    end
    return w, fits
end

local started = false

-- `setup(opts)` — wire the renderer up. Idempotent: a second call
-- logs a warn and returns the same module table without
-- double-subscribing. Defaults match the previous bundled plugin's
-- baked constants.
--
-- Options:
--   ttl_s          (number, default 4)  — popup lifetime in wall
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
        ttymap.log:warn("ttymap.notify: setup() called twice; ignoring second call")
        return M
    end
    started = true

    opts = opts or {}
    local ttl_s = opts.ttl_s or 4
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

    ttymap.api.frame.on_tick(function(map)
        if #entries == 0 then return end

        -- Prune expired entries from the head.
        local now = now_s()
        while #entries > 0 and now - entries[1].posted_at >= ttl_s do
            table.remove(entries, 1)
        end
        if #entries == 0 then return end

        -- One popup per entry, newest at the bottom. 1-row gap between
        -- popups so borders don't visually run together. The bottom
        -- nine rows stay free for the scale bar, the compass and a gap.
        local row = 9
        local front = { front = true }
        for i = #entries, 1, -1 do
            local inner = " " .. entries[i].message .. " "
            local border = string.rep("─", (dwidth(inner)))
            map:text_anchored("bottom-right", row + 2, "╭" .. border .. "╮", "body", front)
            map:text_anchored("bottom-right", row + 1, "│" .. inner .. "│",  "body", front)
            map:text_anchored("bottom-right", row,     "╰" .. border .. "╯", "body", front)
            row = row + 4
        end
    end, { before_map = true })

    return M
end

return M
