//! P2-10 done-when scenarios for the graphics-thread frame loop
//! (`crates/obs-media-io/src/graphics_loop.rs` + `clock.rs`), driven
//! through the public API + the [`Clock`] seam.
//!
//! The done-whens covered here:
//!
//! - **P2-10.1** the clock seam: the loop runs through `&dyn Clock` with
//!   both implementations (the [`SystemClock`] run asserts the wall-clock
//!   invariants; the exact C arithmetic is pinned by the fake-clock runs).
//! - **P2-10.2** the **1000-frame fake-clock run equals the C trace**:
//!   the on-time run below reproduces, value for value, the output of the
//!   REAL C runner (`test/conformance/run.sh`'s `obsvideo` area —
//!   `gen/obsvideo_runner.c` #includes `libobs/obs-video.c`) for the
//!   script embedded in [`ontime_script`].
//! - **P2-10.3** the **drift test**: the catch-up run reproduces the C
//!   runner's output for the script embedded in [`catchup_script`]
//!   (500 on-time frames, one 50-interval catch-up frame, 499 on-time),
//!   plus the sustained-drift edge (the clock exactly one interval ahead
//!   → the loop never sleeps) and the `obs_get_video_frame_time` /
//!   `obs_get_active_fps` / `obs_get_average_frame_time_ns` getters.
//!
//! Ground-truth provenance: both C outputs were generated on this host
//! with the real runner (all 23 committed obsvideo vectors pass here) —
//! `obsvideo-runner <script>` from `test/conformance/run.sh check
//! obsvideo`'s build directory; the pinned values below are that output
//! (the `loop ->` / `counters` lines), cross-checked against the closed
//! form of the C `video_sleep` arithmetic. The scripts are embedded
//! verbatim so the traces are regenerable without touching the committed
//! vector set.
//!
//! Concurrency: the P2-10 port is single-owner (`&mut self`, no worker
//! threads — the vectors drive the loop single-threaded; the §7 lock
//! structure lands with the Phase-4 integration), so the P2-08/P2-09
//! `Gated`/`TEST_LOCK` worker patterns have nothing to guard here: every
//! test builds its own [`GraphicsLoop`] + fake clock (no process-global
//! state), which is what keeps `cargo test --tests` (shared-process) and
//! `cargo nextest` equally happy.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use obs_media_io::clock::{Clock, FakeClock, SystemClock};
use obs_media_io::graphics_loop::{GraphicsLoop, VframeBuffer, VideoOutputStopped};

/// The runner's mix video-output fake (C `video_output_stopped`:
/// `return ++stop_calls > stop_after;` — the runner's `stop_after NAME N`).
struct CountingStopped {
    calls: AtomicU64,
    after: u64,
}

impl CountingStopped {
    fn new(after: u64) -> Arc<Self> {
        Arc::new(Self {
            calls: AtomicU64::new(0),
            after,
        })
    }
}

impl VideoOutputStopped for CountingStopped {
    fn stopped(&self) -> bool {
        let call = self.calls.fetch_add(1, Ordering::SeqCst) + 1;
        call > self.after
    }
}

/// A mix that never stops (the 1000-frame runs' `stop_after M 2000`
/// within 1000 frames is equivalent; this keeps the intent explicit).
struct NeverStopped;

impl VideoOutputStopped for NeverStopped {
    fn stopped(&self) -> bool {
        false
    }
}

/// The runner's `loop ->` line check (post-frame context state).
fn assert_line(
    loop_state: &GraphicsLoop,
    last_time: u64,
    frame_time_total: u64,
    fps_total_ns: u64,
    fps_frames: u32,
) {
    let ctx = loop_state.context();
    assert_eq!(
        (
            ctx.last_time,
            ctx.frame_time_total_ns,
            ctx.fps_total_ns,
            ctx.fps_total_frames
        ),
        (last_time, frame_time_total, fps_total_ns, fps_frames)
    );
}

/// The C `video_fps` publication for `frames` frames over `fps_total_ns`
/// (R22: `(double)frames / ((double)ns / 1e9)` — the same IEEE operations
/// as C, so the comparison is exact).
fn c_fps(frames: u32, fps_total_ns: u64) -> f64 {
    frames as f64 / (fps_total_ns as f64 / 1e9)
}

