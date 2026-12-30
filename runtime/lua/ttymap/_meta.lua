---@meta
-- The `ttymap` global for lua-language-server: what the host gives every
-- plugin, with the types it takes and returns. ttymap never loads this
-- file. The libraries under `lua/ttymap/` (geo, fmt, location, …) are
-- plain Lua and carry their own comments. Prose and examples:
-- docs/plugin-api.md. A test checks that every name here exists and that
-- every name ttymap gives is here.

---@alias ttymap.Color string|integer A style keyword ("accent", "muted", …), a `ttymap.opt.colors` name, an xterm-256 index, or "#rrggbb".
---@alias ttymap.Anchor "top-left"|"top-right"|"bottom-left"|"bottom-right"|"bottom"

---@class ttymap.Camera
---@field lon number
---@field lat number
---@field zoom number
---@field heading number Degrees clockwise from north the top of the map faces, `0..360`.
---@field pitch number Degrees tilted away from straight down; `0` on the flat map.
---@field mode "2d"|"3d"
---@field alt number|false Metres up the 3D camera was put, as `set_camera` takes it; `false` for a camera circling the ground.
---@field sea boolean `alt` is above the sea.
---@field eye boolean The camera itself stands at `lon`, `lat` and `alt`.
---@field fov number Degrees the 3D map area spans across; 45 unless set.
---@field roll number Degrees the 3D camera banks clockwise, `-180..180`.
---@field driver? "user"|"flight"|"follow" Who moves the camera; `ttymap.map.camera()` only.

---@class ttymap.CameraChange
---@field lon? number
---@field lat? number
---@field zoom? number
---@field heading? number
---@field pitch? number
---@field mode? "2d"|"3d"
---@field alt? number|false Metres above the ground at the point the camera circles; `false` goes back to the ground.
---@field sea? boolean `alt` is above the sea.
---@field eye? boolean Stand the camera itself at `lon`, `lat` and `alt`, looking along `heading` and `pitch`.
---@field distance? number Metres from the camera to the point it circles.
---@field fov? number Degrees the 3D map area spans across, `15..100`.
---@field roll? number Degrees the 3D camera banks clockwise, its right side down.
---@field look_at? { lon: number, lat: number, alt?: number } A point to face, in place of `heading` and `pitch`; `alt` counts as the camera's own.

---@class ttymap.Handle
local Handle = {}
--- Drop the registration. Idempotent.
function Handle:remove() end

---@class ttymap.Window
local Window = {}
--- Close the window. Idempotent.
function Window:close() end
--- Bring hidden windows back with this one focused; false when they were not hidden.
---@return boolean
function Window:show() end

---@class ttymap.Job
local Job = {}
--- `nil, nil` while in flight, then once `body, nil` or `nil, err`; a stale cached copy adds `{ stale = true, age, err }`.
---@return any body
---@return string? err
---@return { stale: boolean, age: number, err: string }? stale
function Job:try_take() end
--- Discard the request.
function Job:cancel() end

---@class ttymap.ProcessJob
local ProcessJob = {}
--- `nil, nil` while running, then once `{ code, stdout, stderr }` or `nil, err`.
---@return { code: integer, stdout: string, stderr: string }?
---@return string? err
function ProcessJob:try_take() end
--- Stop the program and discard its outcome.
function ProcessJob:cancel() end

---@class ttymap.Connection
local Connection = {}
--- The next line, `nil, nil` when none waits, and `nil, err` from then on once the program has ended.
---@return string? line
---@return string? err `"closed"` after a clean exit or `close`, else the exit code and the last line of stderr.
function Connection:try_take() end
--- Queue a line for the program's stdin.
---@param line string
---@return true? ok
---@return ("full"|"closed")? err
function Connection:send(line) end
--- Stop the program. Idempotent.
function Connection:close() end

---@class ttymap.Download
local Download = {}
--- `{ state, total, done, copied, fetched, mb, failed, message }`; `state` is `"running"`, `"done"`, `"part_done"`, `"cancelled"` or `"failed"`.
---@return table
function Download:progress() end
--- Stop after the tiles on their way.
function Download:cancel() end

