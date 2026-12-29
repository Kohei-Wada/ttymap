-- ttymap.pack.runner — installs, restores and updates packages with git.
--
-- git runs through `ttymap.process`, so the steps are written as a
-- coroutine that yields while a command is running. A tick callback
-- that exists only while an operation runs resumes it.

local lock = require "ttymap.pack.lock"

local M = {}

local TIME_LIMIT_S = 120
-- Columns of a toast, as `ttymap.toast` draws one by default.
local TOAST_WIDTH = 60
local ENOENT = 2

-- The variables that point git at another repository or its objects.
local REPOSITORY_VARS = {
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_COMMON_DIR",
    "GIT_OBJECT_DIRECTORY",
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_SHALLOW_FILE",
    "GIT_NAMESPACE",
}

local running = false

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

-- Opening a directory fails on Windows, but not with ENOENT.
local function exists(path)
    local f, _, errno = io.open(path, "rb")
    if f then f:close() end
    return f ~= nil or errno ~= ENOENT
end

-- git must fail rather than prompt on the raw-mode screen, and must not
-- follow a repository inherited from, say, a git hook.
local function git_env()
    ---@type table<string, string|false>
    local env = { GIT_TERMINAL_PROMPT = "0" }
    for _, name in ipairs(REPOSITORY_VARS) do
        env[name] = false
    end
    if not os.getenv("GIT_SSH_COMMAND") then env.GIT_SSH_COMMAND = "ssh -oBatchMode=yes" end
    return env
end

