//! [`LuaPaletteProvider`] — adapter that lets a Lua script implement
//! [`PaletteProvider`].
//!
//! Same shape as [`super::card_component::LuaCardComponent`] but
//! for the palette's universal-picker trait instead of the compositor
//! [`Component`] trait. Used by the search plugin's Lua port:
//! Nominatim's debounced query/result pipeline + Enter→Jump.
//!
//! Errors in any callback are logged + recovered (empty results,
//! Close action) to keep a buggy plugin from crashing the host.

use std::time::Duration;

use mlua::{Lua, Table};

use super::card_parse::unknown_color;
use super::handle::{CallOutcome, LuaBridgeHandle};
use crate::api::args::{check_keys, unknown_value};
use crate::plugin_stats::Charge;
use ttymap_engine::theme::{Color, ColorOverrides, Indexed};
use ttymap_tui::compositor::Context;
use ttymap_tui::palette::PaletteAction;
use ttymap_tui::palette::provider::{ItemColor, PaletteItem, PaletteProvider, SubmitMode};
use ttymap_tui::theme::StyleKind;

/// Boxed PaletteProvider that dispatches to a Lua module.
pub struct LuaPaletteProvider {
    /// Bridge plumbing shared with `LuaCardComponent`. The registered
    /// table here is the `module.palette` sub-table — every method
    /// (filter / items / execute / cancel / is_loading) reads from
    /// it.
    handle: LuaBridgeHandle,
    /// Cached `prompt` string read once at construction so
    /// [`PaletteProvider::prompt`] can hand back `&str` without
    /// running Lua per call.
    prompt: String,
    /// Cached submit mode read once at construction.
    submit_mode: SubmitMode,
    /// Cached items rebuilt after `filter` and every frame. The trait method
    /// `items()` returns `&[PaletteItem]` so we keep a local copy
    /// rather than round-tripping into Lua per call.
    items: Vec<PaletteItem>,
}

impl LuaPaletteProvider {
    /// Build a palette provider from a `spec` table that was already
    /// constructed in an existing Lua VM (the *shared Lua state* — the VM
    /// that ran the script's top-level `register_*` calls and continues
    /// to run palette / keybind callbacks). Used by
    /// `ttymap.palette.open(spec)` where the script builds the spec
    /// inline inside an activation callback rather than at top level.
    ///
    /// Host services (`ttymap.map`, `ttymap.api`, …) are already
    /// installed on `lua` by the prior [`crate::api::install`]
    /// call that produced the shared Lua state. `ttymap.map.set_camera` inside
    /// this provider's `execute` callback hits the shared Lua state's
    /// shared `intent_tx` — drained centrally by [`crate::app::App`]
    /// per frame and dispatched as `UserCommand::Map(MapAction::SetCamera)`.
    /// `execute` returns purely structural [`PaletteAction`] variants
    /// (`Close`, future `Push` / `SwitchProvider`); map intents leave
    /// through the host channel, not the action return value.
    pub fn from_spec(lua: Lua, spec: Table, log_tag: &'static str) -> mlua::Result<Self> {
        check_keys(&spec, "palette.open", SPEC_FIELDS)?;
        let prompt: String = spec
            .get::<Option<String>>("prompt")?
            .unwrap_or_else(|| ":".to_string());
        let submit_mode = parse_submit_mode(&spec)?;
        let handle = LuaBridgeHandle::new(lua, spec, log_tag)?;

        Ok(Self {
            handle,
            prompt,
            submit_mode,
            items: Vec::new(),
        })
    }

    /// Charge every call to the spec's functions to a plugin.
    pub fn charged(mut self, charge: Option<Charge>) -> Self {
        self.handle.charge_to(charge);
        self
    }

