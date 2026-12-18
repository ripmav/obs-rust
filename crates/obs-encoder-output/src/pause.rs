//! P2-22.2 — the pause state (`pause_data`), ported from
//! `libobs/obs-internal.h` (`struct pause_data`), `libobs/obs-encoder.c`
//! (`pause_reset`, `video_pause_check_internal`, `video_pause_check`) and —
//! because pause/unpause is explicitly **not** specified (S-041 §1.2/§11)
//! and must be ported by reading the C — the pause-state transitions the
//! output applies in `libobs/obs-output.c` (`end_pause`, `get_closest_v_ts`,
//! `pause_can_start`, `pause_can_stop`, and the `obs_encoded_output_pause`
//! shape they feed).
//!
//! `encoder->paused` (the `os_atomic` bool) is set by the **output**
//! (P4-23); the P2-22 traces feed it as fake input. The C guards the four
//! fields with `pause.mutex` (taken around every read/write in
//! `video_pause_check`/`audio_pause_check`/`pause_reset` and in the output's
//! pause path); the mutex belongs to the P4-23 object model — the port's
//! methods take `&mut self`, so the caller serialises (the C's critical
//! sections are exactly these `&mut` scopes).
//!
//! The pause timeline (read from the C):
//!
//! 1. the output requests a pause: `ts_start = get_closest_v_ts(...)` (the
//!    frame-boundary timestamp closest to the request), `paused = true`;
//! 2. every raw video frame runs [`PauseData::video_pause_check`]: frames
//!    with `ts >= ts_start` (and `ts != ts_end`) are **held** (dropped —
//!    R06(b): "a frame delivered before the audio has been seen is
//!    therefore *lost*, not queued" applies equally to pause);
//! 3. the output requests unpause: `end_pause` sets `ts_end` and accumulates
//!    `ts_offset += ts_end - ts_start`;
//! 4. the frame whose timestamp equals `ts_end` clears the pause
//!    (`ts_start = ts_end = 0`) and is delivered;
//! 5. packets emitted while paused carry `sys_dts_usec = dts_usec +
//!    ts_offset / 1000` (R08 — [`crate::timestamps::sys_dts_usec`]), so the
//!    downstream timeline shifts by the paused duration.

/// C: `struct pause_data` (obs-internal.h:1194) minus the mutex (the P4-23
/// object owns it; see the module docs).
///
/// Field order mirrors the C struct's data fields.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PauseData {
    /// C: `uint64_t last_video_ts` — the timestamp of the last frame the
    /// pause check saw (updated on *every* check, paused or not — the C's
    /// first line of `video_pause_check_internal`); the anchor for
    /// [`PauseData::get_closest_v_ts`].
    pub last_video_ts: u64,
    /// C: `uint64_t ts_start` — the pause start boundary (0 = not paused);
    /// set by the output's pause request.
    pub ts_start: u64,
    /// C: `uint64_t ts_end` — the pause end boundary (0 while the pause is
    /// open); set by the output's unpause request (`end_pause`).
    pub ts_end: u64,
    /// C: `uint64_t ts_offset` — the accumulated paused duration (ns);
    /// added to `sys_dts_usec` by R08.
    pub ts_offset: u64,
}

impl PauseData {
    /// C: `pause_reset(struct pause_data *pause)` (obs-encoder.c:799) —
    /// clears all four fields under `pause.mutex`. Called by
    /// `obs_encoder_start_internal` when the FIRST callback is registered
    /// (R05: "the paused flag is cleared, pause state reset").
    ///
    /// Note: the C also clears `encoder->paused` (the output-side flag) at
    /// the same point (obs-encoder.c:828, `os_atomic_set_bool(&encoder->
    /// paused, false)`) — that flag is P4-23's; the trace feeds it as fake
    /// input.
    pub fn reset(&mut self) {
        self.last_video_ts = 0;
        self.ts_start = 0;
        self.ts_end = 0;
        self.ts_offset = 0;
    }

    /// C: `video_pause_check_internal(struct pause_data *pause, uint64_t ts)`
    /// (obs-encoder.c:1510) — the hold decision for one raw video frame:
    ///
    /// - `last_video_ts = ts` (always — even when not paused);
    /// - not paused (`ts_start == 0`) → deliver (`false`);
    /// - `ts == ts_end` → the resume frame: clear the pause
    ///   (`ts_start = ts_end = 0`) and deliver (`false`);
    /// - `ts >= ts_start` → hold (`true`);
    /// - `ts < ts_start` (the request landed on a future boundary and this
    ///   frame precedes it) → deliver (`false`).
    pub fn video_pause_check_internal(&mut self, ts: u64) -> bool {
        self.last_video_ts = ts;
        if self.ts_start == 0 {
            return false;
        }
        if ts == self.ts_end {
            self.ts_start = 0;
            self.ts_end = 0;
        } else if ts >= self.ts_start {
            return true;
        }
        false
    }

