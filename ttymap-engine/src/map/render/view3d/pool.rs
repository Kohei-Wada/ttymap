//! Threads kept from frame to frame to draw the 3D view on, so a frame
//! does not start new ones for each of its steps.

use std::any::Any;
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;

/// A job for the threads, its lifetime erased: `run` keeps what it
/// borrows alive until every thread is done with it.
#[derive(Clone, Copy)]
struct Job(*const (dyn Fn() + Sync));

// SAFETY: the job is `Sync`, and `run` does not return while a thread
// may still call it.
unsafe impl Send for Job {}

#[derive(Default)]
struct State {
    job: Option<Job>,
    /// Counts the jobs, so each thread takes each one once.
    round: u64,
    /// Threads still on the current job.
    busy: usize,
    panic: Option<Box<dyn Any + Send>>,
    quit: bool,
}

#[derive(Default)]
struct Shared {
    state: Mutex<State>,
    /// A job is up, or it is time to quit.
    start: Condvar,
    /// The last thread finished the job.
    done: Condvar,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

pub(super) struct Pool {
    shared: Arc<Shared>,
    threads: Vec<JoinHandle<()>>,
}

impl Pool {
    /// A pool of `helpers` threads besides the one calling `run`.
    pub(super) fn new(helpers: usize) -> Self {
        let shared = Arc::new(Shared::default());
        let threads = (0..helpers)
            .filter_map(|k| {
                let shared = Arc::clone(&shared);
                std::thread::Builder::new()
                    .name(format!("draw-3d-{k}"))
                    .spawn(move || help(&shared))
                    .ok()
            })
            .collect();
        Pool { shared, threads }
    }

    /// Run `f` on this thread and on every thread of the pool at once,
    /// and return once all are done; a panic in any of them is raised
    /// here after that.
    pub(super) fn run(&self, f: &(dyn Fn() + Sync)) {
        let helpers = self.threads.len();
        if helpers > 0 {
            // SAFETY: only the lifetime changes. The threads call the job
            // until `busy` is back to 0, which is waited for below before
            // `f` can go out of scope, even when `f` panics here.
            let job = Job(unsafe {
                std::mem::transmute::<*const (dyn Fn() + Sync + '_), *const (dyn Fn() + Sync)>(f)
            });
            let mut s = self.shared.lock();
            (s.job, s.round, s.busy) = (Some(job), s.round + 1, helpers);
            drop(s);
            self.shared.start.notify_all();
        }
        let mine = catch_unwind(AssertUnwindSafe(f));
        let mut s = self.shared.lock();
        while s.busy > 0 {
            s = self
                .shared
                .done
                .wait(s)
                .unwrap_or_else(PoisonError::into_inner);
        }
        s.job = None;
        let theirs = s.panic.take();
        drop(s);
        if let Err(e) = mine {
            resume_unwind(e);
        }
        if let Some(e) = theirs {
            resume_unwind(e);
        }
    }
}

impl Drop for Pool {
    fn drop(&mut self) {
        self.shared.lock().quit = true;
        self.shared.start.notify_all();
        for t in self.threads.drain(..) {
            let _ = t.join();
        }
    }
}

/// A pool thread: take each job once, until told to quit.
fn help(shared: &Shared) {
    let mut seen = 0;
    let mut s = shared.lock();
    loop {
        if s.quit {
            return;
        }
        match s.job {
            Some(job) if s.round != seen => {
                seen = s.round;
                drop(s);
                // SAFETY: `run` keeps the job alive until `busy` is 0.
                let r = catch_unwind(AssertUnwindSafe(|| unsafe { (*job.0)() }));
                s = shared.lock();
                if let Err(e) = r {
                    s.panic.get_or_insert(e);
                }
                s.busy -= 1;
                if s.busy == 0 {
                    shared.done.notify_one();
                }
            }
            _ => s = shared.start.wait(s).unwrap_or_else(PoisonError::into_inner),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn every_thread_runs_each_job_once() {
        let pool = Pool::new(3);
        for _ in 0..100 {
            let n = AtomicUsize::new(0);
            pool.run(&|| {
                n.fetch_add(1, Ordering::Relaxed);
            });
            assert_eq!(n.into_inner(), 4);
        }
    }

    #[test]
    fn a_panic_on_a_thread_reaches_the_caller_and_the_pool_carries_on() {
        let pool = Pool::new(2);
        let on = std::thread::current().id();
        let r = catch_unwind(AssertUnwindSafe(|| {
            pool.run(&|| {
                if std::thread::current().id() != on {
                    panic!("drawing failed");
                }
            })
        }));
        assert!(r.is_err());
        let n = AtomicUsize::new(0);
        pool.run(&|| {
            n.fetch_add(1, Ordering::Relaxed);
        });
        assert_eq!(n.into_inner(), 3);
    }
}
