//! The crate's shared test-side counting allocator (`cfg(test)` only).
//!
//! A binary may register only **one** `#[global_allocator]`, and the
//! lib-test target needs a counting allocator for each of the two
//! subsystems that pin their allocation behaviour:
//!
//! - **P2-08 (audio)** — [`count_allocs`]: the allocation-count guard of
//!   `audio_output.rs` (the test-side counterpart of the P2-12
//!   `assert_no_alloc` harness that P2-08.5 defers).
//! - **P2-09 (video)** — [`count_live`]: the live-block guard of
//!   `video_output.rs` (R62: every block the window's allocations left
//!   behind must be freed by the time it closes).
//!
//! Each half is inert unless its window/flag is open, so one allocator
//! serves both. Isolation: `cargo nextest` runs each test in its own
//! process (the counters never mix across tests — the real isolation);
//! under shared-process `cargo test --tests` the `WINDOW_LOCK` serialises
//! the two windows crate-wide (one window at a time), so neither harness
//! counts the other's straddling allocations/frees — and **both windows
//! count only the opening (calling) thread's allocations**, so the other
//! lib tests running in parallel in the same process never inflate the
//! counts (the `clamp_tick_path_no_alloc` flake: a process-global
//! counter counted every thread's allocations while counting was on).

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};

/// The counting allocator (delegating to [`System`]) — the gated
/// allocation counter ([`count_allocs`]) and the thread-scoped
/// live-block window ([`count_live`]) in one struct; each half is inert
/// unless its window/flag is open.
pub struct CountingAlloc;

// --- count_allocs state (P2-08) -------------------------------------------

static ALLOC_COUNT: AtomicUsize = AtomicUsize::new(0);
static ALLOC_COUNTING: AtomicBool = AtomicBool::new(false);
// The thread that opened the counting window (false = not the counting
// thread): only **this** thread's allocations increment `ALLOC_COUNT`,
// so parallel tests in the same process never inflate the count (the
// `count_live` `MY_WINDOW` model, applied to the P2-08 counter).
thread_local! {
    static MY_COUNTING: Cell<bool> = const { Cell::new(false) };
}

// --- count_live state (P2-09) ----------------------------------------------

/// The open window's token (0 = no window; tokens are 1-based and
/// unique per window, so a stale read can never match a live window).
static WINDOW: AtomicU64 = AtomicU64::new(0);
static NEXT_TOKEN: AtomicU64 = AtomicU64::new(0);
// The thread that opened the window (0 = not the window thread).
thread_local! {
    static MY_WINDOW: Cell<u64> = const { Cell::new(0) };
}

/// The counted blocks: pointers allocated on the counting thread while
/// the window is open. A `dealloc` of one of these — on **any** thread —
/// removes it (that is the live-count decrement). The lock guards short,
/// allocation-free critical sections only (`position`/`remove` never
/// allocate; the Vec is pre-reserved when the window opens, so `push`
/// never grows either — a growing `push` would re-enter the allocator
/// while the lock is held and deadlock).
static OWNED: Mutex<Vec<usize>> = Mutex::new(Vec::new());

/// Serialises BOTH counting windows crate-wide ([`count_allocs`] and
/// [`count_live`]): one window at a time. Under shared-process `cargo
/// test --tests` the two harnesses would otherwise count each other's
/// straddling allocations (nextest's per-test process is the other
/// isolation layer).
static WINDOW_LOCK: Mutex<()> = Mutex::new(());

