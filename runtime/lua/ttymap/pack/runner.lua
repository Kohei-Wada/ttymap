-- ttymap.pack.runner — runs git for `ttymap.pack`.

local lock = require "ttymap.pack.lock"

local M = {}

-- head(dir) -> commit | nil. An installed checkout is detached, so its
-- HEAD file holds the commit itself; before that it holds `ref: ...`.
function M.head(dir)
    local f = io.open(dir .. "/.git/HEAD", "rb")
    if not f then return nil end
    local text = f:read("a")
    f:close()
    local commit = text and text:match("^%s*(.-)%s*$")
    return lock.is_commit(commit) and commit or nil
end

function M.start() end

return M
