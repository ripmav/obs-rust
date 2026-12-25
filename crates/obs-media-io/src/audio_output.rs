//! The audio output core (P2-08): the `audio_thread` loop, the mixes, the
//! per-input buffering and the live input modification, ported from the
//! pinned OBS 33.0.1 checkout `libobs/media-io/audio-io.c` (455 lines) +
//! `audio-io.h` (228 lines). Spec S-044 §5.8–5.11 (R70–R90), §7 (the
//! concurrency contract) and §8 (Q-2…Q-9, D-4/D-5).
//!
//! Ported surface — the whole of `audio-io.c`:
//!
//! - [`open`] / [`audio_output_close`] (R70–R72, R90): the validation, the
//!   derived geometry (R71), the worker thread and the stop/join discipline.
//! - [`AudioOutput::connect`] / [`AudioOutput::disconnect`] (R74–R77): the
//!   6 mixes (`MAX_AUDIO_MIXES`), the `(mix, callback, param)` identity, the
//!   conversion defaulting (R75) and the per-input resampler (R76).
//! - The tick (R80–R86): the loop timing from the **absolute sample
//!   counter**, the mix zeroing + the mixes table, the input callback, the
//!   clamp (R82/Q-3) and the delivery from the last input to the first with
//!   the index re-read after each callback (R83/Q-2).
//! - The getters (R72/R73, D-4) and [`AudioOutput::active`].
//!
//! ## Seams (spec S-044 §9 "testability by construction")
//!
//! - **Clock** (P2-10.1 dependency): the loop never calls a clock or a sleep
//!   directly — [`Clock::now_ns`] / [`Clock::sleep_until`] are the seam
//!   (R80). [`SystemClock`] is the real implementation; [`FakeClock`] is the
//!   lock-step fake the conformance harness drives (the C runner's
//!   `os_gettime_ns`/`os_sleepto_ns_fast` fakes, `test/conformance/gen/
//!   avio_stubs.c`). The trait is deliberately minimal (two methods) so
//!   P2-10.1 can promote it to the shared `&dyn Clock` seam unchanged.
//! - **Resampler** (P2-06.1): the per-input resampler (R76) is the
//!   [`Resampler`] trait object; the creation factory is injected at
//!   [`open`] ([`AudioOutputOptions::resampler_factory`]). The swresample-
//!   backed implementation landed with P2-06.2 behind the `swresample`
//!   feature (off by default): available on the dev host (FFmpeg 7.1.5),
//!   not yet in CI's default build; the default factory is still an
//!   always-fail stub, which drives the R76 failure path (ERROR
//!   `audio_input_init: Failed to create resampler`, `connect` returns
//!   `false`). The conformance harness uses a
//!   stand-in (the avio fake: output = input × 0.5, scripted frame count and
//!   `ts_offset` — `test/conformance/gen/avio_stubs.c`).
//! - **Logging**: the one `blog(LOG_ERROR, …)` in `audio-io.c` is reported
//!   through [`AudioOutputOptions::log_error`] (interim seam — the shared
//!   logging lands with the P2-10 group; until then no sink means no line).
//!
//! ## Reproduced quirks (spec §8 — SHOULD match)
//!
//! - **R80 truncation:** `frames_to_ns(r, n) = (n / r) * 1e9 + ((n % r) *
//!   1e9) / r` (integer, wrapping — [`crate::audio::util_mul_div64`]); the
//!   due time is derived from the absolute sample count (no accumulated
//!   rounding): 44100 Hz tick 1 = 23219954 ns. A late tick returns at once
//!   and later ticks run back to back (no skipping).
//! - **Q-2 (reentrancy):** delivery runs from the last input to the first
//!   and re-reads the list after each callback; removing an input with a
//!   *lower* index than the running one shifts the list and the running
//!   input is called again (vector `audio_reentrancy`: [1,2,3], 3
//!   disconnects 1 → order 3,3,2). Self-removal is safe.
//! - **Q-3 (clamp region):** the clamp/copy size is `1024 * block_size`
//!   **bytes** read as floats — FLOAT_PLANAR clamps the whole 1024-sample
//!   plane, 16BIT_PLANAR 512 samples, U8BIT_PLANAR 256, FLOAT stereo
//!   (interleaved, one plane) 2048 floats spilling into the next plane row
//!   (the mix buffer is one contiguous `MAX_AUDIO_CHANNELS * 1024` float
//!   array, as in C). Samples outside the region reach consumers unclamped
//!   and un-copied.
//! - **Q-5:** `new_ts` starts at 0 — a callback that does not set it makes
//!   consumers see timestamp 0.
//! - **Q-6 (close):** the stop flag is polled only at the top of the loop,
//!   so a close lets the thread finish its sleep and run **one more tick**.
//! - **Q-9 (borrowed name):** C keeps the caller's `name` pointer; the port
//!   owns it ([`AudioOutputInfo::name`]) — strictly safer, no observable
//!   change (`get_info` returns the same text).
//! - **Q-8/D-5:** a non-layout `speakers` value (C: 7) is **not
//!   representable** in the Rust [`SpeakerLayout`] enum (`TryFrom<i32>`
//!   rejects it) and [`open`] rejects any layout with
//!   `get_audio_channels == 0` — the D-5 requirement (`INVALIDPARAM`). The
//!   C reference accepts it and runs with `planes = 0` (uninitialised
//!   pointers — unspecified); that state cannot exist here.
//! - **D-4:** the `audio_output_get_*` free functions take
//!   `Option<&AudioOutput>` and return 0/`false`/`None` for `None` (the C
//!   reference crashes on NULL; vector `audio_defects` records the crash —
//!   the port must not, per D-4).
//!
//! ## Deviations (typed, documented)
//!
//! - The delivery loop re-reads the list after each callback and **skips**
//!   an index that has shifted out of the list (C reads a stale array slot
//!   there — undefined behaviour when a callback removes enough inputs that
//!   the cursor passes the end; not exercised by any vector).
//! - The lock discipline (spec §7): C holds one recursive `input_mutex`
//!   across a whole mix delivery; this port releases it **around each
//!   callback** (the spec's own §9 note: copy the input out, release, re-
//!   borrow and re-check the length — "this also reproduces Q-1/Q-2
//!   naturally"). Output callbacks may therefore `connect`/`disconnect`
//!   without a recursive lock, and a concurrent input change from another
//!   thread becomes visible to the next index re-read. The mask computation
//!   and the clamp's active-mix check take the lock as in C (the clamp's
//!   list read is lock-free in C — a race; the port takes the lock, no
//!   observable difference). The resampler factory and the log sink run
//!   **under** the `inputs` lock, and the port's mutex is non-reentrant
//!   (C's is recursive) — they must not re-enter the `AudioOutput` API
//!   (see the [`ResamplerFactory`] / [`LogErrorSink`] requirements), and a
//!   self-`close` from a callback would join the caller's own thread
//!   (panic on glibc's `EDEADLK`; see [`AudioOutput::close`]).
//! - The profiler hooks (`profile_start`/`profile_end`/"audio_thread(name)")
//!   and the Windows MMCSS registration are not ported (no profiler/FFI in
//!   this crate yet); the thread is named via `Builder::name` (C:
//!   `os_set_thread_name("audio-io: audio thread")`).
//! - **P2-08.5 (RT audit) — delivered with P2-12.2-audio**: the tick runs
//!   under the P2-12 harness (`tests/rt_audit.rs`,
//!   `audio_tick_steady_state_does_not_alloc`) via the
//!   [`AudioOutput::worker_thread_id`] seam — zero allocations on the
//!   worker thread in steady state. The discipline the audit verifies:
//!   all mix buffers are allocated at `open`, resamplers at `connect`, and
//!   the tick path allocates nothing (the mixes table, the delivery array
//!   and the resampler input-plane array are all fixed-size stack values;
//!   the [`FakeClock`] due-time log is a bounded ring for the same
//!   reason — it is written on the worker thread).
//!
//! The conformance vectors are the ten `audio_*` scripts of the avio area
//! (`test/conformance/scripts/avio/`, lock-step fake clock): their
//! expected values are pinned inline by this module's unit tests (which
//! drive the production code through the `FakeClock` seam — including the
//! `audio_reentrancy` delivery order and the Q-3 clamp regions), and the
//! cross-thread lock discipline of P2-08.4 is model-checked by
//! `tests/audio_output_loom.rs`. A byte-exact script replay harness (the
//! mediaconv mini-runner pattern) is a P2-08 follow-up; the video half of
//! avio is P2-09.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::enums::{
    AUDIO_OUTPUT_FRAMES, AudioConvertInfo, AudioData, AudioFormat, AudioOutputData,
    MAX_AUDIO_CHANNELS, MAX_AUDIO_MIXES, MAX_AV_PLANES, ResampleInfo, SpeakerLayout,
};
use crate::resampler::{Resampler, ResamplerError};

/// C `AUDIO_OUTPUT_FRAMES` re-exported for the loop arithmetic (R80:
/// `samples += AUDIO_OUTPUT_FRAMES`).
pub const FRAMES: usize = AUDIO_OUTPUT_FRAMES;

/// The C `bool (*)(void *param, uint64_t start_ts, uint64_t end_ts,
/// uint64_t *new_ts, uint32_t active_mixers, struct audio_output_data
/// *mixes)` input callback (audio-io.h): called once per tick (R81/R85),
/// `mixes` has `MAX_AUDIO_MIXES` entries whose `data[p]` plane pointers are
/// set for `p < planes` and NULL beyond (R86). The plane pointers are
/// **writable** (C `float *data[]` — the callback writes the tick's samples
/// through them, as the avio runner's `afeed` does). Returning `false` ends
/// the tick (no clamp, no delivery, R81 step 3).
// The slice models C's fixed `struct audio_output_data mixes[6]` parameter
// with a length-checked Rust type; this crate has no FFI boundary (the
// C-ABI callback typedef is a model, spec S-044 §9), so the slice is not
// an FFI-safety problem here.
#[allow(improper_ctypes_definitions)]
pub type AudioInputCallback = extern "C" fn(
    param: usize,
    start_ts: u64,
    end_ts: u64,
    new_ts: &mut u64,
    active_mixes: u32,
    mixes: &[AudioOutputData],
) -> bool;

/// The C `void (*)(void *param, size_t mix_idx, struct audio_data *data)`
/// output callback (audio-io.h): called per input per tick under the
/// delivery rules of R83/Q-2. `data` carries raw plane pointers into the
/// mix buffers (or the resampler's output storage — valid until the next
/// `resample`, as in C); entries at or beyond the plane count are NULL
/// (R86). The plane pointers are **writable** in the C contract
/// (`uint8_t *data[]`); see the [`AudioData`] note for the resampler-
/// storage provenance caveat.
pub type AudioOutputCallback = extern "C" fn(param: usize, mix_idx: usize, data: &mut AudioData);

/// The resampler creation factory injected at [`open`] (the C hard-calls
/// `audio_resampler_create(dst, src)`; spec S-044 §9: "the resampler … [is
/// a] trait injected at construction"). Called with **`(dst, src)`** —
/// destination first (R76: `dst` = the input's conversion, `src` = the
/// output's info). The landed P2-06.2 factory (`audio_resampler_create`,
/// behind the `swresample` feature) returns a `Box<dyn Resampler>`; the
/// `Arc<Mutex<…>>` object-safety + sharing wrapper the input list stores
/// (C returns a bare object) is applied by the consumer at wiring time
/// (see the test `FactoryStub` below). The default factory is still the
/// always-fail stub, driving the R76 failure path.
///
/// # Lock discipline — non-reentrancy requirement
///
/// The factory runs **under the input lock** ([`AudioOutput::connect`]; C
/// holds the recursive `input_mutex` across `audio_resampler_create`,
/// `pthread_mutex_init_recursive`). C's mutex is recursive, so C tolerates
/// the factory re-entering the output API from the calling thread; the
/// port's `std::sync::Mutex` is **not** reentrant — a factory that calls
/// back into the `AudioOutput` API (`connect`/`disconnect`/`close`/
/// `active`/…, directly or transitively) from the thread that is calling
/// `connect` **deadlocks** (std's lock blocks forever on a mutex the same
/// thread already holds; C's `EDEADLK`-free recursion has no equivalent
/// here). The factory must be a pure constructor. (`connect` was not
/// restructured to release the lock around the factory call: that would
/// diverge from C's lock discipline, add a duplicate-identity TOCTOU that
/// needs a re-check after re-acquire, and invalidate the P2-08.4 loom
/// model, which mirrors the committed acquire/release points 1:1.)
pub type ResamplerFactory = Arc<
    dyn Fn(&ResampleInfo, &ResampleInfo) -> Result<Arc<Mutex<dyn Resampler + Send>>, ResamplerError>
        + Send
        + Sync,
>;

/// The `blog(LOG_ERROR, …)` seam (interim — see the module docs): the one
/// error log of `audio-io.c` (R76: `audio_input_init: Failed to create
/// resampler`). `None` = no sink (the message is dropped).
///
/// # Lock discipline — non-reentrancy requirement
///
/// The sink runs **under the input lock** (the R76 failure path of
/// [`AudioOutput::connect`]) — same requirement as [`ResamplerFactory`]:
/// the sink must not call back into the `AudioOutput` API (the port's
/// mutex is non-reentrant; C's recursive `input_mutex` tolerates the
/// re-entry, this one deadlocks).
pub type LogErrorSink = Arc<dyn Fn(&str) + Send + Sync>;

// ------------------------------------------------------------------- clock

/// The clock seam of the audio loop (R80; spec S-044 §9: "Do not call a
/// clock or sleep directly: give the audio loop a `Clock { now_ns(),
/// sleep_until(ns) }`"). Deliberately minimal so P2-10.1 can promote it to
/// the shared `&dyn Clock` seam unchanged.
///
/// `sleep_until(ns)` blocks until the absolute time `ns` (same time base as
/// [`Clock::now_ns`]); a due time in the past returns at once (R80: a late
/// tick does not skip — the next tick's `sleep_until` also returns at once
/// and the ticks run back to back).
pub trait Clock: Send + Sync {
    /// C `os_gettime_ns()` (monotonic, read **once** at thread start, R80).
    fn now_ns(&self) -> u64;
    /// C `os_sleepto_ns_fast(ns)`.
    fn sleep_until(&self, ns: u64);
}

/// The real clock: `Instant`-based monotonic nanoseconds (C
/// `os_gettime_ns` is `CLOCK_MONOTONIC`) and a `thread::sleep` of the
/// remaining duration (a past due time returns at once, R80).
pub struct SystemClock {
    base: Instant,
}

impl SystemClock {
    /// A new system clock (the time base is created here; the C base is the
    /// process boot — the offset is unobservable: only differences matter).
    #[must_use]
    pub fn new() -> Self {
        Self {
            base: Instant::now(),
        }
    }
}

impl Default for SystemClock {
    fn default() -> Self {
        Self::new()
    }
}

impl Clock for SystemClock {
    fn now_ns(&self) -> u64 {
        u64::try_from(self.base.elapsed().as_nanos()).unwrap_or(u64::MAX)
    }

    fn sleep_until(&self, ns: u64) {
        let now = self.now_ns();
        if ns > now {
            std::thread::sleep(Duration::from_nanos(ns - now));
        }
    }
}

