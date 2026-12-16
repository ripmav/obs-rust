//! The `Clock` seam (P2-10.1).
//!
//! Spec S-044 §9 (implementation notes): *"Do not call a clock or sleep
//! directly: give the audio loop a `Clock { now_ns(), sleep_until(ns) }`"*.
//! This module defines that trait once for the whole crate — the graphics
//! frame loop ([`crate::graphics_loop`], C `obs_graphics_thread_loop` /
//! `video_sleep`, S-058 §5.1/§5.5) is its first consumer on this branch; the
//! audio loop (P2-08, `audio_output.rs`, landed on the parallel
//! `feat/p2-08-audio-io` branch) models the same shape and promotes to this
//! seam unchanged.
//!
//! - [`Clock`] — `now_ns()` + `sleep_until(ns)`; all timing code takes
//!   `&dyn Clock` (the P2-10.1 done-when).
//! - [`SystemClock`] — the real implementation (`Instant`-based monotonic
//!   nanoseconds; `sleep_until` of a past due time returns at once, like
//!   C `os_sleepto_ns` which returns false for `target < now`).
//! - [`FakeClock`] — the lock-free fake for the frame-loop tests and the
//!   conformance harness: the Rust form of the obsvideo runner's clock fake
//!   (`test/conformance/gen/obsvideo_runner.c`: `clock` / `clock_step` /
//!   `sleep_result` — `now_ns` advances by `step` after **every** read,
//!   `sleep_until` moves the clock to the target exactly like the runner's
//!   `g_now = t` on a reached deadline).
//!
//! The video worker (P2-09 [`crate::video_output`]) is semaphore-driven and
//! reads no clock in its production path (its `Instant` use is the bounded
//! `wait_for_wakes` test seam), so the only timing code on this branch that
//! needs the seam is the frame loop — which takes `&dyn Clock` throughout.
//!
//! Reference: `/home/ripmav/projects/obs-studio/libobs/util/platform-nix.c`
//! (`os_gettime_ns`, `os_sleepto_ns`) + `test/conformance/gen/obsvideo_runner.c`.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

/// The clock seam (S-044 §9): no timing code calls a clock or a sleep
/// directly — it takes `&dyn Clock` and drives everything through these two
/// operations. Deliberately minimal (the shape both the P2-08 audio loop and
/// the P2-10 frame loop need); `sleep_until` has no result because the real
/// clock blocks until the deadline (a past due time returns at once).
pub trait Clock: Send + Sync {
    /// C `os_gettime_ns()` — monotonic nanoseconds (C: `CLOCK_MONOTONIC`).
    fn now_ns(&self) -> u64;
    /// C `os_sleepto_ns(ns)`: block until the absolute time `ns` (same time
    /// base as [`Clock::now_ns`]); a due time at or behind `now` returns at
    /// once (C returns false for `target < now` — the caller's catch-up
    /// branch, see [`crate::graphics_loop::GraphicsLoop::frame`]).
    fn sleep_until(&self, ns: u64);
}

/// The real clock: `Instant`-based monotonic nanoseconds and a
/// `thread::sleep` of the remaining duration.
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

/// The fake clock for the frame-loop tests and conformance harness — the
/// Rust form of the obsvideo runner's clock fake (the `clock`,
/// `clock_step` and `sleep_result` script commands):
///
/// - [`Clock::now_ns`] returns the current value and then advances it by
///   `step` (C: `g_now += g_step` after **every** `os_gettime_ns` call —
///   `clock_step 7` in vector `13_fps_stats` makes a 2-read frame time
///   measurable);
/// - [`Clock::sleep_until`] moves the clock to the target (C runner:
///   `if (r) g_now = t` — the deadline is *reached*, so the clock lands
///   exactly on it; the runner's fake never blocks, it is driven in
///   lock-step with the loop).
///
/// The frame loop selects its sleep branch from the clock alone (it reads
/// `now` before sleeping and compares against the target — the C
/// `os_sleepto_ns` contract: false exactly when the deadline is already
/// behind), so the fake needs no scripted sleep *result*: a target behind
/// `now` never reaches [`Clock::sleep_until`] from the loop (the catch-up
/// branch runs instead), and every call the loop does make is the runner's
/// "deadline reached" case. See [`crate::graphics_loop`] for the equivalence
/// argument against the runner's `sleep_result` scripting.
#[derive(Debug)]
pub struct FakeClock {
    now: AtomicU64,
    step: AtomicU64,
    sleep_calls: AtomicU64,
}