    /// C: `video_pause_check(struct pause_data *pause, uint64_t timestamp)`
    /// (obs-encoder.c:1528) — the mutex wrapper around
    /// [`PauseData::video_pause_check_internal`]. The port's `&mut self`
    /// *is* the critical section (module docs), so this is the same call.
    pub fn video_pause_check(&mut self, timestamp: u64) -> bool {
        self.video_pause_check_internal(timestamp)
    }

    // ── the output-side transitions (obs-output.c; P4-23 owns the call
    //    sites — `obs_encoded_output_pause` — these are the state maths) ──

    /// C: `end_pause(struct pause_data *pause, uint64_t ts)`
    /// (obs-output.c:648) — the unpause step: when no `ts_end` is set yet,
    /// record it and accumulate the paused duration into `ts_offset`.
    /// (A second `end_pause` before the resume frame is a no-op — the C's
    /// `if (!pause->ts_end)` guard.)
    pub fn end_pause(&mut self, ts: u64) {
        if self.ts_end == 0 {
            self.ts_end = ts;
            // C: `pause->ts_offset += pause->ts_end - pause->ts_start;`
            // (unsigned wrapping arithmetic, as in the C).
            self.ts_offset = self
                .ts_offset
                .wrapping_add(self.ts_end.wrapping_sub(self.ts_start));
        }
    }

    /// C: `pause_can_start(struct pause_data *pause)` (obs-output.c:665) —
    /// a pause may start only when neither boundary is set.
    #[must_use]
    pub fn pause_can_start(&self) -> bool {
        self.ts_start == 0 && self.ts_end == 0
    }

    /// C: `pause_can_stop(struct pause_data *pause)` (obs-output.c:670) — a
    /// pause may stop only when it has started and not ended yet.
    #[must_use]
    pub fn pause_can_stop(&self) -> bool {
        self.ts_start != 0 && self.ts_end == 0
    }

