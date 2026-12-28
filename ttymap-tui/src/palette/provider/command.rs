//! [`CommandProvider`] — the default palette provider.
//!
//! Built per palette open from:
//! - map actions (harvested from [`MapAction::all_listed`] with keymap
//!   hints — static, cached on [`CommandSeed`])
//! - plugin palette entries — read live from the shared
//!   [`LuaRegistry`](crate::lua::LuaRegistry) so plugin
//!   `:remove()` / dynamic registration is reflected on the next
//!   palette open
//!
//! A dynamic "Theme" entry is appended per-open with the current
//! `ThemeId` so the "(current)" hint stays accurate after runtime
//! theme changes.
//!
//! Plugin entries carry their handle ID (`Kind::PluginEntry(u64)`)
//! rather than a `Vec` index, so a stale snapshot pointing at a
//! since-removed entry resolves to `None` at execute time and
//! silently no-ops instead of dispatching against a phantom factory.

use std::rc::Rc;

use crate::compositor::{Context, PaletteIndex};
use crate::input::keymap::KeyMap;
use crate::theme::ThemeId;
use ttymap_engine::map::MapAction;
use ttymap_shared::UserCommand;

use super::{PaletteAction, PaletteItem, PaletteProvider, ThemeProvider};

/// Cached static-half of the palette source. Held as `Rc` so the
/// `:` activation closure can clone cheaply for each push. The
/// dynamic plugin half is read from `palette_index` at
/// [`CommandProvider::build`] time per open.
pub struct CommandSeed {
    map_actions: Vec<(MapAction, String)>, // (action, key hint)
    palette_index: Rc<dyn PaletteIndex>,
}

impl CommandSeed {
    pub fn build(keymap: &KeyMap, palette_index: Rc<dyn PaletteIndex>) -> Self {
        let map_actions = MapAction::all_listed()
            .iter()
            .map(|a| {
                let hint = keymap.keys_for(&UserCommand::Map(a.clone())).join(", ");
                (a.clone(), hint)
            })
            .collect();
        Self {
            map_actions,
            palette_index,
        }
    }
}

#[derive(Clone)]
enum Kind {
    /// Plain map action — selecting runs `UserCommand::Map(action)`.
    MapAction(MapAction),
    /// Plugin-registered entry — selecting looks up the matching
    /// [`PaletteEntry`](crate::compositor::PaletteEntry) in the live
    /// [`LuaRegistry`](crate::lua::LuaRegistry) by ID and
    /// invokes its factory. If the entry has been `:remove()`d
    /// since this snapshot was built, the lookup returns `None` and
    /// the palette closes silently.
    PluginEntry(u64),
    /// "Theme" entry — swaps provider to [`ThemeProvider`].
    OpenThemeProvider(ThemeId),
    /// "Restart engine" entry — runs [`UserCommand::RestartEngine`],
    /// recycling the engine subprocess (reclaims a runaway engine's
    /// leaked CPU/memory; the view is preserved).
    RestartEngine,
    /// "Restart ttymap" entry — runs [`UserCommand::RestartTtymap`].
    RestartTtymap,
}

#[derive(Clone)]
struct Entry {
    label: String,
    hint: String,
    kind: Kind,
}

pub struct CommandProvider {
    seed: Rc<CommandSeed>,
    all: Vec<Entry>,
    /// Indices into `all` matching the current query.
    filtered: Vec<usize>,
    items: Vec<PaletteItem>,
}

impl CommandProvider {
    pub fn build(seed: Rc<CommandSeed>, current_theme: ThemeId) -> Self {
        let mut all: Vec<Entry> = Vec::new();

        for (action, hint) in &seed.map_actions {
            all.push(Entry {
                label: action.label().to_string(),
                hint: hint.clone(),
                kind: Kind::MapAction(action.clone()),
            });
        }

        // Snapshot the plugin entries from the live index. We keep
        // label / hint locally so the palette can render without
        // re-touching the index during paint; the factory itself
        // stays in the index and we look it up by id at execute
        // time. `entries()` returns an owned `Vec` — the snapshot
        // for *this* open, independent of subsequent removals.
        for (id, entry) in seed.palette_index.entries() {
            all.push(Entry {
                label: entry.label,
                hint: entry.hint,
                kind: Kind::PluginEntry(id),
            });
        }

        all.push(Entry {
            label: "Theme".to_string(),
            hint: current_theme.name().to_string(),
            kind: Kind::OpenThemeProvider(current_theme),
        });

        all.push(Entry {
            label: "Restart engine".to_string(),
            hint: String::new(),
            kind: Kind::RestartEngine,
        });

        if cfg!(unix) {
            all.push(Entry {
                label: "Restart ttymap".to_string(),
                hint: String::new(),
                kind: Kind::RestartTtymap,
            });
        }

        all.sort_by_cached_key(|e| e.label.to_lowercase());

        let mut provider = Self {
            seed,
            all,
            filtered: Vec::new(),
            items: Vec::new(),
        };
        provider.filter("");
        provider
    }
}

impl PaletteProvider for CommandProvider {
    fn prompt(&self) -> &str {
        ":"
    }

    fn filter(&mut self, query: &str) {
        let q = query.to_lowercase();
        self.filtered = if q.is_empty() {
            (0..self.all.len()).collect()
        } else {
            let mut ranked: Vec<(usize, usize)> = self
                .all
                .iter()
                .enumerate()
                .filter_map(|(i, e)| {
                    let label = e.label.to_lowercase();
                    label.find(&q).map(|pos| (pos, i))
                })
                .collect();
            ranked.sort_by_key(|&(pos, i)| (pos, i));
            ranked.into_iter().map(|(_, i)| i).collect()
        };
        self.items = self
            .filtered
            .iter()
            .map(|&i| PaletteItem {
                label: self.all[i].label.clone(),
                hint: self.all[i].hint.clone(),
                ..Default::default()
            })
            .collect();
    }