/// The lock-step fake clock for tests and the conformance harness — the
/// Rust form of the C runner's `os_gettime_ns`/`os_sleepto_ns_fast` fakes
/// (`test/conformance/gen/avio_stubs.c`): [`now_ns`](Clock::now_ns) returns
/// a settable value and records that the thread started;
/// [`sleep_until`](Clock::sleep_until) blocks the audio thread until the
/// driver [`release_tick`](FakeClock::release_tick)s one iteration.
///
/// Driver protocol (the C runner's semaphore dance, one output at a time):
///
/// 1. [`set_now`](FakeClock::set_now) before `open` (C `aclock`);
/// 1. after `open`, [`wait_started`](FakeClock::wait_started) (C: wait for
///    the `avio_clock_read` token — the thread has read the clock and is
///    inside the first `sleep_until`);
/// 1. per tick, [`release_tick`](FakeClock::release_tick) (C `atick`: post
///    `avio_audio_go`, wait for the iteration to finish via
///    `profile_end`/`avio_audio_done`) — it returns the tick's due time
///    (C `tick sleepto=`);
/// 1. at close: `request_stop()` on the output, then
///    [`release_pending`](FakeClock::release_pending) once (C `aclose`:
///    `os_event_signal` + `sem_post(avio_audio_go)` — the stop event alone
///    does **not** wake a blocked `sleep_until`, exactly as in C), then
///    [`close`](AudioOutput::close) joins. Skipping the release hangs the
///    join — the same shape as the C harness (the posted `go` is what
///    releases the sleep; the thread then completes that sleep and runs one
///    more tick, Q-6).
pub struct FakeClock {
    now: AtomicU64,
    state: Mutex<FakeState>,
    cv: Condvar,
}

/// The [`FakeState::dues`] ring capacity — the log is bounded (a `Vec`
/// would reallocate on the **worker thread**, which the P2-12 rt-audit
/// audits); see the field docs for why the ring cannot clobber an
/// unread due.
const DUES_RING: usize = 4;

struct FakeState {
    /// `sleep_until` entries (0-based index = tick number - 1).
    calls: u64,
    /// Iterations released by the driver.
    released: u64,
    /// The due time of every `sleep_until` call, indexed by **tick
    /// number mod [`DUES_RING`]** (the driver reads it back for
    /// `tick sleepto=`). A **bounded ring**, not a growing `Vec`:
    /// `sleep_until` runs on the **worker thread**, which is the
    /// audited RT thread (P2-12 rt-audit) — a `Vec` growth would
    /// allocate on it mid-tick. The ring cannot clobber a due the
    /// driver has not read: the worker only advances to
    /// `sleep_until(k+1)` (the push that writes slot `(k+1) %
    /// DUES_RING`) after the driver released tick `k`; the driver reads
    /// `dues[k]` inside `release_tick` (slot `k % DUES_RING`) before its
    /// next release, and slot `k % DUES_RING` is only overwritten by
    /// push `k + DUES_RING` (≥ k + 2 for [`DUES_RING`] ≥ 2 — pushes are
    /// sequential, so push `k + DUES_RING` cannot have happened while
    /// the driver is still inside release `k`). One driver per clock
    /// (the C runner's single-thread protocol, and the unit/rt-audit
    /// tests).
    dues: [u64; DUES_RING],
    /// [`Clock::now_ns`] has been called (the thread started).
    started: bool,
}

impl FakeClock {
    /// A new fake clock reading `now` (the C `aclock` value).
    #[must_use]
    pub fn new(now: u64) -> Self {
        Self {
            now: AtomicU64::new(now),
            state: Mutex::new(FakeState {
                calls: 0,
                released: 0,
                dues: [0; DUES_RING],
                started: false,
            }),
            cv: Condvar::new(),
        }
    }

    /// C `aclock`: the value the thread reads as its start time (set before
    /// `open`).
    pub fn set_now(&self, ns: u64) {
        self.now.store(ns, Ordering::SeqCst);
    }

    /// Wait until the audio thread has read the clock and entered the first
    /// `sleep_until` (C `aopen` waits for the `avio_clock_read` token).
    pub fn wait_started(&self) {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        while !st.started || st.calls == 0 {
            st = self.cv.wait(st).expect("FakeClock condvar poisoned");
        }
    }

    /// Driver: release the next pending tick and wait until the audio thread
    /// has finished that iteration (re-entered `sleep_until`). Returns the
    /// released tick's due time (C `atick` / `tick sleepto=`).
    pub fn release_tick(&self) -> u64 {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        while st.calls == 0 {
            // The thread has not entered its first sleep yet — wait for it
            // (keeps the fake total; the C protocol always has a pending
            // tick after a successful `aopen`).
            st = self.cv.wait(st).expect("FakeClock condvar poisoned");
        }
        let idx = st.released;
        st.released += 1;
        self.cv.notify_all();
        // Wait for the iteration to finish: the thread runs the tick and
        // re-enters `sleep_until` (calls == released + 1).
        while st.calls < st.released + 1 {
            st = self.cv.wait(st).expect("FakeClock condvar poisoned");
        }
        st.dues[usize::try_from(idx % DUES_RING as u64).expect("ring index fits usize")]
    }

    /// Driver: release the pending tick **without waiting** — the close path
    /// (C `aclose`'s `sem_post(&avio_audio_go)`): the thread completes that
    /// sleep, runs one more tick (Q-6) and exits at the top of the loop;
    /// [`AudioOutput::close`] then joins.
    pub fn release_pending(&self) {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        st.released += 1;
        self.cv.notify_all();
    }
}

impl Clock for FakeClock {
    fn now_ns(&self) -> u64 {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        st.started = true;
        self.cv.notify_all();
        drop(st);
        self.now.load(Ordering::SeqCst)
    }

    fn sleep_until(&self, ns: u64) {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let idx = st.calls;
        st.calls += 1;
        // Bounded ring — no allocation on the worker thread (see
        // [`FakeState::dues`]).
        st.dues[usize::try_from(idx % DUES_RING as u64).expect("ring index fits usize")] = ns;
        self.cv.notify_all();
        while st.released <= idx {
            st = self.cv.wait(st).expect("FakeClock condvar poisoned");
        }
    }
}

// ------------------------------------------------------------------- info

/// C `struct audio_output_info` (audio-io.h). Q-9: C borrows `name` (the
/// caller's pointer must outlive the object); the port owns it — no
/// observable difference, the borrow hazard is gone.
#[derive(Debug, Clone)]
pub struct AudioOutputInfo {
    /// C `name` (`NULL` → [`AudioOutputOpenError::InvalidParam`], R70; the
    /// runner's `-`).
    pub name: Option<String>,
    /// C `samples_per_sec` (0 → `InvalidParam`, R70).
    pub samples_per_sec: u32,
    /// C `format` (`AUDIO_FORMAT_UNKNOWN` → `InvalidParam`, R70).
    pub format: AudioFormat,
    /// C `speakers` (`SPEAKERS_UNKNOWN` → `InvalidParam`, R70; any layout
    /// with `get_audio_channels == 0` too — D-5).
    pub speakers: SpeakerLayout,
    /// C `input_callback` (the per-tick input callback, R81).
    pub input_callback: AudioInputCallback,
    /// C `input_param`.
    pub input_param: usize,
}

/// [`open`] options — the injected seams (spec S-044 §9).
#[derive(Default)]
pub struct AudioOutputOptions {
    /// The loop clock; `None` → [`SystemClock`] (C hard-calls
    /// `os_gettime_ns`/`os_sleepto_ns_fast`).
    pub clock: Option<Arc<dyn Clock>>,
    /// The resampler creation factory; `None` → a factory that always fails
    /// with [`ResamplerError::Create`] (the real swresample factory —
    /// `audio_resampler_create` — landed with P2-06.2 behind the
    /// `swresample` feature, off by default; wiring it into the default is
    /// a deliberate follow-up — until then an input whose conversion
    /// differs from the output cannot connect, R76's failure path).
    pub resampler_factory: Option<ResamplerFactory>,
    /// The `blog(LOG_ERROR, …)` sink (R76); `None` → the message is dropped.
    pub log_error: Option<LogErrorSink>,
}

/// The `audio_output_open` result codes (audio-io.h): the C `int` return
/// (R70: 0 / -1; -2 = thread-start failure) as a typed error.
#[derive(Debug)]
pub enum AudioOutputOpenError {
    /// C `AUDIO_OUTPUT_INVALIDPARAM` (-1): R70 validation or D-5
    /// (`get_audio_channels(speakers) == 0`).
    InvalidParam,
    /// C `AUDIO_OUTPUT_FAIL` (-2): the worker thread could not start.
    ThreadSpawn(std::io::Error),
}

impl AudioOutputOpenError {
    /// The C `int` return value (0 on success; this is the failure arm).
    #[must_use]
    pub fn to_int(&self) -> i32 {
        match self {
            Self::InvalidParam => crate::enums::AUDIO_OUTPUT_INVALIDPARAM,
            Self::ThreadSpawn(_) => crate::enums::AUDIO_OUTPUT_FAIL,
        }
    }
}

// ------------------------------------------------------------------ input

/// C `struct audio_input` (audio-io.c): the conversion, the per-input
/// resampler (R76) and the `(callback, param)` identity (R74).
struct AudioInput {
    conversion: AudioConvertInfo,
    resampler: Option<Arc<Mutex<dyn Resampler + Send>>>,
    callback: AudioOutputCallback,
    param: usize,
}

/// One input as read for [`AudioOutput::input_dump`] (the C runner's
/// `adump` prints exactly these fields).
#[derive(Debug, Clone, Copy)]
pub struct InputInfo {
    /// The output callback (pointer identity — compare against the caller's
    /// callbacks, as C compares `input->callback == aout_a`).
    pub callback: AudioOutputCallback,
    /// The callback param.
    pub param: usize,
    /// The defaulted conversion (R75).
    pub conversion: AudioConvertInfo,
    /// Whether the input has a resampler (R76).
    pub has_resampler: bool,
}

/// The per-iteration copy of an input taken under the input lock (the
/// snapshot released around the callback — spec §9's re-borrow pattern).
struct InputSnapshot {
    callback: AudioOutputCallback,
    param: usize,
    allow_clipping: bool,
    resampler: Option<Arc<Mutex<dyn Resampler + Send>>>,
}

// ------------------------------------------------------------------ mixes

/// C `struct audio_mix`'s buffers: the clamped and the unclamped mix, one
/// **contiguous** `MAX_AUDIO_CHANNELS * AUDIO_OUTPUT_FRAMES` float array
/// each (C `float buffer[8][1024]` — row-major, so plane `p` starts at
/// `p * 1024` and the Q-3 clamp region may spill into the following rows,
/// exactly as in C). Allocated at `open` (the P2-08.5 preallocation
/// discipline — verified by the P2-12 rt-audit audio-tick run).
struct MixBuffers {
    clamped: Box<[f32]>,
    unclamped: Box<[f32]>,
}

impl MixBuffers {
    fn new() -> Self {
        Self {
            clamped: vec![0.0f32; MAX_AUDIO_CHANNELS * FRAMES].into_boxed_slice(),
            unclamped: vec![0.0f32; MAX_AUDIO_CHANNELS * FRAMES].into_boxed_slice(),
        }
    }

    /// The mutable base of a buffer (C `mix->buffer` /
    /// `mix->buffer_unclamped` — the C plane pointers are writable
    /// `float *`, audio-io.h). **One `as_mut_ptr` derivation per buffer**:
    /// the plane rows are offsets of this base (`.add` does not retag), so
    /// every pointer derived from it stays writable. Under Stacked Borrows
    /// two separate `as_mut_ptr` calls on the same buffer would invalidate
    /// each other's tags (each `&mut` derivation pops the prior one), and
    /// a callback writing through an earlier plane pointer would be UB —
    /// the bug this derivation shape avoids.
    fn base_mut(&mut self, unclamped: bool) -> *mut f32 {
        let buf = if unclamped {
            &mut self.unclamped
        } else {
            &mut self.clamped
        };
        // The box holds `MAX_AUDIO_CHANNELS * FRAMES` elements (allocated
        // at `open`, never reallocated); `as_mut_ptr` is safe, the base is
        // only handed to callbacks/readers during the tick (as in C).
        buf.as_mut_ptr()
    }

    /// The plane-`p` row base (C `mix->buffer[p]`) — offset `p * FRAMES`
    /// from [`base_mut`](Self::base_mut), same writable provenance.
    fn plane(&mut self, unclamped: bool, p: usize) -> *mut f32 {
        debug_assert!(p < MAX_AUDIO_CHANNELS);
        // SAFETY: as [`base_mut`](Self::base_mut) — `p < MAX_AUDIO_CHANNELS`
        // (callers bound it by `planes`, which is <= channels <=
        // MAX_AUDIO_CHANNELS) and the arrays hold
        // `MAX_AUDIO_CHANNELS * FRAMES` elements, so the row start is in
        // bounds.
        unsafe { self.base_mut(unclamped).add(p * FRAMES) }
    }
}

// ----------------------------------------------------------------- output

struct Inner {
    info: AudioOutputInfo,
    channels: usize,
    planes: usize,
    block_size: usize,
    stop: AtomicBool,
    clock: Arc<dyn Clock>,
    log_error: Option<LogErrorSink>,
    resampler_factory: ResamplerFactory,
    /// C `input_mutex` — one lock guarding all 6 input lists (spec §7).
    /// Released around each output callback (the module docs' deviation
    /// note; Q-2 still reproduces — the list is re-read per iteration).
    inputs: Mutex<[Vec<AudioInput>; MAX_AUDIO_MIXES]>,
    /// The mix buffers. C touches them from the audio thread only (no lock —
    /// spec §7 describes only the input mutex); here they are behind a
    /// `Mutex` for Rust's borrow rules: the tick path locks for zeroing,
    /// clamping and plane-pointer extraction, and the callbacks write
    /// through the C-ABI plane pointers (as in C). Cross-thread inspection
    /// ([`AudioOutput::mix_buffer_ptr`]) takes the lock too.
    mixes: Mutex<[MixBuffers; MAX_AUDIO_MIXES]>,
    /// The worker thread's id — the P2-12 rt-audit seam: the worker
    /// registers it as its **first action** (before entering the loop),
    /// mirroring video_output's `Shared::worker_tid`;
    /// [`AudioOutput::worker_thread_id`] exposes it.
    worker_tid: Mutex<Option<std::thread::ThreadId>>,
}

/// C `struct audio_output` / `audio_t`: the opened audio output. The worker
/// thread runs [`Inner::run`] (the ported `audio_thread`, R80); dropping the
/// handle closes it (R90: signal stop, join, destroy the inputs).
pub struct AudioOutput {
    inner: Arc<Inner>,
    handle: Mutex<Option<JoinHandle<()>>>,
}