impl FakeClock {
    /// A new fake clock reading `now` (the runner's `clock T` value; step 0,
    /// i.e. the clock only moves when the script moves it).
    #[must_use]
    pub fn new(now: u64) -> Self {
        Self {
            now: AtomicU64::new(now),
            step: AtomicU64::new(0),
            sleep_calls: AtomicU64::new(0),
        }
    }

    /// The runner's `clock T`: set the clock (the next read returns `ns`).
    pub fn set_now(&self, ns: u64) {
        self.now.store(ns, Ordering::SeqCst);
    }

    /// The current value **without** the read side effect (test inspection;
    /// the runner reads `g_now` only through the script commands).
    #[must_use]
    pub fn now(&self) -> u64 {
        self.now.load(Ordering::SeqCst)
    }

    /// The runner's `clock_step N`: every [`Clock::now_ns`] read advances
    /// the clock by `step` after returning its value.
    pub fn set_step(&self, step: u64) {
        self.step.store(step, Ordering::SeqCst);
    }

    /// The number of [`Clock::sleep_until`] calls (the runner's
    /// `ev sleepto <t> -> <r>` lines): the loop sleeps only while the
    /// deadline is ahead of the clock.
    #[must_use]
    pub fn sleep_calls(&self) -> u64 {
        self.sleep_calls.load(Ordering::SeqCst)
    }
}

impl Clock for FakeClock {
    fn now_ns(&self) -> u64 {
        let read = self.now.load(Ordering::SeqCst);
        self.now
            .fetch_add(self.step.load(Ordering::SeqCst), Ordering::SeqCst);
        read
    }

    fn sleep_until(&self, ns: u64) {
        self.sleep_calls.fetch_add(1, Ordering::SeqCst);
        // The runner's fake: a reached deadline moves the clock exactly to
        // the target (never blocks — the harness drives the loop in lock
        // step).
        self.now.store(ns, Ordering::SeqCst);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// [`SystemClock::now_ns`] is monotonic and starts near zero (the base
    /// is created at construction).
    #[test]
    fn system_clock_monotonic() {
        let clock = SystemClock::new();
        let a = clock.now_ns();
        let b = clock.now_ns();
        assert!(b >= a);
        assert!(a < 60_000_000_000, "base starts at construction, not boot");
    }

    /// A past due time returns at once (C `os_sleepto_ns` false path); a
    /// future one blocks until reached.
    #[test]
    fn system_clock_sleep_past_returns_at_once() {
        let clock = SystemClock::new();
        let start = std::time::Instant::now();
        clock.sleep_until(0);
        clock.sleep_until(clock.now_ns().saturating_sub(1));
        assert!(start.elapsed() < Duration::from_secs(1));
    }

    #[test]
    fn system_clock_sleep_until_blocks_to_target() {
        let clock = SystemClock::new();
        let target = clock.now_ns() + 5_000_000; // 5 ms
        clock.sleep_until(target);
        assert!(clock.now_ns() >= target);
    }

    /// The runner's `clock_step`: every read advances after returning.
    #[test]
    fn fake_clock_step_advances_after_every_read() {
        let clock = FakeClock::new(1000);
        clock.set_step(7);
        assert_eq!(clock.now_ns(), 1000);
        assert_eq!(clock.now_ns(), 1007);
        assert_eq!(clock.now(), 1014); // the peek does not advance
        clock.set_step(0);
        assert_eq!(clock.now_ns(), 1014);
    }

    /// `sleep_until` moves the clock exactly to the target and counts the
    /// call (the runner's `g_now = t` + `ev sleepto` line).
    #[test]
    fn fake_clock_sleep_moves_clock_to_target() {
        let clock = FakeClock::new(500);
        clock.set_step(3);
        clock.sleep_until(900);
        assert_eq!(clock.now(), 900);
        assert_eq!(clock.sleep_calls(), 1);
        // A read after the move still steps from the new value.
        assert_eq!(clock.now_ns(), 900);
        assert_eq!(clock.sleep_calls(), 1);
    }

    /// `set_now` is the runner's `clock T` command.
    #[test]
    fn fake_clock_set_now() {
        let clock = FakeClock::new(0);
        clock.set_now(1_000_000_000);
        assert_eq!(clock.now_ns(), 1_000_000_000);
    }
}
