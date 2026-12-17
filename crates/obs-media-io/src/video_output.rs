//! The `video-io.c` core (P2-09): `video_output_open`, the cache ring, the
//! worker thread, the inputs, the counters and the frame-rate-divisor
//! children — spec S-044 §5.1–5.7 (R01–R62), §7–§9.
//!
//! Reference (read-only pin, OBS 33.0.1):
//! `libobs/media-io/video-io.c` (679 lines) + `video-io.h` (338) +
//! `frame-rate.h`. The conformance vectors are the fifteen `video_*`
//! scripts of spec S-044 §10's rule coverage (`test/conformance/scripts/avio/`
//! also holds a sixteenth, `video_defects` — the D-1..D-3 NULL-handle
//! defect scripts, moot here: the type system guarantees them); their
//! expected values are pinned inline by this module's unit tests (the
//! threading/lock-discipline scenarios live in
//! `tests/video_output_thread.rs` / `tests/video_output_loom.rs`).
//!
//! # Seams (the crate is dependency-free and FFI-free)
//!
//! - **[`ScalerFactory`]** — C hard-calls `video_scaler_create` (libswscale;
//!   deferred with P2-03.2). The factory is injected at [`open`] with the
//!   C creation shape `(dst, src, FAST_BILINEAR)` and returns the P2-03.1
//!   [`Scaler`](crate::scaler::Scaler) trait object (the avio vectors drive
//!   it with logging fakes whose creation arguments are part of the
//!   expectations — S-044 §9). The default factory always fails, driving
//!   the R35 failure path (the same pattern as P2-08's deferred
//!   resampler factory).
//! - **[`LogSink`]** — the `blog(LOG_ERROR/WARNING/INFO, …)` seam: the
//!   scaler-creation ERRORs (R35), the `video-io: Could not scale frame!`
//!   WARNING (R21) and the *log_skipped* INFO summary (R43/Q-7, including
//!   the `inf` / `> 100%` artefacts). `None` = no sink (messages dropped).
//! - The video worker has **no clock seam**: unlike the audio loop it never
//!   sleeps — it waits on the wake semaphore and burns passes between wakes
//!   (R20; a `count > 1` frame is delivered `count` times back to back).
//!   The conformance runner's "wait until the worker finished that wake"
//!   seam is [`VideoOutput::wait_for_wakes`] (a bounded spin on the
//!   completed-wake counter).
//!
//! # Lock discipline (spec §7)
//!
//! C holds two **recursive** mutexes: `data` guards the ring indices/slots
//! (taken only in [`VideoOutput::lock_frame`], [`VideoOutput::unlock_frame`]
//! and the two short sections of a pass — never while a callback runs) and
//! `input` guards the input list and is held **across the callbacks** (so
//! C tolerates a callback that connects/disconnects — Q-1). This port uses
//! `std::sync::Mutex` (non-reentrant) with the pattern spec S-044 §9 itself
//! recommends: the pass takes the `input` lock, snapshots the input at the
//! cursor (an `Arc` clone) **and advances its divisor counter**, releases,
//! runs the scaler + callback **outside** the lock, then re-borrows and
//! re-reads the list length — which reproduces Q-1 naturally (a callback
//! that removes an input shifts the list; the next index re-read skips the
//! input that moved into the vacated slot, and the skipped input's divisor
//! counter is not advanced). Consequences versus C (documented deviations):
//!
//! - A callback may `connect`/`disconnect`/`lock`/`unlock` freely (no
//!   deadlock — C needed the recursive lock for exactly this); a callback
//!   that calls `stop` would join its own thread and panic (out of
//!   precondition in C too: "neither worker may be started or stopped from
//!   within its own callbacks", §7).
//! - A *concurrent* (other-thread) `connect`/`disconnect` is no longer
//!   blocked until the pass ends; it becomes visible at the next index
//!   re-read. The `Arc` clone keeps the input (scaler, buffers) alive until
//!   the pass drops it, so a mid-pass disconnect cannot free a scaler under
//!   the worker (C blocks instead; the port defers the free — the only
//!   observable difference is *when* the fake scaler's destroy log lands).
//! - The factory and the log sink run **under** the `input` lock (C holds
//!   the recursive mutex across `video_scaler_create`); they must not
//!   re-enter the `VideoOutput` API (same requirement as P2-08's
//!   `ResamplerFactory`/`LogErrorSink`).
//! - `total`/`skipped`/`gpu_refs`/`raw_active`/`stop`/the wake counter are
//!   atomics (C: `os_atomic_*` / a plain `stop` flag — the port's `stop` is
//!   an `AtomicBool`, a benign strengthening).
//!
//! The scaler's conversion buffers, the cache-slot frames and the wake
//! semaphore follow C exactly: three `FAST_BILINEAR` buffers per scaled
//! input (R35), `MAX_CACHE_SIZE` = 16 physical slots with only the first
//! `cache_size` initialised (R03; `cache_size` 0 still folds failed locks
//! into physical slot 0 — vector `video_cache0`), and a counting semaphore
//! (n unlocks queue n wake-ups, §7).
//!
//! # Not ported
//!
//! - The profiler hooks (`profile_start`/`profile_end`, the
//!   `video_thread(name)` store name) and `os_set_thread_name` (the thread
//!   is named via `Builder::name`: "video-io: video thread").
//! - `video_output_free_frame_rate_divisor` is a no-op in Rust by
//!   construction: a child handle is freed by dropping it (R52: only a
//!   handle *with a parent* is freed — the type system gives the child
//!   handle its own `Drop`, and a root's drop stops the worker instead).
//! - The NULL-handle defects D-1/D-2/D-3 have no Rust counterpart (there
//!   is no NULL handle): the required behaviour (return `false`/`0`/no-op)
//!   is the type-system guarantee.
//! - Q-9: C borrows `info.name` (the caller's pointer); the port owns it
//!   (`Option<String>`, the P2-08 `AudioOutputInfo` pattern) — the borrow
//!   hazard is gone.

use std::cell::Cell;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::enums::{
    MAX_AV_PLANES, VideoColorspace, VideoData, VideoFormat, VideoRangeType, VideoScaleInfo,
    VideoScaleType,
};
use crate::frame::{VideoFrame, video_frame_free, video_frame_init};
use crate::scaler::{Scaler, ScalerStatus};

/// C `MAX_CACHE_SIZE` (video-io.c): the ring physically has 16 slots even
/// when `info.cache_size` is smaller (or 0 — R03, vector `video_cache0`).
pub const MAX_CACHE_SIZE: usize = 16;

/// C `MAX_CONVERT_BUFFERS` (video-io.c): the per-input scaler output
/// buffers (R35).
const MAX_CONVERT_BUFFERS: usize = 3;

/// C `void (*)(void *param, struct video_data *frame)` (video-io.h): the
/// input callback, called once per processed pass per input (R21) on the
/// worker thread. `data` is a shallow copy of the cache slot's plane
/// pointers, linesizes and timestamp (or of the input's scaler buffer when
/// the input is scaled — R21 step 3; the timestamp is never rewritten by
/// the scaler). The plane pointers are the slot's / buffer's **stable**
/// allocations (they live for the output's lifetime); the callback reads
/// them (the port models C's `const`-ish read use — the planes are
/// producer-written through [`VideoOutput::lock_frame`]).
pub type VideoOutputCallback = extern "C" fn(param: usize, data: &mut VideoData);

/// The `blog` level of the three video-io log sites (R21 WARNING, R35
/// ERROR, R43 INFO).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LogLevel {
    /// `blog(LOG_ERROR, …)` — the scaler-creation failures (R35).
    Error,
    /// `blog(LOG_WARNING, …)` — `video-io: Could not scale frame!` (R21).
    Warning,
    /// `blog(LOG_INFO, …)` — the *log_skipped* summary (R43).
    Info,
}

/// The `blog(…)` seam (interim — see the module docs): `None` = no sink,
/// messages are dropped.
///
/// # Lock discipline — non-reentrancy requirement
///
/// The sink runs **under the `input` lock** on the R35 failure paths and on
/// the worker thread for the R21 WARNING / R43 INFO sites — it must not
/// call back into the `VideoOutput` API (the port's mutex is non-reentrant;
/// C's recursive `input_mutex` tolerates the re-entry, this one deadlocks).
pub type LogSink = Arc<dyn Fn(LogLevel, &str) + Send + Sync>;

/// The scaler creation factory injected at [`open`] (C hard-calls
/// `video_scaler_create`; spec S-044 §9: the scaler is *injected at
/// construction*). Called with the C creation arguments
/// **`(dst, src, flags)`** — `dst` = the input's conversion, `src` = the
/// output's info, `flags` = `FAST_BILINEAR` (R35) — returning the P2-03.1
/// [`Scaler`] behind the same `Arc<Mutex<…>>` sharing wrapper P2-08 uses
/// for the resampler (C returns a bare object; the deferred swscale factory
/// — P2-03.2 — will build the wrapper around the swscale context).
/// `Err(ScalerStatus::BadConversion)` → ERROR `video_input_init: Bad scale
/// conversion type` (Q-10), any other `Err` → ERROR `video_input_init:
/// Failed to create scaler`; either way the connect fails and nothing
/// changes (R35).
///
/// # Lock discipline — non-reentrancy requirement
///
/// The factory runs **under the `input` lock** ([`VideoOutput::connect2`];
/// C holds the recursive `input_mutex` across `video_scaler_create`). The
/// port's `std::sync::Mutex` is **not** reentrant — a factory that calls
/// back into the `VideoOutput` API from the calling thread **deadlocks**
/// (the P2-08 `ResamplerFactory` requirement, verbatim). The factory must
/// be a pure constructor.
///
/// The default (no factory injected; P2-03.2 deferred) always fails with
/// [`ScalerStatus::Failed`], driving the R35 failure path.
pub type ScalerFactory = Arc<
    dyn Fn(
            &VideoScaleInfo,
            &VideoScaleInfo,
            VideoScaleType,
        ) -> Result<Arc<Mutex<dyn Scaler + Send>>, ScalerStatus>
        + Send
        + Sync,
>;

/// C `struct video_output_info` (video-io.h). Q-9: C borrows `name` (the
/// caller's pointer must outlive the object); the port owns it — no
/// observable difference, the borrow hazard is gone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VideoOutputInfo {
    /// C `const char *name` (the profiler name; `None` models NULL).
    pub name: Option<String>,
    /// C `enum video_format format`.
    pub format: VideoFormat,
    /// C `uint32_t fps_num`.
    pub fps_num: u32,
    /// C `uint32_t fps_den`.
    pub fps_den: u32,
    /// C `uint32_t width`.
    pub width: u32,
    /// C `uint32_t height`.
    pub height: u32,
    /// C `size_t cache_size` — clamped to [`MAX_CACHE_SIZE`] in the *stored*
    /// info at open (R03); `0` is accepted (vector `video_cache0`).
    pub cache_size: usize,
    /// C `enum video_colorspace colorspace`.
    pub colorspace: VideoColorspace,
    /// C `enum video_range_type range`.
    pub range: VideoRangeType,
}

/// The injected seams of [`open`] (P2-08 `AudioOutputOptions` pattern).
#[derive(Clone, Default)]
pub struct VideoOutputOptions {
    /// The scaler factory (R35); `None` = the always-failing default.
    pub scaler_factory: Option<ScalerFactory>,
    /// The `blog` sink; `None` = messages dropped.
    pub log_sink: Option<LogSink>,
}

impl std::fmt::Debug for VideoOutputOptions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VideoOutputOptions")
            .field("scaler_factory", &self.scaler_factory.is_some())
            .field("log_sink", &self.log_sink.is_some())
            .finish()
    }
}

impl Default for VideoOutputInfo {
    fn default() -> Self {
        Self {
            name: None,
            format: VideoFormat::None,
            fps_num: 0,
            fps_den: 0,
            width: 0,
            height: 0,
            cache_size: 0,
            colorspace: VideoColorspace::Default,
            range: VideoRangeType::Default,
        }
    }
}

/// The [`open`] failure of R01: one of `height`, `width`, `fps_den`,
/// `fps_num` is 0 (nothing else is validated — format `NONE` and
/// `cache_size` 0 are accepted).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VideoOutputInvalidParam;

impl std::fmt::Display for VideoOutputInvalidParam {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("video_output_open: invalid params (R01)")
    }
}

impl std::error::Error for VideoOutputInvalidParam {}

/// C `struct cached_frame_info` (video-io.c): the ring slot. C embeds the
/// `video_data` (whose first 96 bytes are reinterpreted as a
/// `struct video_frame` by `init_cache`'s cast — the plane pointers and
/// linesizes; the timestamp lives at the `video_data` tail); the port keeps
/// the allocated [`VideoFrame`] and the timestamp as separate fields — the
/// memory layout is unobservable (the C `memcpy(frame, &cfi->frame,
/// sizeof(*frame))` in `lock_frame` copies only the 96-byte
/// frame/image half, **not** the timestamp — R10).
#[derive(Debug, Default)]
struct CachedFrameInfo {
    /// The slot's plane allocation (`video_frame_init` at open, R03).
    frame: VideoFrame,
    /// C `cfi->frame.timestamp` (the `video_data` tail).
    timestamp: u64,
    /// C `int skipped` — the fold-in extra repeats still to burn (R23).
    skipped: i32,
    /// C `int count` — the remaining passes of the frame (R22).
    count: i32,
}

impl Drop for CachedFrameInfo {
    /// C `video_output_close` frees every initialised slot frame
    /// (`video_frame_free`); `VideoFrame` is `Copy` and never frees its
    /// block itself, so the slot carries the free (a zeroed slot — the
    /// `cache_size` 0 tail or a D-1 zero-size frame — is the `bfree(NULL)`
    /// no-op).
    fn drop(&mut self) {
        video_frame_free(&mut self.frame);
    }
}

/// The ring state C guards with `data_mutex` (video-io.c `video_output`).
#[derive(Debug)]
struct Ring {
    /// C `size_t available_frames` — free slots (starts at `cache_size`,
    /// R03; `unlock_frame` decrements, a completed pass increments, R22).
    available: usize,
    /// C `size_t first_added` — the slot the worker consumes.
    first: usize,
    /// C `size_t last_added` — the slot the next successful lock fills.
    last: usize,
    /// The clamped `info.cache_size` (the ring modulus; 0 is accepted —
    /// every lock then fails and folds into physical slot 0).
    cache_size: usize,
    /// The **physical** 16-slot array (C `struct cached_frame_info
    /// cache[MAX_CACHE_SIZE]` — always 16 entries, only the first
    /// `cache_size` initialised, R03/`video_cache0`).
    cache: Vec<CachedFrameInfo>,
}

// SAFETY: the ring slot's raw plane pointers follow the C threading model
// exactly: the slot allocation is written by the producer thread through
// the pointers `lock_frame` handed out and read by the worker thread, with
// the semaphore/mutex hand-off (unlock posts after the producer's writes;
// the worker's phase 1 takes the `data` lock after the post) establishing
// the happens-before edges. No other thread touches a slot's payload.
unsafe impl Send for CachedFrameInfo {}

// SAFETY: as [`Send`](CachedFrameInfo::Send) — the slot payload's
// producer/worker hand-off disciplines the raw pointers; the `skipped`/
// `count`/`timestamp` scalars are only touched under the `data` mutex.
unsafe impl Sync for CachedFrameInfo {}

/// A counting semaphore (`os_sem_t`; §7: *n* unlocks queue *n* wake-ups).
struct Sem {
    tokens: Mutex<usize>,
    cv: Condvar,
}

impl Sem {
    fn new() -> Self {
        Self {
            tokens: Mutex::new(0),
            cv: Condvar::new(),
        }
    }

    /// C `os_sem_post`.
    fn post(&self) {
        let mut n = self.tokens.lock().unwrap_or_else(|e| e.into_inner());
        *n += 1;
        self.cv.notify_one();
    }

    /// C `os_sem_wait` (blocks until a token is available, then consumes
    /// it).
    fn wait(&self) {
        let mut n = self.tokens.lock().unwrap_or_else(|e| e.into_inner());
        while *n == 0 {
            n = self.cv.wait(n).unwrap_or_else(|e| e.into_inner());
        }
        *n -= 1;
    }
}

