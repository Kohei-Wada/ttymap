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
without, it moves while the terminal repeats the key. Two keys held
work best in a terminal with the kitty keyboard protocol, such as kitty,
Ghostty or Alacritty. In others the first, unless a turn, goes on a
second after the second is let go. The wheel steps the camera; a drag turns the drone and tilts its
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
over 20 km, so it never hangs in space.

Above 100 km it flies on free, as far as you like, its top speed
growing by 7800 m/s for every 200 km over 100 km. With `k` held and the
nose up, 1,000 km is a minute from the runway, the Moon's distance
about four. Coming down, the top speed falls again and slows it.

## In orbit

`o` puts the shuttle in orbit above 100 km, from where it is, as fast
and the same way; `o` again frees it, as fast and as steep. Lower, `o`
says why it does nothing.

In orbit gravity alone moves it, round the turning earth: it follows a
great circle, holds its height at orbital speed (the speed dial reads
about 25,000 km/h beside the ISS), sinks slower and climbs faster.
Started beside the ISS at its speed and heading, in orbit, it stays
with it.

Each press pushes it by a fixed step, along, across and over its path,
and a press the other way takes it back:

| Keys | What a press does |
| --- | --- |
| `k` / `j` | 20 m/s faster / slower |
| `h` / `l` | 1 m/s to the left / right |
| `K` / `J` | 1 m/s up / down |

A held key pushes once for each repeat the terminal sends. It neither
banks nor pitches. Under 100 km it flies as above again, as fast and as
steep as it left orbit.

In orbit, the line bottom left says how far the target is, where it is
and how fast it closes: `in orbit  ISS 120 m, 113 m ahead, 40 m above,
10 m right, closing 2.1 m/s`. Ahead, right and above are along, across and over the
shuttle's path, as `k`, `l` and `K` push it. The target is the
satellite picked in the [satellite](plugins.md) panel, the ISS until
another is picked. The line shows once the panel has loaded its orbit.

While the target is ahead and over the top of the view, the chase
camera comes down behind the shuttle and looks up. It keeps the target
a fifth of the way down the view, up to 1000 km away. Where that
would take looking more than 5° up at the shuttle, it looks as before
and only the line tells where the target is. A look down or round with
the look keys lets go of it.

- **Up**: hold `k` to its top speed and hold `K` until the nose is up.
  100 km comes in about 15 seconds where the terminal repeats a held key
  25 times a second. Level out near the ISS's height and press `o`.
- **To the ISS**: from behind it, press `k` twice and it closes at
  40 m/s. Going faster it climbs: tap `J` while the line says the ISS
  is below. Near it,
  press `j` twice to stop. When the line says it is closing or opening
  at under 1 m/s, it holds.
- **Back**: hold `j` and it sinks, or press `o` and fly down. Under
  100 km, pull up with `K` and slow down with `j` below 20 km, where it
  levels out again.
