//! `LuaRegistry` — live home for Lua-registered keys and
//! palette entries.
//!
//! Lua scripts call `ttymap.register_keybind(spec)` /
//! `ttymap.register_palette_command(spec)` and each call pushes
//! directly into [`LuaRegistry`] paired with a monotonic handle
//! ID. The Lua-facing handle (`RegistryRemoveHandle`)
//! exposes `:remove()` which finds and drops the entry by that ID.
//! The host has no notion of "plugin" — that's purely a Lua-side
//! organisational unit (a `.lua` file's worth of `register_*` calls).
//!
//! The registry lives behind an `Rc<RefCell<...>>` so:
//!
//! - [`ttymap_tui::compositor::BaseLayer`] borrows it on each keypress to
//!   dispatch
//! - The `:` palette installer borrows it on each open to build a
//!   fresh `CommandSeed` snapshot
//! - `RegistryRemoveHandle:remove()` from
//!   Lua mutably borrow it to drop the matching entry by ID
//!
//! `LuaRegistry` stays alive for the program's lifetime, owned
//! jointly through `Rc` clones by every consumer.
//!
//! Lives in `lua/` rather than `compositor/` because it's purely the
//! Lua side's collection — the compositor itself never names it.

use std::cell::RefCell;
use std::rc::Rc;

use crossterm::event::{KeyCode, KeyModifiers};

use ttymap_config::KeybindingOverrides;
use ttymap_tui::compositor::{ActivationIndex, PaletteEntry, PaletteIndex, SpawnComponent};
use ttymap_tui::input::keymap::{KeyBinding, parse_key_binding};

/// A plugin key: `register_keybind`, or `register_palette_command`
/// with an `id`. `keys` are the plugin's defaults; a
/// `ttymap.keymap.set(id, …)` / `del(id)` replaces them.
#[derive(Clone)]
pub struct KeyEntry {
    pub id: String,
    pub label: String,
    pub keys: Vec<String>,
    pub spawn: SpawnComponent,
}

/// Live registry of Lua-registered keys + palette entries.
/// Each entry is paired with the handle ID Lua holds, so a
/// `:remove()` from Lua can find and drop the exact entry. A palette
/// command with an `id` adds one of each under the same handle ID.
///
/// Order is registration order (a `Vec<(id, T)>`). Removal is
/// `retain` — `O(n)` linear, but the entry counts stay small in
/// practice (a handful of registrations per script across the
/// whole program lifetime).
#[derive(Default)]
pub struct LuaRegistry {
    keys: Vec<(u64, KeyEntry)>,
    palette_entries: Vec<(u64, PaletteEntry)>,
    /// The `ttymap.keymap.set/del` table, read on every lookup so a
    /// user's `init.lua` can rebind a plugin that registers later.
    overrides: Rc<RefCell<KeybindingOverrides>>,
    /// The key being pressed while the compositor handles it.
    pressing: Option<KeyCode>,
    /// Keys held on plugin keys with an `on_release`, by key and handle.
    held: Vec<(KeyCode, u64, ReleaseFn)>,
    /// Whether the terminal has sent a key release.
    releases_seen: bool,
}

/// A plugin key's `on_release`.
pub type ReleaseFn = Rc<dyn Fn()>;

/// Cheap-clone shared owner of a [`LuaRegistry`]. Cloned into
/// every consumer that needs to read or mutate the registry.
pub type LuaRegistryHandle = Rc<RefCell<LuaRegistry>>;

pub fn new_lua_registry() -> LuaRegistryHandle {
    Rc::new(RefCell::new(LuaRegistry::default()))
}

impl LuaRegistry {
    /// Resolve plugin keys against `overrides` from now on.
    pub fn set_overrides(&mut self, overrides: Rc<RefCell<KeybindingOverrides>>) {
        self.overrides = overrides;
    }

    pub fn add_key(&mut self, handle: u64, entry: KeyEntry) {
        self.keys.push((handle, entry));
    }

    pub fn add_palette_entry(&mut self, id: u64, e: PaletteEntry) {
        self.palette_entries.push((id, e));
    }