-- git(args) -> stdout | nil, detail, no_git. Yields until git is done.
local function git(args)
    local argv = table.move(args, 1, #args, 2, { "git" })
    local job = ttymap.process.spawn(argv, { env = git_env() })
    local deadline = os.time() + TIME_LIMIT_S
    while true do
        local result, err = job:try_take()
        if err then return nil, err, true end
        if result and result.code == 0 then return result.stdout end
        if result then return nil, result.stderr end
        if os.time() >= deadline then
            job:cancel()
            return nil, "timed out"
        end
        coroutine.yield()
    end
end

-- Put `target` of package `p` in its checkout.
-- fetch(p, target, depth) -> commit | nil, failed_step, detail, no_git
local function fetch(p, target, depth)
    -- Once initialized it would look like an interrupted install, whose
    -- files get overwritten.
    if exists(p.dir) and not exists(p.dir .. "/.git") then
        return nil, "init", p.dir .. " exists but is not a git checkout"
    end
    local installed = M.head(p.dir) ~= nil
    local out, detail, no_git = git({ "init", "-q", p.dir })
    if not out then return nil, "init", detail, no_git end

    out, detail, no_git = git({
        "-C",
        p.dir,
        "-c",
        "core.autocrlf=false",
        "fetch",
        "-q",
        "--depth",
        tostring(depth),
        p.url,
        target,
    })
    if not out then return nil, "fetch", detail, no_git end

    out, detail, no_git = git({ "-C", p.dir, "rev-parse", "FETCH_HEAD^{commit}" })
    if not out then return nil, "resolve", detail, no_git end
    local commit = out:match("^%s*(.-)%s*$")
    if not lock.is_commit(commit) then return nil, "resolve", out end
    if p.pin and commit ~= p.pin then return nil, "pin", ("%s fetched, %s pinned"):format(commit, p.pin) end

    local checkout = { "-C", p.dir, "-c", "core.autocrlf=false", "checkout", "-q", "--detach" }
    -- An interrupted first checkout leaves files a plain one refuses to
    -- overwrite. Force only if HEAD has no commit at all (a silent
    -- failure here); one on a branch holds someone's work.
    if not installed then
        local head, why = git({ "-C", p.dir, "rev-parse", "-q", "--verify", "HEAD" })
        if not head and why == "" then checkout[#checkout + 1] = "--force" end
    end
    checkout[#checkout + 1] = commit
    out, detail, no_git = git(checkout)
    if not out then return nil, "checkout", detail, no_git end
    return commit
end

-- Commits an update brings fetch this deep: their subjects say what changed.
local LOG_DEPTH = 20

-- log(p, from, to) -> { "abc1234 subject", ... } | nil when `from` is not
-- among the commits fetched before `to`.
local function log(p, from, to)
    if not git({ "-C", p.dir, "merge-base", "--is-ancestor", from, to }) then return nil end
    local out = git({ "-C", p.dir, "log", "--format=%h %s", from .. ".." .. to })
    if not out then return nil end
    local lines = {}
    for line in out:gmatch("[^\n]+") do
        lines[#lines + 1] = line
    end
    return lines
end

-- The row a following package had while the user pinned it is read no more.
local function drop_pinned(p)
    local path = lock.path()
    local packages = lock.read(path)
    if not packages or not packages[p.id] then return end
    packages[p.id] = nil
    local ok, err = lock.write(packages, path)
    if not ok then ttymap.log.warn("pack: cannot write " .. lock.name() .. ": " .. tostring(err)) end
end

-- Read again for every package: another ttymap may have written since.
local function write_lock(p, commit)
    local packages, err = lock.read(lock.path(p))
    if not packages then return nil, err end
    if not lock.matches(packages[p.id], p, commit) then
        packages[p.id] = { source = p.source, version = p.version, commit = commit }
        local ok, write_err = lock.write(packages, lock.path(p))
        if not ok then return nil, write_err end
    end
    if p.follows then drop_pinned(p) end
    return true
end

-- `text` on one line, without the credentials of a URL in it.
function M.clean(text)
    text = text:gsub("://[^/%s]*@", "://"):gsub("%s+", " ")
    return text:match("^ ?(.-) ?$")
end

local function set_failed(p, message)
    p.state, p.message = "failed", M.clean(message)
end

local function width(text) return utf8.len(text) or #text end

-- summary(changed, failed, names, width) -> "1 failed, 2 changed: a, b",
-- with the names that do not fit in `width` columns as "and N more";
-- the first is always there.
function M.summary(changed, failed, names, room)
    if changed == 0 or #names == 0 then return ("%d changed, %d failed"):format(changed, failed) end
    local head = (failed > 0 and ("%d failed, "):format(failed) or "") .. ("%d changed: "):format(changed)
    local text
    for n = #names, 1, -1 do
        text = head .. table.concat(names, ", ", 1, n)
        if n < #names then text = text .. (" and %d more"):format(#names - n) end
        if width(text) <= room then return text end
    end
    return text
end

-- What the update changed, for the next start.
local function remember(packages)
    local changed = {}
    for _, p in ipairs(packages) do
        if p.outcome == "changed" then changed[p.id] = { from = p.from, commit = p.commit, log = p.log or {} } end
    end
    if not next(changed) then return end
    local ok, err = lock.write_updated(os.time(), changed)
    if not ok then ttymap.log.warn("pack: cannot write updated.json: " .. tostring(err)) end
end

-- Fetches at once. lazy.nvim has no limit, vim-plug 16; a burst of git
-- processes is what a limit prevents.
M.CONCURRENCY = 8

-- The operation running or last run, for `ttymap.pack.progress`.
M.current = nil

-- The whole operation; runs inside the coroutine. Packages are fetched
-- at once, up to `CONCURRENCY`, and load in their order as each one and
-- all before it have arrived.
local function operate(kind, packages, hooks, locked, op)
    local git_missing = false ---@type boolean?

    local function fail(p, what, detail, quiet)
        op.failed = op.failed + 1
        local msg = p.name .. ": " .. what
        detail = M.clean(detail or "")
        set_failed(p, detail == "" and what or (what .. ": " .. detail))
        ttymap.log.warn("pack: " .. msg .. ": " .. detail)
        if not quiet then hooks.notify(msg, "warn") end
    end

    -- Everything up to loading, in a coroutine of its own.
    local function fetch_one(p)
        local entry = locked[lock.name(p)][p.id]
        local before = M.head(p.dir)
        local at_lock = before and lock.matches(entry, p, before) and (not p.pin or before == p.pin)
        if kind == "restore" and at_lock then
            p.state, p.message, p.outcome = "ok", nil, "same"
            return
        end

        p.state, p.started = "working", ttymap.now()
        local target = p.pin or p.version or "HEAD"
        if not p.pin and kind ~= "update" and lock.declares(entry, p) then target = entry.commit end
        local commit, step, detail, no_git = fetch(p, target, kind == "update" and LOG_DEPTH + 1 or 1)
        p.took = ttymap.now() - p.started
        if not commit then
            -- The first to find git missing says so, for all.
            local quiet = no_git and git_missing
            git_missing = git_missing or no_git
            -- Offline, a package with a copy from before says so once, itself.
            quiet = quiet or (kind == "install" and step == "fetch" and p.fallback ~= nil)
            local what = no_git and "cannot run git" or step == "pin" and "not the pinned commit" or (step .. " failed")
            fail(p, what, detail, quiet)
            p.failed_fetch = true
            return
        end

        p.state, p.message, p.commit = "ok", nil, commit
        p.outcome = not before and "installed" or commit ~= before and "changed" or "same"
        if commit ~= before then
            op.changed = op.changed + 1
            p.from, p.updated_at = before, os.time()
            if kind == "update" and before then p.log = log(p, before, commit) end
        end
        local ok, err = write_lock(p, commit)
        if not ok then fail(p, "lock failed", err) end
        p.stale = p.loaded and commit ~= before
        op.restart = op.restart or p.stale
    end

    local function arrive(p)
        if p.failed_fetch then
            hooks.failed(p)
        elseif not p.loaded then
            hooks.load(p)
        end
    end

    local fetching, next_up, to_load = {}, 1, 1
    while to_load <= #packages do
        while #fetching < M.CONCURRENCY and next_up <= #packages do
            local p = packages[next_up]
            next_up = next_up + 1
            if git_missing then
                set_failed(p, "cannot run git")
                p.failed_fetch, p.done = true, true
                op.done = op.done + 1
            else
                fetching[#fetching + 1] = { p = p, co = coroutine.create(fetch_one) }
            end
        end
        local still = {}
        for _, r in ipairs(fetching) do
            local ok, err = coroutine.resume(r.co, r.p)
            if not ok then error(err, 0) end
            if coroutine.status(r.co) == "dead" then
                r.p.done = true
                op.done = op.done + 1
            else
                still[#still + 1] = r
            end
        end
        fetching = still
        while to_load <= #packages and packages[to_load].done do
            arrive(packages[to_load])
            to_load = to_load + 1
        end
        if to_load <= #packages then coroutine.yield() end
    end

    if kind == "update" then remember(packages) end
    if kind ~= "install" then
        local names = {}
        for _, p in ipairs(packages) do
            if p.outcome == "changed" or p.outcome == "installed" then names[#names + 1] = p.name end
        end
        local summary = M.summary(op.changed, op.failed, names, TOAST_WIDTH)
        local restart = "Restart ttymap to load changes"
        if not op.restart then
            hooks.notify(summary)
        elseif width(summary) + 2 + #restart <= TOAST_WIDTH then
            hooks.notify(summary .. ". " .. restart)
        else
            -- Two toasts, rather than one cut short.
            hooks.notify(summary)
            hooks.notify(restart)
        end
    elseif op.restart then
        hooks.notify("Restart ttymap to load changes")
    end
end

-- The packages whose lockfile can be read; complains about the others.
local function with_lockfile(packages, hooks, locked)
    local usable = {}
    for _, p in ipairs(packages) do
        local name = lock.name(p)
        if locked[name] == nil then
            local content, err = lock.read(lock.path(p))
            if not content then
                ttymap.log.warn("pack: cannot read " .. name .. ": " .. tostring(err))
                hooks.notify("pack: cannot read " .. name, "warn")
            end
            locked[name] = content or false
        end
        if locked[name] then
            usable[#usable + 1] = p
        else
            set_failed(p, "cannot read " .. name)
            hooks.failed(p)
        end
    end
    return usable
end

-- start(kind, packages, hooks [, locked]) — begin one operation.
--
-- `kind` is "install", "restore" or "update"; `hooks` has
-- `load(package)`, `failed(package)` for one that could not be installed,
-- `notify(msg, level)` and, optionally, `started(op)`. Each package's
-- `state`, `message`, `commit`, `started`, `took`, `from`, `updated_at` and `log`
-- follow the operation, for `ttymap.pack.list`; `op`, also `M.current`,
-- counts it. `locked` is the content of the lockfiles the caller has
-- just read, by `lock.name`.
function M.start(kind, packages, hooks, locked)
    if running then
        hooks.notify("pack: another operation is in progress", "warn")
        return
    end
    locked = locked or {}
    local usable = with_lockfile(packages, hooks, locked)
    if #usable == 0 then return end

    running = true
    for _, p in ipairs(usable) do
        p.state, p.message, p.started, p.took, p.from = "waiting", nil, nil, nil, nil
        p.stale, p.done, p.failed_fetch, p.outcome, p.log, p.updated_at = nil, nil, nil, nil, nil, nil
    end
    local op = { kind = kind, packages = usable, done = 0, failed = 0, changed = 0, restart = false, running = true }
    M.current = op
    if hooks.started then hooks.started(op) end
    local co = coroutine.create(operate)
    local subscription
    subscription = ttymap.on_tick(function()
        local ok, err = coroutine.resume(co, kind, usable, hooks, locked, op)
        if not ok then
            ttymap.log.error("pack: " .. tostring(err))
            hooks.notify("pack: internal error", "error")
            for _, p in ipairs(usable) do
                if p.state == "waiting" or p.state == "working" then
                    set_failed(p, "internal error")
                    op.failed = op.failed + 1
                end
                hooks.failed(p)
            end
            op.done = #usable
        end
        if coroutine.status(co) == "dead" then
            running, op.running, op.ended = false, false, ttymap.now()
            subscription:remove()
        end
    end)
end

return M
