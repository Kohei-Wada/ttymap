//! `DiskCachedFetcher<F>` — a decorator that adds an on-disk
//! read-through / write-through cache to any `TileFetcher`.
//!
//! The inner fetcher is `HttpFetcher`.
//!
//! Note: `TileCache` also reads the same on-disk layout as a
//! synchronous render-thread fast path (see `tile::disk`). The two
//! readers stay consistent because they share the helpers in
//! `tile::disk`.

use std::sync::Arc;

use super::{FetchError, TileFetcher};
use crate::map::tile::disk::{self, DiskBudget, TileDir};
use crate::map::tile::key::TileKey;

pub struct DiskCachedFetcher<F: TileFetcher> {
    inner: F,
    dir: TileDir,
    budget: Option<Arc<DiskBudget>>,
}

impl<F: TileFetcher> DiskCachedFetcher<F> {
    pub fn new(inner: F, dir: TileDir, budget: Option<Arc<DiskBudget>>) -> Self {
        Self { inner, dir, budget }
    }
}

impl<F: TileFetcher> TileFetcher for DiskCachedFetcher<F> {
    fn fetch(&self, key: &TileKey) -> Result<Vec<u8>, FetchError> {
        // Read-through.
        if let Some(dir) = self.dir.get()
            && let Some((bytes, _)) = disk::read_tile(&dir, key)
        {
            return Ok(bytes);
        }
        // Miss: ask the inner fetcher (HTTP, …).
        let before = self.dir.get();
        let bytes = self.inner.fetch(key)?;
        // Write-through, to the directory as of after the fetch: the
        // inner fetch is what resolves a TileJSON source's build.
        // Best-effort; disk failures don't fail the fetch.
        let after = self.dir.get();
        if let Some(dir) = before.as_ref().or(after.as_ref()) {
            disk::write_disk(dir, key, &bytes);
            if let Some(budget) = &self.budget {
                budget.note_write();
            }
        }
        if before.is_some() && before != after {
            // Fetched from the build just left: kept as its tile, and
            // asked for again from the new one.
            return Err(FetchError::Failed("the tile build changed".into()));
        }
        Ok(bytes)
    }

    fn attribution(&self) -> &str {
        self.inner.attribution()
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};
    use std::time::{SystemTime, UNIX_EPOCH};
    use std::{env, fs};

    use super::*;

    const TILE: &[u8] = include_bytes!("../../../../benches/fixtures/z14.pbf");

    /// Stdlib-only TempDir.
    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> Self {
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let path = env::temp_dir().join(format!("ttymap-disk-cached-{}", nanos));
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    /// Inner fetcher with a configurable canned response and an
    /// observable call counter.
    struct CannedFetcher {
        bytes: Vec<u8>,
        calls: Arc<AtomicUsize>,
        attribution: &'static str,
    }

    impl TileFetcher for CannedFetcher {
        fn fetch(&self, _key: &TileKey) -> Result<Vec<u8>, FetchError> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            Ok(self.bytes.clone())
        }
        fn attribution(&self) -> &str {
            self.attribution
        }
    }

    /// Inner fetcher that records every key it was asked to fetch.
    struct RecordingFetcher(Arc<Mutex<Vec<TileKey>>>);
    impl TileFetcher for RecordingFetcher {
        fn fetch(&self, key: &TileKey) -> Result<Vec<u8>, FetchError> {
            self.0.lock().unwrap().push(key.clone());
            Ok(TILE.to_vec())
        }
        fn attribution(&self) -> &str {
            ""
        }
    }

    #[test]
    fn disk_hit_short_circuits_inner_fetcher() {
        let dir = TempDir::new();
        let key = TileKey::new(3, 1, 2);
        // Plant a tile on disk.
        disk::write_disk(&dir.0, &key, TILE);

        let calls = Arc::new(AtomicUsize::new(0));
        let inner = CannedFetcher {
            bytes: b"from-inner".to_vec(),
            calls: calls.clone(),
            attribution: "test",
        };
        let fetcher = DiskCachedFetcher::new(inner, TileDir::new(Some(dir.0.clone())), None);

        let got = fetcher.fetch(&key).expect("disk hit");
        assert_eq!(got, TILE);
        assert_eq!(
            calls.load(Ordering::SeqCst),
            0,
            "inner fetcher must not be called on disk hit"
        );
    }