    /// Drop the key and palette entry registered with `id`.
    /// Returns true if a matching entry was found. Handle IDs come
    /// from one process-global counter, so an id names one
    /// registration across both lists.
    pub fn remove(&mut self, id: u64) -> bool {
        let before = self.keys.len() + self.palette_entries.len();
        self.keys.retain(|(i, _)| *i != id);
        self.palette_entries.retain(|(i, _)| *i != id);
        before != self.keys.len() + self.palette_entries.len()
    }

    pub fn has_key_id(&self, id: &str) -> bool {
        self.keys.iter().any(|(_, k)| k.id == id)
    }

    /// The keys `entry` answers to: the override for its id, or its
    /// defaults.
    fn bindings(&self, entry: &KeyEntry) -> Vec<KeyBinding> {
        let overrides = self.overrides.borrow();
        overrides
            .get(&entry.id)
            .unwrap_or(&entry.keys)
            .iter()
            .filter_map(|k| parse_key_binding(k))
            .collect()
    }

    fn key_display(&self, entry: &KeyEntry) -> Vec<String> {
        self.bindings(entry)
            .iter()
            .map(KeyBinding::display)
            .collect()
    }

    /// The spawn factory of the first plugin key bound to
    /// `(code, modifiers)`.
    pub fn find_key(&self, code: KeyCode, modifiers: KeyModifiers) -> Option<SpawnComponent> {
        self.keys.iter().find_map(|(_, k)| {
            self.bindings(k)
                .iter()
                .any(|b| b.code == code && b.modifiers == modifiers)
                .then(|| Rc::clone(&k.spawn))
        })
    }

    /// `(id, keys, label)` of every plugin key, keys in display form,
    /// for `ttymap.keymap.list()`.
    pub fn key_rows(&self) -> Vec<(String, Vec<String>, String)> {
        self.keys
            .iter()
            .map(|(_, k)| (k.id.clone(), self.key_display(k), k.label.clone()))
            .collect()
    }

    /// Palette entries in registration order, each `hint` set to the
    /// keys its command is bound to now.
    pub fn palette_entries(&self) -> Vec<(u64, PaletteEntry)> {
        self.palette_entries
            .iter()
            .map(|(id, e)| {
                let mut e = e.clone();
                if let Some((_, k)) = self.keys.iter().find(|(i, _)| i == id) {
                    e.hint = self.key_display(k).join(", ");
                }
                (*id, e)
            })
            .collect()
    }

    /// Look up a palette entry by its handle ID. Used by
    /// `CommandProvider::execute` so a stale snapshot pointing at a
    /// since-removed entry resolves to `None` instead of dispatching
    /// against a phantom factory.
    pub fn palette_entry(&self, id: u64) -> Option<&PaletteEntry> {
        self.palette_entries
            .iter()
            .find_map(|(i, e)| if *i == id { Some(e) } else { None })
    }

    pub fn palette_entry_count(&self) -> usize {
        self.palette_entries.len()
    }

    pub fn key_count(&self) -> usize {
        self.keys.len()
    }

    /// Whether releases come: the terminal has sent one.
    pub fn releases_seen(&self) -> bool {
        self.releases_seen
    }

    /// The plugin key `handle` was invoked: hold its `release` until the
    /// key pressed now is let go. Not for an invoke that no key press
    /// made, nor before the terminal is known to send releases.
    pub fn hold(&mut self, handle: u64, release: &ReleaseFn) {
        let Some(key) = self.pressing else { return };
        if !self.releases_seen
            || !self.keys.iter().any(|(i, _)| *i == handle)
            || self.held.iter().any(|(k, h, _)| *k == key && *h == handle)
        {
            return;
        }
        self.held.push((key, handle, release.clone()));
    }

    fn take_held(&mut self, mut pick: impl FnMut(&KeyCode, u64) -> bool) -> Vec<ReleaseFn> {
        let mut out = Vec::new();
        self.held.retain(|(k, h, f)| {
            if pick(k, *h) {
                out.push(f.clone());
                false
            } else {
                true
            }
        });
        out
    }
}

