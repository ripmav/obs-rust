//! P2-12 real-time audit harness (P2-12.1) + the video- and audio-tick
//! runs (P2-12.2-video / P2-12.2-audio): `assert_no_alloc` + lock-detect
//! in pure std — no
//! external `assert_no_alloc` crate (the crates are dependency-free /
//! std-only), per ADR 0006's RT rules ("no allocation, no blocking lock,
//! no syscall on the hot path; enforce with the harness from P2-12") and
//! spec S-044 §7.
//!
//! # The harness
//!
//! - **[`RtWindow`]** — the `assert_no_alloc` guard. A
//!   [`#[global_allocator]`] wrapper ([`AuditAlloc`], forwarding to
//!   `System`) counts — or panics on — every allocation an **audited
//!   thread** makes while a window is open. Hardened for
//!   **shared-process** `cargo test --tests` runs (the P2-09 `CountingAlloc`
//!   lesson — a process-global counter flakes when parallel tests'
//!   allocations straddle the window) with the same two rules, plus a
//!   thread registry instead of ownership tracking:
//!
//!   1. **Thread-gated** — only the threads in the window's audited set
//!      ([`AUDITED`], plus the opening thread, implicitly) count; every
//!      other thread's allocations — the parallel tests' — are invisible.
//!   2. **Window-gated** — the bookkeeping only runs while a window is
//!      open, and the window is serialised crate-wide ([`WINDOW_LOCK`]);
//!      the closed-state fast path is one relaxed atomic load.
//!
//!   Two modes: [`RtWindow::count`] records violations (the report is
//!   what a test asserts on — clean failure diagnostics, and the mode
//!   the RT-thread runs use: a panic inside the *worker* thread would
//!   fail the test through a 30 s wake timeout instead of a report);
//!   [`RtWindow::assert_no_alloc`] panics on the first violating
//!   allocation — the harness **itself** failing, which is P2-12.1's
//!   done-when (demonstrated by the self-test below; the panic fires
//!   *after* the window is disarmed, so the panic machinery's own
//!   allocations take the fast path instead of re-entering the panic,
//!   and a thread that is already unwinding only records — a panic
//!   during unwind would abort).
//!
//!   Unlike P2-09's `CountingAlloc` (which tracks *live* blocks for the
//!   R62 leak check — frees on any thread decrement the count), this
//!   harness counts *violations* (every allocation, freed or not — the
//!   RT rule forbids the allocation itself), so no dealloc bookkeeping
//!   is needed.
//!
//! - **[`AuditMutex`] / [`AuditRwLock`]** — the lock-detect wrappers:
//!   std locks with a contention probe (`try_lock` before blocking —
//!   `WouldBlock` records a contention) and hold-time accounting
//!   (`LockStats`: acquisitions, contentions, max/total hold). They
//!   wrap the locks the *harness and the tests* own; the video worker's
//!   own locks are production-internal (`std::sync::Mutex` fields of
//!   `video_output`'s `Shared` — wrapping them would mean instrumenting
//!   the code under audit), so the worker path's lock discipline is
//!   pinned structurally instead: S-044 §7 (locks never held across a
//!   callback), the P2-09 tests, and the wake round-trip budget the
//!   video-tick tests below assert (a lock fight or a stalled wake
//!   blows it). The audio worker's locks (`inputs`/`mixes`) are
//!   production-internal the same way — pinned structurally (S-044 §7,
//!   the P2-08.4 loom model).
//!
//! # The run (P2-12.2)
//!
//! - **Video tick — run here.** `video_output.rs` (P2-09) steady state
//!   under the window, on the two RT-side threads: the **worker**
//!   (wake-semaphore loop, `cur_frame`'s three phases, the cache-slot
//!   handling, the input callback — all production code) and the
//!   **producer** side (`lock_frame` / pixel write / `unlock_frame`,
//!   both on the driver thread and on a separate producer thread).
//!   The window opens only after a warm-up frame (the worker has
//!   started and registered its tid — [`VideoOutput::worker_thread_id`],
//!   the P2-12 seam — and the ring/semaphore are in steady state), so
//!   only the steady-state tick is measured. The one-time setup
//!   allocations (`open`'s ring frames, `connect2`'s scaler buffers —
//!   R35) are legitimate and happen **outside** the window (the
//!   "preallocated at connect" rule of ADR 0006); the exceptions are
//!   documented in ADR 0006 §"P2-12 audit results".
//! - **Audio tick — run here (P2-12.2-audio).** `audio_output.rs`
//!   (P2-08) steady state under the window on the audio **worker**
//!   thread (the `audio_thread` loop, the per-tick zeroing + mixes
//!   table, the input callback, the clamp and the delivery — all
//!   production code), driven in lock-step by the `FakeClock` seam and
//!   registered via `AudioOutput::worker_thread_id` (the P2-12 seam —
//!   mirrors video's). The window opens only after warm-up ticks (the
//!   worker has started and registered its tid, and the
//!   mixes/input list are in steady state), so only the steady-state
//!   ticks are measured; the one-time setup allocations (`open`'s
//!   `MixBuffers`, `connect`'s input-list entry) stay outside the
//!   window (same "preallocated at connect" rule). The audio worker's
//!   short-lived `inputs`/`mixes` mutexes are pinned structurally like
//!   the video worker's (never held across a callback — the input lock
//!   is released around each output callback; the P2-08.4 loom model +
//!   the S-044 §7 discipline).
//!
//! Panic-safety (hard-won lesson 2): the window guard is RAII (a
//! panicking test closes it via `Drop` — the window never stays open
//! process-wide); the worker is stopped by the handle's last-drop rule;
//! every wait is bounded ([`wait_for_wakes`], the probe deadlines) — a
//! stuck worker fails the test fast instead of parking it (lesson 3:
//! no ad-hoc thread repro programs; concurrency is verified by the
//! production code's own discipline + these bounded windows).

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, RwLock, TryLockError};
use std::thread::ThreadId;
use std::time::{Duration, Instant};