/// C `audio_output_open` (R70–R72): validate, derive the geometry (R71),
/// start the worker thread. On `Ok` the thread is running and waiting for
/// the first tick (the C runner's `aopen`).
///
/// # Errors
///
/// [`AudioOutputOpenError::InvalidParam`] for the R70/D-5 invalid cases
/// (`format == Unknown`, `name == None`, `samples_per_sec == 0`,
/// `get_audio_channels(speakers) == 0`); [`AudioOutputOpenError::
/// ThreadSpawn`] when the worker cannot start (C `AUDIO_OUTPUT_FAIL`).
pub fn open(
    info: AudioOutputInfo,
    options: &AudioOutputOptions,
) -> Result<AudioOutput, AudioOutputOpenError> {
    // C valid_audio_params: `info->format && info->name &&
    // info->samples_per_sec > 0 && info->speakers > 0`. The Rust
    // `speakers > 0` check becomes `get_audio_channels(speakers) == 0` —
    // the D-5 requirement (it also covers `Unknown`; every representable
    // non-Unknown layout has channels > 0).
    if info.format == AudioFormat::Unknown
        || info.name.is_none()
        || info.samples_per_sec == 0
        || crate::audio::get_audio_channels(info.speakers) == 0
    {
        return Err(AudioOutputOpenError::InvalidParam);
    }

    let planar = crate::audio::is_audio_planar(info.format);
    let channels = crate::audio::get_audio_channels(info.speakers) as usize;
    let inner = Arc::new(Inner {
        // R71: channels = get_audio_channels(speakers); planes = planar ?
        // channels : 1; block_size = (planar ? 1 : channels) *
        // bytes_per_channel(format).
        channels,
        planes: if planar { channels } else { 1 },
        block_size: (if planar { 1 } else { channels })
            * crate::audio::get_audio_bytes_per_channel(info.format),
        info,
        stop: AtomicBool::new(false),
        clock: options
            .clock
            .clone()
            .unwrap_or_else(|| Arc::new(SystemClock::new())),
        log_error: options.log_error.clone(),
        resampler_factory: options
            .resampler_factory
            .clone()
            .unwrap_or_else(|| Arc::new(|_dst, _src| Err(ResamplerError::Create))),
        inputs: Mutex::new(Default::default()),
        mixes: Mutex::new(std::array::from_fn(|_| MixBuffers::new())),
        worker_tid: Mutex::new(None),
    });

    // C pthread_create(audio_thread, out); the thread name via Builder
    // (os_set_thread_name; Linux truncates to 15 chars, as C's does).
    let thread_inner = Arc::clone(&inner);
    let thread_clock = Arc::clone(&inner.clock);
    let handle = std::thread::Builder::new()
        .name("audio-io: audio thread".to_owned())
        .spawn(move || {
            // The P2-12 seam: register the worker's tid as its first
            // action (mirrors video_output's spawn wrapper).
            *thread_inner
                .worker_tid
                .lock()
                .unwrap_or_else(|e| e.into_inner()) = Some(std::thread::current().id());
            thread_inner.run(&*thread_clock)
        })
        .map_err(AudioOutputOpenError::ThreadSpawn)?;

    Ok(AudioOutput {
        inner,
        handle: Mutex::new(Some(handle)),
    })
}

impl AudioOutput {
    /// C `audio_output_connect` (R74–R76): register `(callback, param)` on
    /// mix `mix_idx` with the given conversion.
    ///
    /// - `mix_idx >= MAX_AUDIO_MIXES` → `false` (R74; C also `!audio` →
    ///   `false`, see the [`audio_output_connect`] free function).
    /// - Duplicate `(callback, param)` on the same mix → `false`, no change
    ///   (R74). The same pair on another mix is a separate input.
    /// - `conversion == None` → the output's `{format, speakers, rate}` and
    ///   `allow_clipping = false`; otherwise a copy, then each
    ///   `UNKNOWN`/0 field is replaced by the output's value (R75).
    /// - A resampler is created iff `conv.format != out.format || conv.rate
    ///   != out.rate || conv.speakers != out.speakers`, with `(dst = conv,
    ///   src = out)`; failure → ERROR `audio_input_init: Failed to create
    ///   resampler` and `false` (nothing registered, R76).
    ///
    /// Thread-safe: takes the input lock (the tick path re-reads the list
    /// per delivery iteration, so a connect during a running loop is
    /// delivered from the next tick at the latest — no data dropped, R74).
    /// The resampler factory and the error sink run **under the input
    /// lock** — see the non-reentrancy requirements on
    /// [`ResamplerFactory`] / [`LogErrorSink`].
    pub fn connect(
        &self,
        mix_idx: usize,
        conversion: Option<&AudioConvertInfo>,
        callback: AudioOutputCallback,
        param: usize,
    ) -> bool {
        if mix_idx >= MAX_AUDIO_MIXES {
            return false;
        }

        let mut inputs = self.inner.inputs.lock().unwrap_or_else(|e| e.into_inner());
        let mix = &mut inputs[mix_idx];

        // R74: identity (callback, param); a duplicate changes nothing.
        // C compares the function pointers by address; `fn_addr_eq` is the
        // same address comparison (spec S-044 §9: "compared by address").
        if mix
            .iter()
            .any(|input| std::ptr::fn_addr_eq(input.callback, callback) && input.param == param)
        {
            return false;
        }

        // R75: the conversion, with the UNKNOWN/0 fields defaulted.
        let mut conv = conversion.copied().unwrap_or(AudioConvertInfo {
            samples_per_sec: self.inner.info.samples_per_sec,
            format: self.inner.info.format,
            speakers: self.inner.info.speakers,
            allow_clipping: false,
        });
        if conv.format == AudioFormat::Unknown {
            conv.format = self.inner.info.format;
        }
        if conv.speakers == SpeakerLayout::Unknown {
            conv.speakers = self.inner.info.speakers;
        }
        if conv.samples_per_sec == 0 {
            conv.samples_per_sec = self.inner.info.samples_per_sec;
        }
        // `allow_clipping` is kept as given (R75).

        // R76: the resampler iff any of (format, rate, speakers) differs,
        // created (dst = conv, src = the output's info).
        let differs = conv.format != self.inner.info.format
            || conv.samples_per_sec != self.inner.info.samples_per_sec
            || conv.speakers != self.inner.info.speakers;
        let resampler = if differs {
            let dst = ResampleInfo {
                samples_per_sec: conv.samples_per_sec,
                format: conv.format,
                speakers: conv.speakers,
            };
            let src = ResampleInfo {
                samples_per_sec: self.inner.info.samples_per_sec,
                format: self.inner.info.format,
                speakers: self.inner.info.speakers,
            };
            match (self.inner.resampler_factory)(&dst, &src) {
                Ok(rs) => Some(rs),
                Err(_) => {
                    // C: blog(LOG_ERROR, "audio_input_init: Failed to
                    // create resampler"); connect returns false, nothing
                    // registered.
                    if let Some(sink) = &self.inner.log_error {
                        sink("audio_input_init: Failed to create resampler");
                    }
                    return false;
                }
            }
        } else {
            None
        };

        mix.push(AudioInput {
            conversion: conv,
            resampler,
            callback,
            param,
        });
        true
    }

    /// C `audio_output_disconnect` (R77): remove the `(callback, param)`
    /// input from mix `mix_idx`. `mix_idx >= MAX_AUDIO_MIXES` or an unknown
    /// pair: no-op. Otherwise the resampler is destroyed (dropped) and the
    /// input removed, preserving the order of the rest.
    pub fn disconnect(&self, mix_idx: usize, callback: AudioOutputCallback, param: usize) {
        if mix_idx >= MAX_AUDIO_MIXES {
            return;
        }
        let mut inputs = self.inner.inputs.lock().unwrap_or_else(|e| e.into_inner());
        let mix = &mut inputs[mix_idx];
        if let Some(idx) = mix.iter().position(|input| {
            std::ptr::fn_addr_eq(input.callback, callback) && input.param == param
        }) {
            mix.remove(idx); // the resampler drops here (C audio_input_free)
        }
    }

    /// C `audio_output_active` (R73): true iff at least one mix has at
    /// least one input.
    #[must_use]
    pub fn active(&self) -> bool {
        let inputs = self.inner.inputs.lock().unwrap_or_else(|e| e.into_inner());
        inputs.iter().any(|mix| !mix.is_empty())
    }

    /// C `audio_output_get_info` (R72): the stored info.
    #[must_use]
    pub fn info(&self) -> &AudioOutputInfo {
        &self.inner.info
    }

    /// C `audio_output_get_block_size` (R71).
    #[must_use]
    pub fn get_block_size(&self) -> usize {
        self.inner.block_size
    }

    /// C `audio_output_get_planes` (R71).
    #[must_use]
    pub fn get_planes(&self) -> usize {
        self.inner.planes
    }

    /// C `audio_output_get_channels` (R71).
    #[must_use]
    pub fn get_channels(&self) -> usize {
        self.inner.channels
    }

    /// C `audio_output_get_sample_rate` (R72).
    #[must_use]
    pub fn get_sample_rate(&self) -> u32 {
        self.inner.info.samples_per_sec
    }

    /// The inputs of mix `mix_idx` in registration order (the C runner's
    /// `adump` inspection; takes the input lock).
    #[must_use]
    pub fn input_dump(&self, mix_idx: usize) -> Vec<InputInfo> {
        if mix_idx >= MAX_AUDIO_MIXES {
            return Vec::new();
        }
        let inputs = self.inner.inputs.lock().unwrap_or_else(|e| e.into_inner());
        inputs[mix_idx]
            .iter()
            .map(|input| InputInfo {
                callback: input.callback,
                param: input.param,
                conversion: input.conversion,
                has_resampler: input.resampler.is_some(),
            })
            .collect()
    }

    /// The plane-0 base pointer of a mix buffer (clamped or unclamped) —
    /// the C runner's `buf=clamped|unclamped|resampled` detection compares
    /// `d->data[0]` against `A->mixes[m].buffer[0]` /
    /// `buffer_unclamped[0]` (avio_runner.c `aout_common`). Conformance/
    /// inspection only.
    #[must_use]
    pub fn mix_buffer_ptr(&self, mix_idx: usize, unclamped: bool) -> *const f32 {
        if mix_idx >= MAX_AUDIO_MIXES {
            return std::ptr::null();
        }
        let mut mixes = self.inner.mixes.lock().unwrap_or_else(|e| e.into_inner());
        mixes[mix_idx].plane(unclamped, 0)
    }

    /// Test seam (P2-12 rt-audit): the **worker thread's id** — mirrors
    /// [`VideoOutput::worker_thread_id`](crate::video_output::VideoOutput::worker_thread_id).
    ///
    /// The worker registers it as its first action, before entering the
    /// loop — so a driver that has observed the worker start (e.g., one
    /// [`FakeClock::wait_started`] / released tick with the fake clock)
    /// always sees `Some`; `None` only while the worker has not started
    /// yet. The P2-12 harness (`tests/rt_audit.rs`) gates its allocation
    /// window on this id: the worker thread is the audited RT thread.
    #[must_use]
    pub fn worker_thread_id(&self) -> Option<std::thread::ThreadId> {
        // ThreadId is Copy — copy it out of the guard.
        *self
            .inner
            .worker_tid
            .lock()
            .unwrap_or_else(|e| e.into_inner())
    }

    /// Request the stop (C `os_event_signal(stop_event)`): the loop notices
    /// at the top of the next iteration — a thread inside `sleep_until`
    /// completes that sleep and **one more tick** (Q-6). With a blocking
    /// fake clock, release the pending tick after this (the C `aclose` posts
    /// `avio_audio_go` for the same effect) before [`close`](Self::close)
    /// joins.
    pub fn request_stop(&self) {
        self.inner.stop.store(true, Ordering::SeqCst);
    }

    /// C `audio_output_close` (R90): signal stop, join the thread (Q-6: one
    /// more tick may run), destroy every remaining input's resampler.
    /// Idempotent; also runs on drop. With a blocking fake clock, release
    /// the pending tick first (see [`request_stop`](Self::request_stop) and
    /// [`FakeClock::release_pending`]).
    ///
    /// # Self-close from a callback is a program error
    ///
    /// Calling `close` (or dropping the output) from inside any callback
    /// makes the audio thread join its **own** `JoinHandle`: std's join
    /// asserts `pthread_join == 0`, and glibc returns `EDEADLK` when a
    /// thread specifies the calling thread to `pthread_join`
    /// (pthread_join(3): "or thread specifies the calling thread") — the
    /// join panics (`failed to join thread: <EDEADLK>`) instead of
    /// completing. Documented std behaviour, not a platform surprise:
    /// `JoinHandle::join` "may panic on some platforms if a thread
    /// attempts to join itself", and on unix the sys impl's `assert!` is
    /// that panic — the `let _ = handle.join()` below does **not** catch
    /// it. The panic unwinds out of this `close` (the input lists are not
    /// cleared by this call) and std's spawn wrapper catches it at the
    /// thread root: the audio thread dies as panicked (no process abort
    /// on the default unwind profile). The handle was already `take`n
    /// and the failed join consumes it (the unix impl `ManuallyDrop`s the
    /// thread in `into_id`), so the dead thread is never joined nor
    /// detached — its pthread resources leak until process exit.
    /// Memory-safe: the thread holds its own `Arc<Inner>` (the spawn
    /// closure's clone), and a later `close`/drop finds the handle
    /// already taken. The C
    /// reference has the same edge: `pthread_join(self)` returns `EDEADLK`
    /// there, which the reference ignores, and then frees the object under
    /// the still-running thread (UB). Neither is supported: a callback may
    /// `connect`/`disconnect` (the input lock is not held during callbacks
    /// — the module docs' deviation note) but must **not** close or drop
    /// the output.
    pub fn close(&self) {
        self.request_stop();
        if let Some(handle) = self.handle.lock().unwrap_or_else(|e| e.into_inner()).take() {
            let _ = handle.join(); // a panicking tick must not poison close
        }
        // R90: destroy the remaining inputs (the resamplers drop here — the
        // C runner prints `resampler destroy` per input before `= closed`).
        let mut inputs = self.inner.inputs.lock().unwrap_or_else(|e| e.into_inner());
        for mix in inputs.iter_mut() {
            mix.clear();
        }
    }
}

impl Inner {
    /// The ported `audio_thread` loop (R80): `start` is read **once**; every
    /// iteration adds `AUDIO_OUTPUT_FRAMES` to the absolute sample counter
    /// and sleeps until `start + frames_to_ns(rate, samples)` (integer
    /// arithmetic — the truncation pitfall: 44100 Hz tick 1 = 23219954 ns);
    /// a late tick returns at once and later ticks run back to back (no
    /// skipping). `prev_time` of tick 1 is `start`; of tick k > 1 the due
    /// time of tick k-1.
    fn run(&self, clock: &dyn Clock) {
        let rate =
            usize::try_from(self.info.samples_per_sec).expect("rate fits usize (validated > 0)");
        let mut samples: u64 = 0;
        let start = clock.now_ns();
        let mut prev = start;

        while !self.stop.load(Ordering::SeqCst) {
            samples += FRAMES as u64;
            // C: `audio_time = start_time + audio_frames_to_ns(rate,
            // samples)` — wrapping u64 arithmetic (util_mul_div64).
            let due = start.wrapping_add(
                crate::audio::audio_frames_to_ns(rate, samples)
                    .expect("rate validated > 0 at open"),
            );
            clock.sleep_until(due);
            self.tick(due, prev);
            prev = due;
        }
    }

