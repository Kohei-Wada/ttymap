//! `ttymap.areas` — saved areas for use without the network
//! (`ttymap_engine::map::area`). The download runs on threads of its
//! own in this process; the engine reads what it writes.
//!
//! - `plan(bounds [, id [, refresh]])` — what saving `bounds` takes,
//!   counted from the area `id` and the cache; past
//!   [`save::MAX_AREA_TILES`] only how many tiles, and `too_large`
//! - `save{ name, bounds, id?, refresh? }` — start one download,
//!   returning a `Download` and the area's id
//! - `list()`, `rename(id, name)`, `delete(id)`

use std::path::PathBuf;

use mlua::{Table, UserData};
use ttymap_engine::geo;
use ttymap_engine::map::area::{self, Bounds, save};
use ttymap_engine::map::tile::TileSource;

use super::ns::Methods;

pub(super) struct HostAreas {
    root: PathBuf,
    cache: Option<PathBuf>,
}

impl HostAreas {
    pub(super) fn new(dirs: Option<&ttymap_config::AppDirs>) -> Option<Self> {
        let dirs = dirs?;
        Some(Self {
            root: dirs.areas(),
            cache: Some(dirs.cache.clone()),
        })
    }
}

/// `t` kept to the map; round the earth when its west is not west of its
/// east, as a view across the date line or wider than the earth gives.
fn bounds(t: &Table) -> mlua::Result<Bounds> {
    let lon = |v: f64| v.clamp(-180.0, 180.0);
    let lat = |v: f64| v.clamp(-geo::MAX_LAT, geo::MAX_LAT);
    let mut b = Bounds {
        west: lon(t.get("west")?),
        south: lat(t.get("south")?),
        east: lon(t.get("east")?),
        north: lat(t.get("north")?),
    };
    if b.west >= b.east {
        (b.west, b.east) = (-180.0, 180.0);
    }
    if b.south >= b.north
        || [b.west, b.south, b.east, b.north]
            .iter()
            .any(|v| v.is_nan())
    {
        return Err(mlua::Error::external("ttymap.areas: empty bounds"));
    }
    Ok(b)
}

fn bounds_table(lua: &mlua::Lua, b: &Bounds) -> mlua::Result<Table> {
    lua.create_table_from([
        ("west", b.west),
        ("south", b.south),
        ("east", b.east),
        ("north", b.north),
    ])
}

/// Refuses an area past [`save::MAX_AREA_TILES`], counted without
/// making its tiles: `Err` holds how many it has.
fn within_limit(b: &Bounds) -> Result<(), usize> {
    match area::plan::size(b) {
        n if n > save::MAX_AREA_TILES => Err(n),
        _ => Ok(()),
    }
}

fn checked_id(id: &str) -> mlua::Result<&str> {
    if id.is_empty() || id.starts_with('.') || id.contains(['/', '\\']) {
        return Err(mlua::Error::external(format!(
            "ttymap.areas: bad id {id:?}"
        )));
    }
    Ok(id)
}