use obs_media_io::audio_output::{
    AudioOutputInfo, AudioOutputOptions, Clock, FakeClock, open as audio_open,
};
use obs_media_io::enums::{
    AudioData, AudioFormat, AudioOutputData, SpeakerLayout, VideoColorspace, VideoData,
    VideoFormat, VideoRangeType,
};
use obs_media_io::video_output::{VideoOutput, VideoOutputInfo, VideoOutputOptions, open};

/// The bounded wait every cross-thread hand-off in this file uses (the
/// P2-09 thread-test `WAIT`): a stuck worker fails the test fast.
const WAIT: Duration = Duration::from_secs(30);

// --------------------------------------------------------------------------
// The assert-no-alloc harness (P2-12.1)
// --------------------------------------------------------------------------

/// The window's open flag (0 = closed, 1 = open). Gating is
/// **registry-only**: [`AuditAlloc`] tests this flag and scans
/// [`AUDITED`]; there is deliberately **no per-thread window token**.
/// P2-09's `CountingAlloc` made its token meaningful by comparing it
/// against a thread-local mirror (`MY_WINDOW`) — but that works there
/// because `count_live` runs the guarded code on the *calling* thread,
/// the one that sets the mirror. This harness audits **other** threads:
/// above all the production video worker, which never runs harness code
/// and so can never set a mirror. A token here could only ever be
/// checked against the opener thread — dead weight whose documented
/// "stale reads can never match" invariant would be false. Known
/// boundary limitation (documented, not fixed): an allocation whose
/// flag read straddles a close→reopen can be scanned against the *new*
/// registry; windows are serialised by [`WINDOW_LOCK`] and every test
/// reads its report before the next window opens, so no run in this
/// file straddles the boundary.
static WINDOW: AtomicU64 = AtomicU64::new(0);

/// The window's mode ([`Mode`] as `u8`).
static MODE: AtomicU8 = AtomicU8::new(0);

/// The violation counters: every allocation an audited thread makes
/// while a window is open (count mode records; assert mode records the
/// first and then fails the harness). `FIRST_SIZE` stays 0 when unset —
/// a zero-size first violation would leave it 0 (harmless: diagnostics
/// only).
static VIOLATIONS: AtomicU64 = AtomicU64::new(0);
static FIRST_SIZE: AtomicU64 = AtomicU64::new(0);

/// The audited threads: the window's set (plus the opening thread,
/// added implicitly). Guarded by a mutex whose critical sections never
/// allocate (the registry is pre-reserved at window open; the scan only
/// compares `ThreadId`s) and never panic while held (the assert panic
/// fires after the guard is dropped).
static AUDITED: Mutex<Vec<ThreadId>> = Mutex::new(Vec::new());

/// Serialises [`RtWindow`]s crate-wide ("one window at a time" — two
/// overlapping windows would overwrite each other's registry).
/// Held by the window guard for the window's whole life, so a second
/// window (even on another thread) waits for the first to close; a
/// thread blocked on this lock allocates nothing, so it cannot corrupt
/// the window it is waiting for.
static WINDOW_LOCK: Mutex<()> = Mutex::new(());

#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
enum Mode {
    Count = 0,
    Assert = 1,
}

/// The allocation-counting allocator: forwards to `System` always; while
/// a window is open it records (count mode) or fails on (assert mode)
/// every allocation of an audited thread.
pub struct AuditAlloc;

