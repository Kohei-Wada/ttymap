# ttymap

ttymap is a terminal map viewer. It draws OpenStreetMap vector tiles as
Unicode braille, as a flat map or as a 3D view with buildings and terrain,
and almost every feature is a Lua plugin.

- [Install](install.md) it, then [start it and learn the keys](usage.md).
- [The 3D view](3d-view.md), and [flying over it](flight.md)
  with the other [bundled plugins](plugins.md).
- [Configure it](configuration.md) in `init.lua`: options, keys, colors,
  which plugins load.
- [Write your own plugins](plugin-api.md). Drive it from a script: [Scripting](scripting.md).
- How it works inside: [architecture](architecture.md),
  [design decisions](design.md), [the Lua subsystem](lua-architecture.md).
- [Moving a plugin to a newer ttymap](migrating.md).

The source, issues and releases are on
[GitHub](https://github.com/Kohei-Wada/ttymap).

## Map data

Map data © [OpenStreetMap](https://www.openstreetmap.org/copyright)
contributors, served by [OpenFreeMap](https://openfreemap.org) in the
OpenMapTiles schema; the attribution is always shown on the map. Terrain
comes from AWS Terrain Tiles; its sources are listed in
[Terrain data and attribution](3d-view.md#terrain-data-and-attribution).

OpenFreeMap tiles carry maritime boundaries only from zoom 4. For the
world view ttymap draws them from an overlay made of the same OSM lines
by [`scripts/gen-maritime.py`](https://github.com/Kohei-Wada/ttymap/blob/main/scripts/gen-maritime.py),
fetched once from the
[`data-maritime-1`](https://github.com/Kohei-Wada/ttymap/releases/tag/data-maritime-1)
release and cached. Like all OSM data it is under the
[Open Database License 1.0](https://opendatacommons.org/licenses/odbl/);
the OpenStreetMap attribution on the map covers it.

The stars of the 3D view are those brighter than magnitude 5 from
[Wikidata](https://www.wikidata.org), under
[CC0](https://www.wikidata.org/wiki/Wikidata:Licensing), kept in
`ttymap-engine/data/stars.tsv` and made by
[`scripts/gen-stars.py`](https://github.com/Kohei-Wada/ttymap/blob/main/scripts/gen-stars.py).

The 3D view stands some 25 large bridges at their real height from
`ttymap-engine/data/bridges.tsv`, made by
[`scripts/gen-bridges.py`](https://github.com/Kohei-Wada/ttymap/blob/main/scripts/gen-bridges.py)
from OpenStreetMap ways, the terrain tiles and each bridge's clearance.
Being OSM data, the table is under the ODbL, not ttymap's license; see
[its notice](https://github.com/Kohei-Wada/ttymap/blob/main/ttymap-engine/data/bridges-LICENSE.txt).

To add a bridge, add a line to `BRIDGES` in the script. Give its
clearance over the sea from two sources that agree within 2 m, and name
them; give its main span's length and the middle of that span. Run the
script as its first lines say, then look at the bridge from the side
with `ttymap snap --3d`.