    #[test]
    fn disk_miss_falls_through_and_writes_through() {
        let dir = TempDir::new();
        let key = TileKey::new(4, 5, 6);

        let calls = Arc::new(AtomicUsize::new(0));
        let inner = CannedFetcher {
            bytes: TILE.to_vec(),
            calls: calls.clone(),
            attribution: "test",
        };
        let fetcher = DiskCachedFetcher::new(inner, TileDir::new(Some(dir.0.clone())), None);

        // First call: miss → inner fetcher → write-through.
        let got = fetcher.fetch(&key).expect("inner fetch");
        assert_eq!(got, TILE);
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert_eq!(
            disk::read_disk(&dir.0, &key),
            Some(TILE.to_vec()),
            "miss path must persist bytes for next time"
        );
    }

    #[test]
    fn second_fetch_after_write_through_is_a_disk_hit() {
        let dir = TempDir::new();
        let key = TileKey::new(2, 0, 0);

        let calls = Arc::new(AtomicUsize::new(0));
        let inner = CannedFetcher {
            bytes: TILE.to_vec(),
            calls: calls.clone(),
            attribution: "test",
        };
        let fetcher = DiskCachedFetcher::new(inner, TileDir::new(Some(dir.0.clone())), None);

        let _ = fetcher.fetch(&key).unwrap();
        let _ = fetcher.fetch(&key).unwrap();
        assert_eq!(
            calls.load(Ordering::SeqCst),
            1,
            "second fetch must be served from disk, not inner"
        );
    }

    #[test]
    fn undecodable_file_on_disk_is_refetched_and_replaced() {
        let dir = TempDir::new();
        let key = TileKey::new(4, 5, 6);
        fs::create_dir_all(dir.0.join("4")).unwrap();
        fs::write(dir.0.join("4").join("5-6.pbf"), &TILE[..TILE.len() / 2]).unwrap();

        let calls = Arc::new(AtomicUsize::new(0));
        let inner = CannedFetcher {
            bytes: TILE.to_vec(),
            calls: calls.clone(),
            attribution: "test",
        };
        let fetcher = DiskCachedFetcher::new(inner, TileDir::new(Some(dir.0.clone())), None);

        assert_eq!(fetcher.fetch(&key).unwrap(), TILE);
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert_eq!(disk::read_disk(&dir.0, &key), Some(TILE.to_vec()));
    }

    #[test]
    fn attribution_delegates_to_inner() {
        let dir = TempDir::new();
        let inner = CannedFetcher {
            bytes: Vec::new(),
            calls: Arc::new(AtomicUsize::new(0)),
            attribution: "© Some Source",
        };
        let fetcher = DiskCachedFetcher::new(inner, TileDir::new(Some(dir.0.clone())), None);
        assert_eq!(fetcher.attribution(), "© Some Source");
    }

    #[test]
    fn forwards_each_distinct_key_only_to_inner_when_uncached() {
        let dir = TempDir::new();
        let log = Arc::new(Mutex::new(Vec::new()));
        let fetcher = DiskCachedFetcher::new(
            RecordingFetcher(log.clone()),
            TileDir::new(Some(dir.0.clone())),
            None,
        );

        let keys = [
            TileKey::new(0, 0, 0),
            TileKey::new(0, 1, 0),
            TileKey::new(0, 0, 0),
        ];
        for k in &keys {
            let _ = fetcher.fetch(k);
        }

        let recorded = log.lock().unwrap().clone();
        assert_eq!(
            recorded,
            vec![TileKey::new(0, 0, 0), TileKey::new(0, 1, 0)],
            "third call (repeat of first) must hit disk, not inner"
        );
    }

    #[test]
    fn a_fetch_across_a_build_change_is_kept_in_the_old_build_and_asked_again() {
        let dir = TempDir::new();
        let (old, new) = (dir.0.join("b1"), dir.0.join("b2"));
        let tile_dir = TileDir::new(Some(old.clone()));
        /// Moves the build while it fetches.
        struct Switching(TileDir, PathBuf);
        impl TileFetcher for Switching {
            fn fetch(&self, _: &TileKey) -> Result<Vec<u8>, FetchError> {
                self.0.set(self.1.clone());
                Ok(TILE.to_vec())
            }
            fn attribution(&self) -> &str {
                ""
            }
        }
        let fetcher =
            DiskCachedFetcher::new(Switching(tile_dir.clone(), new.clone()), tile_dir, None);
        let key = TileKey::new(3, 1, 2);

        assert!(matches!(fetcher.fetch(&key), Err(FetchError::Failed(_))));
        assert_eq!(disk::read_disk(&old, &key), Some(TILE.to_vec()));
        assert_eq!(disk::read_disk(&new, &key), None);
    }
}