// SAFETY: the impl only forwards to `System` (the platform allocator,
// which fulfils the `GlobalAlloc` contract) and performs atomic/lock
// updates that never allocate or fail.
unsafe impl GlobalAlloc for CountingAlloc {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        // Count only the counting window's own thread: under shared-process
        // `cargo test --tests` the other lib tests run in parallel, and
        // counting their allocations too inflated the window's count (the
        // `clamp_tick_path_no_alloc` flake). `MY_COUNTING.with` is a
        // const-init cell read — it never allocates or re-enters.
        if ALLOC_COUNTING.load(Ordering::Relaxed) && MY_COUNTING.with(|c| c.get()) {
            ALLOC_COUNT.fetch_add(1, Ordering::Relaxed);
        }
        // SAFETY: delegating to the platform allocator.
        let ptr = unsafe { System.alloc(layout) };
        let window = WINDOW.load(Ordering::Relaxed);
        if !ptr.is_null() && window != 0 && MY_WINDOW.with(|w| w.get()) == window {
            // This thread's own allocation inside the window: record it
            // so a free on ANY thread decrements the live count.
            let mut owned = OWNED.lock().unwrap_or_else(|e| e.into_inner());
            if owned.len() < owned.capacity() {
                owned.push(ptr as usize);
            }
            // (capacity is reserved 64Ki entries per window vs the few
            // hundred a window uses; the guard only keeps a hypothetical
            // overflow from re-entering the allocator.)
        }
        ptr
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        if WINDOW.load(Ordering::Relaxed) != 0 {
            let mut owned = OWNED.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(i) = owned.iter().position(|&p| p == ptr as usize) {
                owned.remove(i);
            }
        }
        // SAFETY: delegating to the platform allocator.
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[global_allocator]
static COUNTING: CountingAlloc = CountingAlloc;

/// Run `f` with allocation counting enabled; returns the number of
/// allocations the **calling thread** performed while counting was on.
///
/// Counting is gated by `ALLOC_COUNTING` (off by default), so the other
/// tests of this crate are unaffected. **Thread-gated**: only the
/// calling thread's allocations are counted (the thread-local
/// `MY_COUNTING`), so under shared-process `cargo test --tests` the other
/// lib tests running in parallel in the same process never inflate the
/// count — the window is exact as long as `f` runs synchronously on the
/// calling thread (the only caller, `clamp`, does). Serialised against
/// [`count_live`] via `WINDOW_LOCK`. Restores the flag even if `f` panics
/// (an RAII guard — counting must not stay on process-wide).
pub fn count_allocs<T>(f: impl FnOnce() -> T) -> (T, usize) {
    let _serial = WINDOW_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    ALLOC_COUNT.store(0, Ordering::Relaxed);
    ALLOC_COUNTING.store(true, Ordering::Relaxed);
    MY_COUNTING.with(|c| c.set(true));
    // RAII: a panic in `f` must not leave `ALLOC_COUNTING` true
    // process-wide (every later allocation would be counted); the
    // guard restores the flag on the unwind path too.
    struct RestoreCounting;
    impl Drop for RestoreCounting {
        fn drop(&mut self) {
            ALLOC_COUNTING.store(false, Ordering::Relaxed);
            MY_COUNTING.with(|c| c.set(false));
        }
    }
    let _restore = RestoreCounting;
    let out = f();
    let allocs = ALLOC_COUNT.load(Ordering::Relaxed);
    drop(_restore);
    (out, allocs)
}

/// Run `f` with live-block counting enabled; returns the **net** block
/// count `f` left behind (0 = every block the counting thread allocated
/// inside the window was freed by the time it closed).
///
/// Hardened for **shared-process** `cargo test --tests` runs: the naive
/// form (a process-global alloc−dealloc counter) counts *every* thread's
/// allocations while the window is open — and under `cargo test` the
/// other lib tests run in parallel in the same process, so their
/// straddling allocations/frees corrupt the count (the `left: 3` flake).
/// Two rules make the window exact:
///
/// 1. **Only the counting thread's allocations count** — a window is
///    opened by one thread (token `WINDOW`, mirrored in the thread-local
///    `MY_WINDOW`); every other thread's allocations are invisible to it.
/// 2. **A free of a counted block counts wherever it happens** — the
///    worker thread frees the blocks `open`/`connect` allocated on the
///    test thread when the handle drops (R62's very frees), so each
///    counted block's pointer is recorded in `OWNED` and its free — on
///    any thread — removes it. The live count is `OWNED.len()`.
///
/// Serialised against [`count_allocs`] via `WINDOW_LOCK`. Restores the
/// window state even if `f` panics (RAII guard).
pub fn count_live<T>(f: impl FnOnce() -> T) -> (T, usize) {
    let _serial = WINDOW_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let token = NEXT_TOKEN.fetch_add(1, Ordering::Relaxed) + 1;
    // Reset the owned list and pre-reserve it BEFORE the window opens
    // (the reserve allocates — outside the window, uncounted).
    {
        let mut owned = OWNED.lock().unwrap_or_else(|e| e.into_inner());
        owned.clear();
        owned.reserve(1 << 16);
    }
    MY_WINDOW.with(|w| w.set(token));
    WINDOW.store(token, Ordering::Relaxed);
    // RAII: a panic in `f` must not leave the window open process-wide.
    struct RestoreWindow;
    impl Drop for RestoreWindow {
        fn drop(&mut self) {
            WINDOW.store(0, Ordering::Relaxed);
            MY_WINDOW.with(|w| w.set(0));
        }
    }
    let _restore = RestoreWindow;
    let out = f();
    let live = OWNED.lock().unwrap_or_else(|e| e.into_inner()).len();
    drop(_restore);
    (out, live)
}

#[cfg(test)]
mod tests {
    use super::count_allocs;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::thread;

    /// Regression pin for the shared-process flake: `count_allocs` must
    /// count **only the calling thread's** allocations. Allocations on a
    /// **different** thread inside the window must be ignored, while the
    /// calling thread's own are still counted. Under `cargo test --tests`
    /// the other lib tests run in parallel in the same process — the
    /// pre-fix process-global counter counted their allocations too,
    /// which is how `clamp_tick_path_no_alloc` flaked.
    #[test]
    fn count_allocs_ignores_other_threads_allocations() {
        // Handshake via atomics only (no mpsc: its send/recv may
        // allocate on the calling thread inside the window and pollute
        // the exact count). The helper thread is spawned BEFORE the
        // window opens (thread setup allocates on the caller) and waits
        // for the open signal.
        let open = Arc::new(AtomicBool::new(false));
        let done = Arc::new(AtomicBool::new(false));
        let open_w = Arc::clone(&open);
        let done_w = Arc::clone(&done);
        let helper = thread::spawn(move || {
            while !open_w.load(Ordering::Acquire) {
                std::hint::spin_loop();
            }
            // Allocations on the OTHER thread, inside the window: the
            // pre-fix counter counted these (the flake); the fixed one
            // must ignore them.
            let v: Vec<u64> = (0..4096).collect();
            drop(v);
            done_w.store(true, Ordering::Release);
        });
        let (out, allocs) = count_allocs(|| {
            open.store(true, Ordering::Release);
            while !done.load(Ordering::Acquire) {
                std::hint::spin_loop();
            }
            // The calling thread's own allocations inside the window:
            // exactly one (the Vec below); everything else in here is
            // allocation-free (atomics, spin, `len`).
            let own: Vec<u64> = vec![7u64; 4];
            own.len()
        });
        helper.join().unwrap();
        assert_eq!(out, 4);
        assert_eq!(
            allocs, 1,
            "only the calling thread's allocations are counted; the \
             other thread's in-window allocations must be ignored"
        );
    }
}