    /// Re-pull `items()` from Lua and cache them. Called after
    /// `filter` and every frame, since both can change the result list.
    fn refresh_items(&mut self) {
        let read = |raw: Vec<Table>| {
            raw.into_iter()
                .map(|t| {
                    Ok(PaletteItem {
                        label: t.get("label").unwrap_or_default(),
                        hint: t.get("hint").unwrap_or_default(),
                        color: item_color(&t.get("color")?)?,
                        kind: t.get("kind").unwrap_or_default(),
                    })
                })
                .collect::<mlua::Result<_>>()
        };
        match self.handle.try_call_then("items", (), read) {
            CallOutcome::Ok(items) => self.items = items,
            // Missing items() means the palette never produces rows
            // (rare but legal); error already logged.
            CallOutcome::Missing | CallOutcome::Errored => self.items.clear(),
        }
    }
}

/// A row's `color`: an xterm-256 index, `"#rrggbb"`, or a name map
/// drawing takes.
fn item_color(value: &mlua::Value) -> mlua::Result<Option<ItemColor>> {
    const WHAT: &str = "palette item color";
    Ok(Some(match value {
        mlua::Value::Nil => return Ok(None),
        mlua::Value::Integer(n) => ItemColor::Value(Indexed((*n).clamp(0, 255) as u8)),
        mlua::Value::String(s) => {
            let s = s.to_str()?;
            if s.starts_with('#') {
                ItemColor::Value(Color::from_hex(&s).ok_or_else(|| unknown_color(WHAT, &s))?)
            } else if StyleKind::from_name(&s).is_some() || ColorOverrides::has(&s) {
                ItemColor::Name(s.to_string())
            } else {
                return Err(unknown_color(WHAT, &s));
            }
        }
        other => {
            return Err(mlua::Error::runtime(format!(
                "{WHAT}: color must be a name, \"#rrggbb\" or an xterm-256 index, got {}",
                other.type_name()
            )));
        }
    }))
}

/// The fields `palette.open` reads.
const SPEC_FIELDS: &[&str] = &[
    "prompt",
    "submit_mode",
    "filter",
    "items",
    "execute",
    "cancel",
    "select",
    "is_loading",
];

const SUBMIT_MODES: &[&str] = &["on_each_key", "debounced", "on_enter"];

/// Parse `module.submit_mode` — defaults to `OnEachKey` so a plugin
/// that omits it gets the same shape as the built-in command picker.
/// Accepted forms:
/// - `nil` (missing) → OnEachKey
/// - `"on_each_key"` → OnEachKey
/// - `"debounced"` → Debounced(400ms) (sane default for Nominatim)
/// - `"on_enter"` → OnEnter (filter only fires on Enter+empty)
/// - `{ kind = "debounced", ms = 400 }` → Debounced(custom)
/// - `{ kind = "on_enter" }` → OnEnter
///
/// Anything else is an error.
fn parse_submit_mode(module: &Table) -> mlua::Result<SubmitMode> {
    const WHAT: &str = "palette.open: submit_mode";
    let (kind, ms) = match module.get::<mlua::Value>("submit_mode")? {
        mlua::Value::Nil => return Ok(SubmitMode::OnEachKey),
        mlua::Value::String(s) => (s.to_str()?.to_string(), None),
        mlua::Value::Table(t) => {
            check_keys(&t, WHAT, &["kind", "ms"])?;
            (
                t.get::<Option<String>>("kind")?.unwrap_or_default(),
                t.get::<Option<u64>>("ms")?,
            )
        }
        other => {
            return Err(mlua::Error::runtime(format!(
                "{WHAT} must be a string or a table, got {}",
                other.type_name()
            )));
        }
    };
    match kind.as_str() {
        "on_each_key" => Ok(SubmitMode::OnEachKey),
        "debounced" => Ok(SubmitMode::Debounced(Duration::from_millis(
            ms.unwrap_or(400),
        ))),
        "on_enter" => Ok(SubmitMode::OnEnter),
        other => Err(unknown_value(WHAT, other, SUBMIT_MODES)),
    }
}

impl PaletteProvider for LuaPaletteProvider {
    fn prompt(&self) -> &str {
        &self.prompt
    }

    fn filter(&mut self, query: &str) {
        let _ = self.handle.try_call::<_, ()>("filter", query.to_string());
        self.refresh_items();
    }