/// C `struct video_input` (video-io.c). Mutated only by the worker thread
/// after registration (the divisor counter and the scaler state), hence the
/// `Cell`s; the list itself is guarded by the `input` mutex.
struct Input {
    /// C `void (*callback)(void *param, struct video_data *frame)`.
    callback: VideoOutputCallback,
    /// C `void *param` (modelled as `usize`, S-044 §9).
    param: usize,
    /// C `uint32_t frame_rate_divisor` (R21: the explicit counter allows
    /// inputs started at the same time to start on the same frame).
    divisor: u32,
    /// C `uint32_t frame_rate_divisor_counter` — post-incremented on
    /// **every** pass of **every** input, whether or not a callback happens
    /// (R21); reset to 0 when it reaches the divisor.
    counter: Cell<u32>,
    /// C `int cur_frame` — the conversion-buffer index (R21 step 3:
    /// `cur = (cur + 1) % 3` **before** the scale, on every pass that has
    /// a scaler, success or failure).
    cur_frame: Cell<u32>,
    /// C `video_scaler_t *scaler` (`None` when no scaler is needed, R34).
    scaler: Option<Arc<Mutex<dyn Scaler + Send>>>,
    /// C `struct video_frame frame[MAX_CONVERT_BUFFERS]` — the three
    /// conversion buffers allocated for the conversion geometry (R35).
    /// `RefCell` for the worker-confined mutation (the manual `Sync` impl
    /// above carries the confinement argument; the borrows never span the
    /// `scale` call).
    buffers: std::cell::RefCell<[VideoFrame; MAX_CONVERT_BUFFERS]>,
}

impl Drop for Input {
    /// C `video_input_free`: free the three buffers + the scaler (the C
    /// scaler destroy rides on the `Arc` drop — deferred until the in-flight
    /// pass releases its clone, the module docs' deviation).
    fn drop(&mut self) {
        for buffer in self.buffers.get_mut().iter_mut() {
            video_frame_free(buffer);
        }
    }
}

// SAFETY: the input's mutable state is confined to one thread after
// registration: `counter`/`cur_frame`/`buffers`/the `Scaler` are only
// touched by the worker thread during a pass (R21 — `connect2` fully
// initialises the input *before* pushing it, and `disconnect2` only removes
// it from the list, never mutates it); the `Scaler` itself is behind its
// own mutex (the P2-08 `ResamplerFactory` wrapper). The `Arc` clone a pass
// holds is never handed to a callback, so no thread observes the input
// outside this discipline.
unsafe impl Send for Input {}

// SAFETY: as [`Send`](Input::Send) — worker-confined mutable state plus
// the mutex-guarded `Scaler`; the immutable fields (`callback`, `param`,
// `divisor`, `conversion` geometry) are read-only after registration.
unsafe impl Sync for Input {}

/// The shared state behind a [`VideoOutput`] handle (C `struct video_output`
/// minus the handle-specific `info`/`frame_time` copies, which live on the
/// handle — R50/R51: a child's `get_info`/`get_frame_time` read its **own**
/// copies).
struct Shared {
    /// The **root's** stored info (the clamped `cache_size`, R03).
    info: VideoOutputInfo,
    /// The root's `frame_time` (R02) — the worker's timestamp step (R22);
    /// children share it unscaled (Q-4).
    frame_time: u64,
    /// C `data_mutex` + the ring (the module docs' lock discipline).
    data: Mutex<Ring>,
    /// C `input_mutex` + the input list.
    inputs: Mutex<Vec<Arc<Input>>>,
    /// C `update_semaphore` (the wake token, §7).
    sem: Sem,
    /// C `volatile bool stop` (R60).
    stop: AtomicBool,
    /// C `volatile long total_frames` (R06/R20; the getters truncate to
    /// `u32`).
    total: AtomicI64,
    /// C `volatile long skipped_frames` (R06/R22/R23).
    skipped: AtomicI64,
    /// C `volatile long gpu_refs` (R41/R42).
    gpu_refs: AtomicI64,
    /// C `volatile bool raw_active` (R36/R38).
    raw_active: AtomicBool,
    /// Test/conformance seam: the number of **completed** worker wakes (the
    /// C runner's "wait until the worker finished that wake", §9).
    wakes: AtomicU64,
    /// The injected scaler factory (R35).
    factory: ScalerFactory,
    /// The injected `blog` sink.
    log: Option<LogSink>,
    /// The worker's join handle (taken by [`VideoOutput::stop`], R60).
    thread: Mutex<Option<JoinHandle<()>>>,
    /// The worker's thread id — [`VideoOutput::stop`] refuses to join its
    /// own thread (out of precondition §7: "neither worker may be started
    /// or stopped from within its own callbacks"; C's `pthread_join(self)`
    /// returns `EDEADLK`, the port skips the join instead of panicking).
    worker_tid: Mutex<Option<std::thread::ThreadId>>,
    /// The number of live [`VideoOutput`] handles (Rc-like): the worker
    /// stops and joins when the **last root handle** drops (the `Drop`-as-
    /// `close` semantics — C's explicit `video_output_close`). Clones are
    /// cheap handles; dropping one never stops the worker while another
    /// handle lives.
    handles: AtomicUsize,
}

impl Shared {
    fn log(&self, level: LogLevel, msg: &str) {
        if let Some(log) = &self.log {
            log(level, msg);
        }
    }
}

/// C `video_output_t` handle. Cloneable (C passes the pointer around); a
/// child handle ([`VideoOutput::create_with_frame_rate_divisor`]) carries
/// its own `info`/`frame_time` copies and `child = true` (R50/R51/Q-4).
///
/// Dropping a **root** handle stops and joins the worker (the C `close`
/// minus the explicit frees — the `Arc`s do that); dropping a **child**
/// handle is the C `video_output_free_frame_rate_divisor` (R52: only a
/// handle with a parent is "freed"; the worker keeps running until the root
/// handle is dropped or [`VideoOutput::stop`] is called).
pub struct VideoOutput {
    shared: Arc<Shared>,
    /// `true` for a frame-rate-divisor child (R50).
    child: bool,
    /// The handle's own `info` copy (a child's has `fps_den *= divisor`,
    /// R50; `get_info` returns this copy, R51).
    info: VideoOutputInfo,
    /// The handle's own `frame_time` copy (a child's is the **unscaled**
    /// copy, Q-4; `get_frame_time` returns this copy, R51).
    frame_time: u64,
}

/// C `frame_time = util_mul_div64(1000000000ULL, info->fps_den, info->fps_num)`
/// (R02 — exact floor; `30000/1001 -> 33366666`, `60 -> 16666666`,
/// `7/3 -> 428571428`). `1e9 * fps_den` fits `u64` for every `u32`
/// `fps_den` (4.29e18 < 1.8e19), so the 64-bit product is exact.
fn frame_time_ns(fps_den: u32, fps_num: u32) -> u64 {
    (1_000_000_000u64 * u64::from(fps_den)) / u64::from(fps_num)
}

/// The default scaler factory: always [`ScalerStatus::Failed`] (the
/// P2-03.2 swscale factory is deferred; the P2-08 deferred-resampler
/// pattern).
fn default_scaler_factory() -> ScalerFactory {
    Arc::new(|_dst, _src, _flags| Err(ScalerStatus::Failed))
}

/// C `video_output_open` (R01–R04): validate, clamp the cache, compute
/// `frame_time`, allocate the physical ring, start the worker.
///
/// # Errors
/// [`VideoOutputInvalidParam`] when `height`, `width`, `fps_den` or
/// `fps_num` is 0 (R01 — nothing else is validated; format `NONE` and
/// `cache_size` 0 are accepted, vector `video_open`).
pub fn open(
    info: &VideoOutputInfo,
    options: &VideoOutputOptions,
) -> Result<VideoOutput, VideoOutputInvalidParam> {
    // R01: valid_video_params — nothing else is validated.
    if info.height == 0 || info.width == 0 || info.fps_den == 0 || info.fps_num == 0 {
        return Err(VideoOutputInvalidParam);
    }

    // R03: the clamp lands in the *stored* info (`get_info` shows 16).
    let mut stored = info.clone();
    if stored.cache_size > MAX_CACHE_SIZE {
        stored.cache_size = MAX_CACHE_SIZE;
    }

    let frame_time = frame_time_ns(info.fps_den, info.fps_num);

    // R03: the physical 16-slot array; only the first `cache_size` slots
    // own an allocated frame (C `init_cache`; the remaining slots are the
    // `bzalloc`-zeroed tail of C's fixed `cache[MAX_CACHE_SIZE]`). D-1: a
    // zero-size frame (format NONE / zero geometry — the geometry is
    // validated, so only NONE reaches here) stays zeroed instead of
    // aborting the allocator.
    let mut cache = Vec::with_capacity(MAX_CACHE_SIZE);
    for i in 0..MAX_CACHE_SIZE {
        let mut cfi = CachedFrameInfo::default();
        if i < stored.cache_size {
            let _ = video_frame_init(&mut cfi.frame, info.format as i32, info.width, info.height);
        }
        cache.push(cfi);
    }

    let ring = Ring {
        available: stored.cache_size,
        first: 0,
        last: 0,
        cache_size: stored.cache_size,
        cache,
    };

    let shared = Arc::new(Shared {
        info: stored.clone(),
        frame_time,
        data: Mutex::new(ring),
        inputs: Mutex::new(Vec::new()),
        sem: Sem::new(),
        stop: AtomicBool::new(false),
        total: AtomicI64::new(0),
        skipped: AtomicI64::new(0),
        gpu_refs: AtomicI64::new(0),
        raw_active: AtomicBool::new(false),
        wakes: AtomicU64::new(0),
        factory: options
            .scaler_factory
            .clone()
            .unwrap_or_else(default_scaler_factory),
        log: options.log_sink.clone(),
        thread: Mutex::new(None),
        worker_tid: Mutex::new(None),
        handles: AtomicUsize::new(1),
    });

    // R04: the worker thread exists and waits.
    let worker_shared = Arc::clone(&shared);
    let handle = std::thread::Builder::new()
        .name("video-io: video thread".to_owned())
        .spawn(move || {
            *worker_shared
                .worker_tid
                .lock()
                .unwrap_or_else(|e| e.into_inner()) = Some(std::thread::current().id());
            worker(worker_shared)
        })
        .expect("spawn the video-io worker thread");
    *shared.thread.lock().unwrap_or_else(|e| e.into_inner()) = Some(handle);

    Ok(VideoOutput {
        shared,
        child: false,
        info: stored,
        frame_time,
    })
}

/// C `video_thread` (R20): `loop { wait for a wake token; if stop -> exit;
/// while !stop && !pass(): total += 1; total += 1 }`. Each wake processes
/// exactly one *frame* (all of its `count` passes) and adds one to `total`
/// per pass (including the final one — the trailing `total += 1` runs even
/// when the inner loop was left because of `stop`).
fn worker(video: Arc<Shared>) {
    loop {
        video.sem.wait();
        if video.stop.load(Ordering::SeqCst) {
            break;
        }
        while !video.stop.load(Ordering::SeqCst) && !cur_frame(&video) {
            video.total.fetch_add(1, Ordering::SeqCst);
        }
        video.total.fetch_add(1, Ordering::SeqCst);
        video.wakes.fetch_add(1, Ordering::SeqCst);
    }
}

/// C `video_output_cur_frame` — one *pass* of the worker (R21/R22):
/// deliver `cache[first]` to the inputs, then advance the slot. Returns
/// `complete` (the frame's last pass).
fn cur_frame(video: &Shared) -> bool {
    // ---- phase 1 (C: `data_mutex`, read the slot's `video_data`) ----
    // The slot cannot change between the phases: only this worker's phase
    // 3 advances `first`, and a producer only writes slots it owns (a
    // locked-but-unprocessed slot is not handed out again — R10).
    let slot = {
        let ring = video.data.lock().unwrap_or_else(|e| e.into_inner());
        let first = ring.first;
        let cfi = &ring.cache[first];
        VideoData {
            data: cfi.frame.data.map(|p| p as *const u8),
            linesize: cfi.frame.linesize,
            timestamp: cfi.timestamp,
        }
    };

    // ---- phase 2 (C: `input_mutex` held across the callbacks — the port
    // releases it around each callback, the module docs' Q-1 pattern) ----
    let mut i = 0usize;
    loop {
        let run: Option<(Arc<Input>, VideoData)> = {
            let inputs = video.inputs.lock().unwrap_or_else(|e| e.into_inner());
            // Q-1: the list length is re-read after every callback.
            if i >= inputs.len() {
                break;
            }
            let input = &inputs[i];
            // R21: the explicit divisor counter — post-incremented on every
            // pass of every input, whether or not a callback happens;
            // reset to 0 when it reaches the divisor. (C's `uint32` wraps;
            // `wrapping_add` keeps the port total-safe.)
            let skip = input.counter.get();
            let next = skip.wrapping_add(1);
            input
                .counter
                .set(if next == input.divisor { 0 } else { next });
            if skip != 0 {
                // Not this input's frame: no scaling, no callback — but the
                // counter has advanced (R21).
                i += 1;
                continue;
            }
            // C copies `frame_info->frame` into a per-input local (the
            // scaler must not scribble on the slot's `video_data`).
            Some((Arc::clone(input), slot))
        };
        let Some((input, mut frame)) = run else {
            continue;
        };

        // R21 step 3 / C `scale_video_output`: rotate the conversion buffer
        // **first** (on success *and* failure), scale into it, and on
        // success replace the frame's planes/linesizes with the buffer's
        // (the timestamp is unchanged).
        if let Some(scaler) = &input.scaler {
            let cur = input.cur_frame.get().wrapping_add(1) % MAX_CONVERT_BUFFERS as u32;
            input.cur_frame.set(cur);
            let mut buffer = input.buffers.borrow()[cur as usize];
            let src = VideoFrame {
                data: frame.data.map(|p| p as *mut u8),
                linesize: frame.linesize,
            };
            match scaler
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .scale(&mut buffer, &src)
            {
                ScalerStatus::Success => {
                    input.buffers.borrow_mut()[cur as usize] = buffer;
                    frame.data = buffer.data.map(|p| p as *const u8);
                    frame.linesize = buffer.linesize;
                }
                // R21: log WARNING and skip this input's callback for this
                // frame (the buffer index has advanced anyway).
                _ => {
                    video.log(LogLevel::Warning, "video-io: Could not scale frame!");
                    i += 1;
                    continue;
                }
            }
        }

        // R39: the callback runs on the worker thread, outside the `input`
        // lock (the module docs' deviation — Q-1 re-reads still hold).
        (input.callback)(input.param, &mut frame);
        i += 1;
    }

    // ---- phase 3 (C: `data_mutex`, advance the slot — R22) ----
    let mut ring = video.data.lock().unwrap_or_else(|e| e.into_inner());
    let first = ring.first;
    let cfi = &mut ring.cache[first];
    cfi.timestamp = cfi.timestamp.wrapping_add(video.frame_time);
    // C `int` wraps (out-of-contract `count <= 0` never completes — the
    // reference spins until stop; `wrapping_sub` keeps the port total).
    cfi.count = cfi.count.wrapping_sub(1);
    let complete = cfi.count == 0;
    let skipped = cfi.skipped > 0;
    if complete {
        // R22: `first = (first + 1) % N` (N == 0 is unreachable — a wake
        // implies a successful unlock, which implies `cache_size >= 1`);
        // `avail += 1; if avail == N { last = first }`.
        if ring.cache_size > 0 {
            ring.first = (ring.first + 1) % ring.cache_size;
        }
        ring.available += 1;
        if ring.available == ring.cache_size {
            ring.last = ring.first;
        }
    } else if skipped {
        // R22/R23: burn one fold-in repeat per non-final pass.
        cfi.skipped -= 1;
        video.skipped.fetch_add(1, Ordering::SeqCst);
    }
    complete
}