// SAFETY: the impl only forwards to `System` (which fulfils the
// `GlobalAlloc` contract) and performs atomic/lock updates that never
// allocate (the registry is pre-reserved before the window opens; the
// counters are atomics) and never panic while holding [`AUDITED`] (the
// assert-mode panic fires after the registry guard is dropped and the
// window is disarmed). The tid is read with `std::thread::current()`
// **before** the lock is taken — outside the critical section — so
// even if the call allocated or panicked (a `LocalKey` access during
// TLS destruction) it could never re-enter the allocator against a
// lock this thread already holds; inside the section the scan only
// compares `ThreadId`s and allocates nothing.
unsafe impl GlobalAlloc for AuditAlloc {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let window = WINDOW.load(Ordering::Relaxed);
        if window != 0 {
            // The tid is read *before* the lock: `thread::current()` is
            // not contractually allocation-free and can panic during
            // TLS destruction; calling it while holding the
            // non-reentrant `AUDITED` mutex would risk re-entering the
            // allocator against a lock this thread already holds — a
            // deadlock that hangs every other thread in the process.
            let me = std::thread::current().id();
            let hit = {
                let registry = AUDITED.lock().unwrap_or_else(|e| e.into_inner());
                registry.iter().any(|tid| tid == &me)
            };
            if hit {
                VIOLATIONS.fetch_add(1, Ordering::Relaxed);
                FIRST_SIZE
                    .compare_exchange(
                        0,
                        layout.size() as u64,
                        Ordering::Relaxed,
                        Ordering::Relaxed,
                    )
                    .ok();
                if MODE.load(Ordering::Relaxed) == Mode::Assert as u8
                    // Already unwinding? Recording only — a panic
                    // during unwind would abort the process. Checked
                    // *before* the disarm CAS below: on this path the
                    // window must stay armed (the unwinding thread's
                    // allocations, and every later allocation in the
                    // window, are still counted — disarming here would
                    // silently under-report the rest of the window).
                    && !std::thread::panicking()
                    // Disarm the whole window *before* panicking: the
                    // panic's own machinery (payload formatting, hook
                    // output) allocates — with the window closed those
                    // allocations take the fast path instead of
                    // re-entering the panic. One failure per window is
                    // enough; a racer that loses the CAS only records.
                    && WINDOW
                        .compare_exchange(window, 0, Ordering::SeqCst, Ordering::SeqCst)
                        .is_ok()
                {
                    panic!(
                        "P2-12 rt-audit: allocation of {} bytes on an audited thread \
                         inside the guarded region",
                        layout.size()
                    );
                }
            }
        }
        // SAFETY: delegating to the platform allocator.
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        // No ownership tracking: the no-alloc audit counts allocations
        // (the RT rule forbids the allocation itself), not live blocks
        // (P2-09's `CountingAlloc` question).
        // SAFETY: delegating to the platform allocator.
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[global_allocator]
static AUDIT: AuditAlloc = AuditAlloc;

/// A window's outcome: `violations` counts every allocation the audited
/// threads made while it was open (0 = the guarded region is
/// allocation-free); `first_size` is the size of the first violating
/// allocation (diagnostics).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Report {
    pub violations: u64,
    pub first_size: u64,
}

impl Report {
    /// The current window's report (read it before the next window
    /// opens — the counters reset at every open).
    #[must_use]
    pub fn current() -> Report {
        Report {
            violations: VIOLATIONS.load(Ordering::Relaxed),
            first_size: FIRST_SIZE.load(Ordering::Relaxed),
        }
    }
}

/// The `assert_no_alloc` guard: open a window on the calling thread
/// (implicitly audited) plus the given threads, run the guarded region,
/// then read [`Report::current`]. RAII — a panicking test closes the
/// window via `Drop` (it never stays open process-wide).
///
/// ```text
/// let report = {
///     let _window = RtWindow::count(&[worker_tid]);
///     // … the guarded region: must not allocate on an audited thread …
///     Report::current()
/// };
/// assert_eq!(report.violations, 0);
/// ```
pub struct RtWindow {
    _serial: MutexGuard<'static, ()>,
}

impl RtWindow {
    /// Open a **count** window: violations are recorded, the region runs
    /// on. The mode for RT-thread runs (a panic inside the *worker*
    /// thread would fail the test through a wake timeout instead of a
    /// report).
    pub fn count(audited: &[ThreadId]) -> Self {
        Self::open(Mode::Count, audited)
    }

    /// Open an **assert** window: the harness *fails* (panics) on the
    /// first allocation an audited thread makes inside it. P2-12.1's
    /// done-when — the self-test demonstrates it failing on a deliberate
    /// allocation.
    pub fn assert_no_alloc(audited: &[ThreadId]) -> Self {
        Self::open(Mode::Assert, audited)
    }

    fn open(mode: Mode, audited: &[ThreadId]) -> Self {
        let serial = WINDOW_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        // Reset the counters and build the registry BEFORE the window
        // opens — every bookkeeping allocation (the registry's reserve)
        // happens outside the window, uncounted.
        VIOLATIONS.store(0, Ordering::Relaxed);
        FIRST_SIZE.store(0, Ordering::Relaxed);
        MODE.store(mode as u8, Ordering::Relaxed);
        {
            let mut registry = AUDITED.lock().unwrap_or_else(|e| e.into_inner());
            registry.clear();
            registry.reserve(audited.len() + 1);
            // The opening thread is audited implicitly.
            registry.push(std::thread::current().id());
            for tid in audited {
                if !registry.contains(tid) {
                    registry.push(*tid);
                }
            }
        }
        // Arm the window last (registry-only gating — no token; see
        // [`WINDOW`]).
        WINDOW.store(1, Ordering::Relaxed);
        Self { _serial: serial }
    }
}

