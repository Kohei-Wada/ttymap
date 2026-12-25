//! Generic per-backend fetch lane: owns the priority queue, the
//! in-flight set, and a fixed-size worker pool. Each worker pops a
//! key, calls the wrapped [`TileFetcher`]'s `fetch`, and forwards the
//! resulting tile to the cache through an `mpsc` channel.
//!
//! By keeping queue / worker / dedup logic here, every concrete
//! backend (vector-tile HTTP, DEM) only writes its `TileFetcher`
//! impl and is automatically wired up with priority queueing,
//! reprioritize-on-view-change, in-flight dedup, overflow drop, and
//! retry with backoff for failed fetches.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use crossbeam_channel as cb;
use log::debug;

use super::priority::TilePriority;
use super::queue::{PriorityFn, PriorityQueue};
use super::{FetchError, TileFetchLane, TileFetcher};
use crate::map::tile::key::TileKey;

/// Delay before the first retry of a failed fetch; doubles per
/// consecutive failure up to [`RETRY_MAX_DELAY`].
const RETRY_BASE_DELAY: Duration = Duration::from_secs(1);
const RETRY_MAX_DELAY: Duration = Duration::from_secs(30);
/// Consecutive failures after which a key is dropped. It is not
/// cached, so the next request for it starts over.
const MAX_ATTEMPTS: u32 = 8;
/// Failed attempts after which a key no longer keeps the lane from
/// being idle, so a draw that waits for its tiles waits through the
/// first retry only; later ones go on behind.
const WAITED_ATTEMPTS: u32 = 2;

struct Retry {
    due: Instant,
    priority: TilePriority,
}

#[derive(Default)]
struct Work {
    queue: PriorityQueue<TileKey, TilePriority>,
    /// Failed keys waiting out their backoff before re-entering `queue`.
    retry: HashMap<TileKey, Retry>,
    /// Consecutive failures per key, cleared on any definitive answer.
    failures: HashMap<TileKey, u32>,
    /// Keys in the lane that nobody waits for.
    background: HashSet<TileKey>,
}

impl Work {
    fn promote_due(&mut self, now: Instant) {
        let due: Vec<TileKey> = self
            .retry
            .iter()
            .filter(|(_, r)| r.due <= now)
            .map(|(k, _)| k.clone())
            .collect();
        for key in due {
            if let Some(r) = self.retry.remove(&key) {
                self.push(key, r.priority);
            }
        }
    }

    fn push(&mut self, key: TileKey, priority: TilePriority) {
        if let Some(dropped) = self.queue.push(key, priority) {
            self.background.remove(&dropped);
        }
    }

    fn next_due(&self) -> Option<Instant> {
        self.retry.values().map(|r| r.due).min()
    }
}

fn retry_delay(failures: u32) -> Duration {
    RETRY_BASE_DELAY
        .saturating_mul(1 << failures.saturating_sub(1).min(16))
        .min(RETRY_MAX_DELAY)
}

/// Tiles a lane has sent toward the cache that the cache hasn't
/// received yet, i.e. still in the channel. The store
/// calls [`Undelivered::received`] for each tile it drains, so the
/// lane stays busy until its output has actually landed (#465).
#[derive(Clone, Default)]
pub struct Undelivered(Arc<AtomicUsize>);

impl Undelivered {
    fn sent(&self) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }

    pub fn received(&self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }

    fn is_empty(&self) -> bool {
        self.0.load(Ordering::SeqCst) == 0
    }
}

struct SharedState {
    work: Mutex<Work>,
    condvar: Condvar,
    in_flight: Mutex<HashSet<TileKey>>,
    undelivered: Undelivered,
    last_error: Mutex<Option<String>>,
    shutdown: AtomicBool,
}

impl SharedState {
    // Poison = a worker panicked mid-update; crash rather than risk
    // serving corrupted queue state ("Mutex poison = process death"
    // in docs/design.md).
    fn lock_work(&self) -> MutexGuard<'_, Work> {
        self.work.lock().expect("tile worker mutex poisoned")
    }

    fn lock_in_flight(&self) -> MutexGuard<'_, HashSet<TileKey>> {
        self.in_flight.lock().expect("tile worker mutex poisoned")
    }
}

pub struct FetchLane<F: TileFetcher> {
    fetcher: Arc<F>,
    shared: Arc<SharedState>,
    _workers: Vec<thread::JoinHandle<()>>,
}

