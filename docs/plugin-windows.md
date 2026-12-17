# Windows and palettes

Part of [Writing plugins](plugin-api.md).

- **`ttymap.window.open(spec) -> window`** — open a focused window
  floating over the map; `window:close()` closes it. Spec carries `name`, `place`, `render`, `items`, `count`,
  `selected`, `handle_key`, `keys`. `place` asks for `"left"` (the default),
  `"right"` or `"center"`; the user's `ttymap.opt.windows[<name>]` wins.
  The window is as tall as what `items` / `render` return, each called at
  most once per frame; `render` is shown while the list is empty. A spec
  with neither draws nothing. Both are passed the width inside the
  window, in columns: longer lines wrap. `selected` returns the index of
  the selected item, which stays in view, and optionally that of the
  last item to show along with it. A long list also gives `count()`, its
  number of items; `items` is then called as `items(width, first, n)` and
  returns only items `first` to `first + n - 1`, about as many as the
  window can show around the selection, so a list of thousands costs a
  window's worth of rows a frame. Without `count`, `items(width)`
  returns the whole list.
- **`ttymap.window.focused() -> { name, keys }`** — the window that
  has focus, with its spec's `keys`; `name` is `""` on the map. While
  the palette has focus, the window that had it before.
- **`ttymap.palette.open(spec) -> window`** — open a palette of your
  own. Spec carries `prompt`, `submit_mode`,
  `filter`, `items`, `execute`, `cancel`, `is_loading`, `select`. (No `poll` —
  async drain belongs in `on_tick`.) `cancel` fires on Esc and
  Enter+empty (default closes); `select(idx)` fires when the row the
  user is on changes, with its index, or nil once no row is left (to
  mark the candidate on the map, say); `submit_mode` controls when `filter`
  fires — `"on_each_key"` (default), `"debounced"` or `{ kind = "debounced", ms = N }`
  (400 ms by default),
  or `"on_enter"` (filter only on Enter+empty). `items()` returns the
  rows, `{ label, hint, color, kind }` each: `hint` is shown in brackets
  on the right; `color` colors the label, a name map drawing takes, an
  xterm-256 index or `"#rrggbb"` (what `frame:labels()` gives), made
  lighter or darker in its own hue where it is too close to the
  palette's background (WCAG 4.5:1) or, a gray, to the grey `kind`;
  `kind`, a short word for what the row is, is shown in grey beside the
  label when the row has room for it after the label and the hint.

## Window keys

A window's `handle_key(key)` gets `key.name`, the key in the notation of
`ttymap.keymap.set` (`"j"`, `"C-n"`, `"Down"`, `"F5"`; nil for other keys
and with Alt), besides `code`, `char`, `ctrl`, `shift` and `alt`.
`code` is one of `"Char"` (the letter is in `char`), `"Enter"`, `"Esc"`,
`"Tab"`, `"BackTab"`, `"Backspace"`, `"Up"`, `"Down"`, `"Left"`,
`"Right"`, `"Home"`, `"End"`, `"PageUp"`, `"PageDown"`, `"Delete"`,
`"Insert"`, `"F1"` to `"F12"`, or `"Other"` for any other key:

```lua
local spec = {
    handle_key = function(key)
        if key.name == "C-n" or key.name == "Down" then select(1) end
        if key.name == "q" or key.name == "Esc" then return { close = true } end
    end,
}
```

It returns nothing to keep the key, `{ close = true }` to close the
window, or `{ ignore = true }` to pass the key on.

## Toggling a window

Because every plugin shares one Lua state, **plugin-local upvalues**
(a `state` table, a `w` window-handle reference) are visible across
the plugin's own `register_*` callbacks. The toggle pattern works
exactly because the closures share the same module-level locals:

```lua
local w = nil
ttymap.register_keybind({ id = "mine", key = "i", invoke = function()
  if not w then w = ttymap.window.open(spec)
  elseif not w:show() then w:close(); w = nil
  end
end })
```

`\` hides all windows, and then the user cannot see what a toggle closes.
`w:show()` brings the windows back with that one focused and returns true,
or returns false when they were not hidden.

Whether a window toggles, opens twice or closes itself is the plugin's
choice: the host gives `open`, `:show()` and `:close()` (idempotent).

## Keys in the help

The help lists the keys of the window that had focus when it opened
(`ttymap.window.focused()`), then the bound plugin keys, then the map
keys (both from `ttymap.keymap.list()`). **The core names no
plugin.**

A window's keys live inline in the
`ttymap.window.open(spec)` spec via
`keys = { {key, label}, ... }`.
