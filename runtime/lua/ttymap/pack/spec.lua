-- ttymap.pack.spec — turns one declaration from `ttymap.pack.setup`
-- into a normalized package. Pure: no disk, no network.

local defaults = require "ttymap.pack.defaults"

local M = {}

-- What the source is called on disk and in the lockfile: no scheme,
-- credentials or `.git`, so every spelling of a repository agrees.
local function id_of(url)
    local rest = url:gsub("^%a[%w+.-]*://", "")
    local authority, path = rest:match("^([^/]*)(.*)$")
    rest = authority:gsub("^.*@", "") .. path
    rest = rest:gsub("^/+", ""):gsub("/$", ""):gsub("%.git$", "")
    return (rest:gsub("[^%w._/-]", "_"))
end

-- The lockfile gets committed, so no password or token may reach it.
-- Over HTTP the user name alone can be a token.
local function without_secrets(url)
    local scheme, authority, path = url:match("^(%a[%w+.-]*://)([^/]*)(.*)$")
    if not scheme then return url end
    local user, host = authority:match("^(.*)@(.-)$")
    if not user then return url end
    if scheme:lower():match("^https?://$") then
        return scheme .. host .. path
    end
    return scheme .. user:gsub(":.*$", "") .. "@" .. host .. path
end

local function url_of(source)
    if source:find("://", 1, true) or source:find("^git@") then
        return source
    end
    local owner, repo = source:match("^([%w._-]+)/([%w._-]+)$")
    if not owner then return nil end
    return "https://github.com/" .. owner .. "/" .. repo:gsub("%.git$", "") .. ".git"
end

local function valid_path(path)
    for segment in (path .. "/"):gmatch("([^/]*)/") do
        if segment == "" or segment == "." or segment == ".." then
            return false
        end
    end
    return true
end

local function valid_root(root)
    return type(root) == "string"
        and not root:find("\\", 1, true)
        and not root:find("^%a:")
        and valid_path(root)
end

local function copy_plugins(plugins)
    if plugins == nil then return {} end
    if type(plugins) ~= "table" then return nil end
    local out = {}
    for _ in pairs(plugins) do
        local name = plugins[#out + 1]
        if type(name) ~= "string" then return nil end
        out[#out + 1] = name
    end
    return out
end

local function default_of(id)
    for _, d in ipairs(defaults) do
        if d.id == id then return d end
    end
end

-- With more than one plugin in the repository, `opts` is keyed by
-- plugin name; with one, it is that plugin's own.
local function check_opts(opts, names)
    if opts == nil then return true end
    if type(opts) ~= "table" then return nil, "opts must be a table" end
    if #names < 2 then return true end
    local known = {}
    for _, name in ipairs(names) do known[name] = true end
    for name, value in pairs(opts) do
        if not known[name] then
            return nil, ("opts: no plugin %s here; the plugins: %s"):format(
                tostring(name), table.concat(names, ", "))
        end
        if type(value) ~= "table" then
            return nil, "opts." .. name .. " must be a table"
        end
    end
    return true
end

-- A name used in a declaration of default repository `id` that now
-- lives in another default repository is an error naming that one.
local function check_moved(id, plugins, opts, names)
    local used = table.move(plugins, 1, #plugins, 1, {})
    if type(opts) == "table" and #names ~= 1 then
        for name in pairs(opts) do used[#used + 1] = name end
    end
    for _, d in ipairs(defaults) do
        for _, name in ipairs(d.id ~= id and d.plugins or {}) do
            for _, u in ipairs(used) do
                if u == name then
                    return nil, ('%s has its own repository now: declare { "%s" } '
                        .. "(docs/migrating.md)"):format(name, d.source)
                end
            end
        end
    end
    return true
end

-- The plugins of the repository as far as ttymap knows: the default
-- list of a default repository and those the declaration names.
local function names_of(default, plugins)
    local seen, names = {}, {}
    for _, list in ipairs({ default and default.plugins or {}, plugins }) do
        for _, name in ipairs(list) do
            if not seen[name] then
                seen[name] = true
                names[#names + 1] = name
            end
        end
    end
    table.sort(names)
    return names
end

-- parse(entry) -> package | nil, err
--
-- package = { id, name, url, source, version?, root?, local_dir?, plugins,
-- opts?, keyed, config?, enabled, bundled, follows }. `url` is what git gets; `source`
-- is `url` without secrets. `bundled` marks a default repository, `follows`
-- that its version is the default one, and `keyed` that `opts` is keyed by
-- plugin name.
function M.parse(entry)
    if type(entry) == "string" then entry = { entry } end
    if type(entry) ~= "table" then
        return nil, "expected a source string or a table"
    end
    local source = entry[1]
    if type(source) ~= "string" or source == "" then
        return nil, "no source"
    end
    -- git would read a leading dash as an option.
    if source:find("^-") then return nil, "a source cannot start with '-'" end
    local url = url_of(source)
    if not url then
        return nil, "the source must be owner/repo or a URL"
    end
    local id = id_of(url)
    if not valid_path(id) then return nil, "bad path in the source" end

    local version = entry.version
    if version ~= nil and (type(version) ~= "string" or version == "") then
        return nil, "version must be a string"
    end
    if version and version:find("^-") then
        return nil, "a version cannot start with '-'"
    end
    local root = entry.root
    if root ~= nil and not valid_root(root) then
        return nil, "root must be a relative path inside the repository"
    end
    local dir = entry.dir
    if dir ~= nil and (type(dir) ~= "string" or dir == "") then
        return nil, "dir must be a path"
    end
    if dir and version then
        return nil, "dir and version cannot go together"
    end
    local plugins = copy_plugins(entry.plugins)
    if not plugins then return nil, "plugins must be a list of names" end
    if entry.config ~= nil and type(entry.config) ~= "function" then
        return nil, "config must be a function"
    end
    if entry.enabled ~= nil and type(entry.enabled) ~= "boolean" then
        return nil, "enabled must be true or false"
    end

    local default = default_of(id)
    local bundled = default ~= nil
    local follows = bundled and version == nil and dir == nil
    if bundled then
        root = root or default.root
        version = version or (not dir and (default.version or ("v" .. ttymap.version))) or nil
        if entry.plugins == nil then plugins = copy_plugins(default.plugins) end
    end
    local names = names_of(default, plugins)
    local ok, err = true, nil
    if bundled then ok, err = check_moved(id, plugins, entry.opts, names) end
    if ok then ok, err = check_opts(entry.opts, names) end
    if not ok then return nil, err end

    return {
        id = id,
        name = default and default.name or id:match("[^/]+$"),
        url = url,
        source = without_secrets(url),
        version = version,
        root = root,
        local_dir = dir and dir:gsub("[/\\]+$", ""),
        plugins = plugins,
        opts = entry.opts,
        keyed = #names > 1,
        config = entry.config,
        enabled = entry.enabled ~= false,
        bundled = bundled,
        follows = follows,
    }
end

return M