impl Drop for RtWindow {
    fn drop(&mut self) {
        // Disarm first, then release the registry — in that order, so a
        // concurrent allocation during the teardown can never see a live
        // window with a half-cleared registry. (Assert mode may have
        // disarmed already — the store is idempotent.)
        WINDOW.store(0, Ordering::Relaxed);
        AUDITED.lock().unwrap_or_else(|e| e.into_inner()).clear();
    }
}

// --------------------------------------------------------------------------
// The lock-detect wrappers (P2-12.1)
// --------------------------------------------------------------------------

/// What an [`AuditMutex`]/[`AuditRwLock`] recorded.
#[derive(Default)]
pub struct LockStats {
    acquisitions: AtomicU64,
    contentions: AtomicU64,
    max_hold_ns: AtomicU64,
    total_hold_ns: AtomicU64,
}

/// A [`LockStats`] snapshot (Copy — safe to read from any thread).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LockSnapshot {
    pub acquisitions: u64,
    pub contentions: u64,
    pub max_hold_ns: u64,
    pub total_hold_ns: u64,
}

impl LockStats {
    #[must_use]
    pub fn snapshot(&self) -> LockSnapshot {
        LockSnapshot {
            acquisitions: self.acquisitions.load(Ordering::Relaxed),
            contentions: self.contentions.load(Ordering::Relaxed),
            max_hold_ns: self.max_hold_ns.load(Ordering::Relaxed),
            total_hold_ns: self.total_hold_ns.load(Ordering::Relaxed),
        }
    }
}

fn record_hold(stats: &LockStats, started: Instant) {
    let held = u64::try_from(started.elapsed().as_nanos()).unwrap_or(u64::MAX);
    stats.total_hold_ns.fetch_add(held, Ordering::Relaxed);
    stats.max_hold_ns.fetch_max(held, Ordering::Relaxed);
}

/// A std `Mutex` with contention probing + hold accounting (the
/// lock-detect half of the harness). `lock()` probes with `try_lock`
/// first — `WouldBlock` means another holder, recorded as a contention
/// before the caller blocks — and the returned guard records the hold
/// time on drop. The probe's success path drops the guard immediately
/// and re-acquires (a benign harness overhead; the window between probe
/// and re-acquire is microscopic and test-only).
pub struct AuditMutex<T> {
    inner: Mutex<T>,
    stats: Arc<LockStats>,
}

impl<T> AuditMutex<T> {
    #[must_use]
    pub fn new(value: T) -> Self {
        Self {
            inner: Mutex::new(value),
            stats: Arc::new(LockStats::default()),
        }
    }

    #[must_use]
    pub fn stats(&self) -> Arc<LockStats> {
        Arc::clone(&self.stats)
    }

    pub fn lock(&self) -> AuditMutexGuard<'_, T> {
        // Contention probe: `WouldBlock` means another holder — record
        // it before blocking. (`Poisoned` from the probe is not a
        // contention — the poison is recovered by the acquire below.)
        if matches!(self.inner.try_lock(), Err(TryLockError::WouldBlock)) {
            self.stats.contentions.fetch_add(1, Ordering::Relaxed);
        }
        let guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        // The hold starts *after* the acquire returns — time blocked
        // waiting for the lock is the contention probe's business, not
        // the hold's (measuring it would report a 400 ms wait + 1 µs
        // hold as a 400 ms hold).
        let started = Instant::now();
        self.stats.acquisitions.fetch_add(1, Ordering::Relaxed);
        AuditMutexGuard {
            guard,
            stats: Arc::clone(&self.stats),
            started,
        }
    }
}

/// A std `RwLock` with the same contention probe + hold accounting as
/// [`AuditMutex`] (write side via [`lock`](AuditRwLock::lock), shared
/// side via [`read`](AuditRwLock::read)).
pub struct AuditRwLock<T> {
    inner: RwLock<T>,
    stats: Arc<LockStats>,
}

impl<T> AuditRwLock<T> {
    #[must_use]
    pub fn new(value: T) -> Self {
        Self {
            inner: RwLock::new(value),
            stats: Arc::new(LockStats::default()),
        }
    }

    #[must_use]
    pub fn stats(&self) -> Arc<LockStats> {
        Arc::clone(&self.stats)
    }

