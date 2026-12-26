//! CLI subcommands. Each variant of [`Command`] has a corresponding
//! submodule with a `run()` entry point, so `main.rs` stays focused
//! on CLI parsing + process-level setup.
//!
//! Adding a subcommand:
//!   1. Create `src/<name>.rs` with `pub fn run(...) -> Result<(), Box<dyn std::error::Error>>`
//!   2. Add a `pub mod <name>;` line below.
//!   3. Add the variant to [`Command`] and a match arm in [`Command::run`].

use clap::Subcommand;
use ttymap_config::AppDirs;

#[cfg(unix)]
pub mod ctl;
pub mod snap;

#[derive(Subcommand)]
pub enum Command {
    /// Render a single map snapshot as ANSI text (headless).
    #[command(alias = "snapshot")]
    Snap(Box<snap::SnapArgs>),

    /// Run as the headless engine subprocess. Spawned by the TUI
    /// parent over a stdin/stdout IPC pipe; rarely useful from a
    /// shell directly (the worker expects postcard-framed
    /// `EngineCommand`s on stdin). See #348.
    #[command(hide = true)]
    EngineWorker,

    /// Drive a running `ttymap --listen`: camera moves, captions, state, stats, screen.
    #[cfg(unix)]
    Ctl(ctl::CtlArgs),
}

impl Command {
    pub fn run(self, dirs: Option<AppDirs>) -> Result<(), Box<dyn std::error::Error>> {
        match self {
            Self::Snap(args) => snap::run(*args, dirs),
            Self::EngineWorker => ttymap_engine::run_as_subprocess(own_folders(dirs.as_ref())),
            #[cfg(unix)]
            Self::Ctl(args) => ctl::run(args),
        }
    }
}

/// This machine's tile cache and saved areas, for an engine asked to
/// use its own.
pub fn own_folders(dirs: Option<&AppDirs>) -> ttymap_engine::OwnFolders {
    ttymap_engine::OwnFolders {
        cache: dirs.map(|d| d.cache.clone()),
        areas: dirs.map(AppDirs::areas),
    }
}