    /// The ported `input_and_output` — one tick (R81): the active-mix mask,
    /// the zeroed clamped buffers + the mixes table, the input callback,
    /// the clamp (R82/Q-3) and the delivery (R83/Q-2). `end` is the due
    /// time, `start_ts` the previous due (R80).
    fn tick(&self, end: u64, start_ts: u64) {
        // R81 step 1: the mask — bit i per mix with >= 1 input, under the
        // input lock.
        let mask: u32 = {
            let inputs = self.inputs.lock().unwrap_or_else(|e| e.into_inner());
            let mut mask = 0u32;
            for (i, mix) in inputs.iter().enumerate() {
                if !mix.is_empty() {
                    mask |= 1 << i;
                }
            }
            mask
        };

        // R81 step 2: zero **all 6 mixes' clamped buffers** (C memsets the
        // whole `buffer[8][1024]`; the unclamped buffer is not zeroed) and
        // build the mixes table: every mix (active or not) gets
        // `data[p] = &buffer[p]` for `p < planes`, NULL beyond (R86).
        // The row pointers stay valid for the object's lifetime (the boxes
        // never move — spec §9: "keep them stable for the object's
        // lifetime"). They carry **writable** provenance (the C contract:
        // `float *data[]` — the callback writes the tick's samples through
        // them): one `as_mut_ptr` derivation per buffer, plane rows as
        // `.add` offsets (see [`MixBuffers::base_mut`]).
        let mut data = [AudioOutputData {
            data: [std::ptr::null_mut(); MAX_AUDIO_CHANNELS],
        }; MAX_AUDIO_MIXES];
        {
            let mut mixes = self.mixes.lock().unwrap_or_else(|e| e.into_inner());
            for mix in mixes.iter_mut() {
                for sample in mix.clamped.iter_mut() {
                    *sample = 0.0;
                }
            }
            for (m, mix) in mixes.iter_mut().enumerate() {
                let base = mix.base_mut(false);
                for (p, slot) in data[m]
                    .data
                    .iter_mut()
                    .enumerate()
                    .take(self.planes.min(MAX_AUDIO_CHANNELS))
                {
                    // SAFETY: `base` is the clamped buffer's base (in
                    // bounds, writable provenance); the row offset is
                    // within the contiguous array.
                    *slot = unsafe { base.add(p * FRAMES) };
                }
            }
        }

        // R81 step 3: the input callback. `new_ts` starts at 0 (Q-5); a
        // `false` return ends the tick (no clamp, no outputs).
        let mut new_ts: u64 = 0;
        let ok = (self.info.input_callback)(
            self.info.input_param,
            start_ts,
            end,
            &mut new_ts,
            mask,
            &data,
        );
        if !ok {
            return;
        }

        // R81 step 4: clamp (R82).
        self.clamp();

        // R81 step 5: deliver mixes 0..5 with timestamp `new_ts` and
        // AUDIO_OUTPUT_FRAMES frames (R84: order 0, 1, …, 5).
        for mix_idx in 0..MAX_AUDIO_MIXES {
            self.deliver(mix_idx, new_ts, FRAMES as u32);
        }
    }

    /// R82 / Q-3: for every mix with >= 1 input (inactive mixes untouched):
    /// `bytes = 1024 * block_size`, `float_size = bytes / 4`; per plane
    /// `p < planes`: copy `bytes` bytes of the plane to `unclamped` (the
    /// unclamped copy keeps NaN/inf), then clamp the first `float_size`
    /// samples of the plane region: `NaN -> 0`, `> 1 -> 1`, `< -1 -> -1`.
    /// The region starts at the contiguous plane base — for interleaved
    /// formats it spills into the following plane rows, exactly as in C
    /// (Q-3: FLOAT stereo clamps 2048 floats over one 1024-sample plane
    /// row).
    fn clamp(&self) {
        let bytes = FRAMES * self.block_size;
        let float_size = bytes / size_of::<f32>();
        // Block sizes are channel-counts times 1/2/4 bytes, so `bytes` is
        // always a multiple of 4 (min 1024); the region never overruns the
        // flat array: planes > 1 (planar) => float_size <= FRAMES; planes
        // == 1 (interleaved) => float_size <= MAX_AUDIO_CHANNELS * FRAMES.
        debug_assert_eq!(bytes % size_of::<f32>(), 0);

        // C reads `mix->inputs.num` here without the lock (a race); the port
        // takes it (no observable difference, spec §7 discipline). The
        // active-set is the same stack `u32` mask as `tick`'s step-1 loop —
        // no heap allocation on the tick path (P2-08.5: a `Vec<bool>` here
        // would allocate every tick).
        let active: u32 = {
            let inputs = self.inputs.lock().unwrap_or_else(|e| e.into_inner());
            let mut mask = 0u32;
            for (i, mix) in inputs.iter().enumerate() {
                if !mix.is_empty() {
                    mask |= 1 << i;
                }
            }
            mask
        };
        let mut mixes = self.mixes.lock().unwrap_or_else(|e| e.into_inner());
        for (m, mix) in mixes.iter_mut().enumerate() {
            if active & (1 << m) == 0 {
                continue;
            }
            for p in 0..self.planes {
                let region = p * FRAMES..p * FRAMES + float_size;
                // The unclamped copy first (C memcpy, before clamping).
                mix.unclamped[region.clone()].copy_from_slice(&mix.clamped[region.clone()]);
                for sample in &mut mix.clamped[region] {
                    // C: `val = (val == val) ? val : 0.0f` (NaN -> 0), then
                    // the > 1 / < -1 limit arms. `is_nan` + `clamp` are the
                    // exact equivalents: NaN is 0 by the time `clamp` runs,
                    // and ±inf hit the limit arms in C and map the same way
                    // here (+inf -> 1, -inf -> -1).
                    *sample = if sample.is_nan() {
                        0.0
                    } else {
                        sample.clamp(-1.0, 1.0)
                    };
                }
            }
        }
    }

    /// R83 / Q-2: deliver mix `mix_idx` — under the input lock, for the
    /// inputs from **the last to the first** (index `n-1` down to 0, the
    /// list re-read after each callback): point `data` at the clamped or
    /// unclamped buffer (per `allow_clipping`), run the resampler if the
    /// input has one (on failure skip this input's callback; on success the
    /// resampler's planes/frames replace `data`'s and
    /// `timestamp -= ts_offset`, wrapping), then call the callback.
    ///
    /// Removing an input with a **lower** index than the running one shifts
    /// the list and the running input is called again (Q-2, vector
    /// `audio_reentrancy`: [1,2,3], 3 disconnects 1 → order 3,3,2);
    /// self-removal is safe (every remaining input is called once). An
    /// index that has shifted out of the list is skipped (C reads a stale
    /// array slot there — undefined behaviour; see the module docs).
    fn deliver(&self, mix_idx: usize, timestamp: u64, frames: u32) {
        let count = self.inputs.lock().unwrap_or_else(|e| e.into_inner())[mix_idx].len();
        let mut i = count;
        while i > 0 {
            i -= 1;

            // Re-read the list (Q-2): snapshot the input at the cursor.
            let snapshot = {
                let inputs = self.inputs.lock().unwrap_or_else(|e| e.into_inner());
                inputs[mix_idx].get(i).map(|input| InputSnapshot {
                    callback: input.callback,
                    param: input.param,
                    allow_clipping: input.conversion.allow_clipping,
                    resampler: input.resampler.clone(),
                })
            };
            let Some(input) = snapshot else {
                continue;
            };

            // R83: data.data[p] = &(allow_clipping ? unclamped : clamped)[p]
            // for p < planes; frames; timestamp.
            // The row pointers are extracted under the mixes lock and stay
            // valid for the object's lifetime (the boxes never move). They
            // carry **writable** provenance (C `uint8_t *data[]`): one
            // `as_mut_ptr` derivation per buffer, plane rows as `.add`
            // offsets (see [`MixBuffers::base_mut`]).
            let planes: [*mut u8; MAX_AV_PLANES] = {
                let mut mixes = self.mixes.lock().unwrap_or_else(|e| e.into_inner());
                let mix = &mut mixes[mix_idx];
                let mut row = [std::ptr::null_mut::<u8>(); MAX_AV_PLANES];
                let base = mix.base_mut(input.allow_clipping);
                for (p, slot) in row
                    .iter_mut()
                    .enumerate()
                    .take(self.planes.min(MAX_AV_PLANES))
                {
                    // SAFETY: `base` is the selected buffer's base (in
                    // bounds, writable provenance); the row offset is
                    // within the contiguous array.
                    *slot = unsafe { base.add(p * FRAMES) }.cast::<u8>();
                }
                row
            };
            let mut data = AudioData {
                data: planes,
                frames,
                timestamp,
            };

            // R83: the resampler — on failure skip this input's callback;
            // on success the output planes (NULL beyond the dst plane count,
            // R86), frames and `timestamp - ts_offset` (wrapping) replace
            // `data`'s. The resampler's output storage is valid until the
            // next `resample` (C: `rs->output_buffer`, reused across calls)
            // — the callback runs before any further resample of this input
            // (single audio thread).
            if let Some(resampler) = &input.resampler {
                let mut resampler = resampler.lock().unwrap_or_else(|e| e.into_inner());
                // The input planes as byte slices: the mix buffer's float
                // region for these frames (the mix buffer is float storage;
                // C passes raw pointers into the same buffer and the
                // resampler addresses them per the src geometry — here the
                // output's info). Fixed-size stack array — no allocation on
                // the tick path (P2-08.5).
                const EMPTY: &[u8] = &[];
                let mut in_planes = [EMPTY; MAX_AV_PLANES];
                let plane_bytes = if crate::audio::is_audio_planar(self.info.format) {
                    frames as usize * size_of::<f32>()
                } else {
                    frames as usize * self.block_size
                };
                for p in 0..self.planes.min(MAX_AV_PLANES) {
                    let base = planes[p];
                    // SAFETY: the base is the plane row of the mix's float
                    // array (in bounds, aligned for u8), and `plane_bytes`
                    // covers exactly the frame region of that plane:
                    // planar => frames * 4 bytes within the 1024-float row;
                    // interleaved => frames * block_size bytes within the
                    // contiguous MAX_AUDIO_CHANNELS * FRAMES-float array
                    // (the maximum a consumer addresses for these frames).
                    // The shared slice is a read of the plane (the
                    // resampler consumes the input; the writable provenance
                    // of the underlying pointers is for the callback, which
                    // runs after the resampler lock is released).
                    //
                    // Provenance caveat (strict Stacked Borrows only): this
                    // read retags the plane's single `base_mut` derivation
                    // read-only, so a later write through the same pointer
                    // would be flagged under Miri's default SB. No write
                    // path exists today: on the resampled path the
                    // callback's `data.data[]` points at the resampler's
                    // output storage (below), and the test callbacks only
                    // read. Tree Borrows (and the C model) keep the write
                    // item usable, so a Miri run of this module should use
                    // `-Zmiri-tree-borrows` (obs-media-io is not in the CI
                    // Miri job's crate list).
                    in_planes[p] = unsafe { std::slice::from_raw_parts(base, plane_bytes) };
                }
                match resampler.resample(&in_planes[..self.planes.min(MAX_AV_PLANES)], frames) {
                    Ok(outcome) => {
                        for p in 0..MAX_AV_PLANES {
                            // The C contract is a writable `uint8_t *
                            // output[]` (resample_audio_output copies the
                            // resampler's output pointers into
                            // `data->data[]`); the trait hands the storage
                            // out as shared slices (P2-06.1), so the mirror
                            // is `cast_mut`. Nothing in this crate writes
                            // through resampled planes (the C runner's
                            // `aout_common` only reads); a consumer that
                            // does needs the P2-06.2 factory to provide
                            // writable storage.
                            data.data[p] = if outcome.planes[p].is_empty() {
                                std::ptr::null_mut()
                            } else {
                                outcome.planes[p].as_ptr().cast_mut()
                            };
                        }
                        data.frames = outcome.frames;
                        data.timestamp = timestamp.wrapping_sub(outcome.ts_offset);
                    }
                    Err(_) => continue, // R83: skip this input's callback
                }
                // The resampler lock is released before the callback (the
                // callback may disconnect this very input — Q-2).
            }

            (input.callback)(input.param, mix_idx, &mut data);
        }
    }
}

impl Drop for AudioOutput {
    fn drop(&mut self) {
        self.close();
    }
}

// ------------------------------------------------------- C-ABI free forms

// The C surface's NULL behaviour (R74 connect, R77 disconnect, R72/R73
// getters, D-4): the free functions take `Option<&AudioOutput>`. D-4: the C
// reference **crashes** on NULL for the getters (vector `audio_defects`
// records `signal=11`); the port returns 0/`false`/`None` — the required
// behaviour (D-4).

/// C `audio_output_connect(NULL, …)` → `false` (R74 — NULL-safe, unlike
/// the video side's D-1); otherwise [`AudioOutput::connect`].
#[must_use]
pub fn audio_output_connect(
    audio: Option<&AudioOutput>,
    mix_idx: usize,
    conversion: Option<&AudioConvertInfo>,
    callback: AudioOutputCallback,
    param: usize,
) -> bool {
    audio.is_some_and(|audio| audio.connect(mix_idx, conversion, callback, param))
}

/// C `audio_output_disconnect(NULL, …)` → no-op (R77); otherwise
/// [`AudioOutput::disconnect`].
pub fn audio_output_disconnect(
    audio: Option<&AudioOutput>,
    mix_idx: usize,
    callback: AudioOutputCallback,
    param: usize,
) {
    if let Some(audio) = audio {
        audio.disconnect(mix_idx, callback, param);
    }
}

/// C `audio_output_active(NULL)` → `false` (R72/R73); otherwise
/// [`AudioOutput::active`].
#[must_use]
pub fn audio_output_active(audio: Option<&AudioOutput>) -> bool {
    audio.is_some_and(AudioOutput::active)
}

/// C `audio_output_get_info(NULL)` → `NULL` (R72); otherwise
/// [`AudioOutput::info`].
#[must_use]
pub fn audio_output_get_info(audio: Option<&AudioOutput>) -> Option<&AudioOutputInfo> {
    audio.map(AudioOutput::info)
}

/// C `audio_output_get_block_size(NULL)` → **crash** in the reference
/// (D-4, vector `audio_defects`); the port returns 0. Otherwise
/// [`AudioOutput::get_block_size`].
#[must_use]
pub fn audio_output_get_block_size(audio: Option<&AudioOutput>) -> usize {
    audio.map_or(0, AudioOutput::get_block_size)
}

/// C `audio_output_get_planes(NULL)` → crash in the reference (D-4); the
/// port returns 0. Otherwise [`AudioOutput::get_planes`].
#[must_use]
pub fn audio_output_get_planes(audio: Option<&AudioOutput>) -> usize {
    audio.map_or(0, AudioOutput::get_planes)
}

/// C `audio_output_get_channels(NULL)` → crash in the reference (D-4); the
/// port returns 0. Otherwise [`AudioOutput::get_channels`].
#[must_use]
pub fn audio_output_get_channels(audio: Option<&AudioOutput>) -> usize {
    audio.map_or(0, AudioOutput::get_channels)
}

/// C `audio_output_get_sample_rate(NULL)` → crash in the reference (D-4);
/// the port returns 0. Otherwise [`AudioOutput::get_sample_rate`].
#[must_use]
pub fn audio_output_get_sample_rate(audio: Option<&AudioOutput>) -> u32 {
    audio.map_or(0, AudioOutput::get_sample_rate)
}

