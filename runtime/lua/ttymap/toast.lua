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
-- separates them visually. At most three show; "+N more" counts the rest,
-- whose time starts when they show.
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

-- Whole seconds of the core clock, which runs while the user does
-- nothing.
local function now_s() return math.floor(ttymap.now()) end

local fmt = require("ttymap.fmt")
local dwidth = fmt.width

local started = false

local MAX_SHOWN = 3

-- `setup(opts)` — wire the renderer up. Idempotent: a second call
-- logs a warn and returns the same module table without
-- double-subscribing. Defaults match the previous bundled plugin's
-- baked constants.
--
-- Options:
--   ttl_secs       (number, default 4)  — popup lifetime in
--                                          seconds (1 s resolution
--                                          is fine).
--   ring_cap       (number, default 32) — max in-flight entries;
--                                          excess head-evicts.
--   max_text_width (number, default 60) — columns of text in a
--                                          popup; a longer message
--                                          wraps onto more rows.
function M.setup(opts)
    if started then
        ttymap.log.warn("ttymap.notify: setup() called twice; ignoring second call")
        return M
    end
    started = true

    opts = opts or {}
    local ttl_secs = opts.ttl_secs or 4
    local ring_cap = opts.ring_cap or 32
    local max_text_width = opts.max_text_width or 60

    local entries = {}

    ttymap.on_event("notify", function(e)
        table.insert(entries, {
            message = e.message:gsub("%c", " "),
            level = e.level,
            posted_at = now_s(),
        })
        if #entries > ring_cap then table.remove(entries, 1) end
    end)

    ttymap.on_tick(function(frame)
        if #entries == 0 then return end

        -- A hidden entry's time starts when it shows.
        local now = now_s()
        for i = #entries, 1, -1 do
            if now - entries[i].posted_at >= ttl_secs then table.remove(entries, i) end
        end
        for i = 1, #entries - MAX_SHOWN do
            entries[i].posted_at = now
        end
        if #entries == 0 then return end

        -- One popup per entry, newest at the bottom. 1-row gap between
        -- popups so borders don't visually run together. The bottom
        -- nine rows stay free for the scale bar, the compass and a gap.
        local row = 9
        local front = { front = true }
        local cols = math.max(1, math.min(max_text_width, frame:area_width() - 4))
        for i = #entries, 1, -1 do
            if #entries - i == MAX_SHOWN then
                frame:text_anchored("bottom-right", row, "+" .. i .. " more", "body", front)
                break
            end
            local lines, inner = fmt.wrap(entries[i].message, cols), 0
            for _, l in ipairs(lines) do
                inner = math.max(inner, (dwidth(l)))
            end
            local border = string.rep("─", inner + 2)
            frame:text_anchored("bottom-right", row, "╰" .. border .. "╯", "body", front)
            for j = #lines, 1, -1 do
                row = row + 1
                local pad = string.rep(" ", inner - dwidth(lines[j]))
                frame:text_anchored("bottom-right", row, "│ " .. lines[j] .. pad .. " │", "body", front)
            end
            frame:text_anchored("bottom-right", row + 1, "╭" .. border .. "╮", "body", front)
            row = row + 3
        end
    end, { before_map = true })

    return M
end

return M
