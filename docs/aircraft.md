# The aircraft

The aircraft [the flight](flight.md) flies out of the box, as *Fly* in
the `:` palette lists them. The airliner, the fighter and the shuttle
take [the flight's keys](flight.md#keys); the drone has its own.

## Airliner and fighter

| | Airliner | Fighter |
| --- | --- | --- |
| Bank | 15° a press, up to 45° | 25° a press, up to 75° |
| Turn at full bank | 20°/s | 45°/s |
| Nose up / down | 5° a press, up to 20° | 10° a press, up to 40° |
| Climb at 250 m/s | about 85 m/s | about 160 m/s |
| Speed | starts at 80 m/s, reaches 90% of a new speed in about 3.4 s | starts at 250 m/s, about 1.1 s |
| Ceiling | 12000 m above the sea | 15000 m |
| Chase distances | 60, 120 (start), 250, 500, 1000 m | 30, 60 (start), 120, 250, 500 m |
| Afterburner | | A flickering flame, longer the faster it flies |

## Drone

The drone hovers 150 m over the place the map shows, facing where the
camera faces. It goes where
its keys say, stops when they are let go, and slides along walls.

| Keys | Map action | What it does |
| --- | --- | --- |
| `k` `Up` / `j` `Down` | pan up / down | Forward / back, where it faces |
| `h` `Left` / `l` `Right` | pan left / right | Sideways left / right |
| `<` / `>` | turn | Turn left / right |
| `K` / `J` | | Up / down, 1.5 to 300 m over the ground |
| `(` / `)` | pitch up / down | Its camera looks up / down, from straight down to 60° above level |
| `a` `+` / `z` `-` | zoom in / out | Camera closer / farther: 120, 60, 30, 12 m behind it, then its own camera |
| `e` | | Speed: walk (5 km/h), town (29 km/h, the start), fast (101 km/h) |
| `Space` | | Stop |
| `f` | | Stop flying |

With key releases a tap moves it a little and a held key at full speed;
without, it moves while the terminal repeats the key. The wheel steps the camera; a drag turns the drone and tilts its
camera.

## Shuttle

The shuttle flies as the airliner and the fighter do, with the same keys.
It has no ceiling and flies up to 7800 m/s, about 28,000 km/h, high
enough to see the [earth as a ball](3d-view.md). It starts at a runway's
height, 15 m over the ground, at 120 m/s.

| | Shuttle |
| --- | --- |
| Bank | 20° a press, up to 70° |
| Turn at full bank | 40°/s |
| Nose up / down | 10° a press, up to 75° |
| Speed | 90–7800 m/s: 20 m/s a press up to 300 m/s, 500 m/s a press above |
| Speeding up | 90% of a new speed in about 3.5 s |
| Ceiling | none |
| Chase distances | 40, 80, 160 (start), 400, 1000, 3000 m |

More than 20 km over the ground, its nose stays where it was put instead
of levelling out. Its least speed rises there by 1 m/s for every 60 m
over 20 km, so it never hangs in space. That is about 1400 m/s at 100 km,
and its top speed from about 480 km up.

- **Up**: hold `k` to its top speed, about 25 presses, and hold `K` until
  the nose is up. 100 km comes in about 20 seconds, 1000 km in under
  three minutes.
- **Back**: turn with `h` or `l` and press `J` until the nose is down.
  Dive fast. About 30 km up, pull up with `K`, then slow down with `j`
  below 20 km, where it levels out again.