/// C `audio_output_close(NULL)` → no-op (R90); otherwise
/// [`AudioOutput::close`].
pub fn audio_output_close(audio: Option<&AudioOutput>) {
    if let Some(audio) = audio {
        audio.close();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::MutexGuard;
    use std::sync::atomic::{AtomicU32, AtomicUsize};

    use crate::test_alloc::count_allocs;

    // ------------------------------------------------------------ helpers

    /// The thread-driven tests run the real worker thread against a
    /// [`FakeClock`] and the callbacks record into a global scenario, so
    /// they must not overlap (nextest runs tests in parallel).
    static SCENARIO: Mutex<()> = Mutex::new(());

    fn scenario() -> MutexGuard<'static, ()> {
        // A poisoned lock only means a previous scenario test panicked —
        // the scenario state is rebuilt per test anyway.
        SCENARIO.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// One output-callback event: (param, mix_idx, frames, timestamp,
    /// plane-0 probes, plane-1 probes). The probe vectors are at the
    /// configured `probes` indices; the plane-1 vector is empty when
    /// plane 1 is NULL (planes == 1 and not resampled, R86).
    type OutEvent = (usize, usize, u32, u64, Vec<f32>, Vec<f32>);

    /// The per-test scenario the global callbacks read/write (installed by
    /// the test, valid across its ticks; the driver protocol orders every
    /// access — the callbacks run on the audio thread only while the driver
    /// waits inside `release_tick`). `None` = shutdown (the C runner's
    /// `avio_shutdown`: the input callback returns `false`, suppressing the
    /// close tick's work).
    #[derive(Default)]
    struct Scenario {
        /// Input-callback events: (start_ts, end_ts, mask, new_ts stored).
        in_events: Vec<(u64, u64, u32, u64)>,
        /// Input-callback invocation count.
        in_ticks: u64,
        /// `anewts` mode: 0 = leave (Q-5), 1 = end + delta, 2 = absolute.
        new_ts_mode: u8,
        new_ts_val: i64,
        /// `ainret`: the input callback's return value.
        in_ret: bool,
        /// Output-callback events (see [`OutEvent`]).
        out_events: Vec<OutEvent>,
        /// The C runner's `aprobe` indices (default `{0, 1, 2, 3}` in C;
        /// the tests set the vector's exact sets). Empty = the harness
        /// default `[0, 1, 511, 512]` (the pre-existing probe set).
        probes: Vec<usize>,
        /// Feeds the input callback writes into the mixes: (mix, plane,
        /// start, count, value, add). Test feeds use planes 0/1 (the C
        /// runner's `k < 2 * FRAMES` span overruns a high plane's row, as
        /// in the reference — Q-3 territory).
        feeds: Vec<(usize, usize, usize, usize, f32, bool)>,
        /// Output-callback hook applied after recording: (param, action).
        hook: Option<(usize, HookAction)>,
        /// The output handle the hooks disconnect against (set while the
        /// ticks run; the audio thread only dereferences it inside a
        /// callback, and the driver joins before the test ends).
        out: Option<OutPtr>,
    }

    #[derive(Clone, Copy)]
    enum HookAction {
        DisconnectSelf,
        DisconnectOther(usize),
    }

    /// A raw `AudioOutput` handle for [`Scenario::out`]. `Send`/`Sync` are
    /// sound only inside the scenario tests: the driver installs the pointer
    /// before releasing ticks, the audio thread dereferences it only inside
    /// a callback (while the driver waits in `release_tick`), and the driver
    /// joins the thread before the test ends (and before the output drops).
    #[derive(Clone, Copy)]
    struct OutPtr(*const AudioOutput);

    // SAFETY: see the OutPtr doc comment — the pointer's validity window is
    // confined to the test's tick phase by the driver protocol.
    unsafe impl Send for OutPtr {}

    // SAFETY: as above.
    unsafe impl Sync for OutPtr {}

    static SCEN: Mutex<Option<Scenario>> = Mutex::new(None);

    fn scen<T>(f: impl FnOnce(&mut Scenario) -> T) -> T {
        let mut guard = SCEN.lock().unwrap_or_else(|e| e.into_inner());
        f(guard.as_mut().expect("scenario installed"))
    }

    fn install_scenario(scen: Scenario) -> MutexGuard<'static, ()> {
        let lock = scenario();
        *SCEN.lock().unwrap_or_else(|e| e.into_inner()) = Some(scen);
        lock
    }

    fn clear_scenario() {
        *SCEN.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }

    // The slice models C's fixed `struct audio_output_data mixes[6]`
    // parameter (see the `AudioInputCallback` note); no FFI boundary here.
    #[allow(improper_ctypes_definitions)]
    extern "C" fn scenario_input(
        _param: usize,
        start_ts: u64,
        end_ts: u64,
        new_ts: &mut u64,
        active: u32,
        mixes: &[AudioOutputData],
    ) -> bool {
        let Ok(guard) = SCEN.lock() else {
            return false; // shutdown (the C runner's avio_shutdown)
        };
        let Some(s) = guard.as_ref() else {
            return false;
        };
        let (mode, val, ret) = (s.new_ts_mode, s.new_ts_val, s.in_ret);
        let stored = match mode {
            1 => end_ts.wrapping_add(val as u64),
            2 => val as u64,
            _ => *new_ts,
        };
        drop(guard);
        *new_ts = stored;
        scen(|s| {
            s.in_ticks += 1;
            s.in_events.push((start_ts, end_ts, active, stored));
        });
        // The feeds (the C runner's `afeed`: written into the mix buffers
        // through the plane pointers; the `k < 2 * FRAMES` span cap is the
        // runner's).
        let feeds = scen(|s| s.feeds.clone());
        for (mix, plane, start, count, value, add) in feeds {
            let Some(buf) = mixes.get(mix).and_then(|m| m.data.get(plane)).copied() else {
                continue;
            };
            if buf.is_null() {
                continue;
            }
            // SAFETY: the plane pointer is one of the tick's mixes-table
            // buffer rows (set for p < planes, NULL beyond — skipped above);
            // the C contract is a writable `float *` (audio-io.h — the
            // runner writes through it) and the mirror types it
            // `*mut f32` with writable provenance (one `as_mut_ptr`
            // derivation per buffer under the mixes lock — see
            // `MixBuffers::base_mut`), so no const-to-mut cast is needed.
            // The row base plus the 2 * FRAMES-float span stays inside the
            // contiguous MAX_AUDIO_CHANNELS * FRAMES-float array for the
            // test's planes (0/1), exactly as in the C runner; the buffer
            // belongs to the audio thread (the driver is quiescent).
            let buf = unsafe { std::slice::from_raw_parts_mut(buf, 2 * FRAMES) };
            let end = start.saturating_add(count).min(2 * FRAMES);
            for slot in buf[start..end].iter_mut() {
                *slot = if add { *slot + value } else { value };
            }
        }
        ret
    }

    /// Probe the configured indices of a delivery plane (the C runner's
    /// `aprobe` / `aout_common` probe loop: `f[probes[i]]` for every
    /// configured index). An empty vector for a NULL plane pointer (R86).
    fn probe_plane(probes: &[usize], ptr: *mut u8) -> Vec<f32> {
        if ptr.is_null() {
            return Vec::new();
        }
        let span = probes
            .iter()
            .copied()
            .max()
            .map_or(FRAMES, |m| m + 1)
            .max(FRAMES);
        // SAFETY: `ptr` is a delivery plane pointer — the C contract is a
        // writable plane into the mix buffers (the contiguous
        // MAX_AUDIO_CHANNELS * FRAMES-float array) or the resampler's
        // output storage. The runner reads `f[probes[i]]` the same way,
        // PAST the 1024-float row for the interleaved Q-3 spill vectors
        // (the test's probe sets stay within the contiguous array from the
        // row base, or within the resampler's FRAMES * 4-float storage;
        // `span` <= max probe + 1 <= 2 * FRAMES + 1). The shared slice is
        // a read; the plane belongs to the audio thread, which runs inside
        // the callback while the driver waits in `release_tick` (the
        // driver is quiescent).
        let plane = unsafe { std::slice::from_raw_parts(ptr.cast::<f32>(), span) };
        probes.iter().map(|&i| plane[i]).collect()
    }

    extern "C" fn scenario_output(param: usize, mix_idx: usize, data: &mut AudioData) {
        // Record (param, mix, frames, ts, plane-0/plane-1 probes at the
        // configured indices), then run the hook (the C runner's `ahook`:
        // after the print, inside the callback — Q-2).
        let (hook, out) = scen(|s| {
            let probes: &[usize] = if s.probes.is_empty() {
                &[0, 1, 511, 512]
            } else {
                &s.probes
            };
            // The runner prints p1 only for planar formats or resampled
            // deliveries (planes > 1); the NULL check below mirrors it
            // (plane 1 is NULL beyond the plane count, R86).
            let p0 = probe_plane(probes, data.data[0]);
            let p1 = probe_plane(probes, data.data[1]);
            s.out_events
                .push((param, mix_idx, data.frames, data.timestamp, p0, p1));
            (s.hook, s.out)
        });
        if let (Some((hook_param, action)), Some(out)) = (hook, out)
            && hook_param == param
        {
            // SAFETY: `out` is the test's live AudioOutput; the driver
            // installs it before releasing ticks, the audio thread only
            // dereferences it inside a callback (while the driver waits
            // in `release_tick`), and the driver joins before the test
            // drops the output.
            let out = unsafe { &*out.0 };
            match action {
                HookAction::DisconnectSelf => {
                    out.disconnect(0, scenario_output, param);
                }
                HookAction::DisconnectOther(param2) => {
                    out.disconnect(0, scenario_output, param2);
                }
            }
        }
    }

    /// The panic-safe driver handle: pairs the output with its gated clock
    /// so **drop — including panic unwind — always releases the thread**:
    /// stop → release the pending tick → join (`close`).
    ///
    /// Why this exists: with a gated clock the audio thread parks inside
    /// `sleep_until` until the driver releases a tick. A test that panics
    /// mid-way would otherwise leave it parked forever, and the `join` in
    /// `AudioOutput::drop` → `close` would hang the test process (and the
    /// whole `nextest` run) instead of failing it. The C runner has the same
    /// shape — `aclose` posts `avio_audio_go` alongside the stop signal for
    /// exactly this reason (`test/conformance/gen/avio_stubs.c`). The
    /// explicit [`close`](Gated::close) is the C `aclose`; drop runs it too.
    struct Gated {
        out: AudioOutput,
        clock: Arc<FakeClock>,
    }

    impl Gated {
        /// The close path with a gated clock: stop, release the pending
        /// tick (C `aclose`'s `sem_post(avio_audio_go)`), join (Q-6: one
        /// more tick runs). Idempotent.
        fn close(&self) {
            self.out.request_stop();
            self.clock.release_pending();
            self.out.close();
        }
    }

    impl Drop for Gated {
        fn drop(&mut self) {
            self.close();
        }
    }

    /// Open with a gated fake clock + the scenario callbacks; waits for the
    /// thread start (the C `aopen`).
    fn gated_open(
        clock: &Arc<FakeClock>,
        rate: u32,
        format: AudioFormat,
        speakers: SpeakerLayout,
    ) -> Gated {
        gated_open_with(
            clock,
            rate,
            format,
            speakers,
            &AudioOutputOptions::default(),
        )
    }

    /// [`gated_open`] with the injected seams (the resampler factory etc.).
    fn gated_open_with(
        clock: &Arc<FakeClock>,
        rate: u32,
        format: AudioFormat,
        speakers: SpeakerLayout,
        options: &AudioOutputOptions,
    ) -> Gated {
        let out = open(
            AudioOutputInfo {
                name: Some("main".to_owned()),
                samples_per_sec: rate,
                format,
                speakers,
                input_callback: scenario_input,
                input_param: 0,
            },
            &AudioOutputOptions {
                clock: Some(Arc::clone(clock) as Arc<dyn Clock>),
                resampler_factory: options.resampler_factory.clone(),
                log_error: options.log_error.clone(),
            },
        )
        .expect("valid open");
        // The guard is built BEFORE the start wait so even a failure here
        // unwinds through the release path (see the `Gated` docs).
        let gated = Gated {
            out,
            clock: Arc::clone(clock),
        };
        gated.clock.wait_started();
        gated
    }

    /// An always-succeeding resampler factory (the C runner's fake: the
    /// creation always succeeds; the stand-in is never ticked by the tests
    /// that use it — a resampled delivery test uses [`TickResampler`]).
    fn ok_factory() -> ResamplerFactory {
        Arc::new(|_dst, _src| {
            let rs: Arc<Mutex<dyn Resampler + Send>> = Arc::new(Mutex::new(StubResampler));
            Ok(rs)
        })
    }

    // As above (the `AudioInputCallback` slice note).
    #[allow(improper_ctypes_definitions)]
    extern "C" fn dummy_input(
        _param: usize,
        _start_ts: u64,
        _end_ts: u64,
        _new_ts: &mut u64,
        _active: u32,
        _mixes: &[AudioOutputData],
    ) -> bool {
        true
    }

    extern "C" fn dummy_output(_param: usize, _mix: usize, _data: &mut AudioData) {}

    /// C `audio_frames_to_ns` closed form, computed independently of the
    /// port's helper (the vector's formula).
    fn due_of(rate: u64, start: u64, tick: u64) -> u64 {
        let n = tick * 1024;
        start.wrapping_add((n / rate) * 1_000_000_000 + ((n % rate) * 1_000_000_000) / rate)
    }

    /// `assert_eq!` on f32 slices: NaN equals NaN (the clamp vectors feed
    /// NaN and the unclamped copy must keep it — `f32`'s `PartialEq` would
    /// report NaN != NaN and fail an otherwise-identical comparison).
    fn assert_f32_eq(left: &[f32], right: &[f32]) {
        assert_eq!(left.len(), right.len());
        for (i, (a, b)) in left.iter().zip(right).enumerate() {
            assert!(
                a == b || (a.is_nan() && b.is_nan()),
                "probe {i}: {a:?} != {b:?} (full: {left:?} vs {right:?})"
            );
        }
    }

    // ------------------------------------------------- R70/R71 open + geometry

    #[test]
    fn open_validation_r70() {
        // The scenario lock: this test allocates (`"main".to_owned()` per
        // info), and under `cargo test` those allocations must not land
        // inside another test's `count_allocs` window (nextest's
        // process-per-test isolation makes this moot; the guard holds
        // under both harnesses).
        let _lock = scenario();
        // Vector audio_open: format UNKNOWN, name NULL, rate 0, speakers
        // UNKNOWN all -> -1. (The C reference's speakers=7 acceptance is
        // Q-8/D-5: not representable in the Rust enum — `TryFrom<i32>`
        // rejects it — and open rejects any zero-channel layout anyway.)
        let clock = Arc::new(FakeClock::new(1_000_000_000));
        let opts = AudioOutputOptions {
            clock: Some(Arc::clone(&clock) as Arc<dyn Clock>),
            ..Default::default()
        };
        let base = || AudioOutputInfo {
            name: Some("main".to_owned()),
            samples_per_sec: 48_000,
            format: AudioFormat::FloatPlanar,
            speakers: SpeakerLayout::Stereo,
            input_callback: dummy_input,
            input_param: 0,
        };
        let infos = [
            AudioOutputInfo {
                format: AudioFormat::Unknown,
                ..base()
            },
            AudioOutputInfo {
                name: None,
                ..base()
            },
            AudioOutputInfo {
                samples_per_sec: 0,
                ..base()
            },
            AudioOutputInfo {
                speakers: SpeakerLayout::Unknown,
                ..base()
            },
        ];
        for info in infos {
            let err = match open(info, &opts) {
                Ok(_) => panic!("invalid open succeeded"),
                Err(err) => err,
            };
            assert_eq!(err.to_int(), crate::enums::AUDIO_OUTPUT_INVALIDPARAM);
        }
    }

    #[test]
    fn geometry_matches_r71() {
        let _lock = scenario();
        // Vector audio_open (the representable cases): (fmt, spk) ->
        // (block, planes, channels).
        let cases: [(AudioFormat, SpeakerLayout, (usize, usize, usize)); 5] = [
            (AudioFormat::FloatPlanar, SpeakerLayout::Stereo, (4, 2, 2)),
            (AudioFormat::Float, SpeakerLayout::Point51, (24, 1, 6)),
            (AudioFormat::Bit16Planar, SpeakerLayout::Point71, (2, 8, 8)),
            (AudioFormat::U8Bit, SpeakerLayout::Mono, (1, 1, 1)),
            (AudioFormat::Bit32, SpeakerLayout::Point21, (12, 1, 3)),
        ];
        for (format, speakers, (block, planes, channels)) in cases {
            let clock = Arc::new(FakeClock::new(1_000_000_000));
            let g = gated_open(&clock, 48_000, format, speakers);
            assert_eq!(
                (
                    g.out.get_block_size(),
                    g.out.get_planes(),
                    g.out.get_channels()
                ),
                (block, planes, channels),
                "R71 geometry for {format:?}/{speakers:?}"
            );
            assert_eq!(g.out.get_sample_rate(), 48_000);
            assert!(!g.out.active());
            g.close();
        }
    }

    // ------------------------------------------------------- R80 loop timing

    #[test]
    fn timing_r80_matches_vectors() {
        let _lock = scenario();
        // Vector audio_timing: (start, rate, ticks) — 48 kHz @ 1e9; 44100
        // (the truncation pitfall: tick 1 = 23219954); 8000 @ 123456789012;
        // rate 3 (huge per-tick deltas).
        let cases: [(u64, u64, u64); 4] = [
            (1_000_000_000, 48_000, 3),
            (0, 44_100, 4),
            (123_456_789_012, 8_000, 2),
            (0, 3, 3),
        ];
        for (start, rate, ticks) in cases {
            let clock = Arc::new(FakeClock::new(start));
            let g = gated_open(
                &clock,
                u32::try_from(rate).unwrap(),
                AudioFormat::FloatPlanar,
                SpeakerLayout::Mono,
            );
            for k in 1..=ticks {
                let due = g.clock.release_tick();
                assert_eq!(due, due_of(rate, start, k), "tick {k} at {rate} Hz");
            }
            g.close();
        }
        // The R80 truncation pitfall, pinned explicitly: 44100 Hz tick 1 =
        // 23219954 ns (not 23219954.6…; a "now + interval" implementation
        // would drift from here on).
        let clock = Arc::new(FakeClock::new(0));
        let g = gated_open(
            &clock,
            44_100,
            AudioFormat::FloatPlanar,
            SpeakerLayout::Stereo,
        );
        assert_eq!(g.clock.release_tick(), 23_219_954);
        assert_eq!(g.clock.release_tick(), 46_439_909);
        g.close();
    }

    #[test]
    fn simulated_60s_exact_sample_count() {
        let _lock = install_scenario(Scenario {
            in_ret: true,
            ..Default::default()
        });
        // P2-08.1 done-when: a simulated 60 s run at 48 kHz produces the
        // exact sample count — 2812 ticks (the largest tick-complete count
        // whose due time is <= 60 s), samples = 2812 * 1024 = 2879488, and
        // every due time equals the closed form from the absolute sample
        // counter (no drift: a "now + interval" implementation diverges).
        let clock = Arc::new(FakeClock::new(0));
        let g = gated_open(
            &clock,
            48_000,
            AudioFormat::FloatPlanar,
            SpeakerLayout::Stereo,
        );

        let horizon = 60_000_000_000u64;
        let mut ticks = 0u64;
        loop {
            let next = due_of(48_000, 0, ticks + 1);
            if next > horizon {
                break;
            }
            let due = g.clock.release_tick();
            assert_eq!(due, next, "tick {} due drift", ticks + 1);
            ticks += 1;
        }
        g.close();

        let in_ticks = scen(|s| s.in_ticks);
        // Q-6: the close completes the pending sleep and runs one more tick
        // (here even the input callback ran for it).
        assert_eq!(in_ticks, ticks + 1);
        assert_eq!(ticks, 2812);
        assert_eq!(ticks * 1024, 2_879_488); // exact sample count
        clear_scenario();
    }

    // ------------------------------------------------ R74–R77 connect/disconnect

    #[test]
    fn connect_identity_and_defaults_r74_r75() {
        let _lock = scenario();
        let clock = Arc::new(FakeClock::new(0));
        // The 44100 conversion below differs from the output -> the input
        // gets a resampler (R76); inject the always-succeeding stand-in
        // (the C runner's fake creation always succeeds).
        let g = gated_open_with(
            &clock,
            48_000,
            AudioFormat::FloatPlanar,
            SpeakerLayout::Stereo,
            &AudioOutputOptions {
                resampler_factory: Some(ok_factory()),
                ..Default::default()
            },
        );

        // R74: identity (mix, cb, param); duplicate -> false; another mix
        // with the same pair is a separate input.
        assert!(g.out.connect(0, None, dummy_output, 1));
        assert!(!g.out.connect(0, None, dummy_output, 1)); // duplicate
        assert!(g.out.connect(0, None, dummy_output, 2));
        assert!(g.out.connect(1, None, dummy_output, 1)); // same pair, other mix
        assert!(!g.out.connect(6, None, dummy_output, 1)); // mix >= 6
        assert!(g.out.active());

        // R75: partial conversions default the UNKNOWN/0 fields;
        // allow_clipping kept as given.
        assert!(g.out.connect(
            2,
            Some(&AudioConvertInfo {
                samples_per_sec: 44_100,
                format: AudioFormat::Unknown,
                speakers: SpeakerLayout::Unknown,
                allow_clipping: true,
            }),
            dummy_output,
            10
        ));
        let dump = g.out.input_dump(2);
        assert_eq!(dump.len(), 1);
        assert_eq!(dump[0].conversion.samples_per_sec, 44_100);
        assert_eq!(dump[0].conversion.format, AudioFormat::FloatPlanar);
        assert_eq!(dump[0].conversion.speakers, SpeakerLayout::Stereo);
        assert!(dump[0].conversion.allow_clipping);
        assert!(dump[0].has_resampler); // 44100 != 48000 -> R76

        // R77: unknown pair / wrong mix / out-of-range mix are no-ops; the
        // order of the rest is preserved.
        g.out.disconnect(0, dummy_output, 99);
        g.out.disconnect(0, dummy_output, 1);
        g.out.disconnect(5, dummy_output, 1);
        g.out.disconnect(6, dummy_output, 1);
        let dump = g.out.input_dump(0);
        assert_eq!(dump.iter().map(|i| i.param).collect::<Vec<_>>(), vec![2]);
        assert_eq!(g.out.input_dump(1).len(), 1);

        // R74/D-4 free forms: connect on None -> false (NULL-safe); the
        // getters return 0/None instead of crashing (the C reference
        // crashes — vector `audio_defects` records signal=11).
        assert!(!audio_output_connect(None, 0, None, dummy_output, 1));
        audio_output_disconnect(None, 0, dummy_output, 1);
        assert!(!audio_output_active(None));
        assert!(audio_output_get_info(None).is_none());
        assert_eq!(audio_output_get_block_size(None), 0);
        assert_eq!(audio_output_get_planes(None), 0);
        assert_eq!(audio_output_get_channels(None), 0);
        assert_eq!(audio_output_get_sample_rate(None), 0);
        audio_output_close(None);

        g.close();
    }

    /// A factory stub recording the creation arguments (dst, src).
    struct FactoryStub {
        created: Mutex<Vec<(ResampleInfo, ResampleInfo)>>,
        ok: AtomicBool,
    }

    impl FactoryStub {
        fn factory(this: Arc<Self>) -> ResamplerFactory {
            Arc::new(move |dst, src| {
                this.created.lock().unwrap().push((*dst, *src));
                if this.ok.load(Ordering::SeqCst) {
                    let rs: Arc<Mutex<dyn Resampler + Send>> = Arc::new(Mutex::new(StubResampler));
                    Ok(rs)
                } else {
                    Err(ResamplerError::Create)
                }
            })
        }
    }

    /// A stand-in resampler (a test double — P2-06.2 has landed; the real
    /// factory is feature-gated and not exercised here): enough for the
    /// creation-condition tests (never ticks here — `todo!` would fail
    /// loudly).
    struct StubResampler;

    impl Resampler for StubResampler {
        fn resample(
            &mut self,
            _input: &[&[u8]],
            _in_frames: u32,
        ) -> Result<crate::resampler::ResampleOutcome<'_>, ResamplerError> {
            todo!("the creation-condition tests never tick a resampled input")
        }
        fn sample_info(&self) -> ResampleInfo {
            ResampleInfo {
                samples_per_sec: 0,
                format: AudioFormat::Unknown,
                speakers: SpeakerLayout::Unknown,
            }
        }
    }

    #[test]
    fn resampler_creation_r76() {
        let _lock = scenario();
        let stub = Arc::new(FactoryStub {
            created: Mutex::new(Vec::new()),
            ok: AtomicBool::new(true),
        });
        let logged = Arc::new(Mutex::new(Vec::<String>::new()));
        let sink_log = Arc::clone(&logged);
        let clock = Arc::new(FakeClock::new(0));
        let out = open(
            AudioOutputInfo {
                name: Some("main".to_owned()),
                samples_per_sec: 48_000,
                format: AudioFormat::FloatPlanar,
                speakers: SpeakerLayout::Stereo,
                input_callback: scenario_input,
                input_param: 0,
            },
            &AudioOutputOptions {
                clock: Some(Arc::clone(&clock) as Arc<dyn Clock>),
                resampler_factory: Some(FactoryStub::factory(Arc::clone(&stub))),
                log_error: Some(Arc::new(move |msg: &str| {
                    sink_log.lock().unwrap().push(msg.to_owned());
                })),
            },
        )
        .expect("open");
        let g = Gated {
            out,
            clock: Arc::clone(&clock),
        };
        g.clock.wait_started();

        // Identical conversion -> no resampler (the stub factory would
        // record it; connect must succeed without one).
        assert!(g.out.connect(
            0,
            Some(&AudioConvertInfo {
                samples_per_sec: 48_000,
                format: AudioFormat::FloatPlanar,
                speakers: SpeakerLayout::Stereo,
                allow_clipping: false,
            }),
            dummy_output,
            1
        ));
        // Each differing field -> (dst = conv, src = out), dst first.
        assert!(g.out.connect(
            0,
            Some(&AudioConvertInfo {
                samples_per_sec: 44_100,
                format: AudioFormat::FloatPlanar,
                speakers: SpeakerLayout::Stereo,
                allow_clipping: false,
            }),
            dummy_output,
            2
        ));
        assert!(g.out.connect(
            0,
            Some(&AudioConvertInfo {
                samples_per_sec: 48_000,
                format: AudioFormat::Bit16Planar,
                speakers: SpeakerLayout::Stereo,
                allow_clipping: false,
            }),
            dummy_output,
            3
        ));
        assert!(g.out.connect(
            0,
            Some(&AudioConvertInfo {
                samples_per_sec: 48_000,
                format: AudioFormat::FloatPlanar,
                speakers: SpeakerLayout::Mono,
                allow_clipping: false,
            }),
            dummy_output,
            4
        ));
        let created = stub.created.lock().unwrap();
        assert_eq!(created.len(), 3);
        for (dst, src) in created.iter() {
            let _ = dst;
            assert_eq!(src.samples_per_sec, 48_000);
            assert_eq!(src.format, AudioFormat::FloatPlanar);
            assert_eq!(src.speakers, SpeakerLayout::Stereo);
        }
        assert_eq!(created[0].0.samples_per_sec, 44_100);
        assert_eq!(created[1].0.format, AudioFormat::Bit16Planar);
        assert_eq!(created[2].0.speakers, SpeakerLayout::Mono);
        drop(created);

        // Failure -> ERROR log + false + nothing registered (R76).
        stub.ok.store(false, Ordering::SeqCst);
        assert!(!g.out.connect(
            0,
            Some(&AudioConvertInfo {
                samples_per_sec: 24_000,
                format: AudioFormat::FloatPlanar,
                speakers: SpeakerLayout::Stereo,
                allow_clipping: false,
            }),
            dummy_output,
            5
        ));
        assert_eq!(g.out.input_dump(0).len(), 4);
        assert_eq!(
            logged.lock().unwrap().as_slice(),
            ["audio_input_init: Failed to create resampler"]
        );

        g.close();
    }

    // --------------------------------------------- R81/R84/R85 tick + Q-5/Q-6

    #[test]
    fn tick_mask_newts_and_close_r81_r84_r85_q5_q6() {
        let _lock = install_scenario(Scenario {
            in_ret: true,
            ..Default::default()
        });
        let clock = Arc::new(FakeClock::new(1_000_000_000));
        let g = gated_open(
            &clock,
            48_000,
            AudioFormat::FloatPlanar,
            SpeakerLayout::Stereo,
        );

        // R85: the input callback runs even with no mix active (mask 0);
        // Q-5/R84: new_ts defaults to 0 (no callback set it).
        g.clock.release_tick();
        assert_eq!(
            scen(|s| s.in_events[0]),
            (1_000_000_000, 1_021_333_333, 0, 0)
        );

        // R81 step 1: the mask bit per active mix; R84: delivery order 0..5.
        assert!(g.out.connect(2, None, scenario_output, 7));
        g.clock.release_tick();
        assert_eq!(scen(|s| s.in_events[1]).2, 0x04);
        let events = scen(|s| std::mem::take(&mut s.out_events));
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].0, 7); // param
        assert_eq!(events[0].1, 2); // mix
        assert_eq!(events[0].2, 1024); // frames
        assert_eq!(events[0].3, 0); // Q-5: new_ts untouched -> 0

        // R81 step 3: `false` from the input callback ends the tick (no
        // clamp, no delivery); R84: new_ts delta/absolute. Each tick's
        // events are taken (the record list accumulates across ticks).
        scen(|s| s.in_ret = false);
        g.clock.release_tick();
        assert!(scen(|s| s.out_events.is_empty()));
        scen(|s| {
            s.in_ret = true;
            s.new_ts_mode = 1;
            s.new_ts_val = -1000;
        });
        g.clock.release_tick();
        let end = scen(|s| s.in_events[3].1);
        let events = scen(|s| std::mem::take(&mut s.out_events));
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].3, end - 1000);
        scen(|s| {
            s.new_ts_mode = 2;
            s.new_ts_val = 777;
        });
        g.clock.release_tick();
        let events = scen(|s| std::mem::take(&mut s.out_events));
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].3, 777);

        // Q-6: close completes the pending sleep and runs one more tick.
        let before = scen(|s| s.in_ticks);
        g.close();
        let after = scen(|s| s.in_ticks);
        assert_eq!(after, before + 1);
        clear_scenario();
    }

    // ------------------------------------------------- R81/R82/R84 mix pass

    #[test]
    fn mix_clear_and_order_r81_r84() {
        let _lock = install_scenario(Scenario {
            in_ret: true,
            ..Default::default()
        });
        // Vector audio_mix: two non-contiguous active mixes (mask 0x09),
        // the delivery order across mixes 0, 1, …, 5 (R84), the clamped
        // mix buffers cleared every tick (R81 step 2 — the runner's 'add'
        // mode shows a fresh zero start each time) and the clamp (-3 -> -1).
        let clock = Arc::new(FakeClock::new(1_000_000_000));
        let g = gated_open(
            &clock,
            48_000,
            AudioFormat::FloatPlanar,
            SpeakerLayout::Stereo,
        );
        assert!(g.out.connect(0, None, scenario_output, 1));
        assert!(g.out.connect(3, None, scenario_output, 2));
        scen(|s| {
            s.feeds = vec![(0, 0, 0, 1, 0.5, true), (3, 0, 0, 1, -3.0, false)];
            s.new_ts_mode = 1;
            s.new_ts_val = 0;
        });

        g.clock.release_tick();
        let in0 = scen(|s| s.in_events[0]);
        assert_eq!(in0.2, 0x09); // mask: mixes 0 and 3 active
        let events = scen(|s| std::mem::take(&mut s.out_events));
        assert_eq!(events.len(), 2);
        // R84: delivery order across mixes 0, 1, …, 5; ts = new_ts.
        assert_eq!((events[0].0, events[0].1), (1, 0));
        assert_eq!(events[0].3, in0.1);
        assert_f32_eq(&events[0].4, &[0.5, 0.0, 0.0, 0.0]);
        assert_eq!((events[1].0, events[1].1), (2, 3));
        assert_eq!(events[1].3, in0.1);
        assert_f32_eq(&events[1].4, &[-1.0, 0.0, 0.0, 0.0]); // -3 clamped to -1

        // The buffers are cleared every tick: the 'add' feed starts from a
        // fresh zero each time (vector audio_mix), the 'set' feed is
        // re-applied to the cleared buffer.
        g.clock.release_tick();
        let events = scen(|s| std::mem::take(&mut s.out_events));
        assert_f32_eq(&events[0].4, &[0.5, 0.0, 0.0, 0.0]);
        assert_f32_eq(&events[1].4, &[-1.0, 0.0, 0.0, 0.0]);

        // With no feeds, the cleared buffers deliver zeros.
        scen(|s| s.feeds.clear());
        g.clock.release_tick();
        let events = scen(|s| std::mem::take(&mut s.out_events));
        assert_f32_eq(&events[0].4, &[0.0, 0.0, 0.0, 0.0]);
        assert_f32_eq(&events[1].4, &[0.0, 0.0, 0.0, 0.0]);

        // Vector audio_mix, the plane-1 clamp arms (the C `val =
        // (val == val) ? val : 0.0f` NaN arm + the > 1 / < -1 limit arms,
        // probed at the vector's set [0, 1, 2, 3, 1023]): plane 1
        // `nan / inf / -inf` -> `[0, 1, -1]` (NaN -> 0, +inf -> 1,
        // -inf -> -1), and mix 0's plane-0 feed + the plane-1 zeros
        // complete the vector's expected lines.
        scen(|s| {
            s.feeds = vec![
                (0, 0, 0, 4, 0.25, false),
                (3, 0, 0, 2, -3.0, false),
                (3, 1, 0, 1, f32::NAN, false),
                (3, 1, 1, 1, f32::INFINITY, false),
                (3, 1, 2, 1, f32::NEG_INFINITY, false),
            ];
            s.probes = vec![0, 1, 2, 3, 1023];
        });
        g.clock.release_tick();
        let events = scen(|s| std::mem::take(&mut s.out_events));
        // R84: mix 0 then mix 3 (one input each); ts = new_ts (delta 0).
        assert_eq!((events[0].0, events[0].1), (1, 0));
        assert_f32_eq(&events[0].4, &[0.25, 0.25, 0.25, 0.25, 0.0]);
        assert_f32_eq(&events[0].5, &[0.0, 0.0, 0.0, 0.0, 0.0]);
        assert_eq!((events[1].0, events[1].1), (2, 3));
        assert_f32_eq(&events[1].4, &[-1.0, -1.0, 0.0, 0.0, 0.0]);
        // The plane-1 arms: NaN -> 0, +inf -> 1, -inf -> -1.
        assert_f32_eq(&events[1].5, &[0.0, 1.0, -1.0, 0.0, 0.0]);

        clear_scenario();
        g.close();
    }

    // ------------------------------------------------- R82/Q-3 clamp regions

    #[test]
    fn clamp_r82_q3_regions() {
        let _lock = install_scenario(Scenario {
            in_ret: true,
            ..Default::default()
        });
        // Vector audio_clip (compact): FLOAT_PLANAR stereo — the clamp
        // covers the whole 1024-sample plane; NaN -> 0, > 1 -> 1, < -1 ->
        // -1; the unclamped copy keeps the raw values.
        let clock = Arc::new(FakeClock::new(1_000_000_000));
        let g = gated_open(
            &clock,
            48_000,
            AudioFormat::FloatPlanar,
            SpeakerLayout::Stereo,
        );
        assert!(g.out.connect(0, None, scenario_output, 1)); // clamped
        assert!(g.out.connect(
            0,
            Some(&AudioConvertInfo {
                samples_per_sec: 48_000,
                format: AudioFormat::FloatPlanar,
                speakers: SpeakerLayout::Stereo,
                allow_clipping: true,
            }),
            scenario_output,
            2
        )); // unclamped
        // Feeds at the probe set's indices (the scenario probes plane 0 at
        // [0, 1, 511, 512]): the vector's samples 0/1/2 -> here 0/1/511.
        scen(|s| {
            s.feeds = vec![
                (0, 0, 0, 1, 4.0, false),
                (0, 0, 1, 1, f32::NAN, false),
                (0, 0, 511, 1, -0.5, false),
            ];
            s.new_ts_mode = 1;
            s.new_ts_val = 0;
        });
        g.clock.release_tick();
        let events = scen(|s| std::mem::take(&mut s.out_events));
        // Delivery is last-to-first per mix (R83): param 2 (unclamped) then
        // param 1 (clamped).
        assert_eq!(events[0].0, 2);
        assert_f32_eq(&events[0].4, &[4.0, f32::NAN, -0.5, 0.0]); // raw kept
        assert_eq!(events[1].0, 1);
        assert_f32_eq(&events[1].4, &[1.0, 0.0, -0.5, 0.0]); // clamped
        g.close();

        // Q-3 region: 16BIT_PLANAR block_size = 2 -> the clamp/copy region
        // is 512 floats per plane; sample 511 clamped, 512 not (vector
        // audio_formats: p0=[1 1 3 3] for probes 0 511 512 1023).
        // (The close above ran one more delivery tick — Q-6 — so start the
        // second output from an empty record.)
        scen(|s| s.out_events.clear());
        let clock = Arc::new(FakeClock::new(1_000_000_000));
        let g = gated_open(
            &clock,
            48_000,
            AudioFormat::Bit16Planar,
            SpeakerLayout::Stereo,
        );
        assert!(g.out.connect(0, None, scenario_output, 1));
        scen(|s| {
            s.feeds = vec![(0, 0, 0, 1024, 3.0, false)];
        });
        g.clock.release_tick();
        let events = scen(|s| std::mem::take(&mut s.out_events));
        // Fixed probe set [0, 1, 511, 512]: the first 512 floats clamped
        // (3 -> 1), sample 512 outside the region (stays 3).
        assert_f32_eq(&events[0].4, &[1.0, 1.0, 1.0, 3.0]);

        // Q-3 region: FLOAT stereo (interleaved — one plane, block_size =
        // 2 channels * 4 bytes = 8) — the clamp/copy region is
        // 1024 * 8 bytes = 2048 floats, spilling past the 1024-float
        // plane row into the following rows of the contiguous array
        // (vector audio_formats: probes 0/1023/1024/2047/2048 ->
        // p0=[1 1 1 1 0]). The runner's afeed caps the span at
        // 2 * FRAMES, so the 2100-sample feed writes samples 0..2047 and
        // sample 2048 stays 0 (cleared, never fed, outside the region).
        scen(|s| s.out_events.clear());
        let clock = Arc::new(FakeClock::new(1_000_000_000));
        let g = gated_open(&clock, 48_000, AudioFormat::Float, SpeakerLayout::Stereo);
        assert!(g.out.connect(0, None, scenario_output, 1));
        scen(|s| {
            s.feeds = vec![(0, 0, 0, 2100, 3.0, false)];
            s.probes = vec![0, 1023, 1024, 2047, 2048];
        });
        g.clock.release_tick();
        let events = scen(|s| std::mem::take(&mut s.out_events));
        // Samples 0..2047 clamped (3 -> 1) — the region spills into the
        // next plane rows; sample 2048 is outside it (stays 0).
        assert_f32_eq(&events[0].4, &[1.0, 1.0, 1.0, 1.0, 0.0]);

        // Q-3 region: U8BIT_PLANAR block_size = 1 -> the clamp/copy region
        // is 256 floats per plane (vector audio_formats: probes 0/255/256/
        // 1023 -> p0=[1 1 3 3]; samples 256+ outside the region stay 3,
        // unclamped and un-copied).
        scen(|s| s.out_events.clear());
        let clock = Arc::new(FakeClock::new(1_000_000_000));
        let g = gated_open(
            &clock,
            48_000,
            AudioFormat::U8BitPlanar,
            SpeakerLayout::Stereo,
        );
        assert!(g.out.connect(0, None, scenario_output, 1));
        scen(|s| {
            s.feeds = vec![(0, 0, 0, 1024, 3.0, false)];
            s.probes = vec![0, 255, 256, 1023];
        });
        g.clock.release_tick();
        let events = scen(|s| std::mem::take(&mut s.out_events));
        // Samples 0/255 clamped (3 -> 1); samples 256/1023 outside the
        // region stay 3. Plane 1 (never fed) delivers zeros — the runner
        // prints p1 for planar formats.
        assert_f32_eq(&events[0].4, &[1.0, 1.0, 3.0, 3.0]);
        assert_f32_eq(&events[0].5, &[0.0, 0.0, 0.0, 0.0]);
        clear_scenario();
        g.close();
    }

    #[test]
    fn clamp_tick_path_no_alloc() {
        // P2-08.5 (the P2-12 rt-audit now runs the full tick — see
        // `tests/rt_audit.rs`): a
        // direct guard that the clamp path allocates nothing — the
        // active-set is the stack `u32` mask (as in `tick`'s step-1 loop),
        // not a `Vec`. The pre-fix `Vec<bool>` collect allocated once per
        // tick and fails this guard (delta 1). `Inner` is built directly
        // (no thread; `clamp` calls neither the clock nor the resampler
        // factory). The count is thread-gated — `count_allocs` counts only
        // the calling thread's allocations — so the window stays exact even
        // though other tests allocate in parallel in the same process.
        let _lock = scenario();
        let inner = Inner {
            info: AudioOutputInfo {
                name: Some("main".to_owned()),
                samples_per_sec: 48_000,
                format: AudioFormat::FloatPlanar,
                speakers: SpeakerLayout::Stereo,
                input_callback: dummy_input,
                input_param: 0,
            },
            channels: 2,
            planes: 2,
            block_size: 4,
            stop: AtomicBool::new(false),
            clock: Arc::new(SystemClock::new()),
            log_error: None,
            resampler_factory: Arc::new(|_dst, _src| Err(ResamplerError::Create)),
            inputs: Mutex::new(Default::default()),
            mixes: Mutex::new(std::array::from_fn(|_| MixBuffers::new())),
            worker_tid: Mutex::new(None),
        };
        // Two active mixes (0 and 3 — the mask path) with one input each;
        // the setup allocations happen outside the measured window.
        for mix in [0usize, 3] {
            inner.inputs.lock().unwrap()[mix].push(AudioInput {
                conversion: AudioConvertInfo {
                    samples_per_sec: 48_000,
                    format: AudioFormat::FloatPlanar,
                    speakers: SpeakerLayout::Stereo,
                    allow_clipping: false,
                },
                resampler: None,
                callback: dummy_output,
                param: 1,
            });
        }
        // Values the clamp must touch (the unclamped copy + the clamp arms
        // run over the whole region — none of it allocates). The mixes 1/5
        // sentinels are the inactive-mix arms: the mask must skip them —
        // a regression that clamped every mix (mask ignored) would clamp
        // these to ±1.0 and fail the asserts below (the old 0.0 asserts
        // were tautological: those cells are never fed and clamp(0.0)
        // is 0.0 either way).
        {
            let mut mixes = inner.mixes.lock().unwrap();
            mixes[0].clamped[0] = 4.0;
            mixes[3].clamped[511] = -4.0;
            mixes[1].clamped[0] = 4.0;
            mixes[5].clamped[511] = -4.0;
        }

        let (_, allocs) = count_allocs(|| inner.clamp());
        assert_eq!(
            allocs, 0,
            "the clamp path must not allocate on the tick (P2-08.5)"
        );

        // The clamp still did its job (behaviour unchanged): mix 0 plane 0
        // sample 0 clamped 4 -> 1, mix 3 plane 0 sample 511 clamped
        // -4 -> -1; the inactive mixes are untouched — the seeded mixes
        // 1/5 sentinels stay put (a mask-ignoring clamp would have moved
        // them to 1.0 / -1.0).
        let mixes = inner.mixes.lock().unwrap();
        assert_eq!(mixes[0].clamped[0], 1.0);
        assert_eq!(mixes[0].unclamped[0], 4.0);
        assert_eq!(mixes[3].clamped[511], -1.0);
        assert_eq!(mixes[3].unclamped[511], -4.0);
        assert_eq!(mixes[1].clamped[0], 4.0);
        assert_eq!(mixes[5].clamped[511], -4.0);
    }

    #[test]
    fn clip_unclamped_cross_mix_r82() {
        let _lock = install_scenario(Scenario {
            in_ret: true,
            ..Default::default()
        });
        // Vector audio_clip: the unclamped copy keeps the raw values on
        // EVERY plane of EVERY active mix — including a mix other than the
        // one the clamped/unclamped pair feeds (cross-mix) and plane 1
        // (p >= 1): mix 1's unclamped input delivers plane-1 sample 0 =
        // -9 unclamped (the clamped buffer would clamp it to -1).
        let clock = Arc::new(FakeClock::new(1_000_000_000));
        let g = gated_open(
            &clock,
            48_000,
            AudioFormat::FloatPlanar,
            SpeakerLayout::Stereo,
        );
        // a(1) mix 0 clamped; b(2) mix 0 unclamped; a(3) mix 1 unclamped
        // (conversion equals the output's -> no resampler, clip = 1).
        assert!(g.out.connect(0, None, scenario_output, 1));
        assert!(g.out.connect(
            0,
            Some(&AudioConvertInfo {
                samples_per_sec: 48_000,
                format: AudioFormat::FloatPlanar,
                speakers: SpeakerLayout::Stereo,
                allow_clipping: true,
            }),
            scenario_output,
            2
        ));
        assert!(g.out.connect(
            1,
            Some(&AudioConvertInfo {
                samples_per_sec: 48_000,
                format: AudioFormat::FloatPlanar,
                speakers: SpeakerLayout::Stereo,
                allow_clipping: true,
            }),
            scenario_output,
            3
        ));
        // The vector's feeds + probe set (the runner's default aprobe
        // {0,1,2,3}).
        scen(|s| {
            s.feeds = vec![
                (0, 0, 0, 1, 4.0, false),
                (0, 0, 1, 1, f32::NAN, false),
                (0, 0, 2, 1, -0.5, false),
                (1, 1, 0, 1, -9.0, false),
            ];
            s.probes = vec![0, 1, 2, 3];
            s.new_ts_mode = 1;
            s.new_ts_val = 0;
        });
        g.clock.release_tick();
        let events = scen(|s| std::mem::take(&mut s.out_events));
        // Delivery: mix 0 last-to-first (b param 2 unclamped, then a
        // param 1 clamped), then mix 1 (a param 3) — R83/R84.
        assert_eq!((events[0].0, events[0].1), (2, 0));
        assert_f32_eq(&events[0].4, &[4.0, f32::NAN, -0.5, 0.0]); // raw kept
        assert_f32_eq(&events[0].5, &[0.0, 0.0, 0.0, 0.0]);
        assert_eq!((events[1].0, events[1].1), (1, 0));
        assert_f32_eq(&events[1].4, &[1.0, 0.0, -0.5, 0.0]); // clamped
        assert_f32_eq(&events[1].5, &[0.0, 0.0, 0.0, 0.0]);
        assert_eq!((events[2].0, events[2].1), (3, 1));
        assert_f32_eq(&events[2].4, &[0.0, 0.0, 0.0, 0.0]);
        // The cross-mix unclamped plane-1 arm: -9 stays -9 (unclamped;
        // mix 1's clamped buffer holds -1 there, but no clamped input is
        // connected to mix 1 — the vector delivers only the unclamped).
        assert_f32_eq(&events[2].5, &[-9.0, 0.0, 0.0, 0.0]);

        clear_scenario();
        g.close();
    }

    // ---------------------------------------------------- R83 resampler path

    /// The tick-path resampler stand-in's script (the avio fake's shape,
    /// `test/conformance/gen/avio_stubs.c`: output = input × 0.5, scripted
    /// frame count + ts_offset, ok/fail).
    struct TickStub {
        ok: AtomicBool,
        out_frames: AtomicU32,
        offset: AtomicU64,
        calls: Mutex<Vec<(usize, u32)>>, // (input plane count, in_frames)
    }

    /// dst stereo FLOAT_PLANAR stand-in: two output planes of
    /// `FRAMES * 4` samples (the C fake's `AUDIO_OUTPUT_FRAMES * 4`), the
    /// first `n` filled with `input × 0.5`, the rest zero (the C fake's
    /// buffer is calloc'd and only the first `n` samples written per call).
    struct TickResampler {
        stub: Arc<TickStub>,
        out: [[f32; FRAMES * 4]; 2],
    }

    impl Resampler for TickResampler {
        fn resample(
            &mut self,
            input: &[&[u8]],
            in_frames: u32,
        ) -> Result<crate::resampler::ResampleOutcome<'_>, ResamplerError> {
            self.stub
                .calls
                .lock()
                .unwrap()
                .push((input.len(), in_frames));
            if !self.stub.ok.load(Ordering::SeqCst) {
                return Err(ResamplerError::Convert);
            }
            let n = usize::try_from(self.stub.out_frames.load(Ordering::SeqCst))
                .expect("scripted frames");
            assert!(n <= FRAMES * 4);
            for (p, out) in self.out.iter_mut().enumerate() {
                let src = input.get(p).copied().unwrap_or(&[]);
                for (i, sample) in out.iter_mut().enumerate().take(n) {
                    *sample = if i < FRAMES && (i * 4 + 4) <= src.len() {
                        f32::from_ne_bytes(src[i * 4..i * 4 + 4].try_into().unwrap()) * 0.5
                    } else {
                        0.0
                    };
                }
            }
            const EMPTY: &[u8] = &[];
            let mut planes = [EMPTY; MAX_AV_PLANES];
            for (p, slot) in planes.iter_mut().enumerate().take(2) {
                // SAFETY: `out[p]` holds FRAMES * 4 floats; the slice covers
                // the whole storage (as the C fake's `output[p]`, which
                // points into its 4096-sample buffer). The borrow lives as
                // long as `&mut self` (the outcome's lifetime).
                *slot = unsafe {
                    std::slice::from_raw_parts(
                        self.out[p].as_ptr().cast::<u8>(),
                        std::mem::size_of_val(&self.out[p]),
                    )
                };
            }
            Ok(crate::resampler::ResampleOutcome {
                planes,
                frames: self.stub.out_frames.load(Ordering::SeqCst),
                ts_offset: self.stub.offset.load(Ordering::SeqCst),
            })
        }
        fn sample_info(&self) -> ResampleInfo {
            ResampleInfo {
                samples_per_sec: 24_000,
                format: AudioFormat::FloatPlanar,
                speakers: SpeakerLayout::Stereo,
            }
        }
    }

    #[test]
    fn deliver_resampler_r83() {
        let _lock = install_scenario(Scenario {
            in_ret: true,
            new_ts_mode: 2,
            new_ts_val: 5000,
            ..Default::default()
        });
        let stub = Arc::new(TickStub {
            ok: AtomicBool::new(true),
            out_frames: AtomicU32::new(512),
            offset: AtomicU64::new(1000),
            calls: Mutex::new(Vec::new()),
        });
        let factory_stub = Arc::clone(&stub);
        let clock = Arc::new(FakeClock::new(1_000_000_000));
        let out = open(
            AudioOutputInfo {
                name: Some("main".to_owned()),
                samples_per_sec: 48_000,
                format: AudioFormat::FloatPlanar,
                speakers: SpeakerLayout::Stereo,
                input_callback: scenario_input,
                input_param: 0,
            },
            &AudioOutputOptions {
                clock: Some(Arc::clone(&clock) as Arc<dyn Clock>),
                resampler_factory: Some(Arc::new(move |_dst, _src| {
                    let rs: Arc<Mutex<dyn Resampler + Send>> =
                        Arc::new(Mutex::new(TickResampler {
                            stub: Arc::clone(&factory_stub),
                            out: [[0.0; FRAMES * 4]; 2],
                        }));
                    Ok(rs)
                })),
                ..Default::default()
            },
        )
        .expect("open");
        let g = Gated {
            out,
            clock: Arc::clone(&clock),
        };
        g.clock.wait_started();

        // Input A (param 1): differing rate -> resampler (vector
        // audio_resample: 24000 dst); input B (param 2): identity.
        assert!(g.out.connect(
            0,
            Some(&AudioConvertInfo {
                samples_per_sec: 24_000,
                format: AudioFormat::FloatPlanar,
                speakers: SpeakerLayout::Stereo,
                allow_clipping: false,
            }),
            scenario_output,
            1
        ));
        assert!(g.out.connect(0, None, scenario_output, 2));
        // Feeds (vector audio_resample): plane 0 samples 0/1 = 0.5, plane 1
        // sample 0 = -0.75.
        scen(|s| {
            s.feeds = vec![(0, 0, 0, 2, 0.5, false), (0, 1, 0, 1, -0.75, false)];
        });
        g.clock.release_tick();
        let events = scen(|s| std::mem::take(&mut s.out_events));
        // Order: last-to-first -> B (param 2, no resampler) then A (param 1,
        // resampled): frames = scripted 512, ts = new_ts - offset.
        assert_eq!((events[0].0, events[0].2, events[0].3), (2, 1024, 5000));
        assert_eq!((events[1].0, events[1].2, events[1].3), (1, 512, 4000));
        // Resampled plane 0 = input × 0.5: [0.25, 0.25, 0 (i=511), 0 (i>=n
        // stale)] at probes [0, 1, 511, 512].
        assert_eq!(&events[1].4[..], &[0.25, 0.25, 0.0, 0.0][..]);
        // The resampler saw the two src planes and 1024 input frames.
        assert_eq!(*stub.calls.lock().unwrap(), vec![(2, 1024)]);

        // Wrapping ts_offset (R83: u64 wrapping).
        stub.offset.store(6000, Ordering::SeqCst);
        g.clock.release_tick();
        let events = scen(|s| std::mem::take(&mut s.out_events));
        assert_eq!(events[1].3, 5000u64.wrapping_sub(6000));

        // Resampler failure -> skip this input's callback (R83).
        stub.ok.store(false, Ordering::SeqCst);
        g.clock.release_tick();
        let events = scen(|s| std::mem::take(&mut s.out_events));
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].0, 2);

        clear_scenario();
        g.close();
    }

    // ------------------------------------------- R77/R90 resampler destroy

    /// A drop-counting resampler stub: pins the "resampler destroy"
    /// side effect the vectors print on disconnect (audio_resample:
    /// `adisconnect` -> `resampler destroy`) and on close (audio_connect:
    /// `aclose` -> one `resampler destroy` per remaining input; the C
    /// runner prints it from `audio_input_free` / the close teardown).
    struct DropCountingResampler {
        destroyed: Arc<AtomicUsize>,
    }

    impl Drop for DropCountingResampler {
        fn drop(&mut self) {
            self.destroyed.fetch_add(1, Ordering::SeqCst);
        }
    }

    impl Resampler for DropCountingResampler {
        fn resample(
            &mut self,
            _input: &[&[u8]],
            _in_frames: u32,
        ) -> Result<crate::resampler::ResampleOutcome<'_>, ResamplerError> {
            // Never reached by the destroy test (no scenario installed ->
            // the input callback returns false, so no delivery runs); a
            // valid empty outcome keeps it from panicking if ever reached.
            const EMPTY: &[u8] = &[];
            Ok(crate::resampler::ResampleOutcome {
                planes: [EMPTY; MAX_AV_PLANES],
                frames: 0,
                ts_offset: 0,
            })
        }
        fn sample_info(&self) -> ResampleInfo {
            ResampleInfo {
                samples_per_sec: 0,
                format: AudioFormat::Unknown,
                speakers: SpeakerLayout::Unknown,
            }
        }
    }

    #[test]
    fn resampler_destroy_r77_r90() {
        let _lock = scenario();
        // No scenario installed: the Q-6 close tick's input callback
        // returns false (shutdown), so no delivery runs and the resamplers
        // are never resampled — the destroy count comes from the input
        // teardown alone (disconnect / close).
        clear_scenario();
        let destroyed = Arc::new(AtomicUsize::new(0));
        let destroyed_factory = Arc::clone(&destroyed);
        let clock = Arc::new(FakeClock::new(0));
        let g = gated_open_with(
            &clock,
            48_000,
            AudioFormat::FloatPlanar,
            SpeakerLayout::Stereo,
            &AudioOutputOptions {
                resampler_factory: Some(Arc::new(move |_dst, _src| {
                    let rs: Arc<Mutex<dyn Resampler + Send>> =
                        Arc::new(Mutex::new(DropCountingResampler {
                            destroyed: Arc::clone(&destroyed_factory),
                        }));
                    Ok(rs)
                })),
                ..Default::default()
            },
        );

        // Three resampled inputs (differing conversions -> R76) + one
        // identity input (no resampler).
        let conv = |rate: u32, format: AudioFormat, speakers: SpeakerLayout| AudioConvertInfo {
            samples_per_sec: rate,
            format,
            speakers,
            allow_clipping: false,
        };
        assert!(g.out.connect(
            0,
            Some(&conv(
                44_100,
                AudioFormat::FloatPlanar,
                SpeakerLayout::Stereo
            )),
            dummy_output,
            11
        ));
        assert!(g.out.connect(
            0,
            Some(&conv(
                48_000,
                AudioFormat::Bit16Planar,
                SpeakerLayout::Stereo
            )),
            dummy_output,
            12
        ));
        assert!(g.out.connect(
            0,
            Some(&conv(48_000, AudioFormat::FloatPlanar, SpeakerLayout::Mono)),
            dummy_output,
            13
        ));
        assert!(g.out.connect(0, None, dummy_output, 14)); // identity
        assert_eq!(destroyed.load(Ordering::SeqCst), 0);

        // R77: disconnecting a resampled input destroys its resampler (the
        // vector prints `resampler destroy`); an unknown pair and an
        // identity input destroy nothing.
        g.out.disconnect(0, dummy_output, 11);
        assert_eq!(destroyed.load(Ordering::SeqCst), 1);
        g.out.disconnect(0, dummy_output, 99);
        assert_eq!(destroyed.load(Ordering::SeqCst), 1);
        g.out.disconnect(0, dummy_output, 14);
        assert_eq!(destroyed.load(Ordering::SeqCst), 1);
        assert_eq!(
            g.out
                .input_dump(0)
                .iter()
                .map(|i| i.param)
                .collect::<Vec<_>>(),
            vec![12, 13]
        );

        // R90: close destroys every remaining input's resampler (the
        // vector's `aclose` prints one `resampler destroy` per input).
        // Total: 1 (the disconnect above) + 2 (12 and 13 at close) = 3.
        g.close();
        assert_eq!(destroyed.load(Ordering::SeqCst), 3);
    }

    // ------------------------------------------------- Q-2 live reentrancy

    #[test]
    fn q2_reentrancy_order() {
        let _lock = install_scenario(Scenario {
            in_ret: true,
            ..Default::default()
        });
        // Vector audio_reentrancy (P2-08.4 done-when — the deterministic
        // fake-clock test): inputs [1,2,3] on mix 0; delivery is
        // last-to-first with the list re-read after each callback.
        let clock = Arc::new(FakeClock::new(1_000_000_000));
        let g = gated_open(
            &clock,
            48_000,
            AudioFormat::FloatPlanar,
            SpeakerLayout::Stereo,
        );
        assert!(g.out.connect(0, None, scenario_output, 1));
        assert!(g.out.connect(0, None, scenario_output, 2));
        assert!(g.out.connect(0, None, scenario_output, 3));
        scen(|s| {
            s.hook = Some((3, HookAction::DisconnectSelf));
            s.out = Some(OutPtr(&g.out));
        });

        // Self-removal is safe: every remaining input is called once
        // (order 3, 2, 1).
        g.clock.release_tick();
        let order = scen(|s| {
            std::mem::take(&mut s.out_events)
                .into_iter()
                .map(|e| e.0)
                .collect::<Vec<_>>()
        });
        assert_eq!(order, vec![3, 2, 1]);
        assert_eq!(
            g.out
                .input_dump(0)
                .iter()
                .map(|i| i.param)
                .collect::<Vec<_>>(),
            vec![1, 2]
        );

        // Q-2: removing an input with a LOWER index than the running one
        // shifts the list and the running input is called again
        // (order 3, 3, 2; vector `audio_reentrancy`).
        assert!(g.out.connect(0, None, scenario_output, 3));
        scen(|s| {
            s.hook = Some((3, HookAction::DisconnectOther(1)));
        });
        g.clock.release_tick();
        let order = scen(|s| {
            std::mem::take(&mut s.out_events)
                .into_iter()
                .map(|e| e.0)
                .collect::<Vec<_>>()
        });
        assert_eq!(order, vec![3, 3, 2]);
        // The list after the pass (vector adump): [2, 3].
        assert_eq!(
            g.out
                .input_dump(0)
                .iter()
                .map(|i| i.param)
                .collect::<Vec<_>>(),
            vec![2, 3]
        );

        scen(|s| s.hook = None);
        clear_scenario();
        g.close();
    }
}
