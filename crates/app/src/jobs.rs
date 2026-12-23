//! Work that can take longer than a frame (decoding, encoding, reading and
//! writing files) runs on a worker thread, so the UI thread never waits on
//! it (PLAN.md, Architecture: Threads). A job's result comes back to the
//! UI thread, which runs the job's completion with it.
//!
//! A worker puts its result in a queue and calls the waker set with
//! [`set_waker`], which makes the UI thread's event loop call
//! [`run_finished`]. A job that finishes before the window exists (the file
//! named on the command line, decoded while the window is created) waits in
//! the queue until [`set_waker`] wakes the loop for it.

use std::any::Any;
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

type Done = Box<dyn FnOnce(Box<dyn Any + Send>)>;

/// Wakes the UI thread's event loop, once there is one.
static WAKER: OnceLock<fn()> = OnceLock::new();
/// The next job's number: one count for all threads, so a result in
/// [`FINISHED`] names one completion only.
static NEXT: AtomicU64 = AtomicU64::new(1);
/// Finished jobs' results, waiting for the UI thread.
static FINISHED: Mutex<Vec<(u64, Box<dyn Any + Send>)>> = Mutex::new(Vec::new());

thread_local! {
    /// The UI thread's completions, by job.
    static WAITING: RefCell<HashMap<u64, Done>> = RefCell::new(HashMap::new());
}

/// Runs `work` on a new worker thread, then `done` with its result on the
/// UI thread. Call from the UI thread.
pub fn spawn<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static, done: impl FnOnce(T) + 'static) {
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    WAITING.with(|w| {
        w.borrow_mut().insert(
            id,
            Box::new(move |any: Box<dyn Any + Send>| {
                if let Ok(t) = any.downcast::<T>() {
                    done(*t);
                }
            }),
        )
    });
    std::thread::spawn(move || {
        let result = work();
        FINISHED.lock().unwrap_or_else(|e| e.into_inner()).push((id, Box::new(result)));
        if let Some(wake) = WAKER.get() {
            wake();
        }
    });
}

/// This thread's jobs whose completions have not run yet.
pub fn waiting() -> usize {
    WAITING.with(|w| w.borrow().len())
}

/// The window exists: `wake` is called from now on by each worker that
/// finishes, and once here for any results already queued. It may be called
/// once only; a later call is ignored.
pub fn set_waker(wake: fn()) {
    if WAKER.set(wake).is_ok() {
        wake();
    }
}

/// When woken: runs the completions of this thread's jobs that have
/// finished. A completion may open a modal loop (a message box), in which
/// this runs again for other jobs.
pub fn run_finished() {
    loop {
        let next = {
            let mut q = FINISHED.lock().unwrap_or_else(|e| e.into_inner());
            // Another thread's results stay: its completions are there.
            let mine = WAITING.with(|w| q.iter().position(|(id, _)| w.borrow().contains_key(id)));
            mine.map(|i| q.remove(i))
        };
        let Some((id, result)) = next else { break };
        if let Some(done) = WAITING.with(|w| w.borrow_mut().remove(&id)) {
            done(result);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::rc::Rc;
    use std::sync::atomic::AtomicUsize;
    use std::thread;
    use std::time::{Duration, Instant};

    use super::*;

    fn wait_until(what: &str, ready: impl Fn() -> bool) {
        let end = Instant::now() + Duration::from_secs(10);
        while !ready() {
            assert!(Instant::now() < end, "timed out: {what}");
            thread::sleep(Duration::from_millis(1));
        }
    }

    /// A result of one of this thread's jobs is in the queue.
    fn queued() -> bool {
        let q = FINISHED.lock().unwrap();
        WAITING.with(|w| q.iter().any(|(id, _)| w.borrow().contains_key(id)))
    }

    #[test]
    fn a_result_runs_on_the_callers_thread_and_only_in_run_finished() {
        let got = Rc::new(RefCell::new(None));
        let g = got.clone();
        // `Rc` is not `Send`, so the completion can only run here.
        spawn(|| thread::current().id(), move |worker| *g.borrow_mut() = Some((worker, thread::current().id())));
        wait_until("the job", queued);
        assert!(got.borrow().is_none());
        // Another thread's `run_finished` leaves the result queued.
        thread::spawn(run_finished).join().unwrap();
        assert!(queued());
        run_finished();
        let (worker, done) = got.borrow().unwrap();
        assert_ne!(worker, done);
        assert_eq!(done, thread::current().id());
    }

    static WOKEN: AtomicUsize = AtomicUsize::new(0);

    fn count() {
        WOKEN.fetch_add(1, Ordering::SeqCst);
    }

    #[test]
    fn the_waker_is_called() {
        // The process has one waker: another module's test may have set it.
        let ours = WAKER.get().is_none();
        set_waker(count);
        if !ours {
            return;
        }
        // At once, for what was queued before there was a window.
        assert!(WOKEN.load(Ordering::SeqCst) >= 1);
        let before = WOKEN.load(Ordering::SeqCst);
        spawn(|| (), |()| {});
        // Other tests' jobs wake too, so wait for this one's result first.
        wait_until("the job", queued);
        wait_until("the waker", || WOKEN.load(Ordering::SeqCst) > before);
        run_finished();
    }
}