impl<F: TileFetcher + 'static> FetchLane<F> {
    /// Wrap `fetcher` in a `num_workers`-sized worker pool. Each
    /// worker forwards completed fetches as `(key, tile)` to `tx` and
    /// pings `wake`. A tile the source doesn't have arrives as the
    /// default tile; a failed fetch sends nothing and is retried with
    /// backoff.
    pub fn new(
        fetcher: F,
        num_workers: usize,
        tx: mpsc::Sender<(TileKey, F::Tile)>,
        wake: Option<cb::Sender<()>>,
    ) -> Self {
        let shared = Arc::new(SharedState {
            work: Mutex::new(Work::default()),
            condvar: Condvar::new(),
            in_flight: Mutex::new(HashSet::new()),
            undelivered: Undelivered::default(),
            last_error: Mutex::new(None),
            shutdown: AtomicBool::new(false),
        });
        let fetcher = Arc::new(fetcher);

        let mut workers = Vec::with_capacity(num_workers);
        for _ in 0..num_workers {
            let shared = shared.clone();
            let tx = tx.clone();
            let wake = wake.clone();
            let fetcher = fetcher.clone();
            workers.push(thread::spawn(move || {
                worker_loop(&shared, &tx, wake.as_ref(), &*fetcher);
            }));
        }

        Self {
            fetcher,
            shared,
            _workers: workers,
        }
    }

    /// The counter the receiving cache must decrement per arrival.
    pub fn undelivered(&self) -> Undelivered {
        self.shared.undelivered.clone()
    }

    fn push(&self, key: &TileKey, priority: TilePriority, background: bool) {
        let mut work = self.shared.lock_work();
        if !background {
            work.background.remove(key);
        }
        if work.retry.contains_key(key)
            || work.queue.contains(key)
            || self.shared.lock_in_flight().contains(key)
        {
            return;
        }
        if background {
            work.background.insert(key.clone());
        }
        work.push(key.clone(), priority);
        drop(work);
        self.shared.condvar.notify_one();
    }
}

impl<F: TileFetcher + 'static> TileFetchLane for FetchLane<F> {
    fn enqueue(&self, key: &TileKey, priority: TilePriority) {
        self.push(key, priority, false);
    }

    fn enqueue_background(&self, key: &TileKey, priority: TilePriority) {
        self.push(key, priority, true);
    }

    fn forget_waits(&self) {
        let mut work = self.shared.lock_work();
        let held: Vec<TileKey> = work
            .queue
            .items()
            .chain(work.retry.keys())
            .chain(self.shared.lock_in_flight().iter())
            .cloned()
            .collect();
        work.background.extend(held);
    }

    /// Recompute queue priorities. A `TilePriority` with a large
    /// `zoom_diff` sinks the entry to the back, where overflow drop
    /// will evict it as new work arrives.
    fn update_view(&self, priority_fn: &dyn PriorityFn<TileKey, TilePriority>) {
        let mut work = self.shared.lock_work();
        work.queue.reprioritize(priority_fn);
        for (key, retry) in work.retry.iter_mut() {
            retry.priority = priority_fn.priority(key);
        }
    }

    fn attribution(&self) -> &str {
        self.fetcher.attribution()
    }

    fn is_idle(&self) -> bool {
        let work = self.shared.lock_work();
        let in_flight = self.shared.lock_in_flight();
        work.queue
            .items()
            .chain(work.retry.keys())
            .chain(in_flight.iter())
            .all(|key| {
                work.background.contains(key)
                    || work
                        .failures
                        .get(key)
                        .is_some_and(|&n| n >= WAITED_ATTEMPTS)
            })
            && self.shared.undelivered.is_empty()
    }

    fn last_error(&self) -> Option<String> {
        self.shared
            .last_error
            .lock()
            .expect("tile worker mutex poisoned")
            .clone()
    }
}

impl<F: TileFetcher> Drop for FetchLane<F> {
    fn drop(&mut self) {
        self.shared.shutdown.store(true, Ordering::Relaxed);
        self.shared.condvar.notify_all();
    }
}

// ── Worker ────────────────────────────────────────────────────────────────────

