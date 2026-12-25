# Testing a plugin

Part of [Writing plugins](plugin-api.md).

`ttymap test [DIR]` runs the tests of the plugin in the repository at
`DIR`, the current directory when not given: every `test/*_spec.lua` in it.
It prints `ok` or `FAIL` for each test, with the reason under a failure,
and exits 0 when all passed, 1 otherwise. No terminal is needed, so it runs
in CI as it runs on your machine.

The plugin is found as [`ttymap.pack`](plugins-from-git.md#plugins-from-git-repositories)
finds a repository's plugin. `--main NAME` names it where that fails, as
`main` does in a declaration.

## A test file

The plugin of [A first plugin](plugin-api.md#a-first-plugin), in
`lua/plugin/pin.lua` of its repository, with this as `test/pin_spec.lua`:

```lua
local t = require "ttymap.test"

describe("pin", function()
    it("pins the map center", function()
        require "plugin.pin"
        ttymap.map.set_camera({ lon = 139.7671, lat = 35.6812 })
        t.step() -- the camera moves at the next frame, as in ttymap
        t.keys("P")
        assert(t.screen():find("pinned 139.7671, 35.6812", 1, true))
    end)
end)
```

`describe` names a group and `it` one test, as in busted. A test fails
on an error: `assert` or `error` gives the reason printed.

Each `it` runs in a ttymap of its own, on an 80×24 screen. The plugin is
on the path but not yet required: the test requires it and calls its
`setup` with the options it wants.

Its `lua/`, then its `test/`, come right after ttymap's own on the path,
before the system's Lua and the current directory, so specs share a
helper: `require "helper"` loads `test/helper.lua`. Tests run in the
repository's root, wherever `ttymap test` was started, so a path such as
`"test/fixtures/a.json"` opens from there. The shipped plugins load as in
ttymap; your `init.lua` and the plugins `ttymap.pack` fetches do not.
Its config, data and cache directories are empty ones that go away after
the test.

## `ttymap.test`

- `t.keys(...)` — press keys, each followed by one frame. A key is named
  as [`ttymap.keymap.set`](configuration.md#keys) names it (`"q"`, `"C-j"`,
  `"Enter"`, `"Esc"`); another string is typed a letter at a time, so
  `t.keys(":", "Toggle quakes", "Enter")` runs a palette command.
- `t.release(...)` — let go of keys, each followed by one frame, for a key's
  [`on_release`](plugin-loops.md#holding-a-key). Until a test calls it,
  ttymap is in a terminal that reports no releases:
  `ttymap.keymap.releases()` is false and no press is held. The first
  release makes it true, as in a terminal, so only presses after it are
  held: `t.keys("l")`, `t.release("l")`, then the presses under test.
  Releases count at once, as from a terminal that sends real repeats.
- `t.step(n?, dt?)` — run `n` frames (1), each moving
  [`ttymap.now()`](plugin-loops.md#the-clock) by `dt` seconds (1/60).
  Nothing else moves it. The world's clock, `ttymap.clock()`, starts
  every test at noon UTC on 2026-01-01 and moves with it, never with the
  wall clock, until the test [sets it](plugin-loops.md#the-worlds-clock).
  Lua's own `os.time()` and `os.date()` still read the wall clock.
- `t.screen()` — the screen the last frame left, its rows joined by `"\n"`.
- `t.ground(metres)` — stand the world on ground `metres` above sea
  wherever the frame has none: `ttymap.world.elevation` and
  `frame:elevation` answer it from then on.
- `t.http(url_part, answer)` — answer `ttymap.http` requests whose URL
  contains `url_part`: `answer` is the body, or a number for that HTTP
  status. The first answer saved that matches wins. Answers come at once.

A test also fails when a callback raises an error, or when a request
matches no saved answer; no request reaches the network.

No map engine runs. Each frame is a blank map of the camera's view: the
screen holds what Lua and the windows draw, not tiles, marks or models.
`elevation` knows no ground until `t.ground` sets it; `roof`, `wall`
and `deck` never know any.

## On GitHub

The plugins of the [ttymap organization](https://github.com/ttymap) run
their tests, and check their Lua's form, lint and types as ttymap checks
its own, with two shared workflows. Any public repository can call them,
in `.github/workflows/ci.yml`:

```yaml
on: [push, pull_request]
jobs:
  lua-lint:
    uses: ttymap/.github/.github/workflows/lua-lint.yml@main
  test:
    uses: ttymap/.github/.github/workflows/test.yml@main
```
