# ttymap

<!-- video -->

ttymap is a terminal map viewer. It draws OpenStreetMap vector tiles as
Unicode braille, as a flat map or as a 3D view with buildings and terrain,
and almost every feature is a Lua plugin.

- [Install](install.md) it, then [start it and learn the keys](usage.md).
- [The 3D view](3d-view.md), and [flying over it](plugins.md#flight-tps)
  with the other [bundled plugins](plugins.md).
- [Configure it](configuration.md) in `init.lua`: options, keys, colors,
  which plugins load.
- [Write your own plugins](plugin-api.md).
- How it works inside: [architecture](architecture.md),
  [design decisions](design.md), [the Lua subsystem](lua-architecture.md).
- [Moving a plugin to v0.10.0](migrating.md).

The source, issues and releases are on
[GitHub](https://github.com/Kohei-Wada/ttymap).