fn worker_loop<F: TileFetcher + ?Sized>(
    shared: &SharedState,
    tx: &mpsc::Sender<(TileKey, F::Tile)>,
    wake: Option<&cb::Sender<()>>,
    fetcher: &F,
) {
    loop {
        let (key, priority) = {
            let mut work = shared.lock_work();
            loop {
                if shared.shutdown.load(Ordering::Relaxed) {
                    return;
                }
                let now = Instant::now();
                work.promote_due(now);
                if let Some((key, priority)) = work.queue.pop() {
                    let mut in_flight = shared.lock_in_flight();
                    if in_flight.contains(&key) {
                        drop(in_flight);
                        continue;
                    }
                    in_flight.insert(key.clone());
                    break (key, priority);
                }
                work = match work.next_due() {
                    Some(due) => {
                        shared
                            .condvar
                            .wait_timeout(work, due.saturating_duration_since(now))
                            .expect("tile worker condvar poisoned")
                            .0
                    }
                    None => shared
                        .condvar
                        .wait(work)
                        .expect("tile worker condvar poisoned"),
                };
            }
        };

        debug!("worker: fetching {}", key);
        let tile = match fetcher.fetch(&key) {
            Ok(t) => t,
            Err(FetchError::Missing) => {
                debug!("worker: {} not found at source", key);
                F::Tile::default()
            }
            Err(FetchError::Failed(e)) => {
                schedule_retry(shared, key, priority, &e);
                continue;
            }
        };
        {
            let mut work = shared.lock_work();
            work.failures.remove(&key);
            work.background.remove(&key);
        }

        // Count before leaving in-flight so `is_idle` never sees the
        // tile in neither. Remove from in-flight before sending so a
        // re-enqueue racing with `tx.send` doesn't dedup-skip on a
        // stale entry.
        shared.undelivered.sent();
        shared.lock_in_flight().remove(&key);

        debug!("worker: fetched {}", key);
        if tx.send((key, tile)).is_err() {
            log::warn!("tile channel closed");
            return;
        }
        if let Some(wake) = wake {
            let _ = wake.try_send(());
        }
    }
}

fn schedule_retry(shared: &SharedState, key: TileKey, priority: TilePriority, error: &str) {
    *shared
        .last_error
        .lock()
        .expect("tile worker mutex poisoned") = Some(format!("{key}: {error}"));
    let mut work = shared.lock_work();
    let failures = {
        let n = work.failures.entry(key.clone()).or_insert(0);
        *n += 1;
        *n
    };
    if failures >= MAX_ATTEMPTS {
        work.failures.remove(&key);
        work.background.remove(&key);
        log::warn!("tile: fetch failed for {key}: {error}; giving up after {failures} attempts");
    } else {
        let delay = retry_delay(failures);
        log::warn!("tile: fetch failed for {key}: {error}; retry in {delay:?}");
        work.retry.insert(
            key.clone(),
            Retry {
                due: Instant::now() + delay,
                priority,
            },
        );
    }
    drop(work);
    shared.lock_in_flight().remove(&key);
    shared.condvar.notify_all();
}

#[cfg(test)]
mod tests {
    use super::super::FetchError;
    use super::*;

    /// Echoes the key into the result bytes so a test can verify
    /// round-trip without protobuf.
    struct EchoFetcher {
        attribution: &'static str,
    }

    impl TileFetcher for EchoFetcher {
        type Tile = Vec<u8>;
        fn fetch(&self, key: &TileKey) -> Result<Vec<u8>, FetchError> {
            Ok(format!("{}", key).into_bytes())
        }
        fn attribution(&self) -> &str {
            self.attribution
        }
    }

    struct FailingFetcher;
    impl TileFetcher for FailingFetcher {
        type Tile = Vec<u8>;
        fn fetch(&self, _key: &TileKey) -> Result<Vec<u8>, FetchError> {
            Err(FetchError::Failed("nope".into()))
        }
        fn attribution(&self) -> &str {
            ""
        }
    }

    struct MissingFetcher;
    impl TileFetcher for MissingFetcher {
        type Tile = Vec<u8>;
        fn fetch(&self, _key: &TileKey) -> Result<Vec<u8>, FetchError> {
            Err(FetchError::Missing)
        }
        fn attribution(&self) -> &str {
            ""
        }
    }

    /// Fails the first `fail_first` calls, then echoes the key.
    struct FlakyFetcher {
        calls: std::sync::atomic::AtomicU32,
        fail_first: u32,
    }
    impl TileFetcher for FlakyFetcher {
        type Tile = Vec<u8>;
        fn fetch(&self, key: &TileKey) -> Result<Vec<u8>, FetchError> {
            if self.calls.fetch_add(1, Ordering::SeqCst) < self.fail_first {
                Err(FetchError::Failed("transient".into()))
            } else {
                Ok(format!("{}", key).into_bytes())
            }
        }
        fn attribution(&self) -> &str {
            ""
        }
    }

    fn p() -> TilePriority {
        TilePriority {
            refresh: false,
            zoom_diff: 0,
            distance_sq: 0.0,
        }
    }