    fn items(&self) -> &[PaletteItem] {
        &self.items
    }

    fn execute(&mut self, idx: usize, _ctx: &Context) -> PaletteAction {
        // Lua arrays are 1-indexed; PaletteProvider hands us a
        // 0-based index. Bridge here so the script reads naturally.
        let read = |ret| self.action_from_lua("execute", ret);
        match self.handle.try_call_then("execute", (idx + 1) as i64, read) {
            CallOutcome::Ok(action) => action,
            // Missing handler or runtime error → close. Errors are
            // already logged inside `try_call`.
            CallOutcome::Missing | CallOutcome::Errored => PaletteAction::Close,
        }
    }

    fn cancel(&mut self) -> PaletteAction {
        // Mirrors `execute` for the Esc / Enter-on-empty paths so a
        // Lua plugin can react to non-confirm closes (clear a handle,
        // log, …). Missing callback is normal — most providers don't
        // need a hook — so it falls through to the default Close.
        let read = |ret| self.action_from_lua("cancel", ret);
        match self.handle.try_call_then("cancel", (), read) {
            CallOutcome::Ok(action) => action,
            CallOutcome::Missing | CallOutcome::Errored => PaletteAction::Close,
        }
    }

    fn select(&mut self, idx: Option<usize>) {
        let _ = self
            .handle
            .try_call::<_, ()>("select", idx.map(|i| (i + 1) as i64));
    }

    fn submit_mode(&self) -> SubmitMode {
        self.submit_mode
    }

    // Async results land through the plugin's own `on_tick`; re-read
    // its items each frame so they show up.
    fn poll(&mut self) {
        self.refresh_items();
    }

    fn is_loading(&self) -> bool {
        match self.handle.try_call::<_, bool>("is_loading", ()) {
            CallOutcome::Ok(b) => b,
            CallOutcome::Missing | CallOutcome::Errored => false,
        }
    }
}