/// What the App tells plugin keys of keys going down and up. Each
/// `on_release` runs once, after the registry borrow is dropped, so it
/// may register or remove keys.
pub struct HeldKeys(LuaRegistryHandle);

impl HeldKeys {
    pub fn new(registry: LuaRegistryHandle) -> Self {
        Self(registry)
    }

    /// Run `f`, the compositor handling a press of `key`
    /// ([`ttymap_tui::input::release::key_id`]).
    pub fn pressing<T>(&self, key: KeyCode, f: impl FnOnce() -> T) -> T {
        self.0.borrow_mut().pressing = Some(key);
        let out = f();
        self.0.borrow_mut().pressing = None;
        out
    }

    pub fn saw_release(&self) {
        self.0.borrow_mut().releases_seen = true;
    }

    /// `key` was let go.
    pub fn release(&self, key: KeyCode) {
        let fns = self.0.borrow_mut().take_held(|k, _| *k == key);
        fns.iter().for_each(|f| f());
    }

    /// Every key was let go, as far as ttymap can tell.
    pub fn release_all(&self) {
        let fns = self.0.borrow_mut().take_held(|_, _| true);
        fns.iter().for_each(|f| f());
    }

    /// Let go of the keys held on plugin keys removed since.
    pub fn release_removed(&self) {
        let fns = {
            let mut r = self.0.borrow_mut();
            let live: Vec<u64> = r.keys.iter().map(|(i, _)| *i).collect();
            r.take_held(|_, h| !live.contains(&h))
        };
        fns.iter().for_each(|f| f());
    }
}

/// Read-only view of a [`LuaRegistryHandle`] that implements both
/// UI-facing index traits. Lets [`ttymap_tui::compositor::BaseLayer`] and
/// `palette::CommandProvider` consume the registry through
/// `Rc<dyn ActivationIndex>` / `Rc<dyn PaletteIndex>` without
/// knowing it's Lua-backed — every layer outside `lua/` sees just
/// the trait surface.
///
/// Holds a clone of the same `Rc<RefCell<LuaRegistry>>` the Lua
/// `:remove()` handles mutably borrow, so removals on the Lua side
/// are visible to the UI on the very next dispatch / palette open
/// (the wrapper's read methods take a short read borrow each call).
pub struct LuaActivationIndex {
    inner: LuaRegistryHandle,
}

impl LuaActivationIndex {
    pub fn new(inner: LuaRegistryHandle) -> Self {
        Self { inner }
    }
}

impl ActivationIndex for LuaActivationIndex {
    fn find_spawn(&self, code: KeyCode, modifiers: KeyModifiers) -> Option<SpawnComponent> {
        self.inner.borrow().find_key(code, modifiers)
    }
}

impl PaletteIndex for LuaActivationIndex {
    fn entries(&self) -> Vec<(u64, PaletteEntry)> {
        self.inner.borrow().palette_entries()
    }

