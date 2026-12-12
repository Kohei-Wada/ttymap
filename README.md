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

## Install

```bash
yay -S ttymap        # Arch Linux (AUR)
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
| `3` | 3D view; `<` `>` turn, `(` `)` tilt |
| `:` / `/` | Command palette / location search |
| `?` | Help with every key |
| `q` | Quit |

The full key list, CLI flags, headless `ttymap snap` and external control: [docs/usage.md](docs/usage.md).

## Documentation

- **[docs/install.md](docs/install.md)** — install options, packaging, platform support, troubleshooting.
- **[docs/usage.md](docs/usage.md)** — CLI, keys, headless snapshot, proxy, external control socket.
- **[docs/plugins.md](docs/plugins.md)** — the 22 bundled plugins.
- **[docs/configuration.md](docs/configuration.md)** — `init.lua` reference, runtime path resolution, file locations.
- **[docs/lua-architecture.md](docs/lua-architecture.md)** — plugin authoring guide: `ttymap.api.*` surface, shared libraries (`ttymap.fmt` / `.window` / `.animation` / `.director` / `.location` / `.geo`), [scriptable scenes](docs/lua-architecture.md#scriptable-scenes), plugin shapes, dispatcher semantics.
- **[docs/architecture.md](docs/architecture.md)** — system layout, threads, message + render flow, focus model, concurrency.
- **[docs/design.md](docs/design.md)** — load-bearing design decisions (UserCommand vs direct call, controller split, Drop-based cleanup).
- **[docs/3d-view.md](docs/3d-view.md)** — how the 3D view works: camera and pitch convention, look, renderer design.
- **[CONTRIBUTING.md](CONTRIBUTING.md)** — build, dev workflow, and a heads-up about breaking changes during this WIP phase. PRs and issues are very welcome.

## Origin

ttymap started as a Rust port of [mapscii](https://github.com/rastapasta/mapscii) — same Braille rendering, same MVT pipeline, same vim-style nav. The Lua plugin runtime and the scriptable-scenes layer (animation + director) grew on top once the engine was solid; the result is a different category of tool now, but mapscii is the seed and deserves the credit.

If you want the **minimum** mapscii-equivalent experience, ttymap with the bundled runtime gives you that out of the box. If you want to tour cities on a script, paint scientific overlays, or wire a live data feed onto the map, the plugin runtime is there for it.

## Roadmap

Principles:

- **Core stays lean.** A map viewer + plugin runtime, not a GIS platform. Tile rendering, projection, navigation, plugin host. Anything domain-specific is a Lua plugin.
- **Plugin-first.** Every built-in is a Lua script — the bridge dogfoods itself.
- **Boring where it matters.** Stable protocols (MVT, OSM), predictable resource use, one binary plus a runtime directory.

Work and plugin candidates are tracked in [GitHub issues](https://github.com/Kohei-Wada/ttymap/issues). Open: alternate tile backends ([#30](https://github.com/Kohei-Wada/ttymap/issues/30) MBTiles, [#31](https://github.com/Kohei-Wada/ttymap/issues/31) PMTiles).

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