    /// The write side: probes with `try_write` (a `WouldBlock` — a
    /// reader or another writer holds it — records the contention).
    pub fn lock(&self) -> AuditRwWriteGuard<'_, T> {
        if matches!(self.inner.try_write(), Err(TryLockError::WouldBlock)) {
            self.stats.contentions.fetch_add(1, Ordering::Relaxed);
        }
        let guard = self.inner.write().unwrap_or_else(|e| e.into_inner());
        // The hold starts *after* the acquire returns (see
        // [`AuditMutex::lock`] — wait time is not hold time).
        let started = Instant::now();
        self.stats.acquisitions.fetch_add(1, Ordering::Relaxed);
        AuditRwWriteGuard {
            guard,
            stats: Arc::clone(&self.stats),
            started,
        }
    }

    /// The shared side: probes with `try_read` (a `WouldBlock` — a
    /// writer holds it — records the contention; concurrent readers do
    /// not contend).
    pub fn read(&self) -> AuditRwReadGuard<'_, T> {
        if matches!(self.inner.try_read(), Err(TryLockError::WouldBlock)) {
            self.stats.contentions.fetch_add(1, Ordering::Relaxed);
        }
        let guard = self.inner.read().unwrap_or_else(|e| e.into_inner());
        // The hold starts *after* the acquire returns (see
        // [`AuditMutex::lock`] — wait time is not hold time).
        let started = Instant::now();
        self.stats.acquisitions.fetch_add(1, Ordering::Relaxed);
        AuditRwReadGuard {
            guard,
            stats: Arc::clone(&self.stats),
            started,
        }
    }
}

/// The write guard: records the hold on drop.
pub struct AuditRwWriteGuard<'a, T> {
    guard: std::sync::RwLockWriteGuard<'a, T>,
    stats: Arc<LockStats>,
    started: Instant,
}

impl<T> std::ops::Deref for AuditRwWriteGuard<'_, T> {
    type Target = T;
    fn deref(&self) -> &T {
        &self.guard
    }
}

impl<T> std::ops::DerefMut for AuditRwWriteGuard<'_, T> {
    fn deref_mut(&mut self) -> &mut T {
        &mut self.guard
    }
}

impl<T> Drop for AuditRwWriteGuard<'_, T> {
    fn drop(&mut self) {
        record_hold(&self.stats, self.started);
    }
}

/// The read guard: records the hold on drop.
pub struct AuditRwReadGuard<'a, T> {
    guard: std::sync::RwLockReadGuard<'a, T>,
    stats: Arc<LockStats>,
    started: Instant,
}

impl<T> std::ops::Deref for AuditRwReadGuard<'_, T> {
    type Target = T;
    fn deref(&self) -> &T {
        &self.guard
    }
}

impl<T> Drop for AuditRwReadGuard<'_, T> {
    fn drop(&mut self) {
        record_hold(&self.stats, self.started);
    }
}

/// The guard: records the hold on drop.
pub struct AuditMutexGuard<'a, T> {
    guard: MutexGuard<'a, T>,
    stats: Arc<LockStats>,
    started: Instant,
}

impl<T> std::ops::Deref for AuditMutexGuard<'_, T> {
    type Target = T;
    fn deref(&self) -> &T {
        &self.guard
    }
}

impl<T> std::ops::DerefMut for AuditMutexGuard<'_, T> {
    fn deref_mut(&mut self) -> &mut T {
        &mut self.guard
    }
}

impl<T> Drop for AuditMutexGuard<'_, T> {
    fn drop(&mut self) {
        record_hold(&self.stats, self.started);
    }
}

// --------------------------------------------------------------------------
// The video-tick run (P2-12.2-video)
// --------------------------------------------------------------------------

/// Per-param delivery counters (the callback runs on the *audited worker
/// thread* inside the window, so it must not allocate: no log, no
/// `Vec`, no `format`). Keyed by the input's param (7 = the driver-side
/// test, 8 = the producer-thread test) so two video tests running in
/// parallel in one process (the shared-process `cargo test --tests`)
/// cannot feed each other's counts.
static DELIVERIES: [AtomicU64; 16] = [const { AtomicU64::new(0) }; 16];

extern "C" fn rt_consumer(param: usize, _data: &mut VideoData) {
    DELIVERIES[param % DELIVERIES.len()].fetch_add(1, Ordering::Relaxed);
}

fn info(fps_num: u32, fps_den: u32, cache: usize) -> VideoOutputInfo {
    VideoOutputInfo {
        name: Some("rt-audit".to_owned()),
        format: VideoFormat::I420,
        fps_num,
        fps_den,
        width: 16,
        height: 8,
        cache_size: cache,
        colorspace: VideoColorspace::Cs709,
        range: VideoRangeType::Partial,
    }
}

/// No injected seams: `connect(None, …)` matches the output's own info
/// (R34 — no scaler, the factory never runs), and no log sink (the
/// steady-state path logs nothing anyway).
fn no_seams() -> VideoOutputOptions {
    VideoOutputOptions {
        scaler_factory: None,
        log_sink: None,
    }
}

/// The warm-up: one frame through the live worker before the window
/// opens — (a) the worker has started and registered its tid
/// ([`VideoOutput::worker_thread_id`] — the P2-12 seam: the worker sets
/// it as its first action, so one completed wake proves it is set);
/// (b) the ring/semaphore are in steady state, so the window measures
/// only the steady-state tick (the one-time setup allocations — `open`'s
/// ring frames, the handle itself — stay outside, per ADR 0006's
/// "preallocated at connect" rule).
fn warm_up(out: &VideoOutput) -> ThreadId {
    let w0 = out.wake_count();
    let locked = out.lock_frame(1, 1_000).expect("free slot");
    // SAFETY: the slot frame was initialised for I420 16x8 (R03) —
    // plane 0 covers linesize[0] = 16 bytes.
    unsafe {
        *locked.data[0] = 0x11;
    }
    out.unlock_frame();
    assert!(
        out.wait_for_wakes(w0 + 1, WAIT),
        "worker did not finish the warm-up wake within {WAIT:?}"
    );
    out.worker_thread_id()
        .expect("the worker registers its tid before its first wake")
}