    fn entry_spawn(&self, id: u64) -> Option<SpawnComponent> {
        self.inner
            .borrow()
            .palette_entry(id)
            .map(|e| Rc::clone(&e.spawn))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ttymap_tui::compositor::Component;

    fn spawn() -> SpawnComponent {
        Rc::new(|_| -> Option<Box<dyn Component>> { None })
    }

    fn fake_key(id: &str, keys: &[&str]) -> KeyEntry {
        KeyEntry {
            id: id.to_string(),
            label: String::new(),
            keys: keys.iter().map(|k| k.to_string()).collect(),
            spawn: spawn(),
        }
    }

    fn fake_palette_entry(label: &str) -> PaletteEntry {
        PaletteEntry {
            label: label.to_string(),
            hint: String::new(),
            spawn: spawn(),
        }
    }

    const NONE: KeyModifiers = KeyModifiers::NONE;

    #[test]
    fn add_then_remove_key_round_trip() {
        let mut r = LuaRegistry::default();
        r.add_key(7, fake_key("a", &["a"]));
        r.add_key(8, fake_key("b", &["b"]));
        assert_eq!(r.key_count(), 2);

        assert!(r.remove(7));
        assert_eq!(r.key_count(), 1);
        assert!(r.find_key(KeyCode::Char('a'), NONE).is_none());
        assert!(r.find_key(KeyCode::Char('b'), NONE).is_some());

        assert!(!r.remove(7), "second remove returns false");
        assert!(!r.remove(999), "missing id returns false");
    }

    #[test]
    fn keys_with_modifiers_match() {
        let mut r = LuaRegistry::default();
        r.add_key(1, fake_key("x", &["C-x", "Left"]));
        assert!(
            r.find_key(KeyCode::Char('x'), KeyModifiers::CONTROL)
                .is_some()
        );
        assert!(r.find_key(KeyCode::Left, NONE).is_some());
        assert!(r.find_key(KeyCode::Char('x'), NONE).is_none());
        assert!(r.find_key(KeyCode::Char('C'), NONE).is_none());
    }

    #[test]
    fn overrides_rebind_and_delete_plugin_keys() {
        let overrides = Rc::new(RefCell::new(KeybindingOverrides::new()));
        let mut r = LuaRegistry::default();
        r.set_overrides(overrides.clone());
        r.add_key(1, fake_key("help", &["?"]));
        r.add_key(2, fake_key("wiki", &["i"]));

        overrides
            .borrow_mut()
            .insert("help".into(), vec!["H".into()]);
        overrides.borrow_mut().insert("wiki".into(), vec![]);

        assert!(r.find_key(KeyCode::Char('?'), NONE).is_none());
        assert!(r.find_key(KeyCode::Char('H'), NONE).is_some());
        assert!(r.find_key(KeyCode::Char('i'), NONE).is_none());
        assert_eq!(
            r.key_rows(),
            vec![
                ("help".into(), vec!["H".into()], String::new()),
                ("wiki".into(), vec![], String::new()),
            ]
        );
    }

    #[test]
    fn palette_hint_follows_the_bound_keys() {
        let overrides = Rc::new(RefCell::new(KeybindingOverrides::new()));
        let mut r = LuaRegistry::default();
        r.set_overrides(overrides.clone());
        r.add_key(3, fake_key("bookmark", &["m"]));
        r.add_palette_entry(3, fake_palette_entry("Toggle bookmarks"));
        r.add_palette_entry(4, fake_palette_entry("Keyless"));
        let hints = |r: &LuaRegistry| -> Vec<String> {
            r.palette_entries()
                .into_iter()
                .map(|(_, e)| e.hint)
                .collect()
        };
        assert_eq!(hints(&r), vec!["m".to_string(), String::new()]);

        overrides
            .borrow_mut()
            .insert("bookmark".into(), vec!["M".into(), "C-b".into()]);
        assert_eq!(hints(&r), vec!["M, C-b".to_string(), String::new()]);

        assert!(r.remove(3));
        assert_eq!(r.key_count(), 0, "one remove drops key and palette row");
        assert_eq!(r.palette_entry_count(), 1);
    }

    #[test]
    fn add_then_remove_palette_entry_round_trip() {
        let mut r = LuaRegistry::default();
        r.add_palette_entry(11, fake_palette_entry("alpha"));
        r.add_palette_entry(12, fake_palette_entry("beta"));
        assert_eq!(r.palette_entry_count(), 2);

        assert!(r.remove(11));
        assert!(r.palette_entry(11).is_none());
        assert_eq!(r.palette_entry(12).map(|e| e.label.as_str()), Some("beta"));
    }

    #[test]
    fn palette_entries_iter_preserves_registration_order() {
        let mut r = LuaRegistry::default();
        r.add_palette_entry(1, fake_palette_entry("first"));
        r.add_palette_entry(2, fake_palette_entry("second"));
        r.add_palette_entry(3, fake_palette_entry("third"));
        let labels: Vec<String> = r
            .palette_entries()
            .into_iter()
            .map(|(_, e)| e.label)
            .collect();
        assert_eq!(labels, vec!["first", "second", "third"]);
    }
}
