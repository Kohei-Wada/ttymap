# Keys, events and ticks

How a plugin joins the host's loops: top-level functions its setup
calls. Each but `now` returns a handle whose `:remove()` drops that
registration, so a plugin can keep its handles and drop them all the
same way. Part of [Writing plugins](plugin-api.md).

- `ttymap.on_event(name, fn) -> handle` — subscribe to a host
  event by name. See [Events](#events) for the names. `:remove()` drops the subscriber from the bus.
- `ttymap.on_tick(fn [, opts]) -> handle` — call `fn(frame, dt)` once
  per frame (see [Drawing each frame](plugin-drawing.md)), `dt` being
  the seconds the [clock](#the-clock) moved since the previous frame (0
  on the first). Calls stack.
  Frames come at most ~60 Hz (20 Hz when idle), not at the engine's
  render rate, and the rate varies: scale anything timed by `dt`.
  `:remove()` drops the subscriber. With `opts.before_map` it also runs
  before the first map frame arrives, over a `frame` with no map:
  screen-space text draws, points and labels draw nothing (notify uses
  this so popups show while the map loads).
  With `opts.animate` the loop paints at its full rate (~60 Hz) and the
  map redraws the lines and points `fn` draws each frame, for as long as
  the handle stays; register it while something moves and `:remove()`
  it when it stops, as an idle map then costs nothing.
- `ttymap.register_palette_command({ label, invoke [, id, key] }) -> handle`
  — adds a palette row whose `invoke` callback runs in the shared
  Lua state when selected. With `key` (a key string or a list of them)
  the command is bound to those keys on the map too, and the palette and
  the help show them; `key` needs an `id`. An `id` without a `key` adds an
  unbound key the user can bind. `:remove()` drops the row and the key;
  the next palette open won't list it.
- `ttymap.register_keybind({ id, key, invoke [, label, on_release] }) -> handle`
  — a key on the map with no palette row. `invoke` runs on each press and
  each repeat while the key is held. `:remove()` drops it; the next
  press of that key falls through to the keymap as if the plugin had
  never bound it. See [Holding a key](#holding-a-key) for `on_release`.
- `ttymap.now() -> number` — the [clock](#the-clock) in seconds. Only
  differences mean anything. Use it for a deadline or for progress
  measured from a start time, so a timer started between frames still
  lasts its full length.

Keys use the notation of `ttymap.keymap.set` (`"x"`, `"C-x"`, `"Left"`,
`"Enter"`, …); anything else is an error. The `id` is the name the user
rebinds the key by: `ttymap.keymap.set("help", "H")`, or
`ttymap.keymap.del("help")` to unbind it. It may not be a built-in action
or the `id` of another live key. A user's `init.lua` may rebind a plugin
that registers later.

Removal is idempotent — calling `:remove()` on an
already-dropped handle is a no-op. If the palette is open with an
entry visible at the moment a plugin removes it, selecting that
entry afterwards does nothing.

## The clock

`ttymap.now()` and `dt` read ttymap's own clock, not the wall clock. The
loop moves it each time it wakes, so it stands still while a callback
runs: waiting for `ttymap.now()` to pass a time inside one call never
ends. It never goes back.

In the app it keeps pace with the wall clock; a headless run or a fast
replay may run it faster. Use it for anything
timed in the map (animations, deadlines, how long a popup stays). Use
[`ttymap.clock()`](#the-worlds-clock) for where the sun or a satellite
is, and `os.time()` and `os.date()` for real time: when an earthquake
happened, and pacing requests to a server.

## The world's clock

- `ttymap.clock() -> number` — the world's time in unix seconds, with a
  fraction. It is the wall clock until a plugin sets it.
- `ttymap.set_clock{ at?, rate? } -> handle` — set it to `at` (where it
  is when nil), running `rate` times as fast (1 when nil). A `rate` of
  0 stops it; below 0 it runs back. `:remove()` gives it back to the
  wall clock.

The 3D view's sky, the night side of the globe and the stars follow it,
as do `ttymap.sun()` and `ttymap.sgp4.propagate` given no time, the
`satellite` plugin and the solar time `info` shows. A
[sky](configuration.md#sky) held at a look or a time stays held; one at
a solar time such as `"18:30"` takes its day from it. `os.time()`,
`os.date()` and `ttymap.now()` do not follow it.

A clock that was set runs on [ttymap's own clock](#the-clock), so it
stands still inside a callback, and a headless film runs it at its own
pace. The sky is drawn to the minute: a still 3D view is drawn again as
each minute of the world's clock turns, at most once a frame. Running
at 60 it redraws once a second; stopped, never.

There is one clock. A second `set_clock` takes it over, from any plugin,
and the first handle's `:remove()` then does nothing. Nothing else gives
it back, not an error in the plugin's callbacks: remove the handle when
you are done, as when your window closes.

```lua
local fast
ttymap.register_keybind({
    id = "fast_day", key = "T",
    invoke = function()
        if fast then
            fast:remove()
            fast = nil
        else
            fast = ttymap.set_clock{ rate = 1440 } -- a day a minute
        end
    end,
})
```

## Holding a key

`on_release` runs once when a key that ran `invoke` is let go, so a
plugin can act for as long as the key is held:

```lua
local held = false
ttymap.register_keybind({
    id = "boost", key = "b",
    invoke = function() held = ttymap.keymap.releases() end,
    on_release = function() held = false end,
})
```

- Releases come only from terminals that speak the kitty keyboard
  protocol (kitty, ghostty, foot, WezTerm, …), not through tmux.
  `ttymap.keymap.releases()` is true once the terminal has sent one,
  which is when the first key is let go; ask it on each press, and
  where it is false fall back to the presses alone:
  [`ttymap.held`](plugin-libraries.md#held-keys) does both. `on_release` comes
  only for presses made while it is true.
- With two keys held, the terminal repeats only the last one pressed,
  but the first one's `on_release` still waits for it to be let go.
- A release counts once the same key has not come again within 30 ms,
  as some terminals send each repeat as a release and a press. A
  terminal that sends real repeats is trusted at once.
- `on_release` also comes when ttymap can no longer tell: the terminal
  loses focus, the keybind is removed (on the next frame), and for
  Enter, Tab and Backspace, which report no release, right after each
  press. A symbol typed with Shift (`(`, `>`) is reported let go, and
  pressed again if Shift is let go first, under its unshifted key. A
  release ttymap saw no press for lets go of the symbols held. Opening
  a window or the palette does not end a hold; the release still
  arrives.

## Events

`ttymap.on_event(name, fn)` calls `fn(payload)` for each host event of
that name. `on_event` with a name not in the table is an error, so a
typo fails at load instead of never firing. Per-frame work is not an event:
it subscribes with `ttymap.on_tick`.

| Name              | Fired                                                 | Payload              |
|-------------------|-------------------------------------------------------|----------------------|
| `notify`          | `ttymap.notify(...)` or any host notify call           | `{ message, level }` |

Subscribers under different names are independent. One broken
subscriber doesn't stop the others — errors are logged, shown once
and the dispatch loop continues.
