//! Low-zoom maritime boundaries for OpenFreeMap.
//!
//! OpenFreeMap tiles carry maritime boundaries only from z4, so the
//! world view would show none. `scripts/gen-maritime.py` re-tiles the
//! z4 lines (OpenStreetMap, ODbL) for z0–z3 into one small file,
//! published as a GitHub release asset. It is fetched the first time a
//! z0–z3 view is drawn, checked against [`SHA256`], kept through the
//! tile store's disk helpers in the source's cache directory, inside
//! the disk budget, and reused offline. Any failure just leaves
//! the overlay off: it is logged once and retried after [`RETRY`].
//!
//! The tiles hold a `boundary` layer with `admin_level` / `maritime` /
//! `disputed`, so the OpenMapTiles style draws them like the source's
//! own z4+ lines.

use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crossbeam_channel as cb;
use sha2::{Digest, Sha256};

use super::decode::{self, TileLayer};
use super::disk;
use super::key::TileKey;
use crate::shared::http::HttpClient;

const URL: &str =
    "https://github.com/Kohei-Wada/ttymap/releases/download/data-maritime-1/maritime.bin";
const SHA256: &str = "8549f516c6cbe1988a6a151bfd996afc3e03143acb5b8dd3c52f3b7c344fc155";
pub const FILE: &str = "maritime.bin";
const MAGIC: &[u8] = b"TTMAR1";
const RETRY: Duration = Duration::from_secs(300);

/// Highest zoom the overlay covers; the source has its own lines above.
pub const MAX_Z: u32 = 3;

pub type Tiles = HashMap<TileKey, TileLayer>;

enum State {
    Idle,
    Loading,
    Failed(Instant),
    Ready(Tiles),
    Taken,
}

struct Shared {
    state: Mutex<State>,
    logged: AtomicBool,
}

/// Loader handle. [`Self::request`] loads a cached file in place, else
/// starts a background fetch; [`Self::take`] hands the tiles over once,
/// when they're ready.
pub struct Maritime {
    shared: Arc<Shared>,
    file: Option<PathBuf>,
    areas: Option<crate::map::area::Areas>,
    wake: cb::Sender<()>,
}

impl Maritime {
    /// `dir` is the source's cache directory (`None`: memory only);
    /// `wake` is pinged when the tiles are ready.
    pub fn new(
        dir: Option<PathBuf>,
        areas: Option<crate::map::area::Areas>,
        wake: cb::Sender<()>,
    ) -> Self {
        Self {
            areas,
            shared: Arc::new(Shared {
                state: Mutex::new(State::Idle),
                logged: AtomicBool::new(false),
            }),
            file: dir.map(|d| d.join(FILE)),
            wake,
        }
    }

    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.shared.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Load unless a load is running, done, or failed less than
    /// [`RETRY`] ago. A cached file is read synchronously (~5 ms) so
    /// the first z0–z3 frame already has the lines.
    pub fn request(&self) {
        let mut state = self.state();
        match *state {
            State::Idle => {}
            State::Failed(at) if at.elapsed() >= RETRY => {}
            _ => return,
        }
        let in_areas = || {
            let areas = self.areas.as_ref()?;
            let files = areas.source_files(super::TileSource::OpenFreeMap, FILE);
            files.iter().find_map(|f| {
                disk::read_saved(f, |b| verified(b).then(|| parse(b).ok()).flatten()).flatten()
            })
        };
        if let Some(tiles) = self.file.as_deref().and_then(cached).or_else(in_areas) {
            log::info!("maritime overlay: {} tiles", tiles.len());
            *state = State::Ready(tiles);
            return;
        }
        *state = State::Loading;
        let shared = self.shared.clone();
        let file = self.file.clone();
        let wake = self.wake.clone();
        std::thread::spawn(move || {
            let result = fetch(file);
            let mut state = shared.state.lock().unwrap_or_else(|e| e.into_inner());
            match result {
                Ok(tiles) => {
                    log::info!("maritime overlay: {} tiles", tiles.len());
                    *state = State::Ready(tiles);
                    drop(state);
                    let _ = wake.try_send(());
                }
                Err(e) => {
                    *state = State::Failed(Instant::now());
                    if !shared.logged.swap(true, Ordering::Relaxed) {
                        log::warn!("maritime overlay unavailable: {e}");
                    }
                }
            }
        });
    }

    pub fn is_loading(&self) -> bool {
        matches!(*self.state(), State::Loading)
    }

    /// The tiles, the first time this is called after they loaded.
    pub fn take(&self) -> Option<Tiles> {
        let mut state = self.state();
        if !matches!(*state, State::Ready(_)) {
            return None;
        }
        match std::mem::replace(&mut *state, State::Taken) {
            State::Ready(tiles) => Some(tiles),
            _ => unreachable!(),
        }
    }
}