---@class ttymap.Store
local Store = {}
---@param key string
---@param default? any
---@return any
function Store:get(key, default) end
---@param key string
---@param value any
function Store:set(key, value) end
---@param key string
function Store:delete(key) end

---@class ttymap.Flight
local Flight = {}
--- Stop where the camera is; `on_cancel` does not run.
function Flight:stop() end
--- False once it arrived, was stopped or was cancelled.
---@return boolean
function Flight:active() end

---@class ttymap.Follower
local Follower = {}
--- Move the camera at once and hold the axes given; nothing once the follower ended.
---@param change ttymap.CameraChange
function Follower:set(change) end
--- Hand the camera back; `on_cancel` does not run.
function Follower:stop() end
--- False once stopped or cancelled.
---@return boolean
function Follower:active() end

---@class ttymap.Mark
---@field lon number
---@field lat number
---@field glyph? string
---@field label? string
---@field color? ttymap.Color
---@field alt? number Metres above the ground.
---@field sea? boolean `alt` is above the sea; drawn past the near ground in 3D.

---@class ttymap.Marks
local Marks = {}
--- Replace the whole set.
---@param marks ttymap.Mark[]
function Marks:set(marks) end
function Marks:remove() end

---@class ttymap.Pose
---@field lon? number
---@field lat? number
---@field alt? number
---@field sea? boolean
---@field heading? number
---@field pitch? number Nose up, degrees.
---@field roll? number Right wing down, degrees.

---@class ttymap.Model
local Model = {}
---@param pose ttymap.Pose
function Model:set(pose) end
function Model:remove() end

---@class ttymap.Tle

---@class ttymap.Key
---@field name? string The key in the notation of `ttymap.keymap.set` ("x", "C-n", "Down", "F5"); nil for other keys and with Alt.
---@field code "Char"|"Enter"|"Esc"|"Tab"|"BackTab"|"Backspace"|"Up"|"Down"|"Left"|"Right"|"Home"|"End"|"PageUp"|"PageDown"|"Delete"|"Insert"|"F1"|"F2"|"F3"|"F4"|"F5"|"F6"|"F7"|"F8"|"F9"|"F10"|"F11"|"F12"|"Other"
---@field char? string
---@field ctrl boolean
---@field shift boolean
---@field alt boolean

---@class ttymap.Eye
---@field lon number
---@field lat number
---@field alt number Metres above sea level.
---@field fov number Degrees the map area spans across.
---@field row number How far down the map the point the camera circles lies, 0 top to 1 bottom.
---@field min_look_down number The least angle, in degrees, the keys tilt the 3D camera to look down.

---@class ttymap.Label
---@field text string
---@field lon number
---@field lat number
---@field col integer
---@field row integer
---@field kind string What it names, in a word: "city", "station", "lake", …
---@field color integer|string The color it is drawn in: an xterm-256 index, or "#rrggbb".
---@field street? string For a house number on a flat map, the nearest named road in its tile: a guess at its street.