/// P2-10.2 done-when: **1000 frames on the fake clock, on-time** — the
/// trace equals the C runner's output for:
///
/// ```text
/// core 16666667
/// trace 0
/// clock 1000000000
/// video_time 1000000000
/// ctx_new 16666667
/// mix_add M 1 8 8 8 8 BGRA 0 0 0
/// stop_after M 2000
/// clock_step 7
/// sleep_result 1
/// loop 1000
/// counters
/// ```
///
/// whose C output ends with
/// `counters total_frames=1000 lagged_frames=0 video_time=17666667000
/// fps=59.9999988 avg_frame_time_ns=7 mixes=1` — pinned value for value
/// below (the `%.9g` `59.9999988` is the exact f64
/// `60 / (1000000020 / 1e9)`).
#[test]
fn thousand_frame_ontime_run_equals_c_trace() {
    const INTERVAL: u64 = 16_666_667; // 60 fps
    const T0: u64 = 1_000_000_000;

    let mut loop_state = GraphicsLoop::new(INTERVAL);
    loop_state.new_context(INTERVAL, 0); // ctx_new 16666667
    loop_state.add_mix(true, CountingStopped::new(2000)); // stop_after M 2000
    let clock = FakeClock::new(T0); // clock 1000000000
    clock.set_step(7); // clock_step 7
    loop_state.set_video_time(T0); // video_time 1000000000

    for frame in 1..=1000_u64 {
        // Every frame runs (the mix never stops within 1000 calls).
        assert!(loop_state.frame(&clock), "frame {frame} stopped early");

        // The closed form of the C arithmetic (R23 on-time: count = 1).
        assert_eq!(loop_state.total_frames(), u32::try_from(frame).unwrap());
        assert_eq!(loop_state.lagged_frames(), 0);
        assert_eq!(
            loop_state.video_frame_time(),
            T0 + frame * INTERVAL,
            "frame {frame}"
        );

        // The C `loop ->` line at the checkpoints (frames 1, 2, the two
        // publication boundaries 60/960 and the last frame).
        match frame {
            1 => assert_line(&loop_state, T0, 7, INTERVAL, 1),
            2 => assert_line(&loop_state, T0 + INTERVAL, 14, 2 * INTERVAL, 2),
            60 => {
                // R22 publication: 60 * 16666667 = 1000000020 >= 1e9.
                assert_line(&loop_state, T0 + 59 * INTERVAL, 0, 0, 0);
                assert_eq!(loop_state.active_fps(), c_fps(60, 60 * INTERVAL));
                assert_eq!(loop_state.average_frame_time_ns(), 420 / 60);
            }
            960 => {
                assert_line(&loop_state, T0 + 959 * INTERVAL, 0, 0, 0);
                assert_eq!(loop_state.active_fps(), c_fps(60, 60 * INTERVAL));
                assert_eq!(loop_state.average_frame_time_ns(), 7);
            }
            1000 => assert_line(&loop_state, T0 + 999 * INTERVAL, 280, 40 * INTERVAL, 40),
            _ => {}
        }
    }

    // The C `counters` line.
    assert_eq!(loop_state.total_frames(), 1000);
    assert_eq!(loop_state.lagged_frames(), 0);
    assert_eq!(loop_state.video_frame_time(), 17_666_667_000);
    assert_eq!(loop_state.active_fps(), c_fps(60, 60 * INTERVAL)); // 59.9999988...
    assert_eq!(loop_state.average_frame_time_ns(), 7);
    assert_eq!(loop_state.mixes().len(), 1);
    // The on-time branch slept every frame (the C runner's
    // `ev sleepto <t> -> 1` lines).
    assert_eq!(clock.sleep_calls(), 1000);
    // The video clock and the fake clock agree (the sleep branch moves
    // the clock exactly to the target, like the runner's `g_now = t`).
    assert_eq!(clock.now(), loop_state.video_frame_time());
}

