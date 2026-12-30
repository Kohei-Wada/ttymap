# Flown from outside

With `ttymap --listen`, a script or an AI agent can fly more aircraft
beside yours over the [control socket](scripting.md#the-control-socket),
with the same aircraft, physics and stick:

```bash
ttymap ctl call aircraft_add '{"aircraft":"fighter","label":"wing","color":214}'
ttymap ctl call stick '{"id":"ai1","heading":300,"alt":600,"speed":250}'
ttymap ctl call aircraft
```

| Method | Params | Answer |
| --- | --- | --- |
| `aircraft` | none | `{"aircraft": [...]}`: yours first, with id `user`, while you fly, then the added ones |
| `aircraft_add` | `aircraft` (an aircraft's id, default `fighter`), `id` (default `ai1`, `ai2`, ...), `label`, `color` (a 256-color index), `lon`, `lat`, `alt`, `heading`, `speed`; by default where the map is centred, 300 m over the ground (a drone 100 m) | The aircraft |
| `aircraft_remove` | `id` | `{"removed": id}` |
| `stick` | `id`; `turn` and `climb` (-1..1, a drone `fwd`, `side`, `up`, `turn`) held for `seconds` (default 2); `heading`, `alt` and `speed`, which an autopilot holds until changed; `off` to let go of them; `label` | The aircraft |
| `wall` | `id`, `headings` (one or a list), `distance` (default 2000) | Along each heading, the first building or tree higher than the aircraft: `m` along and its `top`; `m` is `false` when the way is clear as far as buildings are loaded, `"unknown"` where none are |

Each aircraft has `lon`, `lat` (degrees), `alt` (m above sea),
`over_ground` (m), `heading`, `pitch`, `bank` (degrees) and `speed`
(m/s).

An added one also has `label`, `hold` (what its autopilot holds), `hits`
(times the ground's floor, or as `building` a building or a tree, stopped it), `touching`, `wall`
straight ahead within 2 km as above, and `ahead`: the highest ground or
roof 250, 500, 1000 and 2000 m ahead.

An unknown `id` or a bad param is an error. Answers come after the next
frame, from where the aircraft is then.

- Nothing steers them: they meet buildings, trees and the ground as yours does,
  and pass through each other and through yours.
- `wall`, `ahead` and the buildings and trees that stop them are those near
  the camera; past them an aircraft sees and meets none.
- An added aircraft may fly 1.25 times its kind's top speed, so it can
  catch yours flying flat out. Yours keeps its own.
- With no aircraft at all, `aircraft` answers `{"aircraft": []}`.
- With none added and no request waiting, they cost no frame time.