impl LuaPaletteProvider {
    /// Translate a Lua-returned execute() / cancel() value into a
    /// [`PaletteAction`]. Recognised table shapes:
    ///
    /// - `nil` / `{ close = true }` / anything but a table → `Close`
    /// - `{ switch = spec_table }` → `SwitchProvider` with a new
    ///   [`LuaPaletteProvider`] built from `spec_table` (same shape as
    ///   the spec passed to `ttymap.palette.open`). Lets a Lua
    ///   plugin do an in-place sub-mode transition (palette stays open,
    ///   prompt + filter + items swap) without close-then-open
    ///   stacking.
    ///
    /// An unknown field, a `switch` that is no table and an invalid
    /// spec are errors, reported as `method`'s.
    ///
    /// Map intents (`ttymap.map.set_camera` inside `execute`) take a
    /// different path: they push onto the shared Lua state's shared
    /// `intent_tx`, which the App drains centrally and dispatches.
    /// `Run([UserCommand::*])` therefore has no return-value form — Lua
    /// emits map intents through the host channel, not the action.
    /// `Push` similarly is reachable today via `ttymap.window.open`
    /// inside the callback (1 frame of layout latency vs. an in-band
    /// return).
    fn action_from_lua(&self, method: &str, value: mlua::Value) -> mlua::Result<PaletteAction> {
        let mlua::Value::Table(t) = &value else {
            return Ok(PaletteAction::Close);
        };
        let what = format!("palette {method}");
        crate::api::args::check_keys(t, &what, &["close", "switch"])?;
        match t.get::<mlua::Value>("switch")? {
            mlua::Value::Nil => Ok(PaletteAction::Close),
            mlua::Value::Table(spec) => {
                let provider = LuaPaletteProvider::from_spec(
                    self.handle.lua().clone(),
                    spec,
                    self.handle.log_tag(),
                )?;
                Ok(PaletteAction::SwitchProvider(Box::new(
                    provider.charged(self.handle.charge()),
                )))
            }
            other => Err(mlua::Error::runtime(format!(
                "{what}: switch must be a palette spec table, got {}",
                other.type_name()
            ))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::install;
    use crate::host::LuaHostShared;
    use ttymap_tui::theme::ThemeId;

    fn ctx() -> Context {
        Context {
            theme_id: ThemeId::Dark,
            cursor: None,
        }
    }

    /// Build a shared Lua VM with the `ttymap` global installed and run
    /// `script` against it, expecting `script` to return the spec
    /// table for `from_spec`. Mirrors how `ttymap.palette.open`
    /// receives a spec from a Lua callback at runtime.
    fn build_provider(script: &str) -> LuaPaletteProvider {
        let lua = Lua::new();
        let bus = std::rc::Rc::new(ttymap_shared::event::EventBus::default());
        let ticks = std::rc::Rc::new(crate::tick::TickRegistry::default());
        let _handles = install(
            &lua,
            LuaHostShared::empty(),
            ttymap_tui::compositor::op::new_ops_buffer(),
            bus,
            ticks,
            crate::new_lua_registry(),
            None,
        )
        .expect("install ttymap");
        let spec: Table = lua.load(script).eval().expect("eval spec");
        LuaPaletteProvider::from_spec(lua, spec, "lua-test").expect("from_spec")
    }

    #[test]
    fn an_item_takes_a_color_and_a_kind() {
        let mut p = build_provider(
            r##"return { items = function() return {
                { label = "a", color = 214, kind = "station" },
                { label = "b", color = "#90daee" },
                { label = "c", color = "label_city" },
                { label = "d" },
            } end }"##,
        );
        p.filter("");
        let got: Vec<_> = p
            .items()
            .iter()
            .map(|i| (i.color.clone(), i.kind.as_str()))
            .collect();
        assert_eq!(
            got,
            [
                (Some(ItemColor::Value(Indexed(214))), "station"),
                (Some(ItemColor::Value(Color::Rgb([0x90, 0xda, 0xee]))), ""),
                (Some(ItemColor::Name("label_city".into())), ""),
                (None, ""),
            ]
        );
        for bad in [r#""blue""#, r##""#zz""##, "{}"] {
            assert!(
                item_color(
                    &build_provider("return {}")
                        .handle
                        .lua()
                        .load(bad)
                        .eval()
                        .unwrap()
                )
                .is_err(),
                "{bad}"
            );
        }
    }

    #[test]
    fn prompt_falls_back_to_colon_when_spec_omits_it() {
        let p = build_provider("return {}");
        assert_eq!(p.prompt(), ":");
    }

    #[test]
    fn prompt_picks_up_spec_value() {
        let p = build_provider(r#"return { prompt = "/" }"#);
        assert_eq!(p.prompt(), "/");
    }

    #[test]
    fn submit_mode_defaults_on_each_key() {
        let p = build_provider("return {}");
        assert!(matches!(p.submit_mode(), SubmitMode::OnEachKey));
    }

    #[test]
    fn submit_mode_string_debounced_uses_default_ms() {
        let p = build_provider(r#"return { submit_mode = "debounced" }"#);
        match p.submit_mode() {
            SubmitMode::Debounced(d) => assert_eq!(d, Duration::from_millis(400)),
            _ => panic!("expected Debounced"),
        }
    }

    #[test]
    fn submit_mode_table_lets_plugin_pick_ms() {
        let p = build_provider(r#"return { submit_mode = { kind = "debounced", ms = 250 } }"#);
        match p.submit_mode() {
            SubmitMode::Debounced(d) => assert_eq!(d, Duration::from_millis(250)),
            _ => panic!("expected Debounced"),
        }
    }

    #[test]
    fn submit_mode_string_on_enter() {
        let p = build_provider(r#"return { submit_mode = "on_enter" }"#);
        assert!(matches!(p.submit_mode(), SubmitMode::OnEnter));
    }

    #[test]
    fn submit_mode_table_on_enter() {
        let p = build_provider(r#"return { submit_mode = { kind = "on_enter" } }"#);
        assert!(matches!(p.submit_mode(), SubmitMode::OnEnter));
    }

    #[test]
    fn items_round_trip_through_lua() {
        // The spec captures `items_list` as a closure upvalue inside
        // the same Lua VM the provider runs against, so `filter`
        // mutating it is visible to the next `items` call.
        let mut p = build_provider(
            r#"
            local items_list = {}
            return {
                filter = function(q)
                    items_list = {}
                    if q ~= "" then
                        table.insert(items_list, { label = q .. " a", hint = "ha" })
                        table.insert(items_list, { label = q .. " b", hint = "hb" })
                    end
                end,
                items = function() return items_list end,
            }
            "#,
        );
        p.filter("hi");
        assert_eq!(p.items().len(), 2);
        assert_eq!(p.items()[0].label, "hi a");
        assert_eq!(p.items()[1].hint, "hb");
    }

    #[test]
    fn execute_close_table_returns_close() {
        let mut p =
            build_provider(r#"return { execute = function(_) return { close = true } end }"#);
        assert!(matches!(p.execute(0, &ctx()), PaletteAction::Close));
    }

    #[test]
    fn cancel_defaults_to_close_when_callback_omitted() {
        let mut p = build_provider("return {}");
        assert!(matches!(p.cancel(), PaletteAction::Close));
    }

    #[test]
    fn cancel_invokes_lua_callback() {
        // `cancel` is a side-effect hook (clear a handle, log, …).
        // Verify the Lua callback fires by mutating an upvalue and
        // probing it from outside through `is_loading`, which the
        // provider already round-trips through the same VM.
        let mut p = build_provider(
            r#"
            local cancelled = false
            return {
                cancel = function() cancelled = true end,
                is_loading = function() return cancelled end,
            }
            "#,
        );
        assert!(!p.is_loading());
        let _ = p.cancel();
        assert!(p.is_loading());
    }

    #[test]
    fn is_loading_defaults_false() {
        let p = build_provider("return {}");
        assert!(!p.is_loading());
    }

    #[test]
    fn is_loading_reads_spec_function() {
        let p = build_provider(r#"return { is_loading = function() return true end }"#);
        assert!(p.is_loading());
    }

    #[test]
    fn execute_switch_table_returns_switch_provider_with_new_prompt() {
        // `{ switch = spec }` lets a Lua plugin swap its provider in
        // place — the palette stays open and adopts the new prompt /
        // filter / items pipeline. Verifies the spec is parsed enough
        // to round-trip a basic field (`prompt`).
        let mut p = build_provider(
            r#"
            return {
                execute = function(_)
                    return { switch = { prompt = "theme>" } }
                end,
            }
            "#,
        );
        match p.execute(0, &ctx()) {
            PaletteAction::SwitchProvider(next) => assert_eq!(next.prompt(), "theme>"),
            PaletteAction::Close => panic!("expected SwitchProvider, got Close"),
            PaletteAction::Run(_) => panic!("expected SwitchProvider, got Run"),
            PaletteAction::Push(_) => panic!("expected SwitchProvider, got Push"),
        }
    }

    #[test]
    fn execute_switch_with_non_table_spec_is_an_error_and_closes() {
        // `switch` value must itself be a table (the new provider's
        // spec). Anything else is reported as the callback's error and
        // closes rather than crashing the host.
        let mut p = build_provider(
            r#"
            return {
                execute = function(_) return { switch = "not a table" } end,
            }
            "#,
        );
        assert!(matches!(p.execute(0, &ctx()), PaletteAction::Close));
    }

    #[test]
    fn execute_switch_carries_submit_mode_through_to_new_provider() {
        // The new provider goes through the same `from_spec` path, so
        // its `submit_mode` is read from the switch spec. Confirms the
        // switch path doesn't accidentally drop spec fields.
        let mut p = build_provider(
            r#"
            return {
                execute = function(_)
                    return { switch = { submit_mode = "on_enter" } }
                end,
            }
            "#,
        );
        match p.execute(0, &ctx()) {
            PaletteAction::SwitchProvider(next) => {
                assert!(matches!(next.submit_mode(), SubmitMode::OnEnter));
            }
            _ => panic!("expected SwitchProvider"),
        }
    }
}