impl HostAreas {
    pub(crate) fn add_methods(methods: &mut Methods<'_, Self>) {
        methods.add_method(
            "plan",
            |lua, this, (b, id, refresh): (Table, Option<String>, Option<bool>)| {
                let b = bounds(&b)?;
                if let Err(n) = within_limit(&b) {
                    let t = lua.create_table()?;
                    t.set("tiles", n)?;
                    t.set("too_large", true)?;
                    t.set("max_area_tiles", save::MAX_AREA_TILES)?;
                    return Ok(t);
                }
                let dir = match &id {
                    Some(id) => this.root.join(checked_id(id)?),
                    None => this.root.join(".none"),
                };
                let c = save::count(
                    &area::plan(&b),
                    &dir,
                    this.cache.as_deref(),
                    TileSource::DEFAULT,
                    refresh.unwrap_or(false),
                );
                let t = lua.create_table()?;
                let mb = |b: u64| b as f64 / f64::from(1 << 20);
                t.set("tiles", c.tiles)?;
                t.set("mb", mb(c.bytes))?;
                t.set("fetch", c.fetch)?;
                t.set("fetch_mb", mb(c.fetch_bytes))?;
                t.set("parts", c.parts)?;
                t.set("by_bytes", c.by_bytes)?;
                t.set("max_tiles", save::MAX_TILES)?;
                t.set("max_mb", save::MAX_BYTES >> 20)?;
                t.set("too_large", false)?;
                t.set("max_area_tiles", save::MAX_AREA_TILES)?;
                Ok(t)
            },
        );
        methods.add_method("save", |_, this, opts: Table| {
            super::args::check_keys(
                &opts,
                "ttymap.areas.save",
                &["name", "bounds", "id", "refresh"],
            )?;
            let name: String = opts.get("name")?;
            let b = bounds(&opts.get("bounds")?)?;
            within_limit(&b).map_err(|n| {
                mlua::Error::external(format!(
                    "ttymap.areas.save: too large to save: {n} tiles, at most {}",
                    save::MAX_AREA_TILES
                ))
            })?;
            let id = match opts.get::<Option<String>>("id")? {
                Some(id) => checked_id(&id)?.to_string(),
                None => area::new_id(&this.root, &name),
            };
            let download = save::start(save::Job {
                area: this.root.join(&id),
                name,
                bounds: b,
                plan: area::plan(&b),
                cache: this.cache.clone(),
                source: TileSource::DEFAULT,
                refresh: opts.get::<Option<bool>>("refresh")?.unwrap_or(false),
            })
            .map_err(|e| mlua::Error::external(format!("ttymap.areas.save: {e}")))?;
            Ok((LuaDownload(download), id))
        });
        methods.add_method("list", |lua, this, ()| {
            let out = lua.create_table()?;
            for (i, a) in area::list(&this.root).into_iter().enumerate() {
                let t = lua.create_table()?;
                t.set("id", a.id)?;
                t.set("name", a.meta.name)?;
                t.set("bounds", bounds_table(lua, &a.meta.bounds)?)?;
                t.set("created", a.meta.created)?;
                t.set("updated", a.meta.updated)?;
                t.set("complete", a.meta.complete)?;
                t.set("busy", a.busy)?;
                t.set("files", a.files)?;
                t.set("mb", a.bytes as f64 / f64::from(1 << 20))?;
                out.set(i + 1, t)?;
            }
            Ok(out)
        });
        methods.add_method("rename", |_, this, (id, name): (String, String)| {
            Ok(area::rename(&this.root, checked_id(&id)?, &name).err())
        });
        methods.add_method("delete", |_, this, id: String| {
            Ok(area::delete(&this.root, checked_id(&id)?).err())
        });
    }
}

/// A download started by `ttymap.areas.save`.
pub struct LuaDownload(save::Download);

