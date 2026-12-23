//! Port of `process_audio_delay` (S-065-R10a) — the WASAPI backend's A/V
//! delay state machine: keeps the monitor's audio from rushing ahead of or
//! dragging behind the video clock, by delaying or cutting blocks. The
//! whole machine is pure logic (the COM playback path around it —
//! `GetCurrentPadding` / `GetBuffer` / the render write — is
//! `#[cfg(windows)]`), so it is portable and tested on every platform.
//!
//! C pushes each playback block onto `monitor->delay_buffer` (three deque
//! items: the `u64` ts, the `u32` frame count, the data bytes) and then
//! loops over the queue: peek the front block's ts, compare it with the
//! video clock (`last_frame_ts`, minus the client's `pad`), and either
//! hold (rushing — the block stays queued), drop (dragging — the block is
//! cut, unless it is the last one), or play it (its frames + bytes move
//! into the caller's variables / the `buf` scratch).
//!
//! Reference quirks pinned here (S-065 §4.4 / §6):
//!
//! - **Q-3**: the C's dead fields (`lowest_audio_offset`, `delay_size`)
//!   are deleted — [`DelayState`] carries only the live bookkeeping.
//! - The staleness cut (`cur_time - last_recv_time > 1 s` → free the
//!   buffer) runs **before** the push, with unsigned (wrapping)
//!   subtraction — a stale clock difference reads as > 1 s.
//! - `prev_video_ts` is only ever set while 0 — the C never updates it
//!   afterwards (the bookkeeping below reproduces that as written).
//! - The dragging cut keeps the **last** block in the buffer (the
//!   `delay_buffer.size > 0` condition) — the audio ends up slightly late
//!   rather than cut at the very end.
//! - The ts arithmetic is the C's: `ts += sync_offset` and
//!   `front_ts = cur_ts - pad_ns` wrap in u64; `diff` is a signed
//!   two's-complement cast difference (wrapping — the C's
//!   overflow-is-UB shape, kept).

use std::collections::VecDeque;

use obs_util_small::uint128::util_mul_div64;

/// C: cut off audio if long-since leftover audio in the delay buffer —
/// `cur_time - last_recv_time > 1 s`.
const STALE_NS: u64 = 1_000_000_000;
/// C: delay audio if rushing — `diff > 75 ms`.
const RUSH_NS: i64 = 75_000_000;
/// C: cut audio if dragging — `diff < -75 ms`.
const DRAG_NS: i64 = -75_000_000;
/// C: `bad_diff` — `llabs(diff) > 5 s`.
const BAD_DIFF_NS: u64 = 5_000_000_000;
/// C: `bad_diff` — `time_since_prev > 100 ms` (the video clock stalled).
const VIDEO_STALL_NS: u64 = 100_000_000;
/// C: `util_mul_div64(*frames, 1000000000ULL, sample_rate)` — the
/// frame-count → nanosecond conversion factor.
const NS_PER_S: u64 = 1_000_000_000;

/// One queued block (C pushes the ts / frames / data as three deque
/// items; the port keeps them together — the same FIFO semantics).
struct DelayBlock {
    ts: u64,
    frames: u32,
    data: Vec<f32>,
}

/// The outcome of a successful [`DelayState::process_audio_delay`]: the
/// block to play.
pub struct DelayPlay<'a> {
    /// The popped block's frame count — C updates the caller's `*frames`
    /// to it (the caller then sizes the render write from it).
    pub frames: u32,
    /// The popped block's audio — C `*data = monitor->buf.array` (the
    /// scratch `DARRAY(float)`). The port hands out the scratch slice,
    /// **mutable**: the C scales it in place for the source volume before
    /// the `memcpy` (S-065-R10 step 7), which needs exactly this.
    pub data: &'a mut [f32],
}

