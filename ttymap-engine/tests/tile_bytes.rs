//! The memory cache's count of a decoded tile against what decoding it
//! asked the allocator for.

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicIsize, Ordering};

use ttymap_engine::map::tile::decode;

/// Live bytes, each allocation as a block of `size + 8` rounded up to
/// 16, at least 32.
static LIVE: AtomicIsize = AtomicIsize::new(0);

fn block(size: usize) -> isize {
    (size + 8).next_multiple_of(16).max(32) as isize
}

struct Counting;

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        LIVE.fetch_add(block(layout.size()), Ordering::Relaxed);
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        LIVE.fetch_sub(block(layout.size()), Ordering::Relaxed);
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[global_allocator]
static COUNTING: Counting = Counting;

#[test]
fn a_tile_counts_what_it_holds() {
    let bytes = include_bytes!("../benches/fixtures/z14.pbf");
    let before = LIVE.load(Ordering::Relaxed);
    let tile = decode::decode(bytes);
    let held = (LIVE.load(Ordering::Relaxed) - before) as f64;
    let counted = tile.approx_bytes() as f64;
    assert!(
        (counted / held - 1.0).abs() < 0.05,
        "counted {counted} bytes, holds {held}"
    );
}
