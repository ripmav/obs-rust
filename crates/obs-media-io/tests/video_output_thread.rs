//! P2-09 done-when scenarios for the `video-io` core
//! (`crates/obs-media-io/src/video_output.rs`), driven through the public
//! API + the injected seams (the P2-08 `audio_output` thread-test pattern;
//! the avio vector pins live in the module's unit tests).
//!
//! The done-whens covered here:
//!
//! - **P2-09.1** ring semantics with the live worker (slot cycling,
//!   timestamp stepping, the exhaustion fold — the module unit tests pin
//!   the slot bookkeeping; this file pins the observable behaviour).
//! - **P2-09.2** two inputs with **different formats** (each gets its
//!   `FAST_BILINEAR` scaler + three conversion buffers; the delivered
//!   frames carry the scaler's output).
//! - **P2-09.3** producer/consumer `lock_frame`/`unlock_frame` (the
//!   producer writes pixels through the handed-out pointers; the consumer
//!   callback reads them back with the right timestamp).
//! - **P2-09.4** the **10-minute simulated run equals C**: 600 s at 30 fps
//!   = 18 000 frames; C's counter formula (R20: one `total += 1` per pass
//!   including the final one; R22/R23 for the repeats/folds) is
//!   reproduced exactly, plus the texture-encoder increments (R40).
//! - **P2-09.5** frame-rate-divisor children for **24/30/60 + NTSC**
//!   (Q-4: the child's `get_frame_rate` reports the root's rate,
//!   `get_frame_time` the unscaled copy, `get_info` the child's).
//!
//! Panic-safety (hard-won lesson 2): every test's guard is constructed
//! **before** the first blocking step; `VideoOutput`'s `Drop` stops +
//! joins the worker (last-handle rule), the gated test's guard releases
//! the gate first on unwind, and the bounded [`VideoOutput::wait_for_wakes`]
//! makes a stuck worker fail the test fast instead of parking it.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread;
use std::time::Duration;

use obs_media_io::enums::{
    VideoColorspace, VideoData, VideoFormat, VideoRangeType, VideoScaleInfo, VideoScaleType,
};
use obs_media_io::frame::VideoFrame;
use obs_media_io::scaler::{Scaler, ScalerStatus};
use obs_media_io::video_output::{
    ScalerFactory, VideoOutput, VideoOutputInfo, VideoOutputOptions, open,
};

const WAIT: Duration = Duration::from_secs(30);

fn wait_wakes(out: &VideoOutput, n: u64) {
    assert!(
        out.wait_for_wakes(n, WAIT),
        "worker did not finish wake {n} within {WAIT:?}"
    );
}

