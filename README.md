<p align="center"><img src="site/logo.svg" width="120" alt=""></p>

# ttymap

[![CI](https://github.com/Kohei-Wada/ttymap/actions/workflows/ci.yml/badge.svg)](https://github.com/Kohei-Wada/ttymap/actions/workflows/ci.yml)
[![AUR version](https://img.shields.io/aur/version/ttymap)](https://aur.archlinux.org/packages/ttymap)

<a href="https://terminaltrove.com/ttymap/"><img src="https://cdn.terminaltrove.com/media/badges/tool_of_the_week/svg/terminal_trove_tool_of_the_week_green_on_dark_grey_bg.svg" height="40" alt="Terminal Trove Tool of the Week"></a>

The world in your terminal. Pan it, tilt it into 3D, fly over it, and script all of it in Lua.

https://github.com/user-attachments/assets/5cd2ad02-5a60-452e-8fff-a2ceb39839d2

- **Map**: OpenStreetMap in braille dots, moved with Vim keys or the mouse.
- **3D**: press `3` for terrain out to the horizon and buildings at their real heights.
- **Flight**: press `f` and fly an airliner, a fighter, a drone or a space shuttle over any place on Earth.
- **Plugins**: live aircraft, satellites, earthquakes and more, all written in Lua, as yours can be. [More to add](#get-more-plugins).
- **Remote control**: a script or an AI agent can drive a running map with `ttymap ctl`.

## Install

```bash
yay -S ttymap                                 # Arch Linux (AUR)
yay -S ttymap-bin                             # Arch Linux (AUR), prebuilt for x86_64
nix profile install github:Kohei-Wada/ttymap  # Nix
```

Binaries for macOS, Windows and other Linux, and building from source: [Install](docs/install.md).

## First keys

| Keys | What it does |
| --- | --- |
| `h` `j` `k` `l`, mouse drag | Pan |
| `a` / `z` | Zoom in / out |
| `3` | The 3D view |
| `f` | Fly |
| `:` | Every command |
| `?` / `q` | Help with every key / quit |

## Get more plugins

Drive a car, ride a dragon, see the wind: browse the [ttymap org](https://github.com/ttymap). Some to start with:

- [ttymap-directions](https://github.com/ttymap/ttymap-directions): a route by car, bicycle, on foot or by train and bus, its turns, and a flight along it.
- [ttymap-cars](https://github.com/ttymap/ttymap-cars): a red coupe, a wedge, a kei truck, a city bus and a formula car to drive through the streets and over the bridges.
- [ttymap-boats](https://github.com/ttymap/ttymap-boats): a speedboat, a jet ski and a ferry to drive on the sea, lakes and wide rivers.
- [ttymap-creatures](https://github.com/ttymap/ttymap-creatures): a dragon, whales, a wyvern and a phoenix to fly with, and a dragon to ride.
- [ttymap-weather](https://github.com/ttymap/ttymap-weather): the wind on the map, as arrows or drifting trails, and the weather at a point, from Open-Meteo.
- [ttymap-demos](https://github.com/ttymap/ttymap-demos): scripted scenes for the 3D view.

Name the ones you want in `~/.config/ttymap/init.lua`, and ttymap fetches them on its next start:

```lua
require("ttymap.pack").setup({
    "ttymap/ttymap-directions",
    "ttymap/ttymap-creatures",
})
```

More on this: [Plugins from git](docs/plugins-from-git.md). What comes with ttymap: [Bundled plugins](docs/plugins.md).

## Documentation

[Usage](docs/usage.md), [Configuration](docs/configuration.md), [Writing plugins](docs/plugin-api.md), and [all pages](docs/README.md).

## Status

Usable every day; the command line, the Lua API and the settings may still change between releases.

## Credits

ttymap grew from [mapscii](https://github.com/rastapasta/mapscii). Map data © [OpenStreetMap](https://www.openstreetmap.org/copyright) contributors, served by [OpenFreeMap](https://openfreemap.org) in the OpenMapTiles schema; terrain from [AWS Terrain Tiles](docs/3d-view.md#terrain-data-and-attribution). All sources and their licenses: [Map data](docs/README.md#map-data).

License: [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE), at your option. Pictures and films draw text in JetBrains Mono, under the [SIL Open Font License 1.1](ttymap-app/assets/fonts/OFL.txt). The table of known bridges is OpenStreetMap data under the [ODbL 1.0](ttymap-engine/data/bridges-LICENSE.txt). Contributing: [Contributing](CONTRIBUTING.md).

## Thanks

[@Ignatius18652](https://github.com/Ignatius18652), whose ideas and testing gave ttymap its street names, solid aircraft and faster flying.
