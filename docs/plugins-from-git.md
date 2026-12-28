# Plugins from git

ttymap's own extra plugins and plugins from other repositories are
installed with `ttymap.pack`, declared in your `init.lua`.

## Choosing plugins

The plugins marked ⬇ in [Bundled plugins](plugins.md) are not shipped with
ttymap. It fetches them on the first start after an install or update.
Each comes from ttymap's own repository at the tag of the running version,
or from its own repository in the [ttymap org](https://github.com/ttymap)
at the tag the running version names. This needs `git` and the network.

Without it, or when the fetch takes more than 10 seconds, they
load from the copy fetched for the version before, with a notification,
until the new one can be fetched; one that lands later loads on the next
start.

All of them load by default. A declaration of one of these repositories
changes only what it says; the rest stays the default. `enabled = false`
turns a repository off: nothing in it is fetched or loaded. `opts` sets
the options of a plugin in its own repository:
`{ "ttymap/ttymap-<name>", opts = { ... } }`. To leave out `wiki`:

```lua
require("ttymap.pack").setup({
    { "ttymap/ttymap-wiki", enabled = false },
})
```

ttymap's own repository holds several plugins. To load only some, declare it:

```lua
require("ttymap.pack").setup({
    { "Kohei-Wada/ttymap", plugins = { "tps" } },
})
```

`plugins = {}` loads none of them and fetches nothing.
`version` pins them to another tag, branch or commit, recorded in
`pack-lock.json` like [any other plugin](#plugins-from-git-repositories);
without it they follow ttymap and stay out of that file.

Here `opts` is keyed by plugin name. Without `plugins`, all of them still load:

```lua
require("ttymap.pack").setup({
    { "Kohei-Wada/ttymap", opts = { tps = { default = "drone" } } },
})
```

The options of each are in [Bundled plugins](plugins.md). A plugin with
its own repository is not named here: that is an error, the declaration
is skipped and all of ttymap's own plugins load
([Migrating](migrating.md#a-plugin-in-its-own-repository)). `require "plugin.wiki"`
in `init.lua` does not work, unless you have your own copy of that file: a
`~/.config/ttymap/lua/plugin/wiki.lua` replaces the fetched `wiki`
([Runtime path resolution](configuration.md#runtime-path-resolution)).

If `ttymap plugins: checkout failed` comes up on every start, files in the
fetched copy were edited, or ttymap was stopped in the middle of an update.
Delete `~/.local/share/ttymap/pack/github.com/Kohei-Wada/ttymap` and it is
fetched afresh. If `replaced by another file` comes up, an older install
left its plugins in `~/.local/share/ttymap/lua/plugin/`; delete them.

In a git checkout of ttymap that also holds its `runtime/`, they load
from the checkout's `plugins/` directory instead, and nothing is fetched.

## Plugins from git repositories

Declare plugins that live outside ttymap in your `init.lua`, one
repository each. This needs `git`.

```lua
require("ttymap.pack").setup({
    "ttymap/ttymap-demos",
    {
        "ttymap/ttymap-hello",
        version = "v2.0.0",      -- tag, branch or full commit; default: remote HEAD
        opts = { greeting = "hi" }, -- optional; the plugin's options
    },
    { "someone/odd-layout", main = "name" }, -- only where it cannot be found
})
```

A repository holds one plugin. ttymap finds it as lazy.nvim finds a
plugin's main module, once the repository is there: among the modules in
its `lua/plugin/` (`name.lua` or `name/init.lua`), the one named like the
repository, else the only one. Case, a `ttymap-` in front and anything
but letters do not count: `ttymap-geo-quiz` holds `geo_quiz`. It loads as
`require "plugin.<name>"`. Where none is found, or several and none
matches, an error names what is there; `main = "name"` then says which.

The plugin gets its `opts` when it starts, as with lazy.nvim. A wrong
option name is an error where the plugin checks them.

`config = function(opts) ... end` starts the plugin yourself: it runs
once it is loaded, gets `opts` as you wrote it, and ttymap then calls
no `setup`:

```lua
config = function(opts)
    require("plugin.hello").setup(opts)
end
```

> ⚠️ **There is no sandbox.** Installing a plugin runs its author's code
> with your permissions: it can read your files and run programs. Install
> only code you trust, and pin a `version`.

`root = "some/dir"` loads the plugin from that directory of the
repository instead of its top. `owner/repo` means GitHub; a full URL or `git@host:path` works too, with
your usual git credentials. ttymap never prompts for a password.

`enabled = false` keeps a declared package from being fetched or loaded.

`dir = "/path/to/checkout"` loads the package from that directory as it
is, without git or the lockfile, so edits show on the next start: for
working on a plugin ([In a git repository](plugin-api.md#in-a-git-repository)).
It does not go with `version`.

A plugin that is not installed yet is fetched in the background when
ttymap starts, and works as soon as it arrives. Several repositories are
fetched at once; their plugins still load in the order they are declared.

When a start has plugins to install, the **Plugins** window (below) opens
by itself. After an install that went well it closes again two seconds
later, unless you pressed a key in it. Keys it does not use still move
the map.

Apart from [ttymap's own plugins](#choosing-plugins), which follow the running version,
nothing else is fetched or changed without one of these palette (`:`) commands:

| Command | What it does |
|---|---|
| **Restore plugins** | make every declared plugin match the lockfile |
| **Update plugins** | look every `version` up again and rewrite the lockfile. A tag normally stays put; a branch moves |

Code that is already loaded keeps running until you restart ttymap.

**Plugins** opens a window with one row per source: ttymap itself, its
fetched plugins (`ttymap extras`, and each that has its own repository),
your own (`init.lua`), and each package. The rows stand in sections by
state, those that need you first: Failed, Working, Updated, Installed,
Loaded, Not loaded.

A failed row shows why under it; an updated one, marked `●` in a color
of its own, shows the commits it moved from and to, and the newest
commit subjects. The last update that changed something stays under
Updated after a restart, with when it ran, until another one changes
something or the commit is no longer checked out.

Enter opens a row: its plugins and the installed commit. Each plugin row
also shows its Lua time per frame. `u` and `R` do the same as the two
commands, and the window opens by itself for those.

The top right counts the repositories fetched from git. While they are
fetched, a thin bar under the keys shows how many are done, and the
selection stays on its row as rows change section. Afterwards that line
says what came of it, naming what changed, and once whether to restart.
After an update the selection moves to the first changed row, unless you
moved it. While the window is open, what it shows is not also a toast.

The exact commits are recorded in `pack-lock.json` next to your
`init.lua`. Keep both in your dotfiles and another machine installs the
same commits. The row of a plugin you no longer declare stays, so one
commented out keeps its commit; delete it by hand if you like. A default
plugin whose `version` you drop loses its row the next time it is fetched.
When something fails, run `ttymap --log` to see what git
said.