/// The frame handed out by [`VideoOutput::lock_frame`]: the slot's plane
/// pointers and linesizes (C `memcpy(frame, &cfi->frame,
/// sizeof(*frame))` — 96 bytes, `struct video_frame`: **not** the
/// timestamp, R10). The producer writes its pixels through `data[i]` into
/// the slot's stable allocation (they live for the output's lifetime).
#[derive(Debug, Clone, Copy)]
pub struct LockedFrame {
    /// C `uint8_t *data[MAX_AV_PLANES]` — write the frame's pixels here.
    pub data: [*mut u8; MAX_AV_PLANES],
    /// C `uint32_t linesize[MAX_AV_PLANES]` — bytes per row.
    pub linesize: [u32; MAX_AV_PLANES],
}

/// C `match_range` (R34): `DEFAULT` and `PARTIAL` are the same — only
/// `FULL` vs not-`FULL` matters.
fn match_range(a: VideoRangeType, b: VideoRangeType) -> bool {
    (a == VideoRangeType::Full) == (b == VideoRangeType::Full)
}

/// C `collapse_space` (R34): `SRGB` → `709`, `2100_HLG` → `2100_PQ`,
/// others identity.
fn collapse_space(cs: VideoColorspace) -> VideoColorspace {
    match cs {
        VideoColorspace::Srgb => VideoColorspace::Cs709,
        VideoColorspace::Cs2100Hlg => VideoColorspace::Cs2100Pq,
        other => other,
    }
}

/// C `match_space` (R34): `DEFAULT` matches anything; otherwise the
/// collapsed spaces must be equal.
fn match_space(a: VideoColorspace, b: VideoColorspace) -> bool {
    a == VideoColorspace::Default
        || b == VideoColorspace::Default
        || collapse_space(a) == collapse_space(b)
}

impl VideoOutput {
    /// The handle's own `info` copy (R51: `get_info` is one of the two
    /// functions that do **not** map to the root — a child shows its
    /// multiplied `fps_den`, Q-4/vector `video_child`).
    #[must_use]
    pub fn info(&self) -> &VideoOutputInfo {
        &self.info
    }

    /// C `video_output_get_frame_time` (R51: the other non-root-mapping
    /// function — a child returns its **unscaled** copy, Q-4).
    #[must_use]
    pub fn frame_time(&self) -> u64 {
        self.frame_time
    }

    /// C `video_output_get_format` (R51: the **root's** format).
    #[must_use]
    pub fn format(&self) -> VideoFormat {
        self.shared.info.format
    }

    /// C `video_output_get_width` (R51: the root's).
    #[must_use]
    pub fn width(&self) -> u32 {
        self.shared.info.width
    }

    /// C `video_output_get_height` (R51: the root's).
    #[must_use]
    pub fn height(&self) -> u32 {
        self.shared.info.height
    }

    /// C `video_output_get_frame_rate` (R05/R51: `(double)fps_num /
    /// (double)fps_den` of the **root** — a child reports the root's rate,
    /// Q-4).
    #[must_use]
    pub fn frame_rate(&self) -> f64 {
        let info = &self.shared.info;
        f64::from(info.fps_num) / f64::from(info.fps_den)
    }

    /// C `video_output_active` (R38: the root's `raw_active` — not affected
    /// by texture encoders, not cleared by `stop`).
    #[must_use]
    pub fn active(&self) -> bool {
        self.shared.raw_active.load(Ordering::SeqCst)
    }

    /// C `video_output_stopped` (R60: the root's `stop`; `NULL` → `true`
    /// has no Rust counterpart).
    #[must_use]
    pub fn stopped(&self) -> bool {
        self.shared.stop.load(Ordering::SeqCst)
    }

    /// C `video_output_get_skipped_frames` (R06: the C `long` truncated to
    /// `u32`; D-2's NULL → 0 has no Rust counterpart).
    #[must_use]
    pub fn skipped_frames(&self) -> u32 {
        self.shared.skipped.load(Ordering::SeqCst) as u32
    }

    /// C `video_output_get_total_frames` (R06: truncated to `u32`).
    #[must_use]
    pub fn total_frames(&self) -> u32 {
        self.shared.total.load(Ordering::SeqCst) as u32
    }

    /// C `video_output_connect` (R30: `connect2` with divisor 1).
    pub fn connect(
        &self,
        conversion: Option<&VideoScaleInfo>,
        callback: VideoOutputCallback,
        param: usize,
    ) -> bool {
        self.connect2(conversion, 1, callback, param)
    }

    /// C `video_output_connect2` (R30–R36): register an input.
    ///
    /// Identity is `(callback, param)` (R30); a duplicate returns `false`
    /// with no state change (R32). `divisor == 0` returns `false` (R31;
    /// D-1's NULL-video crash has no Rust counterpart). The conversion
    /// follows R33 (`None` → the output's info; otherwise a copy with only
    /// `width`/`height` defaulted from 0 — format/range/colorspace are
    /// **never** defaulted, Q-10); a scaler is created per R34/R35
    /// (`FAST_BILINEAR`, three conversion buffers) when needed. On success
    /// the input is appended (order preserved); the **first** input resets
    /// the counters when `gpu_refs == 0` (R36 — even after a `stop`, Q-7)
    /// and sets `raw_active`.
    ///
    /// Acts on the **root** of the handle (R31/R51).
    pub fn connect2(
        &self,
        conversion: Option<&VideoScaleInfo>,
        divisor: u32,
        callback: VideoOutputCallback,
        param: usize,
    ) -> bool {
        // R31 (D-1: the reference dereferences NULL here — required
        // `false`; a Rust handle is never NULL).
        if divisor == 0 {
            return false;
        }

        let video = &self.shared;
        let mut inputs = video.inputs.lock().unwrap_or_else(|e| e.into_inner());

        // R30/R32: identity `(callback, param)`; C compares the function
        // pointers by address — `fn_addr_eq` is the same address
        // comparison (spec S-044 §9). A duplicate changes nothing.
        if inputs
            .iter()
            .any(|input| std::ptr::fn_addr_eq(input.callback, callback) && input.param == param)
        {
            return false;
        }

        // R33: the conversion. `None` → the output's info; otherwise a
        // copy with only width/height defaulted from 0 — format, range and
        // colorspace are **never** defaulted (format 0/NONE is simply a
        // different format — Q-10).
        let conv = match conversion {
            None => VideoScaleInfo {
                format: video.info.format,
                width: video.info.width,
                height: video.info.height,
                range: video.info.range,
                colorspace: video.info.colorspace,
            },
            Some(c) => {
                let mut c = *c;
                if c.width == 0 {
                    c.width = video.info.width;
                }
                if c.height == 0 {
                    c.height = video.info.height;
                }
                c
            }
        };

        let mut input = Input {
            callback,
            param,
            divisor,
            counter: Cell::new(0),
            cur_frame: Cell::new(0),
            scaler: None,
            buffers: std::cell::RefCell::new([VideoFrame::default(); MAX_CONVERT_BUFFERS]),
        };

        // R34: a scaler is needed iff geometry/format/range/colorspace
        // differ.
        let needs_scaler = conv.width != video.info.width
            || conv.height != video.info.height
            || conv.format != video.info.format
            || !match_range(conv.range, video.info.range)
            || !match_space(conv.colorspace, video.info.colorspace);

        if needs_scaler {
            // R35: `(dst = conv, src = {out…}, FAST_BILINEAR)`.
            let src = VideoScaleInfo {
                format: video.info.format,
                width: video.info.width,
                height: video.info.height,
                range: video.info.range,
                colorspace: video.info.colorspace,
            };
            match (video.factory)(&conv, &src, VideoScaleType::FastBilinear) {
                Ok(scaler) => input.scaler = Some(scaler),
                // Q-10: the scaler layer rejects a NONE conversion.
                Err(ScalerStatus::BadConversion) => {
                    video.log(
                        LogLevel::Error,
                        "video_input_init: Bad scale conversion type",
                    );
                    return false;
                }
                Err(_) => {
                    video.log(LogLevel::Error, "video_input_init: Failed to create scaler");
                    return false;
                }
            }
            // R35: three conversion buffers for the conversion geometry
            // (S-013 `video_frame_init`). D-1 deviation: C aborts the
            // allocator on a zero-size frame here; the port fails the
            // connect with the generic ERROR (unreachable for a real
            // scaler — NONE is rejected above — only a fake that accepts
            // NONE reaches it).
            for buffer in input.buffers.get_mut().iter_mut() {
                if video_frame_init(buffer, conv.format as i32, conv.width, conv.height).is_err() {
                    video.log(LogLevel::Error, "video_input_init: Failed to create scaler");
                    return false;
                }
            }
        }

        // R36: append (order preserved); the first input resets the
        // counters when no texture encoder is registered (even after a
        // stop — Q-7) and activates the raw path.
        if inputs.is_empty() {
            if video.gpu_refs.load(Ordering::SeqCst) == 0 {
                video.total.store(0, Ordering::SeqCst);
                video.skipped.store(0, Ordering::SeqCst);
            }
            video.raw_active.store(true, Ordering::SeqCst);
        }
        inputs.push(Arc::new(input));
        true
    }

    /// C `video_output_disconnect` (R37: `disconnect2` with the result
    /// dropped).
    pub fn disconnect(&self, callback: VideoOutputCallback, param: usize) {
        let _ = self.disconnect2(callback, param);
    }

    /// C `video_output_disconnect2` (R37): remove the input with identity
    /// `(callback, param)`; `false` when unknown. Later inputs shift down
    /// (order preserved). When the list becomes empty: `raw_active = false`
    /// and, when `gpu_refs == 0`, *log_skipped* (R43).
    ///
    /// Acts on the **root** (R51). The input's scaler/buffers are released
    /// when the last reference drops — an in-flight pass holds one, so the
    /// free is deferred until that pass ends (C blocks the disconnect on
    /// the recursive `input_mutex` instead; the module docs' deviation —
    /// the only observable difference is when the scaler's destroy log
    /// lands).
    pub fn disconnect2(&self, callback: VideoOutputCallback, param: usize) -> bool {
        let video = &self.shared;
        let mut inputs = video.inputs.lock().unwrap_or_else(|e| e.into_inner());
        let Some(idx) = inputs.iter().position(|input| {
            std::ptr::fn_addr_eq(input.callback, callback) && input.param == param
        }) else {
            return false;
        };
        inputs.remove(idx);
        if inputs.is_empty() {
            video.raw_active.store(false, Ordering::SeqCst);
            if video.gpu_refs.load(Ordering::SeqCst) == 0 {
                log_skipped(video);
            }
        }
        true
    }

    /// C `video_output_unlock_frame` (R11): `avail -= 1` and wake the
    /// worker once. **Must only be called after a successful
    /// [`lock_frame`](VideoOutput::lock_frame)** (out-of-contract use is
    /// unspecified — §11; the C `size_t` wraps, the port mirrors with
    /// `wrapping_sub`). The post happens after the `data` lock is released
    /// (C posts under it — unobservable: the worker re-acquires the `data`
    /// lock for its phase 1 either way).
    pub fn unlock_frame(&self) {
        {
            let mut ring = self.shared.data.lock().unwrap_or_else(|e| e.into_inner());
            ring.available = ring.available.wrapping_sub(1);
        }
        self.shared.sem.post();
    }

    /// C `video_output_stop` (R60): idempotent — the first call sets
    /// `stop`, wakes the worker and joins it; later calls do nothing.
    /// Frames locked/unlocked afterwards stay in the ring unprocessed
    /// (R61); `active` is unchanged.
    ///
    /// Out of precondition (§7): stopping from within an input callback
    /// would join the caller's own thread (C: `pthread_join(self)` →
    /// `EDEADLK`; the port panics on the self-join).
    pub fn stop(&self) {
        let video = &self.shared;
        if !video.stop.swap(true, Ordering::SeqCst) {
            video.sem.post();
            // Out of precondition (§7): stopping from within the worker's
            // own callback. C's `pthread_join(self)` fails with `EDEADLK`;
            // the port skips the join (the `stop` flag + posted token
            // still end the worker) instead of panicking on the self-join.
            let from_worker = video
                .worker_tid
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .is_some_and(|tid| tid == std::thread::current().id());
            if !from_worker {
                let handle = video
                    .thread
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .take();
                if let Some(handle) = handle {
                    // A panicking worker (e.g. a test callback) must not
                    // poison the join — the thread already died.
                    let _ = handle.join();
                }
            }
        }
    }

    /// C `video_output_inc_texture_frames` (R40: the **root's** `total +=
    /// 1`; D-3's NULL crash has no Rust counterpart).
    pub fn inc_texture_frames(&self) {
        self.shared.total.fetch_add(1, Ordering::SeqCst);
    }

    /// C `video_output_inc_texture_skipped_frames` (R40: the root's
    /// `skipped += 1`).
    pub fn inc_texture_skipped_frames(&self) {
        self.shared.skipped.fetch_add(1, Ordering::SeqCst);
    }

    /// C `video_output_inc_texture_encoders` (R41: `gpu_refs += 1`; when
    /// the new value is 1 and no raw input is connected, reset the
    /// counters).
    pub fn inc_texture_encoders(&self) {
        let video = &self.shared;
        let prev = video.gpu_refs.fetch_add(1, Ordering::SeqCst);
        if prev == 0 && !video.raw_active.load(Ordering::SeqCst) {
            video.total.store(0, Ordering::SeqCst);
            video.skipped.store(0, Ordering::SeqCst);
        }
    }

    /// C `video_output_dec_texture_encoders` (R42: `gpu_refs -= 1`; when
    /// the new value is 0 and no raw input is connected, *log_skipped*).
    pub fn dec_texture_encoders(&self) {
        let video = &self.shared;
        let prev = video.gpu_refs.fetch_sub(1, Ordering::SeqCst);
        if prev == 1 && !video.raw_active.load(Ordering::SeqCst) {
            log_skipped(video);
        }
    }

    /// C `video_output_create_with_frame_rate_divisor` (R50): a shallow
    /// child with `info.fps_den *= divisor` (the `frame_time` copy stays
    /// **unscaled** — Q-4) and `parent = self`; `None` for `divisor` 0 or
    /// 1 (and for a NULL handle in C — no Rust counterpart).
    ///
    /// Every other operation on the child maps to the **root** (R51):
    /// inputs, ring, counters, `stop`, active state are shared; only
    /// [`info`](VideoOutput::info) and [`frame_time`](VideoOutput::frame_time)
    /// read the child's copies.
    #[must_use]
    pub fn create_with_frame_rate_divisor(&self, divisor: u32) -> Option<VideoOutput> {
        if divisor == 0 || divisor == 1 {
            return None;
        }
        // R50: a shallow copy of the handle's own info/frame_time with the
        // multiplied `fps_den` (C `uint32` wraps — `wrapping_mul`).
        let mut info = self.info.clone();
        info.fps_den = info.fps_den.wrapping_mul(divisor);
        Some(VideoOutput {
            shared: Arc::clone(&self.shared),
            child: true,
            info,
            frame_time: self.frame_time,
        })
    }

    /// The completed-wake counter (the conformance seam, §9: "for video,
    /// `unlock_frame` followed by *wait until the worker finished that
    /// wake*").
    #[must_use]
    pub fn wake_count(&self) -> u64 {
        self.shared.wakes.load(Ordering::SeqCst)
    }

    /// Wait (bounded) until [`wake_count`](VideoOutput::wake_count) reaches
    /// `target` — the C runner's `vwait n`. Returns `false` on timeout;
    /// callers (tests) should panic on `false` (fail fast, never park —
    /// the P2-08 hard-won lesson).
    pub fn wait_for_wakes(&self, target: u64, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        loop {
            if self.shared.wakes.load(Ordering::SeqCst) >= target {
                return true;
            }
            if Instant::now() >= deadline {
                return false;
            }
            std::thread::yield_now();
        }
    }

    /// Test seam (P2-12 rt-audit): the **worker thread's id**.
    ///
    /// The worker registers it as its first action, before entering the
    /// wake loop — so a test that has waited for one wake
    /// ([`wait_for_wakes`](VideoOutput::wait_for_wakes)) always sees
    /// `Some`; `None` only while the worker has not started yet. The
    /// P2-12 harness (`tests/rt_audit.rs`) gates its allocation window
    /// on this id: the worker thread is the audited RT thread.
    #[must_use]
    pub fn worker_thread_id(&self) -> Option<std::thread::ThreadId> {
        // ThreadId is Copy — copy it out of the guard.
        *self
            .shared
            .worker_tid
            .lock()
            .unwrap_or_else(|e| e.into_inner())
    }