/// The tiles from the cache file, if it is there and current.
fn cached(path: &Path) -> Option<Tiles> {
    disk::read_checked(path, |bytes| {
        verified(bytes).then(|| parse(bytes).ok()).flatten()
    })
}

/// The file's bytes from where it is published, checked.
pub fn download() -> Result<Vec<u8>, String> {
    let bytes = HttpClient::with_timeout("maritime", Duration::from_secs(30))
        .get_bytes(URL)
        .map_err(|e| format!("{URL}: {e}"))?;
    if !verified(&bytes) {
        return Err(format!("{URL}: sha256 mismatch"));
    }
    Ok(bytes)
}

fn fetch(file: Option<PathBuf>) -> Result<Tiles, String> {
    let bytes = download()?;
    let tiles = parse(&bytes)?;
    if let Some(path) = &file {
        disk::write_file(path, &bytes);
    }
    Ok(tiles)
}

pub fn verified(bytes: &[u8]) -> bool {
    let digest = Sha256::digest(bytes);
    let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    hex == SHA256
}

/// Decode the container described in `scripts/gen-maritime.py`.
fn parse(gz: &[u8]) -> Result<Tiles, String> {
    let mut raw = Vec::new();
    flate2::read::GzDecoder::new(gz)
        .read_to_end(&mut raw)
        .map_err(|e| format!("gunzip: {e}"))?;
    let bad = || "malformed maritime file".to_string();
    let rest = raw.strip_prefix(MAGIC).ok_or_else(bad)?;
    let (count, mut rest) = rest.split_first_chunk::<2>().ok_or_else(bad)?;
    let mut tiles = Tiles::new();
    for _ in 0..u16::from_le_bytes(*count) {
        let (head, tail) = rest.split_first_chunk::<9>().ok_or_else(bad)?;
        let z = head[0] as u32;
        let x = u16::from_le_bytes([head[1], head[2]]) as i32;
        let y = u16::from_le_bytes([head[3], head[4]]) as i32;
        let len = u32::from_le_bytes([head[5], head[6], head[7], head[8]]) as usize;
        if tail.len() < len {
            return Err(bad());
        }
        let (mvt, tail) = tail.split_at(len);
        if let Some(layer) = decode::decode(mvt).layers.remove("boundary") {
            tiles.insert(TileKey::new(z, x, y), layer);
        }
        rest = tail;
    }
    Ok(tiles)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn container(tiles: &[(u8, u16, u16, &[u8])]) -> Vec<u8> {
        let mut raw = MAGIC.to_vec();
        raw.extend((tiles.len() as u16).to_le_bytes());
        for (z, x, y, mvt) in tiles {
            raw.push(*z);
            raw.extend(x.to_le_bytes());
            raw.extend(y.to_le_bytes());
            raw.extend((mvt.len() as u32).to_le_bytes());
            raw.extend(*mvt);
        }
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        std::io::Write::write_all(&mut gz, &raw).unwrap();
        gz.finish().unwrap()
    }

    /// One `boundary` LineString (0,0)→(10,10) with `maritime=1`.
    fn boundary_mvt() -> Vec<u8> {
        use decode::proto::{Tile, tile};
        use prost::Message;
        Tile {
            layers: vec![tile::Layer {
                version: 2,
                name: "boundary".into(),
                features: vec![tile::Feature {
                    id: None,
                    tags: vec![0, 0],
                    r#type: Some(tile::GeomType::Linestring as i32),
                    geometry: vec![9, 0, 0, 10, 20, 20],
                }],
                keys: vec!["maritime".into()],
                values: vec![tile::Value {
                    uint_value: Some(1),
                    ..Default::default()
                }],
                extent: Some(4096),
            }],
        }
        .encode_to_vec()
    }

    #[test]
    fn parses_container_tiles_by_key() {
        let mvt = boundary_mvt();
        let tiles = parse(&container(&[(0, 0, 0, &mvt), (3, 7, 2, &mvt)])).unwrap();
        assert_eq!(tiles.len(), 2);
        let layer = &tiles[&TileKey::new(3, 7, 2)];
        assert_eq!(layer.extent, 4096);
        assert_eq!(layer.tree.size(), 1);
    }

    #[test]
    fn rejects_truncated_and_foreign_files() {
        let mvt = boundary_mvt();
        let mut good = container(&[(0, 0, 0, &mvt)]);
        assert!(parse(b"not gzip").is_err());
        assert!(parse(&container(&[])).unwrap().is_empty());
        good.truncate(good.len() - 8);
        assert!(parse(&good).is_err());
    }

    #[test]
    fn only_the_pinned_file_verifies() {
        assert!(!verified(b"anything"));
    }
}