/// P2-10.3 done-when: the **drift** run — 500 on-time frames, one
/// catch-up frame (the clock jumps 50 intervals ahead while the sleep
/// "fails"), then 499 on-time frames — equals the C runner's output for:
///
/// ```text
/// core 16666667
/// trace 0
/// clock 1000000000
/// video_time 1000000000
/// ctx_new 16666667
/// mix_add M 1 8 8 8 8 BGRA 0 0 0
/// stop_after M 2000
/// clock_step 7
/// sleep_result 1
/// loop 500
/// sleep_result 0
/// clock 10166666850
/// loop 1
/// sleep_result 1
/// loop 499
/// counters
/// ```
///
/// whose C output ends with
/// `counters total_frames=1049 lagged_frames=49 video_time=18483333683
/// fps=59.9999988 avg_frame_time_ns=7 mixes=1`. The catch-up frame's C
/// line is `loop -> 1 last_time=9333333500 frame_time_total=0
/// fps_total_ns=0 fps_frames=0` (the 50-interval catch-up also crosses
/// the 1 s R22 boundary: 21 frames over 1166666690 ns publish, then the
/// accumulators reset).
#[test]
fn thousand_frame_catchup_run_equals_c_trace() {
    const INTERVAL: u64 = 16_666_667;
    const T0: u64 = 1_000_000_000;
    const CATCHUP_VT: u64 = 10_166_666_850; // T0 + 500*INTERVAL + 50*INTERVAL

    let mut loop_state = GraphicsLoop::new(INTERVAL);
    loop_state.new_context(INTERVAL, 0);
    loop_state.add_mix(true, CountingStopped::new(2000));
    let clock = FakeClock::new(T0);
    clock.set_step(7);
    loop_state.set_video_time(T0);

    // --- 500 on-time frames.
    for frame in 1..=500_u64 {
        assert!(loop_state.frame(&clock));
        assert_eq!(loop_state.total_frames(), u32::try_from(frame).unwrap());
        assert_eq!(loop_state.lagged_frames(), 0);
        assert_eq!(loop_state.video_frame_time(), T0 + frame * INTERVAL);
    }

    // --- the catch-up frame: the clock is 50 intervals ahead (the C
    // script's `clock 10166666850` after `sleep_result 0`).
    clock.set_now(CATCHUP_VT);
    assert!(loop_state.frame(&clock));
    // R23: diff = 50 intervals + 14 ns — the diff-computing read returns the
    // clock before its own post-read advance, so it carries 14 of the frame's
    // 21 ns total clock_step advance (3 reads). count = clamped / interval = 50;
    // video_time = cur + 50*interval.
    assert_eq!(loop_state.video_frame_time(), CATCHUP_VT);
    assert_eq!(loop_state.total_frames(), 550); // 500 + 50
    assert_eq!(loop_state.lagged_frames(), 49); // count - 1
    // The C line: the catch-up also publishes (21 frames since the last
    // reset at frame 480, over 1166666690 ns) and zeroes the accumulators.
    assert_line(&loop_state, T0 + 500 * INTERVAL, 0, 0, 0);
    assert_eq!(
        loop_state.active_fps(),
        c_fps(21, 20 * INTERVAL + 50 * INTERVAL)
    );
    assert_eq!(loop_state.average_frame_time_ns(), 7); // 147 / 21

    // --- 499 on-time frames again.
    for step in 1..=499_u64 {
        let frame = 500 + step;
        assert!(loop_state.frame(&clock));
        assert_eq!(
            loop_state.total_frames(),
            550 + u32::try_from(step).unwrap()
        );
        assert_eq!(loop_state.lagged_frames(), 49);
        assert_eq!(
            loop_state.video_frame_time(),
            CATCHUP_VT + step * INTERVAL,
            "frame {frame}"
        );
        if step == 1 {
            assert_line(&loop_state, CATCHUP_VT, 7, INTERVAL, 1);
        }
        if step == 60 {
            // The first post-catch-up publication (frame 561).
            assert_line(&loop_state, CATCHUP_VT + 59 * INTERVAL, 0, 0, 0);
            assert_eq!(loop_state.active_fps(), c_fps(60, 60 * INTERVAL));
            assert_eq!(loop_state.average_frame_time_ns(), 7);
        }
        if step == 499 {
            assert_line(
                &loop_state,
                CATCHUP_VT + 498 * INTERVAL,
                133,
                19 * INTERVAL,
                19,
            );
        }
    }

    // The C `counters` line.
    assert_eq!(loop_state.total_frames(), 1049); // 500 + 50 + 499
    assert_eq!(loop_state.lagged_frames(), 49);
    assert_eq!(loop_state.video_frame_time(), 18_483_333_683);
    assert_eq!(loop_state.active_fps(), c_fps(60, 60 * INTERVAL));
    assert_eq!(loop_state.average_frame_time_ns(), 7);
    assert_eq!(loop_state.mixes().len(), 1);
    // The catch-up frame did NOT sleep (the C script's `sleep_result 0`
    // frame takes the catch-up branch); the other 1000 did.
    assert_eq!(clock.sleep_calls(), 999);
}