    /// `true` for a frame-rate-divisor child handle (R50).
    #[must_use]
    pub fn is_child(&self) -> bool {
        self.child
    }
}

/// C `log_skipped` (R43/Q-7): when `skipped != 0`, INFO
/// `Video stopped, number of skipped frames due to encoding lag:
/// %ld/%ld (%0.1f%%)` — the percentage is a `double` from the `long`
/// counters: `total == 0` prints `inf`, the value may exceed 100
/// (`2/1 (200.0%)`, vector `video_log_edge`). Rust's `{:.1}` prints
/// `inf` for `f64::INFINITY` exactly like C's `%f` (no zero-padding
/// difference for these values).
fn log_skipped(video: &Shared) {
    let skipped = video.skipped.load(Ordering::SeqCst);
    let total = video.total.load(Ordering::SeqCst);
    if skipped == 0 {
        return;
    }
    let percentage = skipped as f64 / total as f64 * 100.0;
    video.log(
        LogLevel::Info,
        &format!(
            "Video stopped, number of skipped frames due to encoding lag: {skipped}/{total} ({percentage:.1}%)"
        ),
    );
}

impl Clone for VideoOutput {
    /// A cheap handle clone (C passes the pointer around): a **root**
    /// clone shares the root state and counts as a live handle — dropping
    /// it never stops the worker while another handle lives (the `Drop`
    /// rule below). A **child** clone is neutral on both sides: `handles`
    /// counts **root** handles only — child handles never increment it
    /// ([`create_with_frame_rate_divisor`](VideoOutput::create_with_frame_rate_divisor)
    /// does not either) — so cloning/dropping a child can never strand the
    /// count and the last root drop still stops the worker (R62).
    fn clone(&self) -> Self {
        // Mirror the `Drop` rule's `!self.child` guard: an unconditional
        // increment here would leak one count per child clone (the child's
        // drop never decrements) and the last root handle's `fetch_sub`
        // would never reach 1 — the worker would park in `sem.wait()`
        // forever, leaking its `Arc<Shared>` (ring frames, inputs,
        // semaphore) and the OS thread.
        if !self.child {
            self.shared.handles.fetch_add(1, Ordering::SeqCst);
        }
        Self {
            shared: Arc::clone(&self.shared),
            child: self.child,
            info: self.info.clone(),
            frame_time: self.frame_time,
        }
    }
}

impl std::fmt::Debug for VideoOutput {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VideoOutput")
            .field("info", &self.info)
            .field("frame_time", &self.frame_time)
            .field("child", &self.child)
            .finish()
    }
}

impl Drop for VideoOutput {
    /// A root handle's drop stops and joins the worker (the C `close`
    /// minus the explicit frees — the `Arc`s release the inputs, the ring
    /// frames and the semaphore; R62). A child handle's drop is the C
    /// `video_output_free_frame_rate_divisor` (R52): nothing to do beyond
    /// releasing the handle's copies — the worker keeps running until the
    /// root handle drops or `stop` is called.
    ///
    /// **Clone rule:** clones are cheap handles (C passes the pointer
    /// around); the worker stops when the **last** root handle drops —
    /// dropping one clone while another handle lives changes nothing (the
    /// self-join guard in [`stop`](VideoOutput::stop) keeps even an
    /// out-of-contract stop-from-callback from aborting the process).
    fn drop(&mut self) {
        if !self.child && self.shared.handles.fetch_sub(1, Ordering::SeqCst) == 1 {
            self.stop();
        }
    }
}

impl VideoOutput {
    /// C `video_output_lock_frame` (R10): hand out the next free slot (or
    /// fold the frame into the newest slot when the ring is exhausted —
    /// R23).
    ///
    /// `count >= 1` is a precondition (out-of-contract use is unspecified —
    /// §11: a `count <= 0` frame never completes and the reference spins).
    /// On success the returned [`LockedFrame`] carries the slot's plane
    /// pointers (write through them) and linesizes — **not** the timestamp
    /// (C's 96-byte `memcpy`, R10). Returns `None` when the ring is
    /// exhausted (`avail == 0`): the frame's `count` is folded into the
    /// newest slot as extra repeats **and** as `skipped` (R23, vector
    /// `video_lag`).
    ///
    /// Acts on the **root** (R51).
    pub fn lock_frame(&self, count: i32, timestamp: u64) -> Option<LockedFrame> {
        let mut ring = self.shared.data.lock().unwrap_or_else(|e| e.into_inner());
        if ring.available == 0 {
            // R23: fold into the newest slot (physical slot 0 when
            // `cache_size == 0` — C's fixed array, vector `video_cache0`).
            let last = ring.last;
            let cfi = &mut ring.cache[last];
            cfi.count = cfi.count.wrapping_add(count);
            cfi.skipped = cfi.skipped.wrapping_add(count);
            return None;
        }
        if ring.available != ring.cache_size {
            ring.last = if ring.last + 1 == ring.cache_size {
                0
            } else {
                ring.last + 1
            };
        }
        let last = ring.last;
        let cfi = &mut ring.cache[last];
        cfi.timestamp = timestamp;
        cfi.count = count;
        cfi.skipped = 0;
        Some(LockedFrame {
            data: cfi.frame.data,
            linesize: cfi.frame.linesize,
        })
    }
}

