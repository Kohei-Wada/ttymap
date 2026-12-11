-- ttymap.pack.lock — the lockfile, `pack-lock.json` next to the user's
-- init.lua so that it can be tracked with dotfiles. Packages that follow
-- the running ttymap are recorded in `following.json` in the data
-- directory instead, as machines sharing dotfiles may differ in version.
--
-- In memory: packages[id] = { source, version?, commit }.

local user_config = require "ttymap.user_config"

local M = {}

local ENOENT = 2

-- A full commit id, SHA-1 or SHA-256.
function M.is_commit(s)
    return type(s) == "string"
        and (#s == 40 or #s == 64)
        and s:find("^%x+$") ~= nil
end

-- The file that records package `p`, by default an ordinary one.
function M.name(p)
    return p and p.follows and "following.json" or "pack-lock.json"
end

function M.path(p)
    if p and p.follows then
        return ttymap.data_dir .. "/pack/" .. M.name(p)
    end
    -- A user may shadow ttymap.user_config with a copy from before config_dir.
    local dir = user_config.config_dir and user_config.config_dir()
    return dir and (dir .. "/" .. M.name())
end

local function quote(s)
    return ttymap.json:stringify(s)
end

-- One sorted line per package, so diffs stay readable.
function M.format(packages)
    local ids = {}
    for id in pairs(packages) do ids[#ids + 1] = id end
    table.sort(ids)

    local lines = {}
    for i, id in ipairs(ids) do
        local p = packages[id]
        local fields = { '"source": ' .. quote(p.source) }
        if p.version then
            fields[#fields + 1] = '"version": ' .. quote(p.version)
        end
        fields[#fields + 1] = '"commit": ' .. quote(p.commit)
        lines[i] = ("    %s: { %s }"):format(quote(id), table.concat(fields, ", "))
    end
    local body = #lines > 0 and ("\n" .. table.concat(lines, ",\n") .. "\n  ") or ""
    return '{\n  "version": 1,\n  "packages": {' .. body .. "}\n}\n"
end

local function valid_entry(id, p)
    return type(id) == "string"
        and type(p) == "table"
        and type(p.source) == "string"
        and (p.version == nil or type(p.version) == "string")
        and M.is_commit(p.commit)
end

function M.parse(text)
    local ok, doc = pcall(function() return ttymap.json:parse(text) end)
    if not ok or type(doc) ~= "table" then return nil, "not valid JSON" end
    if doc.version ~= 1 then return nil, "unknown lockfile version" end
    if type(doc.packages) ~= "table" then return nil, "no packages" end
    local packages = {}
    for id, p in pairs(doc.packages) do
        if not valid_entry(id, p) then
            return nil, "bad entry: " .. tostring(id)
        end
        packages[id] = { source = p.source, version = p.version, commit = p.commit }
    end
    return packages
end

-- Was `entry` locked for what package `p` declares?
function M.declares(entry, p)
    return entry ~= nil and entry.source == p.source and entry.version == p.version
end

-- Is package `p`, checked out at `head`, what `entry` locked?
function M.matches(entry, p, head)
    return M.declares(entry, p) and entry.commit == head
end

-- read([path]) -> packages | nil, err. A missing file is an empty lockfile.
function M.read(path)
    path = path or M.path()
    if not path then return nil, "no config directory" end
    local f, err, errno = io.open(path, "rb")
    if not f then
        if errno == ENOENT then return {} end
        return nil, err
    end
    local text, read_err = f:read("a")
    f:close()
    if not text then return nil, read_err end
    return M.parse(text)
end

-- write(packages [, path]) -> true | nil, err. Written in place, so a
-- symlinked lockfile stays a symlink.
function M.write(packages, path)
    path = path or M.path()
    if not path then return nil, "no config directory" end
    local f, err = io.open(path, "wb")
    if not f then return nil, err end
    local ok, write_err = f:write(M.format(packages))
    local closed, close_err = f:close()
    if not ok then return nil, write_err end
    if not closed then return nil, close_err end
    return true
end

return M