/// C `struct audio_monitor`'s delay-loop bookkeeping (S-065 §4.2): the
/// fields `process_audio_delay` reads and writes. `sample_rate` /
/// `channels` are the device mix format (set at init from the mix format —
/// R08 step 6); the rest is the loop state. Q-3: the C's dead fields
/// (`lowest_audio_offset`, `delay_size`) are deleted.
pub struct DelayState {
    /// C `last_recv_time` — ns of the last playback (`os_gettime_ns`).
    pub last_recv_time: u64,
    /// C `prev_video_ts` — the source `last_frame_ts` of the last
    /// processed block (only ever set while 0 — see the module docs).
    pub prev_video_ts: u64,
    /// C `time_since_prev` — ns accumulated while the video ts did not
    /// advance.
    pub time_since_prev: u64,
    /// C `delay_buffer` — the queued blocks (the S-005 deque; the std
    /// `VecDeque` is the same plain FIFO for the operations used —
    /// push_back / pop_front / peek front / size).
    delay_buffer: VecDeque<DelayBlock>,
    /// C `buf` — the `DARRAY(float)` scratch the popped block's audio is
    /// copied into (the C's `da_resize(buf, size)` takes the byte count as
    /// the element count — the oversized `num` is never read; the port's
    /// scratch holds exactly the block's samples).
    buf: Vec<f32>,
    /// C `sample_rate` — the device mix rate.
    pub sample_rate: u32,
    /// C `channels` — the device mix channel count.
    pub channels: u32,
}

impl DelayState {
    /// A fresh delay state (C: the zeroed local struct — create/reset
    /// build one before init; `sample_rate` / `channels` are set from the
    /// mix format at init).
    ///
    /// # Panics
    ///
    /// A `sample_rate` of 0 violates the `util_mul_div64` precondition
    /// (the house port panics — S-024 Q-2/D-1; the C's MSVC divide error /
    /// Linux wrap are both fatal there too). A broken device (mix rate 0)
    /// never gets here: the resampler creation fails first (R08 step 6).
    pub fn new(sample_rate: u32, channels: u32) -> Self {
        Self {
            last_recv_time: 0,
            prev_video_ts: 0,
            time_since_prev: 0,
            delay_buffer: VecDeque::new(),
            buf: Vec::new(),
            sample_rate,
            channels,
        }
    }

    /// C `deque_free(&delay_buffer)` + `da_free(buf)` (R11 — the reconnect
    /// teardown). The staleness bookkeeping (`last_recv_time` /
    /// `prev_video_ts` / `time_since_prev`) is **not** reset, as in C. The
    /// C frees the deque/darray allocations; the port keeps the `Vec`
    /// capacities — invisible (the data is gone either way).
    pub fn free_buffers(&mut self) {
        self.delay_buffer.clear();
        self.buf.clear();
    }

    /// C `process_audio_delay` (S-065-R10a): push the block, run the
    /// delay loop, return the block to play (its frame count + the audio
    /// — the scratch slice) or `None` when nothing should play this call.
    ///
    /// The inputs the C reads off the monitor/source/clock are explicit
    /// parameters here: `now_ns` (C `os_gettime_ns()`), `last_frame_ts`
    /// and `sync_offset` (C `source->last_frame_ts` /
    /// `source->sync_offset`), `ts` (C `audio_data->timestamp -
    /// ts_offset`), `frames` and `data` (the resample output — C `*data`
    /// / `*frames`), `pad` (C `client->GetCurrentPadding`'s frame count).
    ///
    /// # Panics
    ///
    /// `data` must hold at least `frames * channels` samples (C reads
    /// `*frames * blocksize` bytes from the resample buffer — the
    /// resampler's output plane is that size; a shorter slice is a caller
    /// bug, and the C's over-read is UB).
    // The argument count mirrors the C input set (the C reads the same
    // values off the monitor/source/client inside the function; the pure
    // port makes them explicit) — splitting the group would obscure the
    // 1:1 mapping to `process_audio_delay(monitor, data, frames, ts, pad)`.
    #[allow(clippy::too_many_arguments)]
    pub fn process_audio_delay(
        &mut self,
        now_ns: u64,
        last_frame_ts: u64,
        sync_offset: i64,
        ts: u64,
        frames: u32,
        data: &[f32],
        pad: u32,
    ) -> Option<DelayPlay<'_>> {
        // C: cur_time = os_gettime_ns(); cut off audio if long-since
        // leftover audio in the delay buffer (unsigned wrap — a stale
        // clock difference reads as > 1 s). The cut runs BEFORE the push.
        if now_ns.wrapping_sub(self.last_recv_time) > STALE_NS {
            self.delay_buffer.clear();
        }
        self.last_recv_time = now_ns;