    fn items(&self) -> &[PaletteItem] {
        &self.items
    }

    fn execute(&mut self, idx: usize, ctx: &Context) -> PaletteAction {
        let Some(&entry_idx) = self.filtered.get(idx) else {
            return PaletteAction::Close;
        };
        match &self.all[entry_idx].kind {
            Kind::MapAction(a) => PaletteAction::Run(vec![UserCommand::Map(a.clone())]),
            Kind::PluginEntry(id) => {
                // Live lookup against the palette index — the entry
                // may have been `:remove()`d between palette open and
                // selection. The trait returns an owned
                // `SpawnComponent`, so invoking it cannot re-enter
                // whatever borrow the index implementation took.
                let Some(spawn) = self.seed.palette_index.entry_spawn(*id) else {
                    log::info!("palette: entry id={} no longer registered, ignoring", id);
                    return PaletteAction::Close;
                };
                // Factory may decline (Lua plugin returned falsy);
                // close the palette without pushing in that case.
                match spawn(ctx) {
                    Some(c) => PaletteAction::Push(c),
                    None => PaletteAction::Close,
                }
            }
            Kind::OpenThemeProvider(current) => {
                PaletteAction::SwitchProvider(Box::new(ThemeProvider::new(*current)))
            }
            Kind::RestartEngine => PaletteAction::Run(vec![UserCommand::RestartEngine]),
            Kind::RestartTtymap => PaletteAction::Run(vec![UserCommand::RestartTtymap]),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compositor::PaletteEntry;
    use std::cell::RefCell;

    const CTX: Context = Context {
        theme_id: ThemeId::Dark,
        cursor: None,
    };

    struct FakeIndex {
        labels: Vec<(u64, &'static str)>,
        spawned: Rc<RefCell<Vec<u64>>>,
    }

    impl FakeIndex {
        fn spawn_for(&self, id: u64) -> crate::compositor::SpawnComponent {
            let spawned = self.spawned.clone();
            Rc::new(move |_ctx: &Context| {
                spawned.borrow_mut().push(id);
                None
            })
        }
    }

    impl PaletteIndex for FakeIndex {
        fn entries(&self) -> Vec<(u64, PaletteEntry)> {
            self.labels
                .iter()
                .map(|&(id, label)| {
                    (
                        id,
                        PaletteEntry {
                            label: label.to_string(),
                            hint: String::new(),
                            spawn: self.spawn_for(id),
                        },
                    )
                })
                .collect()
        }

        fn entry_spawn(&self, id: u64) -> Option<crate::compositor::SpawnComponent> {
            self.labels
                .iter()
                .any(|&(i, _)| i == id)
                .then(|| self.spawn_for(id))
        }
    }

    fn provider_with(plugins: &[(u64, &'static str)]) -> (CommandProvider, Rc<RefCell<Vec<u64>>>) {
        let spawned = Rc::new(RefCell::new(Vec::new()));
        let index = FakeIndex {
            labels: plugins.to_vec(),
            spawned: spawned.clone(),
        };
        let seed = Rc::new(CommandSeed::build(&KeyMap::default(), Rc::new(index)));
        (CommandProvider::build(seed, ThemeId::Dark), spawned)
    }

    fn labels(p: &CommandProvider) -> Vec<&str> {
        p.items().iter().map(|i| i.label.as_str()).collect()
    }

    #[test]
    fn empty_query_lists_all_entries_alphabetically() {
        let (p, _) = provider_with(&[(1, "bookmarks"), (2, "Layers")]);
        let got = labels(&p);
        let mut expected = got.clone();
        expected.sort_by_key(|l| l.to_lowercase());
        assert_eq!(got, expected);
        assert_eq!(
            got.len(),
            MapAction::all_listed().len() + 4 + usize::from(cfg!(unix))
        );
        let pos = |l: &str| got.iter().position(|&g| g == l).unwrap();
        assert!(pos("bookmarks") < pos("Layers"));
        assert!(pos("Layers") < pos("North up"));
        assert!(pos("Pan up") < pos("Restart engine"));
        #[cfg(unix)]
        assert!(pos("Restart engine") < pos("Restart ttymap"));
        assert!(pos("Rotate right") < pos("Theme"));
    }

    #[test]
    fn query_ties_fall_back_to_alphabetical() {
        let (mut p, _) = provider_with(&[(1, "Auto zoom"), (2, "Zoom history")]);
        p.filter("zoom");
        assert_eq!(
            labels(&p),
            vec![
                "Zoom history",
                "Zoom in",
                "Zoom out",
                "Zoom to world",
                "Auto zoom"
            ]
        );
    }

    #[test]
    fn execute_on_filtered_index_runs_the_matching_entry() {
        let (mut p, spawned) = provider_with(&[(7, "Zoom history"), (8, "Layers")]);
        p.filter("zoom");

        assert!(matches!(p.execute(0, &CTX), PaletteAction::Close));
        assert_eq!(*spawned.borrow(), vec![7]);

        match p.execute(1, &CTX) {
            PaletteAction::Run(cmds) => {
                assert_eq!(cmds, vec![UserCommand::Map(MapAction::ZoomBy(1))])
            }
            _ => panic!("expected Run"),
        }
        assert_eq!(*spawned.borrow(), vec![7]);
    }
}
