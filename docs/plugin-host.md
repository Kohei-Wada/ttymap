# Notifications, costs and the control socket

Part of [Writing plugins](plugin-api.md).

## Notifications, logs and costs

`ttymap.notify(msg [, opts])` is a top-level function on the
`ttymap` global — it enqueues a `notify`
event on the host bus. The bundled `ttymap.toast` lib
(`runtime/lua/ttymap/toast.lua`, wired up by
`runtime/init.lua`'s `require("ttymap.toast").setup()`) subscribes
via `ttymap.on_event("notify", ...)` ([Events](plugin-loops.md#events)) and renders recent entries
bottom-right, over the windows. Pass `setup({ ttl_secs = …, ring_cap = …,
max_text_width = … })` to override the renderer knobs; skipping
the call disables the toast renderer entirely (the bus event still
fires for any other subscriber).

- **`ttymap.frame.tick_stats([opts]) -> table`** — per-frame Lua cost.
  `{ budget_ms, total = stat, subscribers = { stat + label, ... } }`, and
  `plugins = { plugin, ... }` with `opts.plugins = true`
  where `stat` is `{ last_ms, avg_ms, max_ms, calls, over_budget }`
  (`avg_ms` is a moving average) and `label` is where the callback
  was defined (`plugin/info.lua:138`). `total` covers the whole
  tick fan-out. A subscriber or fan-out over the 16 ms budget logs a
  warning at most once per 10 s with the overrun count; nothing is
  killed or disabled. The bundled `info` plugin shows `total.avg_ms`
  and, over budget, the slowest subscriber.
  `plugins` (built only when asked for)
  charges every callback a plugin registered — `on_tick`,
  `on_event`, keys and palette commands, window and palette specs,
  `ctl.handle`, a flight's or follower's `on_done` / `on_cancel` — to
  that plugin: the innermost `lua/plugin/<name>`
  file on the stack when it was registered, else the innermost Lua
  file (`ttymap.notify`, `init.lua`). A callback that runs another's
  (a `ttymap.notify` publishing to the toast lib) is charged only
  its own time. Each `plugin` is `{ name, frames, mean_ms, p95_ms,
  max_ms, marks, lines, models, bytes, parts }`, the costliest first:
  over its last 300 frames (a frame runs from one map tick to the
  next), Lua time per frame, and per frame the points and labels,
  polylines and models placed or moved, and the bytes those add to
  what the renderer is sent. `parts` is the time and calls since
  start by kind of callback (`tick`, `window`, `palette`, `key`,
  `event`, `ctl`, `camera`). The `Plugins` window shows each plugin's
  `mean_ms`; `ttymap ctl stats` prints the whole table.
- **`ttymap.frame.to_ansi() -> string|nil`** — terminal only: return
  the latest `MapFrame` rendered as an ANSI string, or `nil` if no frame has
  arrived yet. Producers (today: bundled `export.lua`) decide where +
  how to persist it.

## Data credits

A plugin that draws someone's data credits them on the attribution line,
after the map's own:

```lua
local attribution = require("ttymap.attribution")
local credit = attribution.add("Earthquakes: USGS")
-- when the layer is hidden:
credit:remove()
```

The same text added twice shows once.

## The control socket

- **`ttymap.ctl.handle(method, { doc = "...", params = { lon = "number?", ... } }, fn(params, reply))`**
  — answer the control socket's requests for `method` ([External control](scripting.md#the-control-socket)). `doc` and
  `params` are what the `methods` method lists. A param's type is
  `number`, `integer`, `string`, `boolean`, `any`, or a choice of
  strings (`'"2d"|"3d"'`); a trailing `?` makes it optional. The host
  holds each request to them, so `fn` sees only declared params of
  the declared types (an absent `params` is `{}`); a param named
  `wait` makes the host answer a request with `wait = true` only once
  the view has settled. A name already registered, the built-ins
  (`state`, `stats`, `command`, `wait`, `screen`, `lua`, `methods`) included,
  is an error, as is a bad spec. `params` is the request's JSON as a
  Lua table. Call `reply(result)` with a JSON-encodable value, or
  `reply(nil, message)` for an error, exactly once, now or from a
  later callback; a handler that raises answers with the error. The
  bundled `ttymap.ctl` lib adds `setup()` to this table, which
  registers `camera`, `goto` and `say`.