--- The frame on screen, handed to `ttymap.on_tick` callbacks.
---@class ttymap.Frame
local Frame = {}
---@param lon number
---@param lat number
---@param glyph string
---@param color? ttymap.Color
---@param opts? { alt?: number }
function Frame:point(lon, lat, glyph, color, opts) end
---@param lon number
---@param lat number
---@param text string
---@param color? ttymap.Color
---@param opts? { alt?: number }
function Frame:label(lon, lat, text, color, opts) end
---@param coords number[][] `{ lon, lat [, alt] }` each.
---@param color? ttymap.Color
---@param opts? { alt?: number, halo?: boolean }
function Frame:polyline(coords, color, opts) end
--- A great-circle line between two points `{ lon, lat [, alt] }`.
---@param a number[]
---@param b number[]
---@param color? ttymap.Color
---@param opts? { alt?: number, halo?: boolean }
function Frame:arc(a, b, color, opts) end
---@param anchor ttymap.Anchor
---@param rows_in integer
---@param text string
---@param color? ttymap.Color
---@param opts? { front?: boolean, width?: integer }
function Frame:text_anchored(anchor, rows_in, text, color, opts) end
---@param col integer
---@param row integer
---@param text string
---@param color? ttymap.Color
---@param opts? { reverse?: boolean }
function Frame:text_at(col, row, text, color, opts) end
---@param anchor ttymap.Anchor
---@param rows_in integer
---@return integer
function Frame:anchored_width(anchor, rows_in) end
---@param anchor ttymap.Anchor
---@return integer
function Frame:anchored_rows(anchor) end
--- The camera this frame was drawn from.
---@return ttymap.Camera
function Frame:camera() end
---@return integer
function Frame:area_width() end
---@return integer
function Frame:area_height() end
-- A small flat map of the coast, rivers and large roads, drawn with the next frame.
---@param spec { lon: number, lat: number, zoom: number, heading?: number, cols: integer, rows: integer }
function Frame:inset(spec) end
-- Paint this frame's inset with its top left at a map cell; false when it has none.
---@param col integer
---@param row integer
---@return boolean
function Frame:draw_inset(col, row) end
--- Nil where a camera put with `eye = true` has sky at the screen's center.
---@return number?
function Frame:meters_per_cell() end
---@return boolean
function Frame:show_ui() end
--- Credit for data drawn besides the map tiles, or nil.
---@return string?
function Frame:credits() end
---@return number? lon
---@return number? lat
function Frame:cursor() end
---@return integer? col
---@return integer? row
function Frame:cursor_cell() end
---@param lon number
---@param lat number
---@param opts? { alt?: number, sea?: boolean, occlude?: boolean }
---@return integer? col
---@return integer? row
function Frame:project(lon, lat, opts) end
---@param col integer
---@param row integer
---@return number? lon
---@return number? lat
function Frame:unproject(col, row) end
--- `ttymap.world.elevation`, of this frame.
---@param lon number
---@param lat number
---@return number? metres
function Frame:elevation(lon, lat) end
--- `ttymap.world.roof`, of this frame.
---@param lon number
---@param lat number
---@return number|false|nil metres
function Frame:roof(lon, lat) end
--- `ttymap.world.wall`, of this frame.
---@param lon number
---@param lat number
---@param alt number metres above sea
---@param heading number degrees
---@param distance number metres
---@param opts? { width?: number, trees?: boolean } trees: false leaves the trees out
---@return number|false|nil metres
---@return number? top
---@return number? facing
function Frame:wall(lon, lat, alt, heading, distance, opts) end
--- `ttymap.world.place`, of this frame; at its center when both are nil.
---@param lon? number
---@param lat? number
---@return string?
function Frame:place(lon, lat) end
---@return string? name
---@return string? number
function Frame:street() end
---@return ttymap.Eye?
function Frame:eye() end
---@return ttymap.Label[]
function Frame:labels() end

---@class ttymap.WindowSpec
---@field name string
---@field place? "left"|"right"|"center"
---@field width? integer Cells inside the border.
---@field height? integer Rows inside the border the window may grow to.
---@field render? fun(width: integer, height: integer): table
---@field items? fun(width: integer, first?: integer, n?: integer, height: integer): table
---@field count? fun(): integer
---@field selected? fun(): integer, integer?
---@field handle_key? fun(key: ttymap.Key): table?
---@field keys? { key: string, label: string }[]

---@class ttymap.PaletteItem
---@field label string
---@field hint? string
---@field color? ttymap.Color|string The label's color; also "#rrggbb".
---@field kind? string A short word for what the row is, in grey beside the label.

---@class ttymap.PaletteSpec
---@field prompt? string
---@field submit_mode? "on_each_key"|"on_enter"|{ kind: "debounced", ms: integer }
---@field filter? fun(query: string)
---@field items? fun(): ttymap.PaletteItem[]
---@field execute? fun(index: integer): table?
---@field cancel? fun(): table?
---@field is_loading? fun(): boolean
---@field select? fun(index: integer?)