/// **P2-12.2-video, driver side.** The steady-state video tick under the
/// window, audited on the two RT-side threads: the **worker** (wake
/// semaphore, `cur_frame`'s three phases — the cache-slot handling, the
/// input-list scan, the callback — all production code) and the
/// **producer** side (`lock_frame` / pixel write / `unlock_frame` — the
/// driver thread). 30 frames: zero allocations on the audited threads,
/// every frame delivered, and the wake round-trip inside a generous
/// budget (the contention proxy — a lock fight or a stalled wake blows
/// it; the worker's per-wake work is microseconds).
#[test]
fn video_tick_steady_state_does_not_alloc() {
    let out = open(&info(30, 1, 3), &no_seams()).expect("open");
    assert!(out.connect(None, rt_consumer, 7));
    let worker = warm_up(&out);

    let before = DELIVERIES[7].load(Ordering::Relaxed);
    let mut slowest = Duration::ZERO;
    let report = {
        let _window = RtWindow::count(&[worker]);
        for frame in 0..30u64 {
            let w0 = out.wake_count();
            let started = Instant::now();
            let locked = out
                .lock_frame(1, 2_000 + frame * 33_333_333)
                .expect("free slot");
            // SAFETY: the slot frame was initialised for I420 16x8 —
            // plane 0 covers 16 bytes.
            unsafe {
                *locked.data[0] = 0x21 + frame as u8;
            }
            out.unlock_frame();
            assert!(
                out.wait_for_wakes(w0 + 1, WAIT),
                "wake {frame} stalled within {WAIT:?}"
            );
            slowest = slowest.max(started.elapsed());
        }
        Report::current()
    };
    assert_eq!(
        report.violations, 0,
        "the video tick allocated on an audited thread (first: {} bytes)",
        report.first_size
    );
    assert_eq!(
        DELIVERIES[7].load(Ordering::Relaxed) - before,
        30,
        "every frame reached the callback"
    );
    assert!(
        slowest < Duration::from_millis(500),
        "wake round-trip {slowest:?} — contention?"
    );
    out.stop();
}

/// **P2-12.2-video, producer-thread side.** The same steady-state tick
/// with `lock_frame`/`unlock_frame` driven from a **separate producer
/// thread** (the graphics-thread shape — C's producer is not the
/// consumer's thread): the window audits the producer's tid (received
/// over a channel *before* the window opens — the mpsc packet's own
/// allocation happens while the producer is not yet audited) plus the
/// worker's. The producer keeps ≤ 2 frames in flight (the ring has 4),
/// so no lock can fail (a failed lock would fold — R23).
#[test]
fn video_tick_producer_thread_does_not_alloc() {
    let out = Arc::new(open(&info(30, 1, 4), &no_seams()).expect("open"));
    assert!(out.connect(None, rt_consumer, 8));
    let worker = warm_up(&out);
    let base = out.wake_count();

    let (tx, rx) = std::sync::mpsc::channel();
    let start = Arc::new(AtomicBool::new(false));
    let out2 = Arc::clone(&out);
    let start2 = Arc::clone(&start);
    let producer = std::thread::spawn(move || {
        // Register the tid before the window can open (the test thread
        // receives it, then opens the window).
        tx.send(std::thread::current().id()).expect("tid channel");
        // Bounded start-wait (fail fast, never park): the test sets the
        // flag right after opening the window.
        let deadline = Instant::now() + WAIT;
        while !start2.load(Ordering::SeqCst) {
            assert!(
                Instant::now() < deadline,
                "the window never opened over the producer"
            );
            std::thread::yield_now();
        }
        for frame in 0..30u64 {
            // Keep ≤ 2 frames in flight: wait until the worker consumed
            // frame `frame - 2` (wake_count ≥ base + frame - 1).
            if frame >= 2 {
                assert!(
                    out2.wait_for_wakes(base + frame - 1, WAIT),
                    "worker starved the producer"
                );
            }
            let locked = out2
                .lock_frame(1, 3_000 + frame * 10)
                .expect("ring has room");
            // SAFETY: the slot frame was initialised for I420 16x8 —
            // plane 0 covers 16 bytes.
            unsafe {
                *locked.data[0] = 0x31;
            }
            out2.unlock_frame();
        }
    });
    let producer_tid = rx.recv().expect("producer tid");

    let before = DELIVERIES[8].load(Ordering::Relaxed);
    let report = {
        let _window = RtWindow::count(&[worker, producer_tid]);
        start.store(true, Ordering::SeqCst);
        assert!(
            out.wait_for_wakes(base + 30, WAIT),
            "the 30 producer frames did not all deliver within {WAIT:?}"
        );
        Report::current()
    };
    producer.join().expect("producer thread");
    assert_eq!(
        report.violations, 0,
        "the producer-side video tick allocated on an audited thread \
         (first: {} bytes)",
        report.first_size
    );
    assert_eq!(
        DELIVERIES[8].load(Ordering::Relaxed) - before,
        30,
        "every frame reached the callback"
    );
    out.stop();
}

