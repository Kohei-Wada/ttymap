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
    if scheme:lower():match("^https?://$") then return scheme .. host .. path end
    return scheme .. user:gsub(":.*$", "") .. "@" .. host .. path
end

local function url_of(source)
    if source:find("://", 1, true) or source:find("^git@") then return source end
    local owner, repo = source:match("^([%w._-]+)/([%w._-]+)$")
    if not owner then return nil end
    return "https://github.com/" .. owner .. "/" .. repo:gsub("%.git$", "") .. ".git"
end

local function valid_path(path)
    for segment in (path .. "/"):gmatch("([^/]*)/") do
        if segment == "" or segment == "." or segment == ".." then return false end
    end
    return true
end

local function valid_root(root)
    return type(root) == "string" and not root:find("\\", 1, true) and not root:find("^%a:") and valid_path(root)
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

-- A plugin or repository name compared as lazy.nvim compares them:
-- `ttymap-geo-quiz` and `geo_quiz` are one name.
function M.normname(name)
    return (name:lower():gsub("^ttymap%-", ""):gsub("%.ttymap$", ""):gsub("[%.%-]lua", ""):gsub("[^a-z]+", ""))
end

-- ttymap's own `opts` is keyed by plugin name.
local function check_opts(opts, names)
    if opts == nil then return true end
    if type(opts) ~= "table" then return nil, "opts must be a table" end
    if names == nil then return true end
    local known = {}
    for _, name in ipairs(names) do
        known[name] = true
    end
    for name, value in pairs(opts) do
        if not known[name] then
            return nil, ("opts: no plugin %s here; the plugins: %s"):format(tostring(name), table.concat(names, ", "))
        end
        if type(value) ~= "table" then return nil, "opts." .. name .. " must be a table" end
    end
    return true
end

-- A name used in a declaration of ttymap's repository that now lives
-- in a default repository is an error naming that one.
local function check_moved(plugins, opts)
    local used = table.move(plugins, 1, #plugins, 1, {})
    for name in pairs(type(opts) == "table" and opts or {}) do
        used[#used + 1] = name
    end
    for _, d in ipairs(defaults) do
        local norm = not d.plugins and M.normname(d.id:match("[^/]+$"))
        for _, u in ipairs(norm and used or {}) do
            if type(u) == "string" and M.normname(u) == norm then
                return nil, ('%s is in %s now: declare { "%s" } (docs/migrating.md)'):format(u, d.source, d.source)
            end
        end
    end
    return true
end

-- The plugins of ttymap's repository: its default list and those the
-- declaration names.
local function names_of(default, plugins)
    local seen, names = {}, {}
    for _, list in ipairs({ default.plugins, plugins }) do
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

local function gone(source)
    return (
        'plugins = { ... } is gone: a repository holds one plugin, found by its name. Declare { "%s" }, '
        .. 'with main = "name" where it cannot be found (docs/migrating.md)'
    ):format(source)
end

-- parse(entry) -> package | nil, err
--
-- package = { id, name, url, source, version?, pin?, root?, local_dir?,
-- main?, plugins?, opts?, keyed, config?, enabled, bundled, follows }.
-- `url` is what git gets; `source` is `url` without secrets. `bundled`
-- marks a default repository, `follows` that its version is the default
-- one; `pin` is then the commit of that version, the only one fetched.
-- Only ttymap's own repository has `plugins` here, with `opts` keyed by
-- plugin name; another gets its one plugin, `main` or the one found,
-- when it is loaded.
function M.parse(entry)
    if type(entry) == "string" then entry = { entry } end
    if type(entry) ~= "table" then return nil, "expected a source string or a table" end
    local source = entry[1]
    if type(source) ~= "string" or source == "" then return nil, "no source" end
    -- git would read a leading dash as an option.
    if source:find("^-") then return nil, "a source cannot start with '-'" end
    local url = url_of(source)
    if not url then return nil, "the source must be owner/repo or a URL" end
    local id = id_of(url)
    if not valid_path(id) then return nil, "bad path in the source" end
    local default = default_of(id)
    -- ttymap's own repository keeps `plugins = { ... }` until they move out.
    local own = default ~= nil and default.plugins ~= nil

    local version = entry.version
    if version ~= nil and (type(version) ~= "string" or version == "") then return nil, "version must be a string" end
    if version and version:find("^-") then return nil, "a version cannot start with '-'" end
    local root = entry.root
    if root ~= nil and not valid_root(root) then return nil, "root must be a relative path inside the repository" end
    local dir = entry.dir
    if dir ~= nil and (type(dir) ~= "string" or dir == "") then return nil, "dir must be a path" end
    if dir and version then return nil, "dir and version cannot go together" end
    if entry.plugins ~= nil and not own then return nil, gone(source) end
    local main = entry.main
    if main ~= nil and (own or type(main) ~= "string" or not main:find("^[%w_]+$")) then
        return nil, own and "main does not go with ttymap's own repository" or "main must be a plugin name"
    end
    local plugins = own and copy_plugins(entry.plugins)
    if own and not plugins then return nil, "plugins must be a list of names" end
    if entry.config ~= nil and type(entry.config) ~= "function" then return nil, "config must be a function" end
    if entry.enabled ~= nil and type(entry.enabled) ~= "boolean" then return nil, "enabled must be true or false" end

    local bundled = default ~= nil
    local follows = bundled and version == nil and dir == nil
    if bundled then
        root = root or default.root
        version = version or (not dir and (default.version or ("v" .. ttymap.version))) or nil
    end
    local names = nil
    if own then
        ---@cast default -nil
        if entry.plugins == nil then plugins = copy_plugins(default.plugins) end
        ---@cast plugins -nil
        names = names_of(default, plugins)
        local ok, err = check_moved(plugins, entry.opts)
        if not ok then return nil, err end
    end
    local ok, err = check_opts(entry.opts, names)
    if not ok then return nil, err end

    return {
        id = id,
        name = default and default.name or id:match("[^/]+$"),
        url = url,
        source = without_secrets(url),
        version = version,
        pin = follows and default.commit or nil,
        root = root,
        local_dir = dir and dir:gsub("[/\\]+$", ""),
        main = main,
        plugins = plugins or nil,
        opts = entry.opts,
        keyed = own,
        config = entry.config,
        enabled = entry.enabled ~= false,
        bundled = bundled,
        follows = follows,
    }
end

return M