impl UserData for LuaDownload {
    fn add_methods<M: mlua::UserDataMethods<Self>>(methods: &mut M) {
        methods.add_method("progress", |lua, this, ()| {
            let p = this.0.progress();
            let t = lua.create_table()?;
            t.set(
                "state",
                match p.state {
                    save::State::Running => "running",
                    save::State::Done => "done",
                    save::State::PartDone => "part_done",
                    save::State::Cancelled => "cancelled",
                    save::State::Failed => "failed",
                },
            )?;
            t.set("total", p.total)?;
            t.set("done", p.done)?;
            t.set("copied", p.copied)?;
            t.set("fetched", p.fetched)?;
            t.set("mb", p.fetched_bytes as f64 / f64::from(1 << 20))?;
            t.set("failed", p.failed)?;
            t.set("message", p.message)?;
            Ok(t)
        });
        methods.add_method("cancel", |_, this, ()| {
            this.0.cancel();
            Ok(())
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn install(name: &str) -> (mlua::Lua, PathBuf) {
        let root =
            std::env::temp_dir().join(format!("ttymap-lua-areas-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let lua = mlua::Lua::new();
        let host = HostAreas {
            root: root.clone(),
            cache: None,
        };
        let ns = super::super::ns::Namespace::build(&lua, "areas", host, HostAreas::add_methods);
        lua.globals().set("areas", ns.unwrap()).unwrap();
        (lua, root)
    }

    #[test]
    fn plan_says_what_a_save_takes_and_refuses_empty_bounds() {
        let (lua, _) = install("plan");
        let (tiles, fetch, parts, max_tiles): (u32, u32, u32, u32) = lua
            .load(
                "local p = areas.plan({ west = 139.52, south = 35.30, east = 139.57, north = 35.33 })
                 return p.tiles, p.fetch, p.parts, p.max_tiles",
            )
            .eval()
            .unwrap();
        assert!(tiles > 100 && fetch >= tiles, "{tiles} {fetch}");
        assert_eq!((parts, max_tiles), (1, 3000));
        let err = lua
            .load("return areas.plan({ west = 1, south = 2, east = 2, north = 2 })")
            .exec()
            .unwrap_err();
        assert!(err.to_string().contains("empty bounds"), "{err}");
    }

    #[test]
    fn an_area_too_large_is_refused_quickly_at_any_size() {
        let (lua, root) = install("large");
        let start = std::time::Instant::now();
        // Japan; the whole earth; a view across the date line, and one
        // wider than the earth, as `bounds_of` gives them.
        let (japan, earth, across, wider): (u64, u64, u64, u64) = lua
            .load(
                "local function n(b)
                     local p = areas.plan(b)
                     assert(p.too_large and p.max_area_tiles == 30000 and p.fetch == nil)
                     return p.tiles
                 end
                 return n({ west = 122.9, south = 24.0, east = 146.0, north = 45.6 }),
                        n({ west = -180, south = -85, east = 180, north = 85 }),
                        n({ west = 179.96, south = -17.72, east = 179.96, north = -17.68 }),
                        n({ west = 59.3, south = 28.7, east = 300.7, north = 111.3 })",
            )
            .eval()
            .unwrap();
        assert!(japan > 2_000_000 && earth > 300_000_000, "{japan} {earth}");
        assert!(across > 30_000 && wider > 30_000, "{across} {wider}");
        let err = lua
            .load(
                "return areas.save{ name = 'Japan',
                     bounds = { west = 122.9, south = 24.0, east = 146.0, north = 45.6 } }",
            )
            .exec()
            .unwrap_err();
        assert!(err.to_string().contains("too large to save"), "{err}");
        assert!(start.elapsed() < std::time::Duration::from_secs(1));
        assert!(!root.exists() || std::fs::read_dir(&root).unwrap().next().is_none());
        let small: bool = lua
            .load("return areas.plan({ west = 139.52, south = 35.30, east = 139.57, north = 35.33 }).too_large")
            .eval()
            .unwrap();
        assert!(!small);
    }

    #[test]
    fn list_rename_and_delete_go_by_id() {
        let (lua, root) = install("list");
        std::fs::create_dir_all(root.join("kamakura")).unwrap();
        std::fs::write(
            root.join("kamakura/area.json"),
            r#"{"name":"Kamakura","bounds":{"west":139.52,"south":35.30,"east":139.57,"north":35.33},
               "created":1,"updated":2,"complete":true}"#,
        )
        .unwrap();
        let (name, complete): (String, bool) = lua
            .load(
                r#"assert(areas.rename("kamakura", "鎌倉") == nil)
                   local a = areas.list()[1]
                   return a.name, a.complete"#,
            )
            .eval()
            .unwrap();
        assert_eq!((name.as_str(), complete), ("鎌倉", true));
        assert!(lua.load(r#"areas.delete("../x")"#).exec().is_err());
        let (gone, left): (Option<String>, usize) = lua
            .load(r#"return areas.delete("kamakura"), #areas.list()"#)
            .eval()
            .unwrap();
        assert_eq!((gone, left), (None, 0));
        std::fs::remove_dir_all(&root).unwrap();
    }
}