// --------------------------------------------------------------------------
// The audio-tick run (P2-12.2-audio)
// --------------------------------------------------------------------------

/// The audio run's callback counters (the callbacks run on the *audited
/// worker thread* inside the window, so they must not allocate: no log,
/// no `Vec`, no `format`). Unkeyed atomics — the one audio test in this
/// file cannot be fed by a parallel test: `WINDOW_LOCK` serialises the
/// windows crate-wide, and the counters are only read across one
/// window.
static AUDIO_IN_TICKS: AtomicU64 = AtomicU64::new(0);
static AUDIO_OUT_DELIVERIES: AtomicU64 = AtomicU64::new(0);

// As above (the `AudioInputCallback` slice note — `&[AudioOutputData]`
// is a modelled C-ABI slice, not an FFI boundary).
#[allow(improper_ctypes_definitions)]
extern "C" fn rt_audio_input(
    _param: usize,
    _start_ts: u64,
    _end_ts: u64,
    _new_ts: &mut u64,
    _active: u32,
    _mixes: &[AudioOutputData],
) -> bool {
    AUDIO_IN_TICKS.fetch_add(1, Ordering::Relaxed);
    true
}

extern "C" fn rt_audio_output(_param: usize, _mix_idx: usize, _data: &mut AudioData) {
    AUDIO_OUT_DELIVERIES.fetch_add(1, Ordering::Relaxed);
}

/// **P2-12.2-audio.** The steady-state audio tick under the window,
/// audited on the audio **worker** thread (`Inner::run` — the ported
/// `audio_thread`: the loop timing, the per-tick zeroing + mixes table,
/// the input callback, the clamp and the delivery — all production
/// code), driven in lock-step by the [`FakeClock`] seam: 3 warm-up
/// ticks (the worker has started and registered its tid —
/// `AudioOutput::worker_thread_id`, the P2-12 seam — and the
/// mixes/input list are in steady state), then 30 ticks under a count
/// window: zero allocations on the worker, every tick delivered. The
/// one-time setup allocations (`open`'s `MixBuffers`, `connect`'s
/// input-list entry) stay outside the window (ADR 0006's
/// "preallocated at connect" rule). The window's own bookkeeping
/// allocations (`RtWindow::open`'s registry reserve) happen before the
/// window arms — and the driver side (`release_tick`: mutex + condvar,
/// no allocation) is audited implicitly.
#[test]
fn audio_tick_steady_state_does_not_alloc() {
    let clock = Arc::new(FakeClock::new(1_000_000_000));
    let out = audio_open(
        AudioOutputInfo {
            name: Some("rt-audit".to_owned()),
            samples_per_sec: 48_000,
            format: AudioFormat::FloatPlanar,
            speakers: SpeakerLayout::Stereo,
            input_callback: rt_audio_input,
            input_param: 0,
        },
        &AudioOutputOptions {
            clock: Some(Arc::clone(&clock) as Arc<dyn Clock>),
            ..Default::default()
        },
    )
    .expect("open");
    // C `aopen`: wait for the worker's first clock read (it has entered
    // the first `sleep_until`); the tid is registered before the loop.
    clock.wait_started();
    // No conversion override — the input's conversion defaults to the
    // output's (R75), so no resampler is created (R76) and the delivery
    // path is the plain mix-buffer one.
    assert!(out.connect(0, None, rt_audio_output, 0));

    // Warm-up: 3 ticks — steady state before the window opens.
    for _ in 0..3 {
        clock.release_tick();
    }
    let worker = out
        .worker_thread_id()
        .expect("the worker registers its tid before its first tick");

    let in0 = AUDIO_IN_TICKS.load(Ordering::Relaxed);
    let out0 = AUDIO_OUT_DELIVERIES.load(Ordering::Relaxed);
    let report = {
        let _window = RtWindow::count(&[worker]);
        for _ in 0..30 {
            clock.release_tick();
        }
        Report::current()
    };
    assert_eq!(
        report.violations, 0,
        "the audio tick allocated on an audited thread (first: {} bytes)",
        report.first_size
    );
    assert_eq!(
        AUDIO_IN_TICKS.load(Ordering::Relaxed) - in0,
        30,
        "every tick reached the input callback"
    );
    assert_eq!(
        AUDIO_OUT_DELIVERIES.load(Ordering::Relaxed) - out0,
        30,
        "every tick delivered to the output callback"
    );

    // C `aclose`: the stop flag alone does not wake a blocked
    // `sleep_until` (Q-6) — release the pending tick, then join.
    out.request_stop();
    clock.release_pending();
    out.close();
}

