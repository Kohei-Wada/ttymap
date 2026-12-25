-- ttymap.test — what a plugin's tests call to drive ttymap under
-- `ttymap test` (docs/plugin-testing.md). Each works only inside an
-- `it` of a spec file.

local M = {}

local function ask(op, ...)
    if not coroutine.isyieldable() then error("ttymap.test." .. op .. ": only inside it() under `ttymap test`", 3) end
    return coroutine.yield(M, op, ...)
end

--- Press keys, each followed by one frame. A key is named as
--- `ttymap.keymap.set` names it ("q", "C-j", "Enter", "Esc"); any other
--- string is typed a letter at a time.
---@param ... string
function M.keys(...)
    for i = 1, select("#", ...) do
        if type((select(i, ...))) ~= "string" then error("ttymap.test.keys: keys are strings", 2) end
    end
    ask("keys", ...)
end

--- Let go of keys, each followed by one frame, as a terminal that
--- reports releases does: the first tells ttymap that releases come.
---@param ... string
function M.release(...)
    for i = 1, select("#", ...) do
        if type((select(i, ...))) ~= "string" then error("ttymap.test.release: keys are strings", 2) end
    end
    ask("release", ...)
end

--- Run `n` frames (1 when nil), each moving `ttymap.now()` by `dt`
--- seconds (1/60 when nil).
---@param n? integer
---@param dt? number
function M.step(n, dt)
    n, dt = n or 1, dt or (1 / 60)
    if math.type(n) ~= "integer" or n < 0 then error("ttymap.test.step: n is a count of frames", 2) end
    if type(dt) ~= "number" or not (dt >= 0 and dt < math.huge) then
        error("ttymap.test.step: dt is seconds, 0 or more", 2)
    end
    ask("step", n, dt)
end

--- Stand the world on ground `metres` above sea wherever the frame
--- knows none, as `ttymap.world.elevation` and `frame:elevation` answer.
---@param metres number
function M.ground(metres)
    if type(metres) ~= "number" or not (metres > -math.huge and metres < math.huge) then
        error("ttymap.test.ground: metres is a finite number", 2)
    end
    ask("ground", metres)
end

--- The screen as the last frame left it, its rows joined by "\n".
---@return string
function M.screen() return ask("screen") end

--- Answer requests whose URL contains `url_part`: `answer` is the body,
--- or a number for that HTTP status. A request that no answer matches
--- fails the test.
---@param url_part string
---@param answer string|integer
function M.http(url_part, answer)
    if type(url_part) ~= "string" then error("ttymap.test.http: url_part is a string", 2) end
    if type(answer) ~= "string" and math.type(answer) ~= "integer" then
        error("ttymap.test.http: answer is a body or an HTTP status", 2)
    end
    ask("http", url_part, answer)
end

return M