    #[test]
    fn enqueue_dispatches_to_fetcher_and_forwards_bytes() {
        let (tx, rx) = mpsc::channel();
        let lane = FetchLane::new(
            EchoFetcher {
                attribution: "test",
            },
            1,
            tx,
            None,
        );
        lane.enqueue(&TileKey::new(2, 3, 4), p());

        let (key, bytes) = rx
            .recv_timeout(Duration::from_secs(60))
            .expect("worker should forward result");
        assert_eq!(key, TileKey::new(2, 3, 4));
        assert_eq!(bytes, b"2/3/4");
    }

    #[test]
    fn enqueue_skips_when_already_in_flight() {
        let (tx, _rx) = mpsc::channel();
        let lane = FetchLane::new(
            EchoFetcher {
                attribution: "test",
            },
            // Zero workers so the in-flight entry we plant doesn't
            // get drained out from under the assertion.
            0,
            tx,
            None,
        );
        let key = TileKey::new(0, 0, 0);

        lane.shared.lock_in_flight().insert(key.clone());

        lane.enqueue(&key, p());

        let queued = lane.shared.lock_work().queue.len();
        assert_eq!(queued, 0, "in-flight key must not be re-enqueued");
    }

    #[test]
    fn missing_tile_yields_empty_bytes_on_channel() {
        let (tx, rx) = mpsc::channel();
        let lane = FetchLane::new(MissingFetcher, 1, tx, None);
        lane.enqueue(&TileKey::new(0, 0, 0), p());
        let (_, bytes) = rx
            .recv_timeout(Duration::from_secs(60))
            .expect("worker should forward an empty tile for a missing key");
        assert!(bytes.is_empty());
    }

    #[test]
    fn failed_fetch_is_not_forwarded_and_is_retried() {
        let (tx, rx) = mpsc::channel();
        let lane = FetchLane::new(
            FlakyFetcher {
                calls: Default::default(),
                fail_first: 1,
            },
            1,
            tx,
            None,
        );
        let key = TileKey::new(2, 3, 4);
        lane.enqueue(&key, p());

        assert!(
            rx.recv_timeout(RETRY_BASE_DELAY / 2).is_err(),
            "a failed fetch must not reach the cache"
        );
        assert!(!lane.is_idle(), "a pending retry keeps the lane busy");
        assert_eq!(
            TileFetchLane::last_error(&lane).as_deref(),
            Some("2/3/4: transient")
        );

        let (got, bytes) = rx
            .recv_timeout(Duration::from_secs(60))
            .expect("retry after backoff should deliver the tile");
        assert_eq!(got, key);
        assert_eq!(bytes, b"2/3/4");
        assert!(lane.shared.lock_work().failures.is_empty());
    }

    #[test]
    fn a_key_that_failed_twice_is_retried_with_the_lane_idle() {
        let (tx, _rx) = mpsc::channel();
        let lane = FetchLane::new(FailingFetcher, 0, tx, None);
        let key = TileKey::new(1, 1, 1);
        lane.enqueue(&key, p());
        lane.shared.lock_work().queue.pop();

        schedule_retry(&lane.shared, key.clone(), p(), "boom");
        assert!(!lane.is_idle(), "its first retry is waited for");
        lane.shared.lock_work().retry.clear();
        schedule_retry(&lane.shared, key.clone(), p(), "boom");
        assert!(lane.is_idle(), "the next ones are not");
        lane.enqueue(&key, p());
        assert!(lane.is_idle(), "however often it is asked for");
        assert!(lane.shared.lock_work().retry.contains_key(&key));
    }

    #[test]
    fn enqueue_skips_key_waiting_for_retry() {
        let (tx, _rx) = mpsc::channel();
        let lane = FetchLane::new(FailingFetcher, 0, tx, None);
        let key = TileKey::new(1, 1, 1);
        schedule_retry(&lane.shared, key.clone(), p(), "boom");

        lane.enqueue(&key, p());

        let work = lane.shared.lock_work();
        assert!(work.queue.is_empty(), "backoff must not be bypassed");
        assert!(work.retry.contains_key(&key));
    }

    #[test]
    fn gives_up_after_max_attempts() {
        let (tx, _rx) = mpsc::channel();
        let lane = FetchLane::new(FailingFetcher, 0, tx, None);
        let key = TileKey::new(1, 0, 0);
        for _ in 0..MAX_ATTEMPTS {
            lane.shared.lock_work().retry.clear();
            schedule_retry(&lane.shared, key.clone(), p(), "boom");
        }
        let work = lane.shared.lock_work();
        assert!(work.retry.is_empty());
        assert!(work.failures.is_empty());
    }