---@class ttymap
ttymap = {}

---@type string
ttymap.version = ""
--- The per-user data directory, or nil.
---@type string?
ttymap.data_dir = nil
--- The per-user runtime layer, or nil.
---@type string?
ttymap.config_dir = nil
--- The runtime layers, highest priority first.
---@type string[]
ttymap.runtime_path = {}
--- Settings `init.lua` sets (docs/configuration.md).
---@type table
ttymap.opt = {}

--- Whether this run was started with `-c`, `--no-ui`, `--headless`,
--- `--record` or `--listen`, or is `ttymap test`. Set after `init.lua`
--- has run, so `false` while plugins load: ask it from a tick or later.
---@return boolean
function ttymap.scripted() end

--- Show a notification.
---@param message string
---@param opts? { level?: "info"|"warn"|"error" }
function ttymap.notify(message, opts) end

--- The point the sun stands straight over, in degrees.
---@param t? number Unix seconds; `ttymap.clock()` when nil.
---@return { lon: number, lat: number }
function ttymap.sun(t) end

--- The names in a directory, sorted.
---@param path string
---@return string[]? names
---@return string? err
function ttymap.read_dir(path) end

--- The world's time in unix seconds: the wall clock unless a plugin set it.
---@return number
function ttymap.clock() end

--- Set the world's time: `at` unix seconds (where it is when nil), running
--- `rate` times as fast (1 when nil; 0 stops it, below 0 runs it back).
--- `:remove()` gives it back to the wall clock, unless another set it since.
---@param spec? { at?: number, rate?: number }
---@return ttymap.Handle
function ttymap.set_clock(spec) end

--- ttymap's clock in seconds: moved by the loop, not the wall clock.
---@return number
function ttymap.now() end

--- Call `fn(frame, dt)` once per frame.
---@param fn fun(frame: ttymap.Frame, dt: number)
---@param opts? { before_map?: boolean, animate?: boolean }
---@return ttymap.Handle
function ttymap.on_tick(fn, opts) end

---@param name "notify"
---@param fn fun(payload: table)
---@return ttymap.Handle
function ttymap.on_event(name, fn) end

---@param spec { label: string, invoke: fun(), id?: string, key?: string|string[] }
---@return ttymap.Handle
function ttymap.register_palette_command(spec) end

---@param spec { id: string, key: string|string[], invoke: fun(), label?: string, on_release?: fun() }
---@return ttymap.Handle
function ttymap.register_keybind(spec) end

---@class ttymap.http
ttymap.http = {}
---@param url string
---@param opts? { method?: string, headers?: table<string, string>, form?: table<string, string>, json?: boolean }
---@return ttymap.Job
function ttymap.http.fetch(url, opts) end
---@param url string
---@param ttl_secs number
---@param opts? { cache_only?: boolean }
---@return ttymap.Job
function ttymap.http.fetch_cached(url, ttl_secs, opts) end
---@param s string
---@return string
function ttymap.http.url_encode(s) end

---@class ttymap.json
ttymap.json = {}
---@param s string
---@return any value
---@return string? err
function ttymap.json.parse(s) end
---@param value any
---@return string
function ttymap.json.stringify(value) end
--- Mark `t` as a list, so that `stringify` gives `[]` when it is empty.
---@generic T: table
---@param t T
---@return T
function ttymap.json.array(t) end