// --------------------------------------------------------------------------
// Tests — the avio `video_*` vectors pinned inline (the P2-08 pattern: the
// module's unit tests drive the production code through the injected seams;
// the cross-thread lock discipline is model-checked by
// `tests/video_output_loom.rs`, the done-when scenarios live in
// `tests/video_output_thread.rs`).
//
// Test-shared state follows the P2-08 `SCEN` pattern: one global scenario
// slot behind a serialising guard (nextest runs each test in its own
// process; the guard additionally serialises the scenario tests within a
// process). Callbacks, the factory and the log sink all read it.
// --------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::MutexGuard;

    /// The allocation-counting harness (the P2-08 `CountingAlloc`
    /// pattern), hardened for **shared-process** `cargo test --tests`
    /// runs. The naive form (a process-global alloc−dealloc counter)
    /// counts *every* thread's allocations while the window is open — and
    /// under `cargo test` the other lib tests run in parallel in the same
    /// process, so their straddling allocations/frees corrupt the count
    /// (the `left: 3` flake). Two rules make the window exact:
    ///
    /// 1. **Only the counting thread's allocations count** — a window is
    ///    opened by one thread (token [`WINDOW`], mirrored in the
    ///    thread-local [`MY_WINDOW`]); every other thread's allocations
    ///    are invisible to it.
    /// 2. **A free of a counted block counts wherever it happens** — the
    ///    worker thread frees the blocks `open`/`connect` allocated on
    ///    the test thread when the handle drops (R62's very frees), so
    ///    each counted block's pointer is recorded in [`OWNED`] and its
    ///    free — on any thread — removes it. The live count is
    ///    `OWNED.len()`.
    ///
    /// Together: `live` = the blocks the counting thread allocated inside
    /// the window that had not been freed (by anyone) when it closed —
    /// 0 proves the window's allocations were all released (R62), while
    /// parallel tests' allocations can neither add to nor mask it.
    pub struct CountingAlloc;

    /// The open window's token (0 = no window; tokens are 1-based and
    /// unique per window, so a stale read can never match a live window).
    static WINDOW: AtomicU64 = AtomicU64::new(0);
    static NEXT_TOKEN: AtomicU64 = AtomicU64::new(0);
    // The thread that opened the window (0 = not the window thread).
    thread_local! {
        static MY_WINDOW: Cell<u64> = const { Cell::new(0) };
    }

    /// The counted blocks: pointers allocated on the counting thread while
    /// the window is open. A `dealloc` of one of these — on **any** thread
    /// — removes it (that is the live-count decrement). The lock guards
    /// short, allocation-free critical sections only (`position`/`remove`
    /// never allocate; the Vec is pre-reserved when the window opens, so
    /// `push` never grows either — a growing `push` would re-enter the
    /// allocator while the lock is held and deadlock).
    static OWNED: Mutex<Vec<usize>> = Mutex::new(Vec::new());

    /// Serialises [`count_live`] windows crate-wide (there is one
    /// counting test today; this makes "one window at a time" a guarantee
    /// rather than a hope — two overlapping windows would otherwise
    /// overwrite each other's token).
    static WINDOW_LOCK: Mutex<()> = Mutex::new(());

    // SAFETY: the impl only forwards to `System` (the platform allocator,
    // which fulfils the `GlobalAlloc` contract) and performs atomic/lock
    // updates that never allocate or fail (see [`OWNED`]).
    unsafe impl std::alloc::GlobalAlloc for CountingAlloc {
        unsafe fn alloc(&self, layout: std::alloc::Layout) -> *mut u8 {
            // SAFETY: delegating to the platform allocator.
            let ptr = unsafe { std::alloc::System.alloc(layout) };
            let window = WINDOW.load(Ordering::Relaxed);
            if !ptr.is_null() && window != 0 && MY_WINDOW.with(|w| w.get()) == window {
                // This thread's own allocation inside the window: record
                // it so a free on ANY thread decrements the live count.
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

        unsafe fn dealloc(&self, ptr: *mut u8, layout: std::alloc::Layout) {
            if WINDOW.load(Ordering::Relaxed) != 0 {
                let mut owned = OWNED.lock().unwrap_or_else(|e| e.into_inner());
                if let Some(i) = owned.iter().position(|&p| p == ptr as usize) {
                    owned.remove(i);
                }
            }
            // SAFETY: delegating to the platform allocator.
            unsafe { std::alloc::System.dealloc(ptr, layout) }
        }
    }

    #[global_allocator]
    static COUNTING: CountingAlloc = CountingAlloc;

    /// Run `f` with live-block counting enabled; returns the **net** block
    /// count `f` left behind (0 = every block the counting thread
    /// allocated inside the window was freed by the time it closed).
    fn count_live<T>(f: impl FnOnce() -> T) -> (T, usize) {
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

    /// A delivery the input callback observed (the runner's `vcb` line:
    /// param, timestamp, linesize 0, first byte of plane 0).
    #[derive(Debug, Clone, PartialEq, Eq)]
    struct Delivery {
        param: usize,
        ts: u64,
        ls0: u32,
        d0: u8,
    }

    /// The callback hook (the runner's `vhook`: a side effect fired inside
    /// a callback — Q-1/R39). A closure (not a captured handle in `Ctx`)
    /// so no `VideoOutput` clone is ever dropped on the worker thread —
    /// a clone dropped there would stop the worker (the `Drop`-as-`close`
    /// caveat on the handle).
    type Hook = Arc<dyn Fn(usize) + Send + Sync>;

    /// The scaler factory's behaviour (the runner's `scaler create
    /// ok|bad|fail`).
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum ScalerMode {
        Ok,
        Bad,
        Fail,
    }

    /// The per-test scenario (the P2-08 `Scenario` slot).
    struct Ctx {
        /// The delivery log (the runner's `vcb` lines, in order).
        delivered: Vec<Delivery>,
        /// The `blog` lines (level, text) — the R35/R21/R43 sites.
        logs: Vec<(LogLevel, String)>,
        /// The gate (the runner's `vgate`/`venter`/`vrelease`): the
        /// callback with `param == gated_param` blocks inside the worker
        /// until released (encoder-lag simulation, R23).
        gate: Option<Arc<Gate>>,
        gated_param: usize,
        /// The callback hook (runs with the callback's param).
        hook: Option<Hook>,
        /// The param the hook is attached to (the runner's `vhook cb
        /// PARAM` — the hook fires only for this input's callback).
        hook_param: usize,
        /// The factory behaviour.
        scaler_mode: ScalerMode,
        /// Whether `scale()` returns `Failed` (the runner's `scaler scale
        /// fail` — the R21 WARNING path).
        scale_fail: bool,
        /// The scaler creation arguments (dst, src, flags) in order — the
        /// runner's `scaler create dst=(…) src=(…) type=(…)` lines.
        creations: Vec<(VideoScaleInfo, VideoScaleInfo, VideoScaleType)>,
        /// The total `scale()` call count.
        scales: u64,
        /// The scaler-destroy count (the runner's `scaler destroy` line —
        /// `video_scale` pins `scales=5` at destroy).
        destroys: u64,
    }

    impl Ctx {
        fn new() -> Self {
            Self {
                delivered: Vec::new(),
                logs: Vec::new(),
                gate: None,
                gated_param: usize::MAX,
                hook: None,
                hook_param: usize::MAX,
                scaler_mode: ScalerMode::Ok,
                scale_fail: false,
                creations: Vec::new(),
                scales: 0,
                destroys: 0,
            }
        }
    }

    static SCENARIO_LOCK: Mutex<()> = Mutex::new(());
    static SCEN: Mutex<Option<Ctx>> = Mutex::new(None);

    /// The serialising guard — held for the whole scenario test (the P2-08
    /// `install_scenario` pattern).
    fn install(ctx: Ctx) -> MutexGuard<'static, ()> {
        let lock = SCENARIO_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        *SCEN.lock().unwrap_or_else(|e| e.into_inner()) = Some(ctx);
        lock
    }

    fn clear_scenario() {
        *SCEN.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }

    fn scen<T>(f: impl FnOnce(&mut Ctx) -> T) -> T {
        let mut guard = SCEN.lock().unwrap_or_else(|e| e.into_inner());
        f(guard.as_mut().expect("scenario installed"))
    }

    /// The gate: the gated callback blocks until released; `wait_entered`
    /// is the runner's `venter` (the worker has entered the callback).
    struct Gate {
        st: Mutex<GateState>,
        cv: Condvar,
    }

    #[derive(Default)]
    struct GateState {
        entered: bool,
        released: bool,
    }

    impl Gate {
        fn new() -> Arc<Self> {
            Arc::new(Self {
                st: Mutex::new(GateState::default()),
                cv: Condvar::new(),
            })
        }

        fn block(&self) {
            let mut st = self.st.lock().unwrap_or_else(|e| e.into_inner());
            st.entered = true;
            self.cv.notify_all();
            while !st.released {
                st = self.cv.wait(st).unwrap_or_else(|e| e.into_inner());
            }
        }

        fn release(&self) {
            let mut st = self.st.lock().unwrap_or_else(|e| e.into_inner());
            st.released = true;
            self.cv.notify_all();
        }

        fn wait_entered(&self, timeout: Duration) -> bool {
            let deadline = Instant::now() + timeout;
            loop {
                if self.st.lock().unwrap_or_else(|e| e.into_inner()).entered {
                    return true;
                }
                if Instant::now() >= deadline {
                    return false;
                }
                std::thread::yield_now();
            }
        }
    }

    /// The panic-safe guard (the P2-08 `Gated` pattern — hard-won lesson
    /// 2): on unwind it releases the gate **first** (so a worker parked
    /// inside the gated callback can finish) and then stops + joins the
    /// worker. A panicking test fails fast; it can never park the worker
    /// and hang the `join`.
    struct Gated {
        out: VideoOutput,
        gate: Arc<Gate>,
    }

    impl Gated {
        fn close(&self) {
            self.gate.release();
            self.out.stop();
        }
    }

    impl Drop for Gated {
        fn drop(&mut self) {
            self.close();
        }
    }

    /// The fake scaler (the runner's logging fake): counts its calls,
    /// optionally fails, and writes a marker byte into every plane so the
    /// delivered frame's provenance (cache slot vs conversion buffer) is
    /// observable.
    struct RecordingScaler;

    impl Drop for RecordingScaler {
        fn drop(&mut self) {
            // The runner's `scaler destroy` line (`video_scale`: the
            // disconnect destroys the scaler). A destroy can land after
            // the scenario was cleared — the output's own drop at test
            // end frees the remaining inputs' scalers — so record it
            // only while a scenario is alive; never panic from a drop (a
            // drop during unwind must not abort the process).
            if let Ok(mut guard) = SCEN.try_lock()
                && let Some(ctx) = guard.as_mut()
            {
                ctx.destroys += 1;
            }
        }
    }

    impl Scaler for RecordingScaler {
        fn scale(&mut self, dst: &mut VideoFrame, _src: &VideoFrame) -> ScalerStatus {
            // The runner's `scaler scale fail|ok` toggles between frames
            // (a global, like the runner's fake — `video_scale` fails one
            // frame and succeeds the next **on the same scaler**), so the
            // failure mode is read per call, not captured at creation.
            let fail = scen(|c| {
                c.scales += 1;
                c.scale_fail
            });
            if fail {
                return ScalerStatus::Failed;
            }
            for plane in dst.data.iter_mut() {
                if plane.is_null() {
                    continue;
                }
                // SAFETY: `dst` is one of the input's three conversion
                // buffers, allocated by `video_frame_init` for the
                // conversion geometry at connect (R35) — every non-NULL
                // plane has linesize ≥ 1, so the first byte exists.
                unsafe {
                    **plane = 0xAB;
                }
            }
            ScalerStatus::Success
        }
    }

    /// The factory (the runner's `scaler create` fake): logs the creation
    /// arguments and honours the scenario mode.
    fn make_factory() -> ScalerFactory {
        Arc::new(|dst, src, flags| {
            let mode = scen(|c| {
                c.creations.push((*dst, *src, flags));
                c.scaler_mode
            });
            match mode {
                ScalerMode::Ok => Ok(Arc::new(Mutex::new(RecordingScaler))),
                ScalerMode::Bad => Err(ScalerStatus::BadConversion),
                ScalerMode::Fail => Err(ScalerStatus::Failed),
            }
        })
    }

    /// The `blog` sink (collects into the scenario).
    fn make_log_sink() -> LogSink {
        Arc::new(|level, msg| {
            scen(|c| c.logs.push((level, msg.to_owned())));
        })
    }

    /// The scenario callback (identity `(rec_cb, param)` — the runner's
    /// `vcb a param=…` line): records the delivery, then blocks on the
    /// gate if this param is the gated one, then fires the hook.
    extern "C" fn rec_cb(param: usize, data: &mut VideoData) {
        let d0 = if data.data[0].is_null() {
            0
        } else {
            // SAFETY: the plane pointer comes from a frame initialised for
            // a non-NONE format (the cache slot or a conversion buffer,
            // R03/R35) — plane 0 has linesize[0] ≥ 1 bytes; a NONE-format
            // output never delivers (its planes are NULL, guarded above).
            unsafe { *data.data[0] }
        };
        let (gate, gated, hook) = {
            let mut guard = SCEN.lock().unwrap_or_else(|e| e.into_inner());
            let Some(ctx) = guard.as_mut() else {
                return;
            };
            ctx.delivered.push(Delivery {
                param,
                ts: data.timestamp,
                ls0: data.linesize[0],
                d0,
            });
            (
                ctx.gate.clone(),
                ctx.gated_param == param,
                // The runner's `vhook cb PARAM`: the hook belongs to one
                // input's callback only.
                (ctx.hook_param == param)
                    .then(|| ctx.hook.clone())
                    .flatten(),
            )
        };
        if gated && let Some(gate) = &gate {
            gate.block();
        }
        // The hook runs outside the scenario lock (it may call back into
        // the output — Q-1).
        if let Some(hook) = &hook {
            hook(param);
        }
    }

    /// A distinct callback (the runner's `vcb b`) — identity by function.
    extern "C" fn other_cb(_param: usize, _data: &mut VideoData) {}

    const WAIT: Duration = Duration::from_secs(10);

    /// The bounded wake wait (the runner's `vwait`): panics on timeout —
    /// fail fast, never park (hard-won lesson 2).
    fn wait_wakes(out: &VideoOutput, n: u64) {
        assert!(
            out.wait_for_wakes(n, WAIT),
            "worker did not finish wake {n} within {WAIT:?}"
        );
    }

    /// Open with the scenario seams installed.
    fn open_scen(cache: usize) -> VideoOutput {
        open(
            &open_info(cache),
            &VideoOutputOptions {
                scaler_factory: Some(make_factory()),
                log_sink: Some(make_log_sink()),
            },
        )
        .expect("valid open")
    }

    /// [`open_scen`] with an explicit output colorspace.
    fn open_with(cache: usize, colorspace: VideoColorspace) -> VideoOutput {
        open(
            &VideoOutputInfo {
                colorspace,
                ..open_info(cache)
            },
            &VideoOutputOptions {
                scaler_factory: Some(make_factory()),
                log_sink: Some(make_log_sink()),
            },
        )
        .expect("valid open")
    }

    /// The base scenario info (I420 30/1 16x8).
    fn open_info(cache: usize) -> VideoOutputInfo {
        VideoOutputInfo {
            name: Some("t".to_owned()),
            format: VideoFormat::I420,
            fps_num: 30,
            fps_den: 1,
            width: 16,
            height: 8,
            cache_size: cache,
            colorspace: VideoColorspace::Cs709,
            range: VideoRangeType::Partial,
        }
    }

    /// The ring state (the runner's `vdump`): first, last, available, and
    /// per physical slot (count, skipped, timestamp).
    fn ring_state(out: &VideoOutput) -> (usize, usize, usize, Vec<(i32, i32, u64)>) {
        let ring = out.shared.data.lock().unwrap_or_else(|e| e.into_inner());
        (
            ring.first,
            ring.last,
            ring.available,
            ring.cache
                .iter()
                .map(|c| (c.count, c.skipped, c.timestamp))
                .collect(),
        )
    }

    fn slot(out: &VideoOutput, i: usize) -> (i32, i32, u64) {
        ring_state(out).3.get(i).copied().unwrap_or((0, 0, 0))
    }

    fn delivered(out_param: usize) -> Vec<Delivery> {
        scen(|c| {
            c.delivered
                .iter()
                .filter(|d| d.param == out_param)
                .cloned()
                .collect()
        })
    }

    fn log_texts() -> Vec<String> {
        scen(|c| c.logs.iter().map(|(_, m)| m.clone()).collect())
    }

    // ------------------------------------------------------------- R01-R06

    /// R01 (vector `video_open` z1–z4): every zero field in
    /// width/height/fps_num/fps_den → `InvalidParam`, nothing created;
    /// format NONE and cache_size 0 are accepted (n1).
    #[test]
    fn open_validates_only_geometry_and_rate() {
        // Take the scenario lock: this test allocates (open spawns a worker),
        // and the process-global counting window in `drop_frees_every_frame_block`
        // must not observe its allocations/frees under shared-process parallel
        // execution (`cargo test`); nextest isolates processes, but the guard
        // makes the count deterministic either way.
        let _serial = SCENARIO_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let base = |f: &dyn Fn(&mut VideoOutputInfo)| {
            let mut info = VideoOutputInfo {
                name: None,
                format: VideoFormat::I420,
                fps_num: 30,
                fps_den: 1,
                width: 16,
                height: 8,
                cache_size: 3,
                colorspace: VideoColorspace::Default,
                range: VideoRangeType::Default,
            };
            f(&mut info);
            info
        };
        for info in [
            base(&mut |i| i.width = 0),
            base(&mut |i| i.height = 0),
            base(&mut |i| i.fps_num = 0),
            base(&mut |i| i.fps_den = 0),
        ] {
            assert!(
                matches!(
                    open(&info, &VideoOutputOptions::default()),
                    Err(VideoOutputInvalidParam)
                ),
                "{info:?}"
            );
        }
        // n1: NONE format + cache 0 opens.
        let n1 = open(
            &VideoOutputInfo {
                format: VideoFormat::None,
                fps_num: 30,
                fps_den: 1,
                width: 16,
                height: 8,
                cache_size: 0,
                ..VideoOutputInfo::default()
            },
            &VideoOutputOptions::default(),
        )
        .expect("NONE/cache0 opens (R01)");
        assert_eq!(n1.format(), VideoFormat::None);
        assert_eq!(n1.info().cache_size, 0);
    }

    /// R02 (vector `video_open` a/c): `frame_time = floor(1e9 * den /
    /// num)` — exact.
    #[test]
    fn frame_time_is_exact_floor() {
        let _serial = SCENARIO_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let ft = |num: u32, den: u32| {
            open(
                &VideoOutputInfo {
                    fps_num: num,
                    fps_den: den,
                    width: 16,
                    height: 8,
                    cache_size: 1,
                    ..VideoOutputInfo::default()
                },
                &VideoOutputOptions::default(),
            )
            .expect("valid")
            .frame_time()
        };
        assert_eq!(ft(30, 1), 33_333_333);
        assert_eq!(ft(30000, 1001), 33_366_666);
        assert_eq!(ft(60, 1), 16_666_666);
        assert_eq!(ft(7, 3), 428_571_428);
    }

    /// R03 (vector `video_open` d/e): `cache_size` > 16 clamps to 16 in
    /// the **stored** info; `avail = N`, `first = last = 0`; the physical
    /// array is always 16 slots.
    #[test]
    fn cache_size_clamps_to_sixteen() {
        let _serial = SCENARIO_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        for requested in [100usize, 16] {
            let out = open_scen(requested);
            assert_eq!(out.info().cache_size, 16);
            let (first, last, avail, cache) = ring_state(&out);
            assert_eq!((first, last, avail), (0, 0, 16));
            assert_eq!(cache.len(), MAX_CACHE_SIZE);
            // The first 16 slots own an allocated frame (I420 16x8:
            // linesize 16, plane heights 8/4/4).
            assert_eq!(cache[0].2, 0);
        }
        // R03: cache_size 0 → avail 0 (every lock fails — `cache0_folds`).
        let out = open_scen(0);
        let (first, last, avail, _) = ring_state(&out);
        assert_eq!((first, last, avail), (0, 0, 0));
    }

    /// R04/R05 (vector `video_open` f/g): a new output has no inputs,
    /// `active = false`, `stopped = false`, counters 0; the getters read
    /// the stored info.
    #[test]
    fn fresh_output_state_and_getters() {
        let _guard = install(Ctx::new());
        let out = open_scen(3);
        assert!(!out.active());
        assert!(!out.stopped());
        assert_eq!(out.skipped_frames(), 0);
        assert_eq!(out.total_frames(), 0);
        assert_eq!(out.format(), VideoFormat::I420);
        assert_eq!((out.width(), out.height()), (16, 8));
        assert_eq!(out.frame_rate(), 30.0);
        assert_eq!(out.frame_time(), 33_333_333);
        assert_eq!(out.info().cache_size, 3);
        assert!(!out.is_child());
        clear_scenario();
    }

    /// R06: the getters truncate the C `long` to `u32` (the D-2 NULL → 0
    /// defect has no Rust counterpart — there is no NULL handle).
    #[test]
    fn counter_getters_truncate_to_u32() {
        let _guard = install(Ctx::new());
        let out = open_scen(1);
        out.shared.total.store((1i64 << 32) + 5, Ordering::SeqCst);
        out.shared.skipped.store((1i64 << 32) + 7, Ordering::SeqCst);
        assert_eq!(out.total_frames(), 5);
        assert_eq!(out.skipped_frames(), 7);
        clear_scenario();
    }

    // ------------------------------------------------------- R10-R25 (ring)

    /// R10–R12 + R24 (vector `video_frames`): with the worker consuming
    /// each frame, N = 3 frames cycle slots 0,1,2,0; every pass advances
    /// the slot timestamp by `frame_time`; a completed frame returns
    /// `avail` to N and re-syncs `last = first`; with **zero** inputs the
    /// loop still counts (R24).
    #[test]
    fn ring_cycles_slots_and_counts_without_inputs() {
        let _guard = install(Ctx::new());
        let out = open_scen(3);
        assert!(out.connect(None, rec_cb, 1));

        let ft = 33_333_333u64;
        for (i, ts) in [1000u64, 2000, 3000, 4000].into_iter().enumerate() {
            let w0 = out.wake_count();
            let locked = out.lock_frame(1, ts).expect("free slot");
            // R10: the producer writes through the handed-out pointers —
            // the runner's FILL (the first byte of plane 0).
            assert!(!locked.data[0].is_null());
            // SAFETY: the slot frame was initialised for I420 16x8 (R03) —
            // plane 0 covers linesize[0] = 16 bytes.
            unsafe {
                *locked.data[0] = 0x11 + i as u8;
            }
            assert_eq!(locked.linesize[0], 16);
            out.unlock_frame();
            wait_wakes(&out, w0 + 1);
        }

        // The delivery log: one callback per frame at the locked timestamp.
        let log = delivered(1);
        assert_eq!(
            log.iter().map(|d| d.ts).collect::<Vec<_>>(),
            vec![1000, 2000, 3000, 4000]
        );
        // The FILL byte reached the callback (the runner's `d0=115a`).
        assert_eq!(log[0].d0, 0x11);
        assert_eq!(log[3].d0, 0x14);

        // R12 + R22: after 4 completed frames first = last = 1, avail = 3.
        let (first, last, avail, cache) = ring_state(&out);
        assert_eq!((first, last, avail), (1, 1, 3));
        // Each slot's timestamp advanced once by frame_time (video_frames:
        // slot0 33337333 = 4000 + ft, slot1 33335333 = 2000 + ft, …).
        assert_eq!(cache[0].2, 4000 + ft);
        assert_eq!(cache[1].2, 2000 + ft);
        assert_eq!(cache[2].2, 3000 + ft);
        assert_eq!(out.total_frames(), 4);
        assert_eq!(out.skipped_frames(), 0);

        // R24: disconnect — the loop still runs and counts.
        out.disconnect(rec_cb, 1);
        assert!(!out.active());
        let w0 = out.wake_count();
        out.lock_frame(1, 5000).expect("free slot");
        out.unlock_frame();
        wait_wakes(&out, w0 + 1);
        assert_eq!(out.total_frames(), 5);
        assert_eq!(delivered(1).len(), 4);
        clear_scenario();
    }

    /// R10/R23 + `video_cache0` part 1: `cache_size` 0 — every lock fails
    /// and folds `count`/`skipped` into **physical** slot 0 (C's fixed
    /// 16-slot array; the fold does not touch the timestamp).
    #[test]
    fn cache0_folds_into_physical_slot_zero() {
        let _guard = install(Ctx::new());
        let out = open_scen(0);
        assert!(out.lock_frame(1, 100).is_none());
        assert!(out.lock_frame(2, 200).is_none());
        let (first, last, avail, cache) = ring_state(&out);
        assert_eq!((first, last, avail), (0, 0, 0));
        // count 1+2, skipped 1+2; the timestamp stays 0 (the fold never
        // writes it — C's fold path touches only count/skipped).
        assert_eq!(cache[0], (3, 3, 0));
        clear_scenario();
    }

    /// R23 (vector `video_cache0` part 2): cache 1 + a gated callback —
    /// the producer exhausts the ring, the failed locks fold into slot 0
    /// (`count = 2, skipped = 1`), and after release the frame is
    /// delivered twice (`ts`, `ts + ft`) with `total = 2`, `skipped = 1`.
    #[test]
    fn cache1_gated_fold_and_repeat() {
        let _guard = install(Ctx::new());
        let gate = Gate::new();
        scen(|c| {
            c.gate = Some(Arc::clone(&gate));
            c.gated_param = 1;
        });
        let out = open_scen(1);
        assert!(out.connect(None, rec_cb, 1));

        // vgate on / vlock slot0 / vunlock_async — the worker enters the
        // callback and parks on the gate.
        let w0 = out.wake_count();
        let gated = Gated {
            out,
            gate: Arc::clone(&gate),
        };
        let out = &gated.out;
        assert!(out.lock_frame(1, 10).is_some());
        out.unlock_frame();
        assert!(gate.wait_entered(WAIT), "worker never entered the callback");

        // The ring is exhausted (avail 0): the next lock fails and folds
        // count/skipped into slot 0 (the runner's vdump: count=2
        // skipped=1 ts=10).
        assert!(out.lock_frame(1, 20).is_none());
        assert_eq!(slot(out, 0), (2, 1, 10));

        // vgate off / vrelease — the worker burns the repeat: callback at
        // ts = 10 + ft, then the frame completes.
        gate.release();
        wait_wakes(out, w0 + 1);

        let log = delivered(1);
        assert_eq!(
            log.iter().map(|d| d.ts).collect::<Vec<_>>(),
            vec![10, 10 + 33_333_333]
        );
        let (first, last, avail, cache) = ring_state(out);
        assert_eq!((first, last, avail), (0, 0, 1));
        // 10 + 2 * ft (two passes each advanced the timestamp).
        assert_eq!(cache[0].2, 10 + 2 * 33_333_333);
        assert_eq!(out.total_frames(), 2);
        assert_eq!(out.skipped_frames(), 1);
        gated.close();
        clear_scenario();
    }

    /// R23 (vector `video_lag`, the binding R23 pitfall): N = 2, frame 0
    /// blocked in a callback, frame 1 queued, two further locks fail →
    /// slot 1 gets `count = 3, skipped = 2`; after release the frame is
    /// delivered 3 times (`ts`, `ts+ft`, `ts+2ft`), `skipped = 2`,
    /// `total = 4`.
    #[test]
    fn lag_folds_into_newest_slot_and_repeats() {
        let _guard = install(Ctx::new());
        let gate = Gate::new();
        scen(|c| {
            c.gate = Some(Arc::clone(&gate));
            c.gated_param = 1;
        });
        let out = open_scen(2);
        assert!(out.connect(None, rec_cb, 1));

        // vgate on; lock slot0 (ts=100), unlock_async — the worker parks
        // in the callback; lock slot1 (ts=200), unlock_async (the token
        // queues); the next two locks fail and fold into slot 1.
        let w0 = out.wake_count();
        let gated = Gated {
            out,
            gate: Arc::clone(&gate),
        };
        let out = &gated.out;
        assert!(out.lock_frame(1, 100).is_some());
        out.unlock_frame();
        assert!(gate.wait_entered(WAIT), "worker never entered the callback");
        assert!(out.lock_frame(1, 200).is_some());
        out.unlock_frame();
        assert!(out.lock_frame(1, 300).is_none());
        assert!(out.lock_frame(1, 400).is_none());

        // The runner's vdump while gated: first=0 last=1 avail=0; slot0
        // untouched (count=1 ts=100), slot1 count=3 skipped=2 ts=200.
        let (first, last, avail, cache) = ring_state(out);
        assert_eq!((first, last, avail), (0, 1, 0));
        assert_eq!(cache[0], (1, 0, 100));
        assert_eq!(cache[1], (3, 2, 200));

        // Release: wake 1 finishes slot0 (one pass); wake 2 delivers slot1
        // three times and completes it.
        gate.release();
        wait_wakes(out, w0 + 2);

        let ft = 33_333_333u64;
        let log = delivered(1);
        assert_eq!(
            log.iter().map(|d| d.ts).collect::<Vec<_>>(),
            vec![100, 200, 200 + ft, 200 + 2 * ft]
        );
        let (first, last, avail, cache) = ring_state(out);
        assert_eq!((first, last, avail), (0, 0, 2));
        assert_eq!(cache[0].2, 100 + ft);
        assert_eq!(cache[1].2, 200 + 3 * ft);
        assert_eq!(out.total_frames(), 4);
        assert_eq!(out.skipped_frames(), 2);
        gated.close();
        clear_scenario();
    }

    /// R20/R22 (vector `video_duplicates`): a frame with `count = 3` is
    /// delivered three times per input (`ts`, `ts+ft`, `ts+2ft`) and adds
    /// 3 to `total`; `count = 2` likewise.
    #[test]
    fn repeated_frames_deliver_per_pass() {
        let _guard = install(Ctx::new());
        let out = open_scen(3);
        assert!(out.connect(None, rec_cb, 1));

        let w0 = out.wake_count();
        assert!(out.lock_frame(3, 1_000_000).is_some());
        out.unlock_frame();
        wait_wakes(&out, w0 + 1);
        let ft = 33_333_333u64;
        assert_eq!(
            delivered(1).iter().map(|d| d.ts).collect::<Vec<_>>(),
            vec![1_000_000, 1_000_000 + ft, 1_000_000 + 2 * ft]
        );
        assert_eq!(out.total_frames(), 3);
        assert_eq!(slot(&out, 0).2, 1_000_000 + 3 * ft);

        let w0 = out.wake_count();
        assert!(out.lock_frame(2, 0).is_some());
        out.unlock_frame();
        wait_wakes(&out, w0 + 1);
        assert_eq!(out.total_frames(), 5);
        assert_eq!(delivered(1).len(), 5);
        clear_scenario();
    }

    /// R21/R22 (vector `video_divisor`): the per-input divisor counter
    /// post-increments on **every** pass of **every** input (repeats
    /// included); an input connected later starts at 0 and catches the
    /// next processed frame.
    #[test]
    fn divisor_counters_advance_every_pass() {
        let _guard = install(Ctx::new());
        let out = open_scen(4);
        assert!(out.connect2(None, 1, rec_cb, 1));
        assert!(out.connect2(None, 2, rec_cb, 2));
        assert!(out.connect2(None, 3, rec_cb, 3));
        assert!(out.connect2(None, 2, rec_cb, 4));

        for ts in 1..=4u64 {
            assert!(out.lock_frame(1, ts).is_some());
            out.unlock_frame();
            wait_wakes(&out, ts);
        }
        // (The video_divisor trace continues at frame 5 after the new
        // input connects — below.)
        // video_divisor: frame 1 calls all four; frame 2 calls only
        // param 1; frame 3 calls 1, 2, 4; frame 4 calls 1, 3.
        let tss = |p: usize| delivered(p).iter().map(|d| d.ts).collect::<Vec<_>>();
        assert_eq!(tss(1), vec![1, 2, 3, 4]);
        assert_eq!(tss(2), vec![1, 3]);
        assert_eq!(tss(3), vec![1, 4]);
        assert_eq!(tss(4), vec![1, 3]);

        // A new input starts on the next processed frame (its counter is
        // 0 — it is called on frame 5).
        assert!(out.connect2(None, 2, rec_cb, 5));
        assert!(out.lock_frame(1, 5).is_some());
        out.unlock_frame();
        wait_wakes(&out, 5);
        assert_eq!(tss(5), vec![5]);
        // Frame 6: only param 1 (the divisor-2 inputs skipped their pass).
        assert!(out.lock_frame(1, 6).is_some());
        out.unlock_frame();
        wait_wakes(&out, 6);

        // Duplicated frame: every pass advances the counters — and the
        // whole frame is ONE wake (R20: a wake processes all passes).
        assert!(out.lock_frame(3, 7).is_some());
        out.unlock_frame();
        wait_wakes(&out, 7);
        // The count=3 frame's passes 1/2/3 run at ts / ts+ft / ts+2ft;
        // the divisor-2 inputs fire on passes 1 and 3, b 3 (divisor 3) on
        // pass 1 only (video_divisor's final block).
        assert_eq!(tss(2), vec![1, 3, 5, 7, 66_666_673]);
        assert_eq!(tss(3), vec![1, 4, 7]);
        assert_eq!(tss(4), vec![1, 3, 5, 7, 66_666_673]);
        assert_eq!(tss(5), vec![5, 7, 66_666_673]);

        let ctr = |p: usize| {
            out.shared
                .inputs
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .iter()
                .find(|i| i.param == p)
                .map(|i| i.counter.get())
                .expect("input present")
        };
        // video_divisor's final vinputs: ctr 0 / 1 / 0 / 1 / 1.
        assert_eq!((ctr(1), ctr(2), ctr(3), ctr(4), ctr(5)), (0, 1, 0, 1, 1));
        clear_scenario();
    }

    // --------------------------------------------------- R30-R39 (inputs)

    /// R30–R33 (vector `video_connect`, real enum values): identity
    /// `(callback, param)`; duplicates refused; `conv == None` → the
    /// output's info; width/height 0 defaulted; format/range/colorspace
    /// **never** defaulted (Q-10: NONE reaches the scaler).
    #[test]
    fn connect_identity_and_conversion_defaults() {
        let _guard = install(Ctx::new());
        let out = open_scen(3);

        // conv == None → no scaler, conversion == the output's info.
        assert!(out.connect(None, rec_cb, 1));
        assert!(scen(|c| c.creations.is_empty()));
        assert!(out.active());

        // Duplicate (same fn + param) → false, no state change; a
        // different param or callback is a new input.
        assert!(!out.connect(None, rec_cb, 1));
        assert!(out.connect(None, rec_cb, 2));
        assert!(out.connect(None, other_cb, 1));
        assert_eq!(scen(|c| c.delivered.len()), 0);
        assert_eq!(scen(|c| c.creations.len()), 0);

        // R31: divisor 0 → false (the NULL-video D-1 defect has no Rust
        // counterpart); a NULL callback likewise (the type is non-null —
        // the runner's `vconnect_nocb` probes the C crash).
        assert!(!out.connect2(None, 0, rec_cb, 9));

        // R33: width/height 0 → the output's size; identical params → no
        // scaler.
        assert!(out.connect(
            Some(&VideoScaleInfo {
                format: VideoFormat::I420,
                width: 0,
                height: 0,
                range: VideoRangeType::Partial,
                colorspace: VideoColorspace::Cs709,
            }),
            rec_cb,
            10
        ));
        assert!(scen(|c| c.creations.is_empty()));
        assert!(out.connect(
            Some(&VideoScaleInfo {
                format: VideoFormat::I420,
                width: 16,
                height: 8,
                range: VideoRangeType::Partial,
                colorspace: VideoColorspace::Default,
            }),
            rec_cb,
            11
        ));
        assert!(scen(|c| c.creations.is_empty()));
        assert!(out.connect(
            Some(&VideoScaleInfo {
                format: VideoFormat::I420,
                width: 16,
                height: 8,
                range: VideoRangeType::Default,
                colorspace: VideoColorspace::Cs709,
            }),
            rec_cb,
            13
        ));
        assert!(scen(|c| c.creations.is_empty()));
        clear_scenario();
    }

    /// R34 (the collapse rules, real enum values): `SRGB`~`709` and
    /// `2100_HLG`~`2100_PQ` match; `601`/`PQ`-vs-`709` do not; `FULL` vs
    /// not-`FULL` differs; `DEFAULT` matches anything. The creation
    /// arguments are `(dst = conv, src = out info, FAST_BILINEAR)` (R35).
    #[test]
    fn scaler_needed_predicate_and_creation_args() {
        let _guard = install(Ctx::new());
        let out = open_scen(3); // out: I420 16x8 PARTIAL 709

        let conv =
            |format: VideoFormat, range: VideoRangeType, cs: VideoColorspace| -> VideoScaleInfo {
                VideoScaleInfo {
                    format,
                    width: 16,
                    height: 8,
                    range,
                    colorspace: cs,
                }
            };

        // Matches → no scaler.
        assert!(out.connect(
            Some(&conv(
                VideoFormat::I420,
                VideoRangeType::Partial,
                VideoColorspace::Cs709
            )),
            rec_cb,
            1
        ));
        assert!(out.connect(
            Some(&conv(
                VideoFormat::I420,
                VideoRangeType::Partial,
                VideoColorspace::Srgb
            )),
            rec_cb,
            2
        ));
        assert!(out.connect(
            Some(&conv(
                VideoFormat::I420,
                VideoRangeType::Default,
                VideoColorspace::Cs709
            )),
            rec_cb,
            3
        ));
        assert!(out.connect(
            Some(&conv(
                VideoFormat::I420,
                VideoRangeType::Partial,
                VideoColorspace::Default
            )),
            rec_cb,
            4
        ));
        assert!(scen(|c| c.creations.is_empty()));

        // Mismatches → scaler, with the R35 arguments.
        assert!(out.connect(
            Some(&conv(
                VideoFormat::I420,
                VideoRangeType::Full,
                VideoColorspace::Cs709
            )),
            rec_cb,
            5
        ));
        assert!(out.connect(
            Some(&conv(
                VideoFormat::I420,
                VideoRangeType::Partial,
                VideoColorspace::Cs601
            )),
            rec_cb,
            6
        ));
        assert!(out.connect(
            Some(&conv(
                VideoFormat::I420,
                VideoRangeType::Partial,
                VideoColorspace::Cs2100Pq
            )),
            rec_cb,
            7
        ));
        assert!(out.connect(
            Some(&conv(
                VideoFormat::Nv12,
                VideoRangeType::Partial,
                VideoColorspace::Cs709
            )),
            rec_cb,
            8
        ));
        assert!(out.connect(
            Some(&conv(
                VideoFormat::I420,
                VideoRangeType::Partial,
                VideoColorspace::Cs2100Hlg
            )),
            rec_cb,
            9
        ));
        // HLG ~ PQ (collapse) → no scaler: an output whose colorspace is
        // 2100_PQ accepts an HLG conversion without a scaler.
        let out2 = open_with(3, VideoColorspace::Cs2100Pq);
        assert!(out2.connect(
            Some(&VideoScaleInfo {
                format: VideoFormat::I420,
                width: 16,
                height: 8,
                range: VideoRangeType::Partial,
                colorspace: VideoColorspace::Cs2100Hlg,
            }),
            rec_cb,
            20
        ));
        assert_eq!(scen(|c| c.creations.len()), 5, "HLG~PQ needs no scaler");
        // …and a 601 conversion against it does.
        assert!(out2.connect(
            Some(&VideoScaleInfo {
                format: VideoFormat::I420,
                width: 16,
                height: 8,
                range: VideoRangeType::Partial,
                colorspace: VideoColorspace::Cs601,
            }),
            rec_cb,
            21
        ));

        let creations = scen(|c| c.creations.clone());
        assert_eq!(creations.len(), 6);
        // R35: src = the output's info, flags = FAST_BILINEAR.
        for (i, (_, src, flags)) in creations.iter().enumerate() {
            assert_eq!(src.format, VideoFormat::I420, "R35 src format");
            assert_eq!((src.width, src.height), (16, 8), "R35 src size");
            assert_eq!(src.range, VideoRangeType::Partial, "R35 src range");
            assert_eq!(
                src.colorspace,
                if i == 5 {
                    VideoColorspace::Cs2100Pq
                } else {
                    VideoColorspace::Cs709
                },
                "R35 src cs"
            );
            assert_eq!(*flags, VideoScaleType::FastBilinear, "R35 flags");
        }
        // dst = the conversion (creation 4 is the NV12 one, 5 the 601-vs-PQ
        // one from out2).
        assert_eq!(creations[0].0.format, VideoFormat::I420);
        assert_eq!(creations[0].0.range, VideoRangeType::Full);
        assert_eq!(creations[3].0.format, VideoFormat::Nv12);
        assert_eq!(creations[3].0.colorspace, VideoColorspace::Cs709);
        assert_eq!(creations[5].0.colorspace, VideoColorspace::Cs601);
        assert_eq!(creations[5].1.colorspace, VideoColorspace::Cs2100Pq);
        clear_scenario();
    }

    /// R35/Q-10 (vector `video_connect_failures`): a `NONE`-format
    /// conversion is not defaulted — it reaches the scaler and is rejected
    /// (`BadConversion` → ERROR `video_input_init: Bad scale conversion
    /// type`); any other failure → ERROR `video_input_init: Failed to
    /// create scaler`; either way connect returns false and nothing
    /// changes; a succeeding factory registers the input.
    #[test]
    fn scaler_creation_failures_leave_no_state() {
        let _guard = install(Ctx::new());
        let out = open_scen(3);
        let conv = VideoScaleInfo {
            format: VideoFormat::Nv12,
            width: 16,
            height: 8,
            range: VideoRangeType::Partial,
            colorspace: VideoColorspace::Cs709,
        };

        scen(|c| c.scaler_mode = ScalerMode::Bad);
        assert!(!out.connect(Some(&conv), rec_cb, 1));
        assert!(!out.active());
        assert_eq!(
            log_texts(),
            vec!["video_input_init: Bad scale conversion type".to_owned()]
        );

        scen(|c| {
            c.logs.clear();
            c.scaler_mode = ScalerMode::Fail;
        });
        assert!(!out.connect(Some(&conv), rec_cb, 1));
        assert!(!out.active());
        assert_eq!(
            log_texts(),
            vec!["video_input_init: Failed to create scaler".to_owned()]
        );

        scen(|c| {
            c.logs.clear();
            c.scaler_mode = ScalerMode::Ok;
        });
        assert!(out.connect(Some(&conv), rec_cb, 1));
        assert!(out.active());
        assert!(log_texts().is_empty());
        clear_scenario();
    }

    /// Q-10 (spec §10: "spec only" — no conformance vector, so this is
    /// the only pin; spec Q-10: "a conversion with format = NONE is not
    /// defaulted: it differs from the output format, a scaler is requested,
    /// and the scaler layer rejects it"): the `NONE`-format conversion
    /// reaches the factory as `dst.format == NONE` (R34: the format differs
    /// from the output's → a scaler is needed; R33 still defaults
    /// width/height from 0), and the rejecting factory (`BadConversion` —
    /// the swscale layer's NONE rejection) fails the connect with the R35
    /// ERROR and changes nothing.
    #[test]
    fn none_conversion_reaches_factory_undefaulted() {
        let _guard = install(Ctx::new());
        let out = open_scen(3); // I420 16x8 PARTIAL 709
        // width/height 0 → defaulted from the output (R33); the format
        // NONE is *not* defaulted to the output's I420 (Q-10).
        let conv = VideoScaleInfo {
            format: VideoFormat::None,
            width: 0,
            height: 0,
            range: VideoRangeType::Partial,
            colorspace: VideoColorspace::Cs709,
        };

        // The NONE-rejecting factory (the spec's "the scaler layer
        // rejects it"): the factory saw the NONE conversion, the connect
        // fails with the R35 ERROR and leaves no state.
        scen(|c| c.scaler_mode = ScalerMode::Bad);
        assert!(!out.connect(Some(&conv), rec_cb, 1));
        assert!(!out.active());
        assert_eq!(
            log_texts(),
            vec!["video_input_init: Bad scale conversion type".to_owned()]
        );
        let (dst, _, _) = scen(|c| c.creations[0]);
        assert_eq!(
            dst.format,
            VideoFormat::None,
            "Q-10: the NONE conversion reaches the factory as NONE"
        );
        assert_eq!(
            (dst.width, dst.height),
            (16, 8),
            "R33: width/height 0 still default from the output"
        );

        // The out-of-contract branch (a fake that *accepts* NONE — the
        // spec's scaler layer never does): the factory still receives the
        // NONE conversion, but the connect fails at the conversion-buffer
        // allocation — NONE owns no pixels (the documented D-1 deviation:
        // C aborts the allocator here; the port fails with the generic
        // ERROR).
        scen(|c| {
            c.logs.clear();
            c.scaler_mode = ScalerMode::Ok;
        });
        assert!(!out.connect(Some(&conv), rec_cb, 1));
        assert!(!out.active(), "nothing was registered");
        assert_eq!(scen(|c| c.creations.len()), 2);
        assert_eq!(scen(|c| c.creations[1].0.format), VideoFormat::None);
        assert_eq!(
            log_texts(),
            vec!["video_input_init: Failed to create scaler".to_owned()],
            "the NONE conversion buffers cannot be allocated"
        );
        clear_scenario();
    }

    /// R21 (the scale-failure path): a scaler that fails logs WARNING
    /// `video-io: Could not scale frame!` and **skips the callback** for
    /// that input — but the conversion-buffer index has advanced anyway.
    #[test]
    fn scale_failure_skips_callback_and_advances_buffer() {
        let _guard = install(Ctx::new());
        scen(|c| c.scale_fail = true);
        let out = open_scen(3);
        assert!(out.connect(
            Some(&VideoScaleInfo {
                format: VideoFormat::Nv12,
                width: 16,
                height: 8,
                range: VideoRangeType::Partial,
                colorspace: VideoColorspace::Cs709,
            }),
            rec_cb,
            1
        ));

        let w0 = out.wake_count();
        assert!(out.lock_frame(2, 100).is_some());
        out.unlock_frame();
        wait_wakes(&out, w0 + 1);

        assert!(delivered(1).is_empty());
        assert_eq!(
            log_texts(),
            vec![
                "video-io: Could not scale frame!".to_owned(),
                "video-io: Could not scale frame!".to_owned()
            ]
        );
        // The buffer index advanced on both passes (C: `++cur_frame`
        // before the scale, on failure too) — 0 → 1 → 2.
        let cur = out
            .shared
            .inputs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .find(|i| i.param == 1)
            .map(|i| i.cur_frame.get())
            .expect("input");
        assert_eq!(cur, 2);
        assert_eq!(out.total_frames(), 2);
        clear_scenario();
    }

    /// R21/R35 + R52 (vector `video_scale`): the conversion-buffer
    /// rotation — each scale pass (success **and** failure) rotates
    /// `cur = (cur + 1) % 3` and delivers through the rotated buffer
    /// (the existing failure test only reaches `cur = 2`; the **wrap**
    /// `2 → 0` is pinned here). The vector's trace: conv0.1 → conv0.2 →
    /// conv0.0 → conv0.1, the failing frame 5 rotates too (1 → 2), frame
    /// 6 wraps back to conv0.0; `vinputs`' final `cur=0`; the disconnect
    /// destroys the scaler (`scaler destroy scales=5` — the runner's fake
    /// counts the five *successful* scales; the port's `scales` counter
    /// counts every `scale()` call, five successes + the failed pass).
    #[test]
    fn scale_buffer_rotation_wraps_and_destroys() {
        let _guard = install(Ctx::new());
        let out = open_scen(3);
        let conv = VideoScaleInfo {
            format: VideoFormat::Nv12,
            width: 16,
            height: 8,
            range: VideoRangeType::Partial,
            colorspace: VideoColorspace::Cs709,
        };
        assert!(out.connect(Some(&conv), rec_cb, 1));

        let cur = || {
            out.shared
                .inputs
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .iter()
                .find(|i| i.param == 1)
                .map(|i| i.cur_frame.get())
                .expect("input")
        };

        // video_scale frames 1-4: conv0.1 → conv0.2 → conv0.0 (the % 3
        // wrap) → conv0.1.
        for (ts, want_cur) in [(1u64, 1u32), (2, 2), (3, 0), (4, 1)] {
            let w0 = out.wake_count();
            assert!(out.lock_frame(1, ts).is_some());
            out.unlock_frame();
            wait_wakes(&out, w0 + 1);
            assert_eq!(cur(), want_cur, "frame {ts}: the rotated buffer");
            assert_eq!(delivered(1).len(), ts as usize, "frame {ts} delivered");
        }

        // Frame 5 with a failing scaler: the WARNING + callback skip, but
        // the buffer index rotates anyway (1 → 2 — the video_scale trace).
        scen(|c| c.scale_fail = true);
        let w0 = out.wake_count();
        assert!(out.lock_frame(1, 5).is_some());
        out.unlock_frame();
        wait_wakes(&out, w0 + 1);
        assert_eq!(cur(), 2, "the failed pass rotates too");
        assert_eq!(delivered(1).len(), 4, "the failed pass delivers nothing");
        scen(|c| {
            c.scale_fail = false;
            c.logs.clear();
        });

        // Frame 6: the wrap again (2 → 0) — conv0.0 delivered.
        let w0 = out.wake_count();
        assert!(out.lock_frame(1, 6).is_some());
        out.unlock_frame();
        wait_wakes(&out, w0 + 1);
        assert_eq!(cur(), 0, "frame 6: cur 2 → 0 (the % 3 wrap)");
        assert_eq!(delivered(1).len(), 5);

        // vinputs' final state: the scaled input sits at cur=0 after five
        // successful scale calls (+ the failed pass — six scale() calls).
        assert_eq!(scen(|c| c.scales), 6);

        // R52 / the vector's last line: the disconnect destroys the
        // scaler (having made exactly those calls) — and the destroy is
        // observable exactly once.
        assert!(out.disconnect2(rec_cb, 1));
        assert_eq!(scen(|c| c.destroys), 1, "the scaler is destroyed");
        assert_eq!(scen(|c| c.scales), 6, "the destroy adds no scale");
        clear_scenario();
    }

    /// R37 (vector `video_disconnect`): unknown pair → false; order
    /// preserved; the last disconnect clears `raw_active` and (with
    /// `skipped > 0`) logs the summary; R44: disconnecting never resets
    /// the counters.
    #[test]
    fn disconnect_rules_and_last_leave_log() {
        let _guard = install(Ctx::new());
        let out = open_scen(2);
        assert!(out.connect(None, rec_cb, 1));
        assert!(out.connect(None, rec_cb, 2));
        assert!(out.connect(None, other_cb, 3));

        assert!(out.disconnect2(rec_cb, 2));
        assert!(!out.disconnect2(rec_cb, 2));
        assert!(!out.disconnect2(other_cb, 99));

        let params: Vec<usize> = out
            .shared
            .inputs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .map(|i| i.param)
            .collect();
        assert_eq!(params, vec![1, 3], "order preserved");

        // Counters first (so the last disconnect logs): skipped 2, total 3.
        out.shared.skipped.store(2, Ordering::SeqCst);
        out.shared.total.store(3, Ordering::SeqCst);

        assert!(out.disconnect2(rec_cb, 1));
        assert!(out.active(), "one input left");
        assert!(log_texts().is_empty());

        out.disconnect(other_cb, 3);
        assert!(!out.active());
        assert_eq!(
            log_texts(),
            vec![
                "Video stopped, number of skipped frames due to encoding lag: 2/3 (66.7%)"
                    .to_owned()
            ]
        );
        // R44: the counters survive the disconnect.
        assert_eq!((out.skipped_frames(), out.total_frames()), (2, 3));
        clear_scenario();
    }

    /// R39/Q-1 (vector `video_reentrancy`): a callback may disconnect
    /// inputs. Self-removal at index i shifts the list — the input that
    /// moved into the vacated index is delivered, the one that shifted
    /// **out** is skipped for this pass (and its divisor counter is not
    /// advanced); a later callback removing an *earlier* input skips the
    /// input that moved into the running index.
    #[test]
    fn reentrant_disconnect_skips_shifted_input() {
        let _guard = install(Ctx::new());
        let out = open_scen(3);

        assert!(out.connect(None, rec_cb, 1));
        assert!(out.connect(None, rec_cb, 2));
        assert!(out.connect(None, rec_cb, 3));

        // Frame 1: input 1 self-disconnects → 1 and 3 delivered, 2 skipped.
        let o = out.clone();
        scen(|c| {
            c.hook = Some(Arc::new(move |p| {
                o.disconnect2(rec_cb, p);
            }));
            c.hook_param = 1;
        });
        let w0 = out.wake_count();
        assert!(out.lock_frame(1, 1).is_some());
        out.unlock_frame();
        wait_wakes(&out, w0 + 1);
        scen(|c| c.hook = None);
        assert_eq!(
            scen(|c| c.delivered.iter().map(|d| d.param).collect::<Vec<_>>()),
            vec![1, 3]
        );
        // Input 2's divisor counter did not advance (skipped, not visited).
        let ctr2 = out
            .shared
            .inputs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .find(|i| i.param == 2)
            .map(|i| i.counter.get())
            .expect("input 2");
        assert_eq!(ctr2, 0);

        // Frame 2: 2 and 3 delivered normally.
        let w0 = out.wake_count();
        assert!(out.lock_frame(1, 2).is_some());
        out.unlock_frame();
        wait_wakes(&out, w0 + 1);
        assert_eq!(
            scen(|c| c
                .delivered
                .iter()
                .skip(2)
                .map(|d| d.param)
                .collect::<Vec<_>>()),
            vec![2, 3]
        );

        // Frame 3: input 4 disconnects 2 (earlier in the list) → 2, 3,
        // 4 delivered; the final list is [3, 4]. (The vector uses a second
        // callback `b` for input 4; identity is `(callback, param)`, so
        // `rec_cb` with a fresh param is an equally distinct input — and
        // it carries the record/hook path the runner's `vhook b 4` needs.)
        assert!(out.connect(None, rec_cb, 4));
        let o = out.clone();
        scen(|c| {
            c.hook = Some(Arc::new(move |_p| {
                o.disconnect2(rec_cb, 2);
            }));
            c.hook_param = 4;
        });
        let w0 = out.wake_count();
        assert!(out.lock_frame(1, 3).is_some());
        out.unlock_frame();
        wait_wakes(&out, w0 + 1);
        scen(|c| c.hook = None);
        assert_eq!(
            scen(|c| c
                .delivered
                .iter()
                .skip(4)
                .map(|d| (d.param, d.ts))
                .collect::<Vec<_>>()),
            vec![(2, 3), (3, 3), (4, 3)]
        );
        let params: Vec<usize> = out
            .shared
            .inputs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .map(|i| i.param)
            .collect();
        assert_eq!(params, vec![3, 4]);
        clear_scenario();
    }

    /// R39/Q-1 (the divisor discrimination the `video_reentrancy` trace
    /// cannot make with divisor-1 inputs — completeness review Note 3):
    /// a Q-1-skipped input's divisor counter is **not** advanced. The
    /// existing test's divisor-1 inputs reset their counter to 0 on every
    /// visit anyway, so there `ctr == 0` cannot discriminate "skipped,
    /// counter untouched" from "visited and reset". With a **divisor-2**
    /// input a visit observably moves the counter 0 → 1 (delivery pass)
    /// and a divisor skip moves it 1 → 0 — so after a Q-1 skip the counter
    /// staying at 1 is the strong pin.
    #[test]
    fn reentrant_skip_does_not_advance_divisor_counter() {
        let _guard = install(Ctx::new());
        let out = open_scen(3);

        // Input 2 carries divisor 2: delivered on every other pass, its
        // counter alternating visit (0 → 1) / divisor skip (1 → 0).
        assert!(out.connect2(None, 1, rec_cb, 1));
        assert!(out.connect2(None, 2, rec_cb, 2));
        assert!(out.connect2(None, 1, rec_cb, 3));
        let ctr = |p: usize| {
            out.shared
                .inputs
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .iter()
                .find(|i| i.param == p)
                .map(|i| i.counter.get())
                .expect("input present")
        };

        // Frame 1 (plain): 1, 2, 3 delivered; input 2's counter 0 → 1.
        let w0 = out.wake_count();
        assert!(out.lock_frame(1, 1).is_some());
        out.unlock_frame();
        wait_wakes(&out, w0 + 1);
        assert_eq!(
            scen(|c| c.delivered.iter().map(|d| d.param).collect::<Vec<_>>()),
            vec![1, 2, 3]
        );
        assert_eq!(ctr(2), 1);

        // Frame 2: input 1 self-disconnects → the list shifts to [2, 3];
        // input 2 moved into the vacated slot 0 and is skipped (Q-1) — its
        // counter must stay 1 (a visit would have run it 1 → 0, the
        // divisor-skip reset — the discriminator the divisor-1 case
        // lacks).
        let o = out.clone();
        scen(|c| {
            c.hook = Some(Arc::new(move |p| {
                o.disconnect2(rec_cb, p);
            }));
            c.hook_param = 1;
        });
        let w0 = out.wake_count();
        assert!(out.lock_frame(1, 2).is_some());
        out.unlock_frame();
        wait_wakes(&out, w0 + 1);
        scen(|c| c.hook = None);
        assert_eq!(
            scen(|c| c
                .delivered
                .iter()
                .skip(3)
                .map(|d| d.param)
                .collect::<Vec<_>>()),
            vec![1, 3],
            "input 1 delivers (then self-disconnects); input 2 skipped (shifted into the vacated slot); 3 delivered"
        );
        assert_eq!(
            ctr(2),
            1,
            "the skipped input's divisor counter is untouched"
        );

        // Frame 3: input 2 (now index 0) is visited — its counter runs the
        // divisor skip 1 → 0 (no delivery: the next frame is its own).
        let w0 = out.wake_count();
        assert!(out.lock_frame(1, 3).is_some());
        out.unlock_frame();
        wait_wakes(&out, w0 + 1);
        assert_eq!(
            scen(|c| c
                .delivered
                .iter()
                .skip(5)
                .map(|d| d.param)
                .collect::<Vec<_>>()),
            vec![3]
        );
        assert_eq!(ctr(2), 0, "the divisor skip ran the counter 1 → 0");

        // Frame 4: input 2's cadence resumed — delivered (counter 0 → 1).
        let w0 = out.wake_count();
        assert!(out.lock_frame(1, 4).is_some());
        out.unlock_frame();
        wait_wakes(&out, w0 + 1);
        assert_eq!(
            scen(|c| c
                .delivered
                .iter()
                .skip(6)
                .map(|d| (d.param, d.ts))
                .collect::<Vec<_>>()),
            vec![(2, 4), (3, 4)]
        );
        assert_eq!(ctr(2), 1);
        clear_scenario();
    }

    // --------------------------------------------- R40-R44 (counters, Q-7)

    /// R40–R44 + Q-7 (vector `video_counters`, full trace): the texture
    /// encoder refs gate the resets and the summary log; the first raw
    /// input resets the counters even after a stop; the stop summary
    /// prints only when `skipped != 0`.
    #[test]
    fn counter_reset_and_log_trace() {
        let _guard = install(Ctx::new());
        let out = open_scen(2);

        // vtex frames/skipped accumulate.
        out.inc_texture_frames();
        out.inc_texture_frames();
        out.inc_texture_skipped_frames();
        assert_eq!((out.skipped_frames(), out.total_frames()), (1, 2));

        // First texture encoder, no raw input → reset (R41).
        out.inc_texture_encoders();
        assert_eq!((out.skipped_frames(), out.total_frames()), (0, 0));

        out.inc_texture_frames();
        out.inc_texture_skipped_frames();
        out.inc_texture_frames();
        assert_eq!((out.skipped_frames(), out.total_frames()), (1, 2));

        // A second encoder does not reset.
        out.inc_texture_encoders();
        assert_eq!((out.skipped_frames(), out.total_frames()), (1, 2));
        out.dec_texture_encoders();
        assert_eq!((out.skipped_frames(), out.total_frames()), (1, 2));

        // A raw input connects while an encoder is registered → no reset.
        assert!(out.connect(None, rec_cb, 1));
        assert_eq!((out.skipped_frames(), out.total_frames()), (1, 2));
        assert!(out.active());

        // One frame delivered → total 3.
        let w0 = out.wake_count();
        assert!(out.lock_frame(1, 1).is_some());
        out.unlock_frame();
        wait_wakes(&out, w0 + 1);
        assert_eq!(out.total_frames(), 3);
        assert_eq!(delivered(1).len(), 1);

        // Raw leaves while an encoder is still registered → no log.
        out.disconnect(rec_cb, 1);
        assert!(!out.active());
        assert!(log_texts().is_empty());

        // Last encoder leaves, raw inactive, skipped > 0 → log (R42/R43).
        out.dec_texture_encoders();
        assert_eq!(
            log_texts(),
            vec![
                "Video stopped, number of skipped frames due to encoding lag: 1/3 (33.3%)"
                    .to_owned()
            ]
        );
        assert_eq!((out.skipped_frames(), out.total_frames()), (1, 3));

        // No encoder: the raw connect resets the counters — even though an
        // encoder was registered before (Q-7: reset on first input).
        assert!(out.connect(None, rec_cb, 1));
        assert_eq!((out.skipped_frames(), out.total_frames()), (0, 0));
        // Disconnect with skipped == 0 → no log.
        out.disconnect(rec_cb, 1);
        assert!(log_texts().len() == 1);

        // Encoder first (reset), counters accumulate, raw connects (no
        // reset), encoder leaves while raw is connected: no log, counters
        // kept; raw leaves with gpu_refs == 0 → summary logged.
        out.inc_texture_encoders();
        out.inc_texture_frames();
        out.inc_texture_skipped_frames();
        assert!(out.connect(None, rec_cb, 1));
        out.dec_texture_encoders();
        assert_eq!((out.skipped_frames(), out.total_frames()), (1, 1));
        assert!(log_texts().len() == 1, "no log while raw active");
        out.disconnect(rec_cb, 1);
        assert_eq!(
            log_texts().last().cloned().expect("logged"),
            "Video stopped, number of skipped frames due to encoding lag: 1/1 (100.0%)".to_owned()
        );
        clear_scenario();
    }

    /// Q-7 (vector `video_log_edge`): the summary percentage is a `double`
    /// from the `long` counters — `2/1 (200.0%)` and `1/0 (inf%)`;
    /// connecting the first input resets the counters even after a stop.
    #[test]
    fn stop_summary_prints_inf_and_over_100() {
        let _guard = install(Ctx::new());
        let out = open_scen(2);

        assert!(out.connect(None, rec_cb, 1));
        out.inc_texture_skipped_frames();
        out.inc_texture_skipped_frames();
        out.inc_texture_frames();
        out.disconnect(rec_cb, 1);
        assert_eq!(
            log_texts(),
            vec![
                "Video stopped, number of skipped frames due to encoding lag: 2/1 (200.0%)"
                    .to_owned()
            ]
        );

        // The first input re-connected resets the counters (Q-7) — even
        // though nothing was ever stopped here; the second disconnect then
        // logs 1/0 (inf%).
        assert!(out.connect(None, rec_cb, 1));
        assert_eq!((out.skipped_frames(), out.total_frames()), (0, 0));
        out.inc_texture_skipped_frames();
        out.disconnect(rec_cb, 1);
        assert_eq!(
            log_texts().last().cloned().expect("logged"),
            "Video stopped, number of skipped frames due to encoding lag: 1/0 (inf%)".to_owned()
        );
        clear_scenario();
    }

    /// Q-7 (the second half): the counters reset on the first input even
    /// **after a stop** (the runner's `video_counters` comment + the spec).
    #[test]
    fn first_input_resets_counters_after_stop() {
        let _guard = install(Ctx::new());
        let out = open_scen(2);
        out.inc_texture_frames();
        out.inc_texture_skipped_frames();
        out.stop();
        assert!(out.stopped());
        assert!(out.connect(None, rec_cb, 1));
        assert_eq!((out.skipped_frames(), out.total_frames()), (0, 0));
        assert!(out.active(), "stop does not clear raw_active (R38/R61)");
        clear_scenario();
    }

    // -------------------------------------------------- R50-R52 (children)

    /// R50–R52 + Q-4 (vector `video_child`, plus the 24/30/60/NTSC
    /// done-when): `create_with_frame_rate_divisor` — NULL for 0/1; the
    /// child is a shallow copy with `fps_den *= d` and the **unscaled**
    /// `frame_time`; every operation maps to the root except `get_info`
    /// and `get_frame_time`; freeing a root through the child-free call
    /// is a no-op (Rust: a child handle's drop never stops the worker).
    #[test]
    fn divisor_children_share_the_root() {
        let _guard = install(Ctx::new());

        // 24 / 30 / 60 / NTSC (30000/1001).
        for (num, den, want_den, want_ft) in [
            (24u32, 1u32, 2u32, 41_666_666u64),
            (30, 1, 2, 33_333_333),
            (60, 1, 2, 16_666_666),
            (30000, 1001, 2002, 33_366_666),
        ] {
            // Open with the requested rate.
            let out = open(
                &VideoOutputInfo {
                    fps_num: num,
                    fps_den: den,
                    width: 16,
                    height: 8,
                    cache_size: 3,
                    ..VideoOutputInfo::default()
                },
                &VideoOutputOptions {
                    scaler_factory: Some(make_factory()),
                    log_sink: Some(make_log_sink()),
                },
            )
            .expect("valid");
            assert!(out.create_with_frame_rate_divisor(0).is_none());
            assert!(out.create_with_frame_rate_divisor(1).is_none());
            let child = out.create_with_frame_rate_divisor(2).expect("divisor 2");
            assert!(child.is_child());
            // R50/Q-4: the child's info has the multiplied fps_den; its
            // frame_time is the unscaled copy; the rate/format/geometry
            // getters read the root.
            assert_eq!(child.info().fps_num, num);
            assert_eq!(child.info().fps_den, want_den);
            assert_eq!(child.frame_time(), want_ft);
            assert_eq!(child.frame_rate(), f64::from(num) / f64::from(den));
            assert_eq!(child.format(), out.format());
            assert_eq!((child.width(), child.height()), (16, 8));
        }

        // video_child's shared-state trace (60/1, child divisor 2).
        let out = open(
            &VideoOutputInfo {
                fps_num: 60,
                fps_den: 1,
                width: 16,
                height: 8,
                cache_size: 3,
                ..VideoOutputInfo::default()
            },
            &VideoOutputOptions {
                scaler_factory: Some(make_factory()),
                log_sink: Some(make_log_sink()),
            },
        )
        .expect("valid");
        let child = out.create_with_frame_rate_divisor(2).expect("div 2");

        // Connections made on the child land on the root.
        assert!(child.connect(None, rec_cb, 1));
        let n_root = out
            .shared
            .inputs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .len();
        assert_eq!(n_root, 1);
        assert!(child.active());
        assert!(out.active());

        // Locking on the child feeds the root's ring; the worker uses the
        // root's frame_time (Q-4: the child's frame_time copy is unscaled —
        // and the worker never reads it anyway).
        let w0 = out.wake_count();
        assert!(child.lock_frame(1, 10).is_some());
        child.unlock_frame();
        wait_wakes(&child, w0 + 1);
        assert_eq!(out.total_frames(), 1);
        assert_eq!(delivered(1)[0].ts, 10);
        assert_eq!(slot(&out, 0).2, 10 + 16_666_666);

        // Texture counters on the child hit the root.
        child.inc_texture_frames();
        assert_eq!(out.total_frames(), 2);
        assert_eq!(child.total_frames(), 2);

        // Disconnect/stop through the child act on the root.
        assert!(child.disconnect2(rec_cb, 1));
        assert!(!out.active());
        child.stop();
        assert!(out.stopped());

        // R52: the child handle's drop is `free_frame_rate_divisor` — it
        // must not stop the root (already stopped here; use a fresh pair
        // to pin the no-op).
        let out2 = open_scen(3);
        let child2 = out2.create_with_frame_rate_divisor(3).expect("div 3");
        drop(child2);
        assert!(!out2.stopped(), "freeing a child never stops the root");
        clear_scenario();
    }

    /// R62 regression (bug review BUG 1): a **child** handle's clone must
    /// not touch the handles count — child handles are neutral on both
    /// clone and drop (`create_with_frame_rate_divisor` never increments
    /// either). Before the fix, `Clone::clone` incremented unconditionally
    /// while `Drop` decremented only roots, so
    /// `open → child → child.clone() → drop(clone, child, root)` left
    /// `handles == 1`: the last root drop's `fetch_sub` returned 2, never
    /// called `stop()`, and the worker parked in `sem.wait()` forever —
    /// leaking its `Arc<Shared>` (the ring frames + inputs + semaphore)
    /// and the OS thread. (A root clone is symmetric and was always fine;
    /// only the child clone was broken.)
    #[test]
    fn child_clone_keeps_last_root_drop_stopping() {
        let _guard = install(Ctx::new());
        let out = open_scen(3);
        let child = out.create_with_frame_rate_divisor(2).expect("div 2");
        let child_clone = child.clone();
        assert_eq!(
            out.shared.handles.load(Ordering::SeqCst),
            1,
            "child handles never count — open alone does"
        );

        // Panic-safe cleanup (the `Gated` lesson — never park the worker on
        // unwind): if anything below panics, stop the worker through the
        // shared state (a no-op once the last root drop has stopped it).
        struct StopOnPanic(Arc<Shared>);
        impl Drop for StopOnPanic {
            fn drop(&mut self) {
                // The production `stop` path, inlined (the `stop` method
                // lives on the handle, and the handle is gone by then):
                // set the flag, wake, join. The worker cannot be this
                // thread (no callback runs in this scenario), so the join
                // is safe; a panicking test fails fast and never parks the
                // worker.
                let video = &self.0;
                if !video.stop.swap(true, Ordering::SeqCst) {
                    video.sem.post();
                    let handle = video
                        .thread
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .take();
                    if let Some(handle) = handle {
                        let _ = handle.join();
                    }
                }
            }
        }
        let stop_on_panic = StopOnPanic(Arc::clone(&out.shared));

        drop(child_clone);
        drop(child);
        assert_eq!(
            out.shared.handles.load(Ordering::SeqCst),
            1,
            "dropping a child clone and the child itself changes nothing"
        );
        let shared = Arc::clone(&out.shared);
        drop(out); // the last root handle — must stop + join the worker

        assert!(
            shared.stop.load(Ordering::SeqCst),
            "the last root handle's drop must stop the worker (R62) even after a child clone"
        );
        // `stop` joined the worker (the handle left the slot) and the
        // worker released its `Arc<Shared>` — no leak of the thread's
        // state (the ring frames, the inputs, the semaphore).
        drop(stop_on_panic);
        assert!(
            shared
                .thread
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .is_none(),
            "stop() took and joined the worker handle"
        );
        assert_eq!(
            Arc::strong_count(&shared),
            1,
            "the worker's Arc<Shared> must be released (no leak)"
        );
    }

    // ------------------------------------------------------ R60-R62 (stop)

    /// R60–R61 (vector `video_stop`): stop is idempotent and observable;
    /// frames locked/unlocked after the stop stay in the ring unprocessed
    /// (the posted wake token is never consumed); `active` is unchanged.
    #[test]
    fn stop_is_idempotent_and_frames_stay_queued() {
        let _guard = install(Ctx::new());
        let out = open_scen(3);
        assert!(out.connect(None, rec_cb, 1));

        let w0 = out.wake_count();
        assert!(out.lock_frame(1, 1).is_some());
        out.unlock_frame();
        wait_wakes(&out, w0 + 1);
        assert_eq!(delivered(1).len(), 1);

        out.stop();
        out.stop();
        assert!(out.stopped());
        assert!(out.active(), "R61: stop does not clear raw_active");
        assert_eq!(out.total_frames(), 1);

        // vlock slot1 / vunlock_async — nobody consumes it.
        let w1 = out.wake_count();
        assert!(out.lock_frame(1, 2).is_some());
        out.unlock_frame();
        // Give the (already-exited) worker a chance to misbehave, then
        // assert nothing moved.
        std::thread::sleep(Duration::from_millis(50));
        assert_eq!(out.wake_count(), w1, "the exited worker consumes nothing");
        let (first, last, avail, cache) = ring_state(&out);
        assert_eq!((first, last, avail), (1, 1, 2));
        assert_eq!(cache[1], (1, 0, 2), "the frame stays in the ring");
        assert_eq!(delivered(1).len(), 1);
        clear_scenario();
    }

    /// R62 (the `close` contract): dropping the output frees everything —
    /// the cache-slot frames (the `VideoFrame`-is-`Copy` leak trap), the
    /// inputs' conversion buffers, the scenario structures: the net live
    /// block count returns to 0 (the P2-08 counting-allocator pattern).
    #[test]
    fn drop_frees_every_frame_block() {
        let _guard = install(Ctx::new());
        scen(|c| c.scaler_mode = ScalerMode::Ok);
        let conv = VideoScaleInfo {
            format: VideoFormat::Nv12,
            width: 16,
            height: 8,
            range: VideoRangeType::Partial,
            colorspace: VideoColorspace::Cs709,
        };
        // Pre-reserve the scenario's log vectors so their growth does not
        // land inside the counting window (the window measures the
        // production's blocks only — the harness frees its Vecs after it).
        scen(|c| {
            c.creations.reserve(8);
            c.delivered.reserve(8);
            c.logs.reserve(8);
        });
        let ((), live) = count_live(|| {
            let out = open_scen(4);
            assert!(out.connect(None, rec_cb, 1));
            // A scaled input: scaler + three conversion buffers.
            assert!(out.connect(Some(&conv), rec_cb, 2));
            let w0 = out.wake_count();
            assert!(out.lock_frame(1, 1).is_some());
            out.unlock_frame();
            wait_wakes(&out, w0 + 1);
            drop(out);
        });
        assert_eq!(live, 0, "drop must free every block (R62)");
        clear_scenario();
    }

    /// R11 precondition (out-of-contract, §11): `unlock_frame` without a
    /// successful lock wraps the `size_t` like C — pinned here so the
    /// behaviour is documented, not accidental.
    #[test]
    fn unlock_without_lock_wraps_like_c() {
        let _guard = install(Ctx::new());
        let out = open_scen(0); // avail starts at 0
        out.unlock_frame(); // out of contract — C wraps size_t
        let (_, _, avail, _) = ring_state(&out);
        assert_eq!(avail, usize::MAX);
        clear_scenario();
    }
}