/// P2-10.1: the seam is `&dyn Clock` — the loop runs with the real
/// [`SystemClock`] through a `&dyn Clock` reference (the compile-time
/// proof) and reproduces the C invariants: one frame per call
/// (`total_frames` grows by `count >= 1`), `video_time` advancing by at
/// least one interval per frame. The exact per-frame values are wall-clock
/// dependent (a scheduling stall takes the catch-up branch — still
/// conforming), so the run pins the invariants; the exact C arithmetic is
/// pinned by the fake-clock runs above.
#[test]
fn system_clock_seam_run() {
    const INTERVAL: u64 = 2_000_000; // 2 ms — ~6 ms of real time

    let clock = SystemClock::new();
    let dyn_clock: &dyn Clock = &clock; // P2-10.1: timing code takes &dyn Clock
    let mut loop_state = GraphicsLoop::new(INTERVAL);
    loop_state.new_context(INTERVAL, 0);
    loop_state.add_mix(true, Arc::new(NeverStopped));
    let vt0 = clock.now_ns();
    loop_state.set_video_time(vt0);

    for _ in 0..3 {
        assert!(loop_state.frame(dyn_clock));
    }

    // Each of the 3 calls adds count >= 1 (R23), so total_frames >= 3.
    // A scheduling stall takes the catch-up branch (count > 1) and adds
    // more — the exact total is wall-clock dependent.
    assert!(loop_state.total_frames() >= 3);
    // lagged = sum(count - 1) = total - calls = total - 3 (R23: every
    // call contributes count >= 1; a stall adds count - 1 to both).
    assert_eq!(loop_state.lagged_frames(), loop_state.total_frames() - 3);
    // The sleep branch sets video_time = target exactly; the catch-up
    // branch (a stall past the deadline) advances by interval*count >=
    // interval — either way video_time >= vt0 + 3 intervals.
    assert!(loop_state.video_frame_time() >= vt0 + 3 * INTERVAL);
}

/// P2-10.3 drift edge: with the clock held **exactly one interval ahead**
/// of `video_time`, every frame takes the catch-up branch (`os_sleepto_ns`
/// false: the deadline is behind) with `diff == interval` → `count = 1`:
/// the loop never sleeps, `lagged_frames` stays 0 and `video_time` tracks
/// the C arithmetic frame for frame.
#[test]
fn drift_clock_ahead_never_sleeps() {
    let mut loop_state = GraphicsLoop::new(100);
    loop_state.new_context(100, 0);
    loop_state.add_mix(true, CountingStopped::new(200));
    let clock = FakeClock::new(1100); // video_time + one interval
    loop_state.set_video_time(1000);

    for frame in 1..=100_u64 {
        assert!(loop_state.frame(&clock));
        assert_eq!(loop_state.total_frames(), u32::try_from(frame).unwrap());
        assert_eq!(loop_state.lagged_frames(), 0);
        assert_eq!(loop_state.video_frame_time(), 1000 + frame * 100);
        // The clock stays exactly one interval ahead (the C script would
        // keep `sleep_result 0` with the clock past the deadline).
        clock.set_now(loop_state.video_frame_time() + 100);
    }

    assert_eq!(clock.sleep_calls(), 0); // the deadline was never ahead
    assert_eq!(loop_state.video_frame_time(), 11_000);
    // The vframe tokens: 100 entries of count 1 (R23 — the mix is
    // inactive, so nothing was pushed; the counters above are the C
    // `counters` line's fields).
    assert!(loop_state.mixes()[0].vframes(VframeBuffer::Raw).is_empty());
}

/// P2-10.3: the `obs.c` getters — `obs_get_video_frame_time` (the video
/// clock), `obs_get_active_fps` / `obs_get_average_frame_time_ns` (the
/// last R22 publication) and the u32 lag counters.
#[test]
fn video_frame_time_getters() {
    let mut loop_state = GraphicsLoop::new(250_000_000);
    loop_state.new_context(250_000_000, 0);
    loop_state.add_mix(true, CountingStopped::new(100));
    let clock = FakeClock::new(0); // step 0: frame_time 0
    loop_state.set_video_time(0);

    for _ in 0..4 {
        loop_state.frame(&clock);
    }

    // obs_get_video_frame_time: the video clock (4 * 250 ms = 1 s).
    assert_eq!(loop_state.video_frame_time(), 1_000_000_000);
    // The 4th frame crossed 1 s: R22 published fps = 4 / 1.0 = 4 and
    // avg = 0 / 4 = 0 (step 0 -> frame_time 0).
    assert_eq!(loop_state.active_fps(), 4.0);
    assert_eq!(loop_state.average_frame_time_ns(), 0);
    assert_eq!(loop_state.total_frames(), 4);
    assert_eq!(loop_state.lagged_frames(), 0);
    // Before any publication the getters report the initial state.
    let mut fresh = GraphicsLoop::new(100);
    fresh.add_mix(true, Arc::new(NeverStopped));
    assert_eq!(fresh.active_fps(), 0.0);
    assert_eq!(fresh.average_frame_time_ns(), 0);
    assert_eq!(fresh.video_frame_time(), 0);
}
