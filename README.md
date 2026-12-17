# ttymap

[![CI](https://github.com/Kohei-Wada/ttymap/actions/workflows/ci.yml/badge.svg)](https://github.com/Kohei-Wada/ttymap/actions/workflows/ci.yml)
[![AUR version](https://img.shields.io/aur/version/ttymap)](https://aur.archlinux.org/packages/ttymap)

**Terminal-native scriptable globe.** Mapbox Vector Tiles rendered as Unicode Braille with ANSI 256-color (24-bit where the terminal draws it), on top of a first-class Lua plugin runtime — real-time data overlays, animated camera tours, scientific computations, and a control socket that lets a script or an AI agent drive the camera — a programmable canvas for spatial data.

> ⚠️ **Work in progress.** Stable enough to use daily, but APIs (CLI flags, Lua surface, config schema) may change without notice during the WIP phase.

https://github.com/user-attachments/assets/92e9470f-df3a-4659-81f1-310ac50f619b

3D view: Shinjuku, then Tokyo Skytree (`vhs vhs/3d.tape`):

https://github.com/user-attachments/assets/d2d3e069-982f-42fb-9e12-7dec38f371cb

Flight: take off over Lake Kawaguchi, bank past Mt. Fuji, then into the cockpit (`vhs vhs/flight.tape`):

https://github.com/user-attachments/assets/50ab00f2-7efe-4e6a-9f67-a273d54fc257

<details>
<summary>Screenshots</summary>

Mt. Fuji in the 3D view, from Fujikawaguchiko facing S 200°: terrain out to the horizon, with the compass:

![ttymap 3D view of Mt. Fuji rising above Fujiyoshida and Fujikawaguchiko, the horizon behind it, a compass facing S 200°](assets/ttymap-3d-fuji.png)

Haneda Airport in the 3D view, facing north-west, with the aircraft plugin's live markers and window:

![ttymap 3D view of Haneda Airport and Tokyo Bay facing NW 320°, aircraft markers on the airport and an aircraft window listing callsigns, altitudes and speeds](assets/ttymap-3d-aircraft.png)

The flat map turned to NW 335° with the satellite tracker:

![ttymap flat map of East Asia turned to face NW 335°, north 25° right of up, the ISS marked over Japan and a satellite window listing positions and altitudes](assets/ttymap-satellite.png)

</details>

## What you get

- **Map core** — MVT decoding, Mercator projection, Braille rendering at 2×4 sub-pixels per cell, ANSI 256-color (24-bit for `#rrggbb` colors where the terminal draws them), per-feature spatial indexing (R-tree). The original `mapscii`-style terminal viewer is here as one component.
- **Vim-style navigation** — `hjkl` pan, `b`/`w` fast pan, `C-u`/`C-d` half-screen pan, `a`/`z` zoom, `gg` world view, `0` reset, mouse drag + scroll.
- **Turn and tilt** — `<`/`>` turn the map, flat or 3D, and `n` turns it back to north up. `3` tilts it into a 3D view with buildings at their heights and terrain out to the horizon; `(`/`)` tilt it. A right drag (Ctrl + left drag) turns, and in 3D also tilts.
- **Command palette** — `:` for actions, `/` to find a place among the names on screen, as Vim searches the text, and `s` to search the world (Nominatim).
- **Floating windows** — plugin windows sit over the map at the left, right or center, where [`init.lua`](docs/configuration.md#windows) says; `\` hides them.
- **Lua plugin runtime** — every in-tree feature is a Lua script under `runtime/lua/plugin/` or `plugins/lua/plugin/`; user plugins go in `~/.config/ttymap/lua/plugin/` (Neovim-style stem-dedup).
- **Plugin manager** — declare plugins from git repositories in `init.lua`; they are fetched in the background and pinned by a lockfile. See [docs/configuration.md](docs/configuration.md#plugins-from-git-repositories).
- **Lua-based config** — `~/.config/ttymap/init.lua`, with conditional / computed values (the killer feature over TOML).
- **Scriptable camera** — `ttymap.map.fly` glides the camera from Lua; plugins can chain flights with its `on_done` callback.
- **Headless snapshot** — `ttymap snap …` writes the current view as ANSI text for dashboards / cron / pipes.
- **Remote control** — `ttymap --listen`, then `ttymap ctl goto Tokyo Tower`, `ttymap ctl turn 360`, `ttymap ctl screen --png -o view.png`: drive a running ttymap from a script or an AI agent and read back the camera, the place names on screen, or a picture of it.

## Install

```bash
yay -S ttymap                                 # Arch Linux (AUR)
nix profile install github:Kohei-Wada/ttymap  # Nix
```

From source (Rust toolchain; `make install` runs `cargo install` and places the bundled runtime, which plain `cargo install` does not):

```bash
git clone https://github.com/Kohei-Wada/ttymap
cd ttymap
make install
```

Prebuilt binaries, packaging, platform support and troubleshooting: [docs/install.md](docs/install.md).

## Keys

| Keys | What it does |
| --- | --- |
| `h` `j` `k` `l` / `b` `w` / `C-u` `C-d` | Pan / fast pan / half-screen pan |
| `a` / `z` | Zoom in / out |
| `gg` / `0` | World view / back to the start position |
| `<` `>` / `n` | Turn the map / back to north up |
| `3` | 3D view; `(` `)` tilt |
| `f` | Fly over the 3D map |
| `:` | Command palette |
| `/` / `s` | Find a place on screen / search the world |
| `?` | Help with every key |
| `q` | Quit |

Every key, CLI flags, headless `ttymap snap` and external control: [docs/usage.md](docs/usage.md).

## Documentation

- **[docs/install.md](docs/install.md)** — install options, packaging, platform support, troubleshooting.
- **[docs/usage.md](docs/usage.md)** — CLI, keys, headless snapshot, proxy, external control socket.
- **[docs/plugins.md](docs/plugins.md)** — the bundled plugins, and flying over the 3D map.
- **[docs/configuration.md](docs/configuration.md)** — `init.lua` reference, runtime path resolution, file locations.
- **[docs/migrating.md](docs/migrating.md)** — moving a plugin to v0.10.0, old and new lines side by side.
- **[docs/plugin-api.md](docs/plugin-api.md)** — writing plugins: a first plugin, then every name the `ttymap` global and the shared libraries give, by what it does.
- **[docs/lua-architecture.md](docs/lua-architecture.md)** — how the Lua subsystem works inside: the binding layer, loading, the plugin manager.
- **[docs/architecture.md](docs/architecture.md)** — system layout, threads, message + render flow, focus model, concurrency.
- **[docs/design.md](docs/design.md)** — load-bearing design decisions (UserCommand vs direct call, controller split, Drop-based cleanup).
- **[docs/3d-view.md](docs/3d-view.md)** — the 3D view: moving the camera, what it draws, terrain credits.
- **[docs/3d-renderer.md](docs/3d-renderer.md)** — how the 3D view is drawn: bands, terrain, fog, sky, screen to ground.
- **[CONTRIBUTING.md](CONTRIBUTING.md)** — build, dev workflow, and a heads-up about breaking changes during this WIP phase. PRs and issues are very welcome.

## Origin

ttymap started as a Rust port of [mapscii](https://github.com/rastapasta/mapscii) — same Braille rendering, same MVT pipeline, same vim-style nav. The Lua plugin runtime and the remote control grew on top once the engine was solid; the result is a different category of tool now, but mapscii is the seed and deserves the credit.

If you want the **minimum** mapscii-equivalent experience, ttymap with the bundled runtime gives you that out of the box. If you want to tour cities on a script, paint scientific overlays, or wire a live data feed onto the map, the plugin runtime is there for it.

## Roadmap

Principles:

- **Core stays lean.** A map viewer + plugin runtime, not a GIS platform. Tile rendering, projection, navigation, plugin host. Anything domain-specific is a Lua plugin.
- **Plugin-first.** Every built-in is a Lua script — the bridge dogfoods itself.
- **Boring where it matters.** Stable protocols (MVT, OSM), predictable resource use, one binary plus a runtime directory.

Work and plugin candidates are tracked in [GitHub issues](https://github.com/Kohei-Wada/ttymap/issues).

## Map data

Map data © [OpenStreetMap](https://www.openstreetmap.org/copyright) contributors, served by [OpenFreeMap](https://openfreemap.org) (OpenMapTiles schema); the attribution is always shown on the map.

Terrain in the 3D view comes from [AWS Terrain Tiles](https://registry.opendata.aws/terrain-tiles/) (Mapzen; USGS 3DEP, SRTM and GMTED2010, NOAA ETOPO1, Copernicus EU-DEM, Geoscience Australia, Kartverket and others). The full list of sources is in [docs/3d-view.md](docs/3d-view.md#terrain-data-and-attribution); while terrain is drawn, the attribution line credits it.

OpenFreeMap tiles carry maritime boundaries only from z4. For the world view (z0–z3) ttymap draws a maritime overlay built from those same OSM lines by [`scripts/gen-maritime.py`](scripts/gen-maritime.py). It is not bundled: it is fetched on first use from the [`data-maritime-1`](https://github.com/Kohei-Wada/ttymap/releases/tag/data-maritime-1) release (about 90 KB, SHA-256 pinned) and cached next to the tile cache. Like all OSM data it is licensed under the [Open Database License (ODbL) 1.0](https://opendatacommons.org/licenses/odbl/); the OpenStreetMap attribution on the map covers its display.

## License

Dual-licensed under either of

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE) or <http://www.apache.org/licenses/LICENSE-2.0>)
- MIT license ([LICENSE-MIT](LICENSE-MIT) or <https://opensource.org/licenses/MIT>)

at your option.

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in the work by you, as defined in the Apache-2.0 license, shall be dual-licensed as above, without any additional terms or conditions.
