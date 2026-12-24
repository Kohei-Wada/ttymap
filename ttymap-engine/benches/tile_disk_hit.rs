//! Tile fetch latency: how fast does a disk-resident tile move from
//! "user requested it" to "available for render"?
//!
//! Three benchmarks isolate where time goes:
//!
//! 1. `disk_read_only` — just read the bytes off disk (warm page
//!    cache).
//! 2. `disk_read_then_decode` — read + `decode::decode`. The
//!    synchronous cost of bringing one tile from disk to a
//!    `DecodedTile`.
//! 3. `memory_hit` — `MapStore::load_tiles` for an LRU-resident
//!    tile.
//!
//! The render-thread poll cycle is **not** measured here. Empirical
//! results (~430 µs pipeline vs. 16 ms POLL_MS) show the poll wait
//! dominates user-perceived latency; the proper fix is push-notify
//! on tile arrival (issue #62).

use std::hint::black_box;
use std::path::PathBuf;
use std::sync::mpsc;
use std::time::{SystemTime, UNIX_EPOCH};
use std::{env, fs};

use criterion::{Criterion, criterion_group, criterion_main};

use ttymap_engine::map::tile::decode;
use ttymap_engine::map::tile::disk;
use ttymap_engine::map::tile::fetch::queue::PriorityFn;
use ttymap_engine::map::tile::fetch::{TileFetchLane, TilePriority};
use ttymap_engine::map::tile::key::TileKey;
use ttymap_engine::map::tile::store::MapStore;

/// Same fixture used by `decode_tile` / `render_frame` benches —
/// real z14 OpenFreeMap tile, ~420 KB gzipped, ~750 KB raw.
const SAMPLE: &[u8] = include_bytes!("fixtures/z14.pbf");

struct BenchDir(PathBuf);

impl BenchDir {
    fn new(label: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = env::temp_dir().join(format!("ttymap-bench-{}-{}", label, nanos));
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}

impl Drop for BenchDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// `TileFetchLane` that does nothing: the bench never fetches.
struct NoopLane;

impl TileFetchLane for NoopLane {
    fn enqueue(&self, _: &TileKey, _: TilePriority) {}
    fn update_view(&self, _: &dyn PriorityFn<TileKey, TilePriority>) {}
    fn attribution(&self) -> &str {
        ""
    }
    fn is_idle(&self) -> bool {
        true
    }
}

fn bench_disk_read_only(c: &mut Criterion) {
    let dir = BenchDir::new("disk-read");
    let key = TileKey::new(14, 14552, 6451);
    disk::write_disk(&dir.0, &key, SAMPLE);

    c.bench_function("disk_read_only", |b| {
        b.iter(|| {
            let bytes = disk::read_disk(black_box(&dir.0), black_box(&key));
            black_box(bytes)
        });
    });
}

fn bench_disk_read_then_decode(c: &mut Criterion) {
    let dir = BenchDir::new("disk-read-decode");
    let key = TileKey::new(14, 14552, 6451);
    disk::write_disk(&dir.0, &key, SAMPLE);

    c.bench_function("disk_read_then_decode", |b| {
        b.iter(|| {
            let bytes = disk::read_disk(&dir.0, &key).expect("planted");
            let decoded = decode::decode(&bytes);
            black_box(decoded)
        });
    });
}

/// `MapStore::load_tiles` for an in-memory tile. This is the steady-
/// state hot path once a region is warmed up — should be O(1) on
/// `LruCache`.
fn bench_memory_hit(c: &mut Criterion) {
    let key = TileKey::new(14, 14552, 6451);
    let (seed_tx, seed_rx) = mpsc::channel();
    let mut store = MapStore::new(Box::new(NoopLane), seed_rx, 4096, usize::MAX, None);
    store.set_view(139.76, 35.68, 14);
    seed_tx
        .send((key.clone(), decode::decode(SAMPLE).into()))
        .unwrap();
    store.poll_completed();

    c.bench_function("memory_hit", |b| {
        b.iter(|| {
            store.load_tiles(std::slice::from_ref(&key));
            black_box(store.peek_tile(&key).is_some())
        });
    });
}

criterion_group!(
    benches,
    bench_disk_read_only,
    bench_disk_read_then_decode,
    bench_memory_hit,
);
criterion_main!(benches);