---@class ttymap.map
ttymap.map = {}
--- The latest camera.
---@return ttymap.Camera
function ttymap.map.camera() end
---@param change ttymap.CameraChange
function ttymap.map.set_camera(change) end
---@param target ttymap.CameraChange|{ turn?: number }
---@param opts? { duration?: number, on_done?: fun(), on_cancel?: fun() }
---@return ttymap.Flight
function ttymap.map.fly(target, opts) end
---@param opts? { on_cancel?: fun(), on_mouse?: fun(m: { wheel?: integer, turn?: number, tilt?: number }), release?: ttymap.CameraChange }
---@return ttymap.Follower
function ttymap.map.follow(opts) end
---@param model { segments: number[][], faces?: number[][], face_colors?: ttymap.Color[], unlit?: boolean, shadow?: boolean, scale?: number, color?: ttymap.Color } | ttymap.Pose
---@return ttymap.Model
function ttymap.map.add_model(model) end
---@param marks ttymap.Mark[]
---@return ttymap.Marks
function ttymap.map.add_marks(marks) end
---@param visible boolean
function ttymap.map.set_labels_visible(visible) end
---@param layer string
---@param visible boolean
function ttymap.map.set_layer_visible(layer, visible) end
--- The 3D view's sky for the session, as `ttymap.opt.render.sky` takes it.
---@param sky boolean|"morning"|"noon"|"evening"|"night"|string `true` follows the time, `false` is none, "HH:MM" a solar time.
function ttymap.map.set_sky(sky) end
--- The 3D view's sky now, in the form `set_sky` takes.
---@return boolean|string
function ttymap.map.sky() end
--- The weather the 3D view shows, until the handle's `:remove()` or another `set_weather`.
---@param weather { cloud?: number, visibility?: number, rain?: number, snow?: number, thunder?: boolean } `cloud` 0 to 1, `visibility` in metres, clear air without it, `rain` and `snow` in mm of water an hour.
---@return ttymap.Handle
function ttymap.map.set_weather(weather) end

---@class ttymap.process
ttymap.process = {}
---@param argv string[]
---@param opts? { cwd?: string, env?: table<string, string|false> }
---@return ttymap.ProcessJob
function ttymap.process.spawn(argv, opts) end
--- Start a program and keep it open: its stdout a line at a time, its stdin to send on.
---@param argv string[]
---@param opts? { cwd?: string, env?: table<string, string|false> }
---@return ttymap.Connection
function ttymap.process.open(argv, opts) end

---@class ttymap.sgp4
ttymap.sgp4 = {}
---@param text string
---@return ttymap.Tle?
---@return string? err
function ttymap.sgp4.parse_tle(text) end
---@param text string
---@return ttymap.Tle[]
---@return string? err
function ttymap.sgp4.parse_tles(text) end
---@param tle ttymap.Tle
---@param t? number Unix seconds; now when nil.
---@return { lon: number, lat: number, alt: number, speed: number }?
function ttymap.sgp4.propagate(tle, t) end
---@param tles ttymap.Tle[]
---@param t? number
---@return ({ lon: number, lat: number, alt: number, speed: number }|false)[]
function ttymap.sgp4.propagate_batch(tles, t) end

---@class ttymap.tile
ttymap.tile = {}
---@return string?
function ttymap.tile.attribution() end

--- What the latest frame loaded: its terrain, buildings, bridge decks, tunnels, water, waterways and place names.
---@class ttymap.world
ttymap.world = {}
---@param lon number
---@param lat number
---@return number? metres
function ttymap.world.elevation(lon, lat) end
---@param lon number
---@param lat number
---@return number|false|nil metres
function ttymap.world.roof(lon, lat) end
---@param lon number
---@param lat number
---@param alt? number metres above sea
---@return number|false|nil metres
function ttymap.world.deck(lon, lat, alt) end
---@param lon number
---@param lat number
---@param alt number metres above sea
---@return number|false|nil metres
function ttymap.world.tunnel(lon, lat, alt) end
---@param lon number
---@param lat number
---@return boolean?
function ttymap.world.water(lon, lat) end
---@param lon number
---@param lat number
---@return number|false|nil width metres
---@return number? surface metres above sea
---@return number? bearing degrees
function ttymap.world.waterway(lon, lat) end
---@param lon number
---@param lat number
---@param alt number metres above sea
---@param heading number degrees
---@param distance number metres
---@param opts? { width?: number, trees?: boolean } trees: false leaves the trees out
---@return number|false|nil metres
---@return number? top
---@return number? facing
function ttymap.world.wall(lon, lat, alt, heading, distance, opts) end
---@param lon number
---@param lat number
---@return string?
function ttymap.world.place(lon, lat) end

