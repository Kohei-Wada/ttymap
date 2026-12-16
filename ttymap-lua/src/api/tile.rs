//! `ttymap.tile` userdata — read-only access to the active tile
//! provider's metadata.

use super::ns::Methods;
use std::sync::Arc;

use crate::host::LuaHostShared;

pub(super) struct HostTile {
    shared: Arc<LuaHostShared>,
}

impl HostTile {
    pub(super) fn new(shared: Arc<LuaHostShared>) -> Self {
        Self { shared }
    }
}

impl HostTile {
    pub(crate) fn add_methods(methods: &mut Methods<'_, Self>) {
        // `ttymap.tile.attribution() -> string | nil` — active
        // TileClient's attribution string (typically "© OpenStreetMap
        // …"). The attribution overlay paints this; other plugins may
        // use it for their own attribution rows. Read at every call:
        // the binary populates the cell after the tile cache is up
        // (post-`build_subsystem`).
        methods.add_method("attribution", |_, this, _: ()| {
            let attribution = this
                .shared
                .attribution
                .lock()
                .map(|g| g.clone())
                .unwrap_or(None);
            Ok(attribution)
        });
    }
}