    #[test]
    fn retry_delay_doubles_and_caps() {
        assert_eq!(retry_delay(1), RETRY_BASE_DELAY);
        assert_eq!(retry_delay(2), RETRY_BASE_DELAY * 2);
        assert_eq!(retry_delay(3), RETRY_BASE_DELAY * 4);
        assert_eq!(retry_delay(MAX_ATTEMPTS), RETRY_MAX_DELAY);
    }

    #[test]
    fn lane_attribution_delegates_to_fetcher() {
        let (tx, _rx) = mpsc::channel();
        let lane = FetchLane::new(
            EchoFetcher {
                attribution: "© Some Source",
            },
            // 0 workers — we don't need to drain.
            0,
            tx,
            None,
        );
        assert_eq!(
            <FetchLane<EchoFetcher> as TileFetchLane>::attribution(&lane),
            "© Some Source"
        );
    }

    #[test]
    fn lane_is_busy_until_the_cache_receives_the_tile() {
        let (tx, rx) = mpsc::channel();
        let lane = FetchLane::new(
            EchoFetcher {
                attribution: "test",
            },
            1,
            tx,
            None,
        );
        let undelivered = lane.undelivered();
        lane.enqueue(&TileKey::new(1, 0, 0), p());

        // The test thread stands in for the store not yet polled.
        rx.recv_timeout(Duration::from_secs(60))
            .expect("worker should forward result");
        assert!(
            !lane.is_idle(),
            "a tile not yet received keeps the lane busy"
        );

        undelivered.received();
        assert!(lane.is_idle());
    }

    #[test]
    fn what_the_lane_held_before_forget_waits_is_waited_for_once_asked_again() {
        let (tx, _rx) = mpsc::channel();
        let lane = FetchLane::new(FailingFetcher, 0, tx, None);
        let key = TileKey::new(1, 1, 1);

        lane.enqueue(&key, p());
        lane.forget_waits();
        assert!(lane.is_idle());
        lane.enqueue(&key, p());
        assert!(!lane.is_idle());
    }

    #[test]
    fn a_background_fetch_keeps_the_lane_idle_until_someone_waits_for_it() {
        let (tx, _rx) = mpsc::channel();
        let lane = FetchLane::new(FailingFetcher, 0, tx, None);
        let key = TileKey::new(1, 1, 1);

        lane.enqueue_background(&key, p());
        assert_eq!(
            lane.shared.lock_work().queue.len(),
            1,
            "fetched all the same"
        );
        assert!(lane.is_idle());

        lane.enqueue(&key, p());
        assert!(!lane.is_idle());
        lane.enqueue_background(&key, p());
        assert!(!lane.is_idle(), "still waited for");
    }

    #[test]
    fn a_failing_background_fetch_is_retried_with_the_lane_idle() {
        let (tx, _rx) = mpsc::channel();
        let lane = FetchLane::new(FailingFetcher, 1, tx, None);
        let key = TileKey::new(1, 1, 1);
        lane.enqueue_background(&key, p());

        let deadline = Instant::now() + Duration::from_secs(60);
        while !lane.shared.lock_work().retry.contains_key(&key) && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(1));
        }
        assert!(lane.shared.lock_work().retry.contains_key(&key));
        assert!(lane.is_idle());

        lane.enqueue(&key, p());
        assert!(!lane.is_idle(), "its retry is waited for now");
    }

    #[test]
    fn a_background_key_is_forgotten_when_given_up_or_dropped_from_a_full_queue() {
        let (tx, _rx) = mpsc::channel();
        let lane = FetchLane::new(FailingFetcher, 0, tx, None);
        let key = TileKey::new(1, 0, 0);
        lane.enqueue_background(&key, p());
        lane.shared.lock_work().queue.pop();
        for _ in 0..MAX_ATTEMPTS {
            lane.shared.lock_work().retry.clear();
            schedule_retry(&lane.shared, key.clone(), p(), "boom");
        }
        assert!(lane.shared.lock_work().background.is_empty());

        lane.enqueue_background(&key, p());
        for x in 0..64 {
            lane.enqueue(&TileKey::new(7, x, 0), p());
        }
        let work = lane.shared.lock_work();
        assert!(!work.queue.contains(&key));
        assert!(work.background.is_empty());
    }

    #[test]
    fn is_idle_reflects_queue_and_in_flight_state() {
        let (tx, _rx) = mpsc::channel();
        let lane = FetchLane::new(FailingFetcher, 0, tx, None);
        assert!(<FetchLane<FailingFetcher> as TileFetchLane>::is_idle(&lane));

        lane.shared
            .lock_work()
            .queue
            .push(TileKey::new(0, 0, 0), p());
        assert!(!<FetchLane<FailingFetcher> as TileFetchLane>::is_idle(
            &lane
        ));
    }
}