---@class ttymap.keymap
ttymap.keymap = {}
---@param name string
---@param keys string|string[]
function ttymap.keymap.set(name, keys) end
---@param name string
function ttymap.keymap.del(name) end
---@return { id: string, keys: string[], label: string, builtin: boolean }[]
function ttymap.keymap.list() end
--- Whether the terminal sends key releases: true once it has sent one.
---@return boolean
function ttymap.keymap.releases() end

---@class ttymap.log
ttymap.log = {}
---@param message string
function ttymap.log.info(message) end
---@param message string
function ttymap.log.warn(message) end
---@param message string
function ttymap.log.error(message) end

---@class ttymap.areas
ttymap.areas = {}
---@param bounds { west: number, south: number, east: number, north: number }
---@param id? string
---@param refresh? boolean
---@return { tiles: integer, too_large: boolean, max_area_tiles: integer, mb?: number, fetch?: integer, fetch_mb?: number, parts?: integer, by_bytes?: boolean, max_tiles?: integer, max_mb?: integer }
function ttymap.areas.plan(bounds, id, refresh) end
---@param opts { name: string, bounds: table, id?: string, refresh?: boolean }
---@return ttymap.Download
---@return string id
function ttymap.areas.save(opts) end
---@return table[]
function ttymap.areas.list() end
---@param id string
---@param name string
---@return string? err
function ttymap.areas.rename(id, name) end
---@param id string
---@return string? err
function ttymap.areas.delete(id) end

---@class ttymap.storage
ttymap.storage = {}
---@param namespace string
---@return ttymap.Store
function ttymap.storage.open(namespace) end

---@class ttymap.window
ttymap.window = {}
---@param spec ttymap.WindowSpec
---@return ttymap.Window
function ttymap.window.open(spec) end
---@return { name: string, keys: table }
function ttymap.window.focused() end
---@param key ttymap.Key
---@return boolean
function ttymap.window.up_pressed(key) end
---@param key ttymap.Key
---@return boolean
function ttymap.window.down_pressed(key) end
---@param key ttymap.Key
---@return boolean
function ttymap.window.is_close_key(key) end
--- Move `index` through `1..n` by `dir` (+1 or -1), wrapping.
---@param index integer
---@param n integer
---@param dir integer
---@return integer
function ttymap.window.cycle(index, n, dir) end
--- A thin bar `width` columns wide: `━` in accent for `done` of `total`,
--- `─` in muted for the rest, as spans for a window line.
---@param done number
---@param total number
---@param width integer
---@return { text: string, style: string }[]
function ttymap.window.bar(done, total, width) end

---@class ttymap.palette
ttymap.palette = {}
---@param spec ttymap.PaletteSpec
---@return ttymap.Window
function ttymap.palette.open(spec) end

---@class ttymap.frame
ttymap.frame = {}
--- The latest map frame as ANSI text, or nil before one arrived.
---@return string?
function ttymap.frame.to_ansi() end
---@param opts? { plugins?: boolean }
---@return table
function ttymap.frame.tick_stats(opts) end

---@class ttymap.ctl
ttymap.ctl = {}
---@param method string
---@param spec { doc?: string, params?: table<string, string> }
---@param fn fun(params: table, reply: fun(result: any, err?: string))
function ttymap.ctl.handle(method, spec, fn) end
--- Register the control socket's `camera`, `goto` and `say` methods.
function ttymap.ctl.setup() end

--- In a spec file under `ttymap test`: a group of tests, named before each of theirs.
---@param name string
---@param fn fun()
function describe(name, fn) end
--- In a spec file under `ttymap test`: one test, run in a ttymap of its own.
---@param name string
---@param fn fun()
function it(name, fn) end