// --------------------------------------------------------------------------
// The harness self-tests (P2-12.1's done-when)
// --------------------------------------------------------------------------

/// **P2-12.1's done-when (count mode).** A deliberate allocation inside
/// the guarded region is caught: the window reports exactly one
/// violation (with its size), while an allocation-free region on the
/// same harness reports zero — the harness fails on the deliberate
/// alloc, and does not false-positive on nothing.
#[test]
fn harness_count_mode_catches_a_deliberate_alloc() {
    let caught = {
        let _window = RtWindow::count(&[]);
        // The deliberate allocation: a heap block through `GlobalAlloc`
        // inside the window (a `Vec`/`vec![]` would trip clippy's
        // `useless_vec` — its array suggestion would remove the very
        // allocation the test is about).
        let b = Box::new(42u64);
        assert_eq!(*b, 42);
        Report::current()
    };
    assert_eq!(
        caught.violations, 1,
        "the deliberate alloc must be caught exactly once"
    );
    assert!(
        caught.first_size > 0,
        "the caught allocation's size is reported"
    );

    let clean = {
        let _window = RtWindow::count(&[]);
        // Allocation-free: stack-only arithmetic through black_box.
        std::hint::black_box(std::hint::black_box(21u64) * 2);
        Report::current()
    };
    assert_eq!(clean.violations, 0, "an allocation-free region stays clean");
}

/// **P2-12.1's done-when (assert mode).** The harness *itself* fails:
/// the deliberate allocation inside an `assert_no_alloc` window panics
/// the allocator — `catch_unwind` observes the harness's own panic (its
/// payload names the audit). The window disarms before panicking, so
/// the panic machinery's allocations take the fast path.
#[test]
fn harness_assert_mode_fails_on_a_deliberate_alloc() {
    let caught = std::panic::catch_unwind(|| {
        let _window = RtWindow::assert_no_alloc(&[]);
        // The deliberate allocation — a heap block through
        // `GlobalAlloc`; trips the harness at creation.
        let b = Box::new(1u64);
        *b
    });
    let panic = caught.expect_err("a deliberate alloc inside the window must fail the harness");
    let msg = panic
        .downcast_ref::<&str>()
        .copied()
        .or_else(|| panic.downcast_ref::<String>().map(String::as_str))
        .unwrap_or_default();
    assert!(
        msg.contains("P2-12 rt-audit"),
        "the panic must name the audit: {msg:?}"
    );
}

/// **The lock-detect half of the harness.** `AuditMutex` records an
/// uncontended hold (acquisition + hold time, zero contentions) and a
/// *second* locker that arrives while the first holds it records a
/// contention (the probe fires before it blocks — the holder releases
/// only after the contention is observed, so the ordering is
/// deterministic, not sleep-guessed). `AuditRwLock` records the writer
/// side the same way (a writer arriving while a reader holds it).
#[test]
fn harness_lock_detect_records_holding_and_contention() {
    // Uncontended hold.
    let m = AuditMutex::new(0u64);
    {
        let mut g = m.lock();
        *g += 1;
    }
    let stats = m.stats();
    let s = stats.snapshot();
    assert_eq!(s.acquisitions, 1);
    assert_eq!(s.contentions, 0);
    assert!(s.max_hold_ns > 0, "the hold is timed");
    assert!(s.total_hold_ns >= s.max_hold_ns);

    // Contended hold: the peer probes while the holder holds.
    let shared = Arc::new(AuditMutex::new(()));
    let holder = shared.lock();
    let peer = Arc::clone(&shared);
    let stats2 = shared.stats();
    let t = std::thread::spawn(move || {
        let _g = peer.lock(); // blocks until the holder releases
    });
    let deadline = Instant::now() + WAIT;
    while stats2.snapshot().contentions == 0 {
        assert!(Instant::now() < deadline, "the peer never probed the lock");
        std::thread::yield_now();
    }
    drop(holder);
    t.join().expect("peer thread");
    let s2 = stats2.snapshot();
    assert_eq!(
        s2.contentions, 1,
        "the blocked locker recorded one contention"
    );
    assert_eq!(s2.acquisitions, 2);

    // RwLock: the writer contends with the reader.
    let rw = Arc::new(AuditRwLock::new(7u64));
    let reader = rw.read();
    assert_eq!(*reader, 7);
    let rw2 = Arc::clone(&rw);
    let stats3 = rw.stats();
    let w = std::thread::spawn(move || {
        let mut g = rw2.lock();
        *g += 1;
    });
    let deadline = Instant::now() + WAIT;
    while stats3.snapshot().contentions == 0 {
        assert!(
            Instant::now() < deadline,
            "the writer never probed the lock"
        );
        std::thread::yield_now();
    }
    drop(reader);
    w.join().expect("writer thread");
    let s3 = stats3.snapshot();
    assert_eq!(s3.contentions, 1);
    assert_eq!(s3.acquisitions, 2);
    assert_eq!(*rw.read(), 8, "the writer's update landed");
}