    /// C: `get_closest_v_ts(struct pause_data *pause)` (obs-output.c:656) —
    /// the frame-boundary timestamp closest to `now`, anchored on
    /// `last_video_ts`:
    ///
    /// ```text
    /// last_video_ts + ((now - last_video_ts + 2*interval) / interval) * interval
    /// ```
    ///
    /// The C reads the interval from `obs->video.video_frame_interval_ns`
    /// (set by `obs_video_reset`, obs.c:697:
    /// `util_mul_div64(1000000000, fps_den, fps_num)`) and `now` from
    /// `os_gettime_ns()`; the port takes both as arguments (fake input in
    /// the traces — the encoutput fake core sets the interval the same way,
    /// mirroring obs.c:697). Unsigned wrapping arithmetic as in the C;
    /// `interval == 0` panics (the C SIGFPEs).
    #[must_use]
    pub fn get_closest_v_ts(&self, now_ns: u64, interval_ns: u64) -> u64 {
        let i2 = interval_ns.wrapping_mul(2);
        let k = now_ns.wrapping_sub(self.last_video_ts).wrapping_add(i2) / interval_ns;
        self.last_video_ts.wrapping_add(k.wrapping_mul(interval_ns))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `pause_reset` clears all four fields (obs-encoder.c:799).
    #[test]
    fn pause_reset_clears_everything() {
        let mut p = PauseData {
            last_video_ts: 111,
            ts_start: 222,
            ts_end: 333,
            ts_offset: 444,
        };
        p.reset();
        assert_eq!(p, PauseData::default());
    }

    /// The four `video_pause_check_internal` branches (obs-encoder.c:1510),
    /// read from the C:
    /// - not paused → false (and `last_video_ts` still updated);
    /// - `ts < ts_start` → false;
    /// - `ts >= ts_start`, `ts != ts_end` → true (held);
    /// - `ts == ts_end` → false + the pause clears.
    #[test]
    fn video_pause_check_branches() {
        let mut p = PauseData::default();

        // not paused: deliver, but last_video_ts is updated.
        assert!(!p.video_pause_check_internal(1000));
        assert_eq!(p.last_video_ts, 1000);

        // paused from 2000.
        p.ts_start = 2000;

        // a frame before the start boundary: deliver.
        assert!(!p.video_pause_check_internal(1500));
        // a frame inside the pause: hold.
        assert!(p.video_pause_check_internal(2500));
        // the resume frame (ts_end set by the output's unpause):
        p.ts_end = 3000;
        assert!(p.video_pause_check_internal(2800)); // still >= ts_start, != ts_end.
        assert!(!p.video_pause_check_internal(3000)); // == ts_end: clears.
        assert_eq!(p.ts_start, 0);
        assert_eq!(p.ts_end, 0);
        // after the clear: deliver again.
        assert!(!p.video_pause_check_internal(3500));
    }

    /// The held frame at `ts_end` clears the pause even when `ts_end < ts`
    /// ordering would suggest otherwise — `ts == ts_end` is checked before
    /// `ts >= ts_start` (the C's branch order).
    #[test]
    fn ts_end_check_precedes_ts_start_check() {
        // Degenerate state (the C never builds it), but the branch order is
        // observable: 4000 == ts_end wins over 4000 < ts_start.
        let mut p = PauseData {
            ts_start: 5000,
            ts_end: 4000,
            ..PauseData::default()
        };
        assert!(!p.video_pause_check_internal(4000));
        assert_eq!(
            p,
            PauseData {
                last_video_ts: 4000,
                ..PauseData::default()
            }
        );
    }

    /// `end_pause` (obs-output.c:648): sets `ts_end`, accumulates
    /// `ts_offset`; a second call before the resume frame is a no-op.
    #[test]
    fn end_pause_accumulates_once() {
        let mut p = PauseData {
            ts_start: 1000,
            ..PauseData::default()
        };
        p.end_pause(3000);
        assert_eq!(p.ts_end, 3000);
        assert_eq!(p.ts_offset, 2000);
        p.end_pause(9999); // no-op: ts_end already set.
        assert_eq!(p.ts_end, 3000);
        assert_eq!(p.ts_offset, 2000);
        // offsets accumulate across pause cycles (reset is the only clear).
        p.ts_start = 4000;
        p.end_pause(6000);
        assert_eq!(p.ts_offset, 2000); // still guarded by the old ts_end!
        assert_eq!(p.ts_end, 3000);
    }

    /// `pause_can_start` / `pause_can_stop` (obs-output.c:665/670).
    #[test]
    fn pause_guards() {
        let mut p = PauseData::default();
        assert!(p.pause_can_start());
        assert!(!p.pause_can_stop());

        p.ts_start = 100;
        assert!(!p.pause_can_start());
        assert!(p.pause_can_stop());

        p.ts_end = 200;
        assert!(!p.pause_can_start());
        assert!(!p.pause_can_stop());
    }

    /// `get_closest_v_ts` (obs-output.c:656) — the rounding arithmetic,
    /// verified against the C formula with the 30 fps interval the vectors
    /// use (`util_mul_div64(1e9, 1, 30) = 33333333`).
    #[test]
    fn closest_v_ts_rounds_to_the_frame_grid() {
        let interval = 33_333_333u64;
        let mut p = PauseData::default();

        // last_video_ts = 0: now=0 → (0 + 2i)/i = 2 → 2*i; now=i → 3*i …
        assert_eq!(p.get_closest_v_ts(0, interval), 2 * interval);
        p.last_video_ts = 1_066_666_666;
        // (1_100_000_000 - 1_066_666_666 + 66_666_666) / 33_333_333
        //   = 100_000_000 / 33_333_333 = 3 → +3*interval.
        assert_eq!(
            p.get_closest_v_ts(1_100_000_000, interval),
            1_066_666_666 + 3 * interval
        );
        // exactly on a boundary: now = last + k*interval → k+2.
        assert_eq!(
            p.get_closest_v_ts(1_066_666_666 + interval, interval),
            1_066_666_666 + 3 * interval
        );
    }

    /// The full pause/resume timeline (the done-when shape): pause at the
    /// closest boundary, hold frames inside, resume at `ts_end`, accumulate
    /// `ts_offset`, and the R08 sys-dts shift.
    #[test]
    fn pause_resume_timeline() {
        let interval = 33_333_333u64;
        let mut p = PauseData::default();

        // two frames delivered (the pause check runs on every frame).
        assert!(!p.video_pause_check_internal(1_000_000_000));
        assert!(!p.video_pause_check_internal(1_033_333_333));

        // the output pauses at clock 1_066_666_666 (fake input):
        let now = 1_066_666_666;
        assert!(p.pause_can_start());
        let start = p.get_closest_v_ts(now, interval);
        p.ts_start = start;

        // frames at/after the start are held …
        assert!(p.video_pause_check_internal(start + 1));
        // … until the resume frame.
        let now2 = start + interval / 2; // unpause mid-interval.
        assert!(p.pause_can_stop());
        let end = p.get_closest_v_ts(now2, interval);
        p.end_pause(end);
        assert_eq!(p.ts_offset, end - start);
        // a frame between start and end: still held.
        assert!(p.video_pause_check_internal(start + 1));
        // the frame at end: delivered + pause cleared.
        assert!(!p.video_pause_check_internal(end));
        assert_eq!(p.ts_start, 0);
        assert_eq!(p.ts_end, 0);
        // later frames: delivered.
        assert!(!p.video_pause_check_internal(end + 1));

        // R08: the sys-dts shift is ts_offset / 1000 (integer).
        let dts_usec = 1_000_000i64;
        assert_eq!(
            crate::timestamps::sys_dts_usec(dts_usec, p.ts_offset),
            dts_usec + (p.ts_offset / 1000) as i64
        );
    }

    #[test]
    #[should_panic]
    fn zero_interval_panics_like_the_c_sigfpes() {
        let p = PauseData::default();
        let _ = p.get_closest_v_ts(100, 0);
    }
}
