# ttymap

[![CI](https://github.com/Kohei-Wada/ttymap/actions/workflows/ci.yml/badge.svg)](https://github.com/Kohei-Wada/ttymap/actions/workflows/ci.yml)
[![AUR version](https://img.shields.io/aur/version/ttymap)](https://aur.archlinux.org/packages/ttymap)

**Terminal-native scriptable globe.** Mapbox Vector Tiles rendered as Unicode Braille with ANSI 256-color, on top of a first-class Lua plugin runtime — real-time data overlays, animated camera tours, scientific computations, and a small "scriptable scenes" engine (animation + coroutine scheduler) that turns ttymap into a programmable canvas for spatial data.

> ⚠️ **Work in progress.** Stable enough to use daily, but APIs (CLI flags, Lua surface, config schema) may change without notice during the WIP phase.

https://github.com/user-attachments/assets/63c6415f-9d3e-4d0c-957c-92ca5f326e43

3D view: Shinjuku, then Tokyo Skytree (`vhs vhs/3d.tape`):

https://github.com/user-attachments/assets/4846d819-1531-4e62-bfbd-e3d9c6a34fd9

<details>
<summary>Screenshots</summary>

Default view with help panel and satellite tracker:

![ttymap default view with help panel and satellite tracker](assets/ttymap-default.png)

Bright theme:

![ttymap bright theme](assets/ttymap-bright.png)

Tokyo zoomed in with the wiki panel open:

![ttymap zoomed-in Tokyo with wiki panel](assets/ttymap-zoom-wiki.png)

</details>

## What you get

- **Map core** — MVT decoding, Mercator projection, Braille rendering at 2×4 sub-pixels per cell, ANSI 256-color, per-feature spatial indexing (R-tree). The original `mapscii`-style terminal viewer is here as one component.
- **Vim-style navigation** — `hjkl` pan, `b`/`w` fast pan, `C-u`/`C-d` half-screen pan, `a`/`z` zoom, `gg` world view, `0` reset, mouse drag + scroll.
- **3D view** — `3` tilts the map into a 3D view with buildings at their heights; `<`/`>` turn it, `(`/`)` tilt it, or drag with the right mouse button (Ctrl + left drag) to do both.
- **Command palette** — `:` for actions, `/` for Nominatim location search.
- **Floating windows** — plugin windows sit over the map at the left, right or center, where [`init.lua`](docs/configuration.md#windows) says; `\` hides them.
- **Lua plugin runtime** — every in-tree feature is a Lua script under `runtime/lua/plugin/` or `plugins/lua/plugin/`; user plugins go in `~/.config/ttymap/lua/plugin/` (Neovim-style stem-dedup).
- **Plugin manager** — declare plugins from git repositories in `init.lua`; they are fetched in the background and pinned by a lockfile. See [docs/configuration.md](docs/configuration.md#plugins-from-git-repositories).
- **Lua-based config** — `~/.config/ttymap/init.lua`, with conditional / computed values (the killer feature over TOML).
- **Scriptable scenes** — `ttymap.animation.fly_to` (frame-based pan/zoom) + `ttymap.director` (coroutine scheduler with `fly` / `wait` / `tween` primitives). Plugins can choreograph multi-step camera + overlay sequences as procedural Lua.
- **Headless snapshot** — `ttymap snap …` writes the current view as ANSI text for dashboards / cron / pipes.

## Bundled plugins

22 plugins. Ten ship with the runtime; the 12 marked ⬇ are fetched from this repository, at the tag of the running version, on the first start after an install or update (see [Requirements](#requirements)). Choose among those in [`init.lua`](docs/configuration.md#choosing-plugins). Each is a reference for one shape — toggleable overlay, palette one-shot, window, palette provider, and a quick game. The list is the answer to "what is ttymap actually for". Plus one bundled lib (`ttymap.notify`) that renders `ttymap.notify(...)` toasts bottom-right for every plugin.

| Plugin | What it does |
| --- | --- |
| `aircraft` ⬇ | Live aircraft markers from the OpenSky ADS-B feed; a window lists altitude / speed; Enter centers the map. Anonymous by default; set OpenSky OAuth2 credentials via `require("ttymap.aircraft")` to lift the rate limit. |
| `antipode` ⬇ | `:` palette → fly to the diametrically opposite point on the sphere. "What's directly below me through Earth?" |
| `attribution` | Always-on © OpenStreetMap chrome (legal hygiene for a map renderer). |
| `autospin` ⬇ | `:` palette → camera drifts eastward at a constant rate, looping at the antimeridian. The "this is a globe" demo. Manual pan yields the spin. |
| `bookmark` | `m` opens the list of saved places: `Enter` flies there, `a` adds the current view, `r` renames, `d` `d` deletes. `require("plugin.bookmark").open("home")` goes there from Lua. Persists across sessions via `ttymap.storage`. Reference for runtime-saved state with zero new Rust. |
| `center` | Crosshair at the map center — handy when fast-panning. |
| `export` | `:` palette → dump current frame as ANSI to disk; pipe to `cat` or share as a snapshot. |
| `geo_quiz` ⬇ | "Find this city before time runs out" — a target pops up, you have ~30 s to pan / zoom so the map center lands as close as possible. Submit with Enter; the camera flies out to a view that frames both your guess and the real city with ◎ markers + a connecting line. Score is cumulative km error (golf-style, lower is better). Easy mode shows the country, hard mode doesn't. |
| `geohash` ⬇ | `:` palette → today's [xkcd #426](https://xkcd.com/426/) geohash in your geoip graticule, or any date in the map-center graticule. MD5 of date + DJIA opening (keyless, from geo.crox.net, cached), 30W rule included; ◎ marker, graticule outline, a window with distance from you. |
| `help` | `?` opens the keys of the focused window, then those of plugins and the map. |
| `here` | `:` palette → IP-geolocate then animate the camera home. |
| `info` | Top-right readouts: center / cursor / zoom / pan speed + bearing / solar time / distance from your geoip home / reverse-geocoded place name. |
| `ping_simulation` ⬇ | "Cyber-attack visualisation"-style growing lines pinging between cities — reference for animated polyline overlays. |
| `plugins` | `:` palette → a window with where the loaded plugins come from, their versions, and what failed to install; Enter opens a row, `u` updates, `R` restores. |
| `quake` ⬇ | USGS magnitude-2.5+ earthquakes from the past 24 hours; colored markers + a list window, auto-jumps to the highest-magnitude event. |
| `satellite` ⬇ | Multi-sat tracker (ISS, Hubble, …) with TLE fetch from CelesTrak and SGP4 propagation in Lua. |
| `scalebar` | Bottom-right scale ruler that adapts to current zoom. |
| `search` | Forward geocoding via Nominatim, palette-provider style with debounced input. |
| `terminator` ⬇ | Day/night boundary as a polyline; ☀ subsolar / ☾ antisolar markers; updates from the wall clock. |
| `traceroute` ⬇ | `r` → host prompt → animated polyline grows hop-by-hop along the route as `traceroute(8)` resolves each next-hop IP via ip-api.com; a window lists hops (Enter to fly to a router), per-hop colour gradient, consecutive `*` runs collapsed in the panel. |
| `travel` ⬇ | Curated multi-country itineraries (Japan + Italy out of the box) with an animated tour: pre-overview → stop loop → post-overview, driven by `ttymap.director`. |
| `wiki` ⬇ | Wikipedia geosearch — markers + a window of nearby articles; Enter opens an extract paragraph. |

Each lives as a single `*.lua` (or directory with `init.lua`) under [`runtime/lua/plugin/`](runtime/lua/plugin/) or [`plugins/lua/plugin/`](plugins/lua/plugin/) — readable as a tutorial for writing your own.

## Scriptable scenes

The animation + director libs are the bit that takes ttymap past "interactive viewer" into "programmable globe". A complete tour script:

```lua
local director = require "ttymap.director"

director.run(function()
    ttymap.notify("Starting tour")
    director.fly(139.69, 35.69, 10)            -- yields until the camera arrives in Tokyo
    director.wait(120)                           -- park there for ~2s at 60fps
    director.fly(-74.00, 40.71, 10)            -- glide to New York
    director.wait(120)
    director.fly(2.35,   48.86, 10)            -- glide to Paris
    director.wait(120)
end, {
    on_cancel = function() ttymap.notify("Tour cancelled") end,
})
```

`director.run` registers a coroutine; `director.fly` / `director.wait` / `director.tween` yield until their condition is met. Multiple `run` calls execute in parallel under one `on_tick` driver. Manual user pan / zoom during a `fly` cancels the script via the animation lib's tolerance check — same hook used to bail a tour cleanly.

The travel plugin's pre / stop-loop / post phases are one such script. ping_simulation's per-ping animations are another:

https://github.com/user-attachments/assets/53790bbf-053c-4515-88b6-405b195b82a3

https://github.com/user-attachments/assets/eef66370-2981-475c-9678-39ecf7113bc3

(Regenerate locally with `vhs vhs/travel.tape` / `vhs vhs/ping_simulation.tape`.)

See [`docs/lua-architecture.md`](docs/lua-architecture.md) for the full plugin authoring surface — `ttymap.api.*`, plugin shapes, drain pattern, runtime path resolution, config chain.

## Install

### Requirements

`git` and network access, once per ttymap version, to fetch the [plugins marked ⬇](#bundled-plugins) (about 9 MB on disk). ttymap starts right away and loads them when they arrive. Without git or the network the map and the nine shipped plugins work, and a notification explains the rest.

### Arch Linux (AUR)

```bash
yay -S ttymap
```

Or any other AUR helper / plain `makepkg` against [`aur.archlinux.org/ttymap.git`](https://aur.archlinux.org/packages/ttymap). Installs `/usr/bin/ttymap` + `/usr/share/ttymap/` (bundled runtime).

### Prebuilt binaries

Each [release](https://github.com/Kohei-Wada/ttymap/releases) ships archives for `x86_64-unknown-linux-gnu`, `aarch64-apple-darwin`, `x86_64-apple-darwin` (`.tar.gz`) and `x86_64-pc-windows-msvc` (`.zip`), plus a `SHA256SUMS` file. Each archive unpacks to `ttymap-<version>-<target>/` holding the binary and the bundled `runtime/` tree, which the binary needs to start.

```bash
version=v0.3.2 target=x86_64-unknown-linux-gnu
base=https://github.com/Kohei-Wada/ttymap/releases/download/$version
curl -LO "$base/ttymap-$version-$target.tar.gz" -LO "$base/SHA256SUMS"
sha256sum --check --ignore-missing SHA256SUMS   # macOS: shasum -a 256 --check --ignore-missing SHA256SUMS
tar -xzf "ttymap-$version-$target.tar.gz"
cd "ttymap-$version-$target"
TTYMAP_RUNTIME="$PWD/runtime" ./ttymap
```

The binary doesn't look for `runtime/` next to itself. Either keep `TTYMAP_RUNTIME` pointing at the unpacked `runtime/`, or copy its contents into the data dir it searches by default and put the binary on your `PATH`:

```bash
mkdir -p ~/.local/share/ttymap                 # macOS: ~/Library/Application Support/ttymap
rm -rf ~/.local/share/ttymap/lua               # files of an older version would hide newer ones
cp -r runtime/. ~/.local/share/ttymap/
install -m755 ttymap ~/.local/bin/ttymap
```

On Windows, unpack the `.zip` and set `TTYMAP_RUNTIME` to the unpacked `runtime` folder.

### From source

```bash
git clone https://github.com/Kohei-Wada/ttymap
cd ttymap
make install
```

Installs `~/.cargo/bin/ttymap` + `~/.local/share/ttymap/` (bundled runtime). Single-user, no root. `cargo install` alone fails fast with a "did you `make install`?" message because the runtime needs to be placed.

### Packaging

Distro packagers stage a system layout without root:

```bash
make install-system DESTDIR="$pkgdir" PREFIX=/usr
```

That writes `$DESTDIR$PREFIX/bin/ttymap` and `$DESTDIR$PREFIX/share/ttymap/`; the package manager does the privileged part. `/usr/local/share/ttymap` and `/usr/share/ttymap` are the binary's lowest-priority runtime tiers, so a per-user `make install` always shadows a packaged copy. A reference `PKGBUILD` lives in [`packaging/`](packaging/).

## Usage

**Interactive:**

```bash
ttymap                                       # default position
ttymap --lat 35.68 --lon 139.76 --zoom 10    # Tokyo
ttymap --style bright                        # bright theme
ttymap --no-ui                               # borderless map without always-on UI chrome
ttymap -c 'require("plugin.bookmark").open("home")'   # at the bookmark "home"
```

`-c` runs Lua once `init.lua` is done. See [docs/configuration.md](docs/configuration.md#lua-from-the-command-line).

To use other [colors](docs/configuration.md#colors), set them in `~/.config/ttymap/init.lua`:

```lua
ttymap.opt.colors = { water = "#90daee", road_motorway = 67 }
```

For "jump to my current location" use the bundled `here` plugin from the `:` palette — it does an IP-geolocation lookup on demand and flies the camera over.

**Headless snapshot:**

```bash
ttymap snap --lat 35.68 --lon 139.76 --zoom 12               # → stdout
ttymap snap --lat 35.68 --lon 139.76 --zoom 12 -o tokyo.ans  # → file
```

`snap` emits raw xterm-256 ANSI; `cat` the file in any compatible terminal or pipe to `less -R`.

**External control (Unix only, opt-in):**

```bash
ttymap --listen                  # $XDG_RUNTIME_DIR/ttymap.sock (or --listen PATH / TTYMAP_LISTEN=PATH)
echo '{"type":"Map","args":"PanLeft"}'    | socat - UNIX-CONNECT:$XDG_RUNTIME_DIR/ttymap.sock
echo '{"type":"Map","args":{"ZoomBy":1}}' | socat - UNIX-CONNECT:$XDG_RUNTIME_DIR/ttymap.sock
echo '{"type":"SetTheme","args":"Bright"}' | socat - UNIX-CONNECT:$XDG_RUNTIME_DIR/ttymap.sock
```

The socket (mode `0600`) takes one JSON command per line, shaped like the internal `UserCommand` enum (`ttymap-shared/src/command.rs`); that shape may still change between releases. Malformed lines are logged and dropped.

Press `?` in interactive mode for the live keymap cheatsheet.

## Build

```bash
cargo build       # build.rs compiles proto/vector_tile.proto via protox
cargo test
cargo clippy
```

Rust 2024 edition. The build uses `protox` so no system `protoc` is needed.

## Documentation

- **[docs/architecture.md](docs/architecture.md)** — system layout, threads, message + render flow, focus model, concurrency.
- **[docs/configuration.md](docs/configuration.md)** — `init.lua` reference, runtime path resolution, file locations.
- **[docs/lua-architecture.md](docs/lua-architecture.md)** — plugin authoring guide: `ttymap.api.*` surface, shared libraries (`ttymap.fmt` / `.sidebar` / `.animation` / `.director` / `.location` / `.geo`), plugin shapes, dispatcher semantics.
- **[docs/design.md](docs/design.md)** — load-bearing design decisions (UserCommand vs direct call, controller split, Drop-based cleanup).

## Write-ups

- **[Spinning a Globe in the Terminal](https://wada-dev.com/en/blog/ttymap-terminal-scriptable-globe/)** — what the bundled plugins actually look like in use: planes, earthquakes, the ISS.
- **[Dropping OpenSky to Receive It Myself](https://wada-dev.com/en/blog/rtlsdr-adsb-ttymap-journey/)** — feeding RTL-SDR ADS-B from your own antenna into the map.
- **[You Can't Kill a Thread, So Make It a Process](https://wada-dev.com/en/blog/ttymap-engine-restart-journey/)** — why the engine restarts as a process; relevant if you touch the concurrency model.

## Origin

ttymap started as a Rust port of [mapscii](https://github.com/rastapasta/mapscii) — same Braille rendering, same MVT pipeline, same vim-style nav. The Lua plugin runtime and the scriptable-scenes layer (animation + director) grew on top once the engine was solid; the result is a different category of tool now, but mapscii is the seed and deserves the credit.

If you want the **minimum** mapscii-equivalent experience, ttymap with the bundled runtime gives you that out of the box. If you want to tour cities on a script, paint scientific overlays, or wire a live data feed onto the map, the plugin runtime is there for it.

## Roadmap

Principles:

- **Core stays lean.** A map viewer + plugin runtime, not a GIS platform. Tile rendering, projection, navigation, plugin host. Anything domain-specific is a Lua plugin.
- **Plugin-first.** Every built-in is a Lua script — the bridge dogfoods itself.
- **Boring where it matters.** Stable protocols (MVT, OSM), predictable resource use, one binary plus a runtime directory.

Short-term work + plugin candidates are tracked in [GitHub issues](https://github.com/Kohei-Wada/ttymap/issues). Notable in-flight: alternate tile backends ([#30](https://github.com/Kohei-Wada/ttymap/issues/30) MBTiles, [#31](https://github.com/Kohei-Wada/ttymap/issues/31) PMTiles), persistent plugin storage ([#194](https://github.com/Kohei-Wada/ttymap/issues/194)), declarative plugin SDK ([#217](https://github.com/Kohei-Wada/ttymap/issues/217)).

## Contributing

PRs and issues are very welcome. See [CONTRIBUTING.md](CONTRIBUTING.md) for the dev workflow and a heads-up about breaking changes during this WIP phase.

## Platform support

CI runs on Linux, macOS, and Windows for every push (see [`.github/workflows/ci.yml`](.github/workflows/ci.yml)). Linux is the primary daily-driver target; macOS and Windows are smoke-tested but get less interactive testing.

### Troubleshooting

- **Windows: install via `cargo` directly** — `make install` assumes a POSIX shell. Until the Makefile grows a Windows path, build with `cargo build --release` and copy `target/release/ttymap.exe` plus the `runtime/` directory to wherever you want them. Set `TTYMAP_RUNTIME=path\to\runtime` if you don't place it under the platform-default data dir (`%APPDATA%\ttymap\runtime`).
- **Windows: use Windows Terminal, not legacy ConHost** — Braille glyphs and xterm-256 colors need a font with full Braille coverage (Cascadia Mono works) and a terminal that respects 256-color ANSI. Legacy ConHost (the default `cmd.exe` window pre-Windows 11) renders Braille as boxes and clamps to 16 colors.
- **macOS: tile cache & exported frames live under `~/Library/Caches/ttymap` and `~/Library/Application Support/ttymap`** — different from Linux's XDG paths. The `directories` crate handles this transparently; only relevant if you script around the cache.
- **Mouse drag/scroll on Windows** — works in Windows Terminal; some third-party emulators don't forward mouse events. Toggle off via config if your terminal traps them.

## Map data

Map data © [OpenStreetMap](https://www.openstreetmap.org/copyright) contributors, served by [OpenFreeMap](https://openfreemap.org) (OpenMapTiles schema); the attribution is always shown on the map.

OpenFreeMap tiles carry maritime boundaries only from z4. For the world view (z0–z3) ttymap draws a maritime overlay built from those same OSM lines by [`scripts/gen-maritime.py`](scripts/gen-maritime.py). It is not bundled: it is fetched on first use from the [`data-maritime-1`](https://github.com/Kohei-Wada/ttymap/releases/tag/data-maritime-1) release (about 90 KB, SHA-256 pinned) and cached next to the tile cache. Like all OSM data it is licensed under the [Open Database License (ODbL) 1.0](https://opendatacommons.org/licenses/odbl/); the OpenStreetMap attribution on the map covers its display.

## License

Dual-licensed under either of

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE) or <http://www.apache.org/licenses/LICENSE-2.0>)
- MIT license ([LICENSE-MIT](LICENSE-MIT) or <https://opensource.org/licenses/MIT>)

at your option.

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in the work by you, as defined in the Apache-2.0 license, shall be dual-licensed as above, without any additional terms or conditions.
