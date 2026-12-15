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

-- Split the plugin `names` asked of ttymap's repository into those it
-- holds and the declarations of `defaults.others` that serve the rest.
-- No `names` asks for all of them.
local function split_off_others(names)
    local moved, others = {}, {}
    for _, other in ipairs(defaults.others) do
        local taken = {}
        for _, name in ipairs(other.plugins) do
            local asked = names == nil
            for _, n in ipairs(names or {}) do asked = asked or n == name end
            if asked then
                taken[#taken + 1] = name
                moved[name] = true
            end
        end
        if #taken > 0 then
            others[#others + 1] = { other[1], version = other.version, plugins = taken }
        end
    end
    local own = {}
    for _, name in ipairs(names or defaults.plugins) do
        if not moved[name] then own[#own + 1] = name end
    end
    return own, others
end

-- parse(entry) -> package | nil, err
--
-- package = { id, name, url, source, version?, root?, plugins, config?,
-- bundled, follows, others? }. `url` is what git gets; `source` is `url`
-- without secrets. `bundled` marks ttymap's own repository, and `follows`
-- that its version is the running ttymap's. `others` are the declarations
-- of ttymap's other default packages that this one asks for.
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
    local plugins = copy_plugins(entry.plugins)
    if not plugins then return nil, "plugins must be a list of names" end
    if entry.config ~= nil and type(entry.config) ~= "function" then
        return nil, "config must be a function"
    end

    local bundled = id == defaults.id
    local follows = bundled and version == nil
    local others
    if bundled then
        root = root or defaults.root
        version = version or ("v" .. ttymap.version)
        plugins, others = split_off_others(entry.plugins and plugins)
    end

    return {
        id = id,
        name = bundled and defaults.name or id:match("[^/]+$"),
        url = url,
        source = without_secrets(url),
        version = version,
        root = root,
        plugins = plugins,
        config = entry.config,
        bundled = bundled,
        follows = follows,
        others = others,
    }
end

return M