        // C: ts += monitor->source->sync_offset (u64 += i64 — the C's
        // two's-complement wrap).
        let ts = ts.wrapping_add(sync_offset as u64);

        // C: push the block (ts, frames, data — the three deque items).
        let block_samples = frames as usize * self.channels as usize;
        self.delay_buffer.push_back(DelayBlock {
            ts,
            frames,
            data: data[..block_samples].to_vec(),
        });

        // C: the video-advance bookkeeping — `prev_video_ts` is only ever
        // set while 0 (the C never updates it afterwards; the accumulation
        // runs while the video ts does not advance, the reset when it
        // does). Reproduced as written (the spec pins this shape).
        if self.prev_video_ts == 0 {
            self.prev_video_ts = last_frame_ts;
        } else if self.prev_video_ts == last_frame_ts {
            self.time_since_prev +=
                util_mul_div64(frames as u64, NS_PER_S, self.sample_rate as u64);
        } else {
            self.time_since_prev = 0;
        }

        // C: the delay loop — `while (delay_buffer.size != 0)`.
        while let Some(front) = self.delay_buffer.front() {
            // C: deque_peek_front(&delay_buffer, &cur_ts, sizeof(ts)).
            let cur_ts = front.ts;
            // C: front_ts = cur_ts - util_mul_div64(pad, 1e9, sample_rate)
            // — unsigned: wraps when the pad exceeds cur_ts (the C's
            // arithmetic, kept — the wrapped ts reads as a huge negative
            // diff → `bad_diff` → the block plays).
            let front_ts = cur_ts.wrapping_sub(util_mul_div64(
                pad as u64,
                NS_PER_S,
                self.sample_rate as u64,
            ));
            // C: diff = (int64_t)front_ts - (int64_t)last_frame_ts (signed;
            // wrapping — the C's overflow-is-UB shape, kept).
            let diff = (front_ts as i64).wrapping_sub(last_frame_ts as i64);
            let bad_diff = last_frame_ts == 0
                || diff.unsigned_abs() > BAD_DIFF_NS
                || self.time_since_prev > VIDEO_STALL_NS;

            // C: delay audio if rushing — return false WITHOUT consuming
            // the block (it stays queued; later blocks accumulate behind
            // it).
            if !bad_diff && diff > RUSH_NS {
                return None;
            }

            // C: pop the block (the ts item is discarded; the frames +
            // data items move into the caller's variables / the scratch).
            let block = self
                .delay_buffer
                .pop_front()
                .expect("the front was just peeked");

            // C: da_resize(buf, size) + deque_pop_front(buf.array, size).
            let block_samples = block.frames as usize * self.channels as usize;
            self.buf.clear();
            self.buf.extend_from_slice(&block.data[..block_samples]);

            // C: cut audio if dragging — this block is dropped, the next
            // one examined; a dragging block that is the LAST one in the
            // buffer is kept (the `size > 0` condition — the audio ends up
            // slightly late rather than cut at the very end).
            if !bad_diff && diff < DRAG_NS && !self.delay_buffer.is_empty() {
                continue;
            }

            // C: *data = monitor->buf.array; return true.
            return Some(DelayPlay {
                frames: block.frames,
                data: &mut self.buf,
            });
        }

        // C: empty buffer — nothing played this call.
        None
    }
}