fn info(fps_num: u32, fps_den: u32, cache: usize) -> VideoOutputInfo {
    VideoOutputInfo {
        name: Some("main".to_owned()),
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

/// A delivery the consumer observed (param, timestamp, linesize 0, first
/// byte of plane 0).
#[derive(Debug, Clone, PartialEq, Eq)]
struct Delivery {
    param: usize,
    ts: u64,
    ls0: u32,
    d0: u8,
}

/// The per-test consumer log (nextest runs each test in its own process;
/// the mutex keeps a plain `cargo test` parallel run honest too).
static LOG: Mutex<Option<Vec<Delivery>>> = Mutex::new(None);

fn reset_log() {
    *LOG.lock().unwrap_or_else(|e| e.into_inner()) = Some(Vec::new());
}

fn log_len() -> usize {
    LOG.lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .map_or(0, Vec::len)
}

fn take_log() -> Vec<Delivery> {
    LOG.lock()
        .unwrap_or_else(|e| e.into_inner())
        .take()
        .unwrap_or_default()
}

/// Serialises the tests **within this binary**: the consumer's [`LOG`] is
/// a process-global static (the `extern "C"` callback cannot carry
/// per-test state), so two tests running at once in the same process
/// would feed one log from both workers (the shared-process `cargo test`
/// flake). `cargo nextest` gives each test its own process; this lock
/// reproduces that isolation for `cargo test --tests` / `cargo llvm-cov`.
/// A panicking test releases it via the guard's poison-tolerant re-lock.
static TEST_LOCK: Mutex<()> = Mutex::new(());

fn serialise() -> MutexGuard<'static, ()> {
    TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

extern "C" fn consumer(param: usize, data: &mut VideoData) {
    let d0 = if data.data[0].is_null() {
        0
    } else {
        // SAFETY: the plane pointer comes from a frame initialised for a
        // non-NONE format (a cache slot or a conversion buffer) — plane 0
        // has linesize[0] ≥ 1 bytes.
        unsafe { *data.data[0] }
    };
    let mut guard = LOG.lock().unwrap_or_else(|e| e.into_inner());
    let Some(log) = guard.as_mut() else {
        return;
    };
    log.push(Delivery {
        param,
        ts: data.timestamp,
        ls0: data.linesize[0],
        d0,
    });
}

/// The fake scaler (the avio runner's): a marker byte in every plane so
/// the delivered frame's provenance is observable; the creation arguments
/// go to the shared log.
struct MarkerScaler;

impl Scaler for MarkerScaler {
    fn scale(&mut self, dst: &mut VideoFrame, _src: &VideoFrame) -> ScalerStatus {
        for plane in dst.data.iter_mut() {
            if plane.is_null() {
                continue;
            }
            // SAFETY: `dst` is one of the input's conversion buffers,
            // allocated by `video_frame_init` for the conversion geometry
            // at connect — every non-NULL plane has linesize ≥ 1.
            unsafe {
                **plane = 0xAB;
            }
        }
        ScalerStatus::Success
    }
}

type Creations = Arc<Mutex<Vec<(VideoScaleInfo, VideoScaleInfo, VideoScaleType)>>>;

fn options(creations: Creations) -> VideoOutputOptions {
    let factory: ScalerFactory = Arc::new(move |dst, src, flags| {
        creations
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push((*dst, *src, flags));
        Ok(Arc::new(Mutex::new(MarkerScaler)) as Arc<Mutex<dyn Scaler + Send>>)
    });
    VideoOutputOptions {
        scaler_factory: Some(factory),
        log_sink: None,
    }
}

// --------------------------------------------------------------------------
// P2-09.1 — ring semantics with the live worker
// --------------------------------------------------------------------------

/// The ring hands out slots in order and wraps at `cache_size`; every
/// frame is delivered at its locked timestamp and adds one to `total`
/// (video_frames); after the worker stops (R61), the ring still accepts
/// `cache_size` more locks and then exhausts (the fold path returns
/// `None`).
#[test]
fn ring_semantics_with_live_worker() {
    let _serial = serialise();
    reset_log();
    let creations = Arc::new(Mutex::new(Vec::new()));
    let out = open(&info(30, 1, 3), &options(creations)).expect("open");
    assert!(out.connect(None, consumer, 1));

    // Four single frames → slots 0,1,2,0 (video_frames), each delivered
    // at its locked timestamp with the producer's fill byte.
    for (i, ts) in [1000u64, 2000, 3000, 4000].into_iter().enumerate() {
        let w0 = out.wake_count();
        let locked = out.lock_frame(1, ts).expect("free slot");
        // SAFETY: the slot frame was initialised for I420 16x8 (R03) —
        // plane 0 covers linesize[0] = 16 bytes.
        unsafe {
            *locked.data[0] = 0x11 + i as u8;
        }
        out.unlock_frame();
        wait_wakes(&out, w0 + 1);
    }
    let log = take_log();
    assert_eq!(
        log.iter().map(|d| (d.ts, d.d0)).collect::<Vec<_>>(),
        vec![(1000, 0x11), (2000, 0x12), (3000, 0x13), (4000, 0x14)]
    );
    assert_eq!(out.total_frames(), 4);
    assert_eq!(out.skipped_frames(), 0);

    // After the stop the ring still accepts `cache_size` locks (each
    // unlock frees a slot nobody consumes) and then exhausts — the failed
    // lock returns `None` (the fold itself is pinned by the module unit
    // tests and `gated_lag_folds_and_repeats` below).
    out.stop();
    let mut locked = 0;
    while out.lock_frame(1, 9000).is_some() {
        locked += 1;
        out.unlock_frame();
        assert!(locked <= 3, "ring accepted more than cache_size locks");
    }
    assert_eq!(locked, 3);
    assert!(out.lock_frame(1, 9500).is_none(), "exhausted → fold");
    drop(out);
}

// --------------------------------------------------------------------------
// P2-09.2 — two inputs with different formats
// --------------------------------------------------------------------------

/// Two inputs with different conversion formats: each gets its own
/// `FAST_BILINEAR` scaler (creation args `(dst = conv, src = out info)`)
/// and three conversion buffers; the delivered frames carry the scaler's
/// output planes (the marker byte + the conversion's linesize), not the
/// cache slot's.
#[test]
fn two_inputs_different_formats() {
    let _serial = serialise();
    reset_log();
    let creations: Creations = Arc::new(Mutex::new(Vec::new()));
    let out = open(&info(30, 1, 3), &options(creations.clone())).expect("open");

    // A: NV12 16x8 (format differs → scaler). B: I420 32x16 (size
    // differs → scaler).
    assert!(out.connect(
        Some(&VideoScaleInfo {
            format: VideoFormat::Nv12,
            width: 16,
            height: 8,
            range: VideoRangeType::Partial,
            colorspace: VideoColorspace::Cs709,
        }),
        consumer,
        1
    ));
    assert!(out.connect(
        Some(&VideoScaleInfo {
            format: VideoFormat::I420,
            width: 32,
            height: 16,
            range: VideoRangeType::Partial,
            colorspace: VideoColorspace::Cs709,
        }),
        consumer,
        2
    ));
    // Duplicate identity → false, no state change.
    assert!(!out.connect(None, consumer, 1));

    let creations = creations.lock().unwrap_or_else(|e| e.into_inner());
    assert_eq!(creations.len(), 2);
    for (_, src, flags) in creations.iter() {
        assert_eq!(src.format, VideoFormat::I420);
        assert_eq!((src.width, src.height), (16, 8));
        assert_eq!(*flags, VideoScaleType::FastBilinear);
    }
    assert_eq!(creations[0].0.format, VideoFormat::Nv12);
    assert_eq!(creations[1].0.width, 32);
    assert_eq!(creations[1].0.height, 16);
    drop(creations);

    // One frame: both inputs receive the scaled frame — the marker byte
    // and the conversion's linesize (NV12 16x8 → 16; I420 32x16 → 32).
    let w0 = out.wake_count();
    assert!(out.lock_frame(1, 777).is_some());
    out.unlock_frame();
    wait_wakes(&out, w0 + 1);

    let log = take_log();
    assert_eq!(log.len(), 2);
    assert_eq!(
        log[0],
        Delivery {
            param: 1,
            ts: 777,
            ls0: 16,
            d0: 0xAB
        }
    );
    assert_eq!(
        log[1],
        Delivery {
            param: 2,
            ts: 777,
            ls0: 32,
            d0: 0xAB
        }
    );
    assert_eq!(out.total_frames(), 1);

    // Disconnect both → inactive.
    assert!(out.disconnect2(consumer, 1));
    assert!(out.disconnect2(consumer, 2));
    assert!(!out.active());
    drop(out);
}

// --------------------------------------------------------------------------
// P2-09.3 — producer/consumer lock/unlock
// --------------------------------------------------------------------------

/// A producer thread writes a pixel pattern through the pointers
/// `lock_frame` handed out and unlocks; the consumer callback (worker
/// thread) reads the pattern back with the locked timestamp — the
/// producer/consumer hand-off of R10/R11 across real threads. The
/// producer keeps at most two frames in flight (the ring has four), so no
/// lock can fail (a failed lock would fold — R23).
#[test]
fn producer_consumer_lock_unlock() {
    let _serial = serialise();
    reset_log();
    let creations: Creations = Arc::new(Mutex::new(Vec::new()));
    let out = open(&info(30, 1, 4), &options(creations)).expect("open");
    assert!(out.connect(None, consumer, 42));

    let producer_out = out.clone();
    let producer = thread::spawn(move || {
        for frame in 0..8u64 {
            // Keep ≤ 2 frames in flight: wait until the worker consumed
            // frame `frame - 2` (wake_count ≥ frame - 1).
            if frame >= 2 {
                assert!(
                    producer_out.wait_for_wakes(frame - 1, WAIT),
                    "worker starved the producer"
                );
            }
            let ts = 1000 + frame * 10;
            let locked = producer_out.lock_frame(1, ts).expect("ring has room");
            // SAFETY: the slot frame was initialised for I420 16x8 —
            // plane 0 covers 16 bytes.
            unsafe {
                std::slice::from_raw_parts_mut(locked.data[0], 16).fill(frame as u8);
            }
            producer_out.unlock_frame();
        }
    });
    producer.join().expect("producer thread");

    wait_wakes(&out, 8);
    let log = take_log();
    assert_eq!(log.len(), 8);
    for (i, d) in log.iter().enumerate() {
        assert_eq!(d.param, 42);
        assert_eq!(d.ts, 1000 + i as u64 * 10);
        assert_eq!(d.d0, i as u8, "frame {i}: the producer's pattern byte");
    }
    assert_eq!(out.total_frames(), 8);
    drop(out);
}

// --------------------------------------------------------------------------
// P2-09.4 — the 10-minute simulated run equals C
// --------------------------------------------------------------------------

/// 600 s at 30 fps = 18 000 frames. C's counter formula (R20): every
/// wake adds one `total += 1` per pass, including the final one — with
/// `count = 1` frames that is exactly one per frame (phase 1, zero inputs
/// connected — R24: the loop still runs and counts). Phase 2 pins the
/// repeat formula (R22: a `count = 2` frame adds 2 and delivers twice),
/// phase 3 the texture-encoder increments (R40).
#[test]
fn ten_minute_simulated_run_equals_c() {
    let _serial = serialise();
    reset_log();
    let creations: Creations = Arc::new(Mutex::new(Vec::new()));
    let out = open(&info(30, 1, 4), &options(creations)).expect("open");
    // The consumer connects BEFORE the run: a first-input connect resets
    // the counters (R36/Q-7), so connecting mid-run would zero phase 1.
    // Phase 1 runs with the input attached (R24 counts the same either
    // way — the delivery log is reset below to keep phase 2's pins).
    assert!(out.connect(None, consumer, 1));

    // Phase 1: 18 000 single frames.
    const FRAMES_10MIN: u64 = 600 * 30; // 18 000
    for ts in 0..FRAMES_10MIN {
        let w0 = out.wake_count();
        assert!(
            out.lock_frame(1, ts).is_some(),
            "ring starved at frame {ts}"
        );
        out.unlock_frame();
        wait_wakes(&out, w0 + 1);
    }
    assert_eq!(out.total_frames(), FRAMES_10MIN as u32);
    assert_eq!(out.skipped_frames(), 0);
    reset_log();

    // Phase 2: 1 000 repeated frames (count = 2): two passes, two `total`
    // increments per frame; the consumer sees both timestamps.
    for i in 0..1000u64 {
        let w0 = out.wake_count();
        assert!(out.lock_frame(2, 50_000 + i).is_some());
        out.unlock_frame();
        wait_wakes(&out, w0 + 1);
    }
    assert_eq!(out.total_frames(), (FRAMES_10MIN + 2000) as u32);
    let log = take_log();
    assert_eq!(log.len(), 2000, "both passes delivered");
    assert_eq!(log[0].ts, 50_000);
    assert_eq!(log[1].ts, 50_000 + 33_333_333);

    // Phase 3: texture-encoder increments (R40) — straight onto the root.
    for _ in 0..5 {
        out.inc_texture_frames();
    }
    for _ in 0..3 {
        out.inc_texture_skipped_frames();
    }
    assert_eq!(out.total_frames(), (FRAMES_10MIN + 2000 + 5) as u32);
    assert_eq!(out.skipped_frames(), 3);
    // The counters stay far below 2^32 here, so the u32 getters are exact
    // (the truncation itself is pinned by the module unit tests, R06).
    drop(out);
}

// --------------------------------------------------------------------------
// P2-09.5 — frame-rate-divisor children (24/30/60 + NTSC)
// --------------------------------------------------------------------------

/// The done-when table: for 24/30/60 and NTSC (30000/1001), the child
/// carries `fps_den *= d` in its `get_info`, the **unscaled** `frame_time`
/// copy and the root's rate/format/geometry (Q-4); divisor 0/1 → NULL;
/// freeing a child never stops the root (R52).
#[test]
fn divisor_children_24_30_60_ntsc() {
    let _serial = serialise();
    let creations: Creations = Arc::new(Mutex::new(Vec::new()));
    for (num, den) in [(24u32, 1u32), (30, 1), (60, 1), (30000, 1001)] {
        let out = open(&info(num, den, 3), &options(creations.clone())).expect("open");
        assert!(out.create_with_frame_rate_divisor(0).is_none());
        assert!(out.create_with_frame_rate_divisor(1).is_none());
        let child = out.create_with_frame_rate_divisor(2).expect("divisor 2");

        // Q-4: get_info → the child's (fps_den multiplied); get_frame_time
        // → the unscaled copy; get_frame_rate/format/width/height → root.
        assert_eq!(child.info().fps_num, num);
        assert_eq!(child.info().fps_den, den * 2);
        assert_eq!(
            child.frame_time(),
            1_000_000_000u64 * u64::from(den) / u64::from(num)
        );
        assert_eq!(child.frame_rate(), f64::from(num) / f64::from(den));
        assert_eq!(child.format(), VideoFormat::I420);
        assert_eq!((child.width(), child.height()), (16, 8));
        assert!(!out.stopped());
        drop(child);
        assert!(!out.stopped(), "freeing a child never stops the root");
        drop(out);
    }
}

/// End-to-end through a child of a 48 fps root: the input registers on
/// the root, the frame locks into the root's ring, and the worker steps
/// timestamps by the **root's** frame_time (Q-4 — the child's 24 fps
/// label changes nothing about the delivery cadence).
#[test]
fn child_delivery_uses_root_frame_time() {
    let _serial = serialise();
    reset_log();
    let creations: Creations = Arc::new(Mutex::new(Vec::new()));
    let out = open(&info(48, 1, 3), &options(creations)).expect("open");
    let child = out.create_with_frame_rate_divisor(2).expect("div 2");
    assert_eq!(child.info().fps_den, 2); // the 48/2 = 24 fps label

    assert!(child.connect(None, consumer, 1));
    let ft = 1_000_000_000u64 / 48; // 20 833 333 — the root's
    let w0 = child.wake_count();
    assert!(child.lock_frame(2, 100).is_some());
    child.unlock_frame();
    wait_wakes(&child, w0 + 1);

    let log = take_log();
    assert_eq!(
        log.iter().map(|d| d.ts).collect::<Vec<_>>(),
        vec![100, 100 + ft]
    );
    assert_eq!(out.total_frames(), 2);
    assert!(out.active());
    drop(child);
    drop(out);
}

// --------------------------------------------------------------------------
// R23 — the gated lag scenario (video_lag) with real threads
// --------------------------------------------------------------------------

/// The gate: the consumer parked inside its callback (encoder lag) lets
/// the producer run a full cache ahead; the failed locks fold into the
/// newest slot; after release the repeats are delivered and the counters
/// match the vector (slot `count = 3, skipped = 2` → `skipped_total = 2`,
/// `total = 4`).
#[test]
fn gated_lag_folds_and_repeats() {
    let _serial = serialise();
    reset_log();
    let creations: Creations = Arc::new(Mutex::new(Vec::new()));

    // The gate lives in a global: the `extern "C" fn` callback signature
    // cannot capture (nextest process isolation + the mutex keep this
    // honest for plain `cargo test` runs too).
    struct Gate {
        released: Mutex<bool>,
        cv: Condvar,
    }
    impl Gate {
        fn wait_released(&self) {
            let mut released = self.released.lock().unwrap_or_else(|e| e.into_inner());
            while !*released {
                released = self.cv.wait(released).unwrap_or_else(|e| e.into_inner());
            }
        }
        fn release(&self) {
            let mut released = self.released.lock().unwrap_or_else(|e| e.into_inner());
            *released = true;
            self.cv.notify_all();
        }
    }
    static GATE: Mutex<Option<Arc<Gate>>> = Mutex::new(None);
    static GATED_PARAM: AtomicUsize = AtomicUsize::new(usize::MAX);

    extern "C" fn gated_consumer(param: usize, data: &mut VideoData) {
        consumer(param, data);
        if GATED_PARAM.load(Ordering::SeqCst) == param
            && let Some(gate) = GATE.lock().unwrap_or_else(|e| e.into_inner()).clone()
        {
            gate.wait_released();
        }
    }

    let gate = Arc::new(Gate {
        released: Mutex::new(false),
        cv: Condvar::new(),
    });
    *GATE.lock().unwrap_or_else(|e| e.into_inner()) = Some(Arc::clone(&gate));
    GATED_PARAM.store(1, Ordering::SeqCst);

    let out = open(&info(30, 1, 2), &options(creations)).expect("open");
    assert!(out.connect(None, gated_consumer, 1));

    // Panic-safe guard: released BEFORE `out` drops (reverse declaration
    // order) so a worker parked in the callback can finish before the
    // join (hard-won lesson 2).
    struct GateGuard(Arc<Gate>);
    impl Drop for GateGuard {
        fn drop(&mut self) {
            self.0.release();
            GATED_PARAM.store(usize::MAX, Ordering::SeqCst);
        }
    }
    let _gate_guard = GateGuard(Arc::clone(&gate));

    let ft = 33_333_333u64;
    // vgate on; lock slot0 (ts=100), unlock — the worker parks in the
    // callback after recording the entry.
    let w0 = out.wake_count();
    assert!(out.lock_frame(1, 100).is_some());
    out.unlock_frame();
    let deadline = std::time::Instant::now() + WAIT;
    while log_len() == 0 {
        assert!(std::time::Instant::now() < deadline, "worker never entered");
        thread::yield_now();
    }

    // The producer runs a full cache ahead: slot1 (ts=200) queued, then
    // the ring exhausts — the two further locks fold into slot1.
    assert!(out.lock_frame(1, 200).is_some());
    out.unlock_frame();
    assert!(out.lock_frame(1, 300).is_none());
    assert!(out.lock_frame(1, 400).is_none());

    // Release: the worker finishes slot0, then delivers slot1 three times.
    gate.release();
    GATED_PARAM.store(usize::MAX, Ordering::SeqCst);
    wait_wakes(&out, w0 + 2);

    let log = take_log();
    assert_eq!(
        log.iter().map(|d| d.ts).collect::<Vec<_>>(),
        vec![100, 200, 200 + ft, 200 + 2 * ft]
    );
    assert_eq!(out.total_frames(), 4);
    assert_eq!(out.skipped_frames(), 2);
    drop(out);
}
