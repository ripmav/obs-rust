//! The A/V delay state machine (S-065-R10a) — the pure-logic core of the
//! WASAPI playback path, runnable on **every** platform (the COM path
//! around it — GetCurrentPadding / GetBuffer / the render write — is
//! CI-verified; the "plays a tone" Done-when is the user's manual gate,
//! S-065 §8).
//!
//! Every case drives [`DelayState::process_audio_delay`] directly with
//! scripted inputs (the clock, the video ts, the block ts/frames/data and
//! the pad are explicit parameters — the C reads them off the
//! monitor/source/client; see the module docs). The expectations pin the C
//! behaviour as written, quirks included (the `prev_video_ts` bookkeeping,
//! the dragging-last-block keep, the unsigned staleness cut).

use obs_audio_monitor_wasapi::delay::DelayState;

/// The test device mix format: 48 kHz stereo (the engine-typical mirror
/// defaults).
const RATE: u32 = 48000;
const CH: u32 = 2;

fn state() -> DelayState {
    DelayState::new(RATE, CH)
}

fn block(frames: u32, fill: f32) -> Vec<f32> {
    vec![fill; frames as usize * CH as usize]
}

/// One playback call: push (ts, frames, data), run the loop.
fn play(
    s: &mut DelayState,
    now_ns: u64,
    last_frame_ts: u64,
    ts: u64,
    frames: u32,
    pad: u32,
) -> Option<(u32, Vec<f32>)> {
    let data = block(frames, 0.5);
    s.process_audio_delay(now_ns, last_frame_ts, 0, ts, frames, &data, pad)
        .map(|play| (play.frames, play.data.to_vec()))
}

// ------------------------------------------------------------- in sync

#[test]
fn first_block_plays_when_in_sync() {
    let mut s = state();
    // 1000 frames @ 48 kHz; pad 0; the video ts equals the audio ts →
    // diff 0 → the block plays with its own frames + data.
    let (frames, data) = play(&mut s, 0, 1000, 1000, 1000, 0).unwrap();
    assert_eq!(frames, 1000);
    assert_eq!(data.len(), 2000);
    assert!(data.iter().all(|&v| v == 0.5));
    // The video-advance bookkeeping: prev_video_ts takes the first
    // last_frame_ts (R10a).
    assert_eq!(s.prev_video_ts, 1000);
    assert_eq!(s.last_recv_time, 0);
}

// -------------------------------------------------------------- rushing

#[test]
fn rushing_block_is_held_and_plays_in_order() {
    let mut s = state();
    // The audio is ~1 s ahead of the video clock (diff > 75 ms, |diff| <
    // 5 s, no stall) → rushing: held (None — the block stays queued).
    assert!(play(&mut s, 100, 1000, 1_000_001_000, 480, 0).is_none());
    // The video catches up: the held block plays first (the loop examines
    // the front — the held block — before anything newer behind it).
    let (frames, data) = play(&mut s, 200, 1_000_001_000, 1_000_002_000, 480, 0).unwrap();
    assert_eq!(frames, 480);
    assert!(data.iter().all(|&v| v == 0.5));
}

#[test]
fn held_blocks_accumulate_and_play_front_to_front() {
    let mut s = DelayState::new(RATE, CH);
    let d1 = block(480, 0.1);
    let d2 = block(480, 0.2);
    // Two blocks held (rushing), in order.
    assert!(
        s.process_audio_delay(0, 1000, 0, 1_000_001_000, 480, &d1, 0)
            .is_none()
    );
    assert!(
        s.process_audio_delay(100, 1000, 0, 1_000_002_000, 480, &d2, 0)
            .is_none()
    );
    // The video catches up to the first: it plays (its own data — not the
    // second's); the second stays.
    let out = s
        .process_audio_delay(200, 1_000_001_000, 0, 1_000_002_000, 480, &d2, 0)
        .unwrap();
    assert_eq!(out.frames, 480);
    assert!(out.data.iter().all(|&v| v == 0.1));
    // The video catches up to the second: it plays.
    let out = s
        .process_audio_delay(300, 1_000_002_000, 0, 1_000_002_000, 480, &d2, 0)
        .unwrap();
    assert!(out.data.iter().all(|&v| v == 0.2));
}

// ------------------------------------------------------------- dragging

#[test]
fn dragging_last_block_is_kept() {
    let mut s = state();
    // A single block ~1 s behind the video clock (diff < -75 ms) — but it
    // is the LAST one in the buffer (the `size > 0` condition): kept, so
    // the audio ends up slightly late rather than cut at the very end.
    let (frames, data) = play(&mut s, 100, 1_000_000_000, 1000, 480, 0).unwrap();
    assert_eq!(frames, 480);
    assert!(data.iter().all(|&v| v == 0.5));
}

#[test]
fn dragging_block_is_dropped_when_another_follows() {
    let mut s = state();
    // Hold a block ahead of the clock (rushing), then let the video clock
    // jump ~1 s ahead: the held block is now ~1 s behind (dragging) with
    // a newer block queued behind it → dropped, the next one examined.
    assert!(play(&mut s, 0, 1000, 1_000_001_000, 480, 0).is_none());
    // The video is at 2 s; the held block (ts ~1 s) drags; the new block
    // (ts 2 s) is in sync → it plays (the dragged one was dropped).
    let (frames, _data) = play(&mut s, 100, 2_000_000_000, 2_000_000_000, 240, 0).unwrap();
    assert_eq!(frames, 240);
    // The buffer is empty now (both blocks consumed/dropped).
    assert!(play(&mut s, 200, 2_000_000_000, 2_000_000_000, 120, 0).is_some());
}

// ------------------------------------------------------------- staleness

#[test]
fn stale_audio_is_cut_before_the_push() {
    let mut s = state();
    // Hold a block (rushing) ...
    assert!(play(&mut s, 0, 1000, 1_000_001_000, 480, 0).is_none());
    // ... then > 1 s of silence: the next call cuts the leftover audio
    // BEFORE pushing — the fresh block plays (480 frames would be the held
    // block's count; 240 proves the cut happened).
    let (frames, _data) =
        play(&mut s, 2_000_000_000, 1_000_001_000, 1_000_001_000, 240, 0).unwrap();
    assert_eq!(frames, 240);
}

#[test]
fn staleness_uses_unsigned_wrap() {
    let mut s = state();
    // Hold a block (rushing) ...
    assert!(play(&mut s, 10, 1000, 1_000_001_000, 480, 0).is_none());
    // ... then a clock "before" the last recv (impossible on a monotonic
    // clock — but the C's unsigned subtraction wraps to a huge difference):
    // the cut runs — the held block is cut, the fresh one plays (480 would
    // be the held block's count; 240 proves the cut happened).
    let (frames, _data) = play(&mut s, 5, 1_000_001_000, 1_000_001_000, 240, 0).unwrap();
    assert_eq!(frames, 240);
}

// --------------------------------------------------------------- bad_diff

#[test]
fn no_video_frame_yet_plays_immediately() {
    // (a) last_frame_ts == 0 → bad_diff → the block plays even when
    // "rushing" (diff = 5 s > 75 ms).
    let mut s = state();
    let (frames, _data) = play(&mut s, 100, 0, 5_000_000_000, 480, 0).unwrap();
    assert_eq!(frames, 480);
}

#[test]
fn huge_diff_is_bad_and_plays() {
    // (b) |diff| > 5 s → bad_diff → plays (no rushing/dragging gate).
    let mut s = state();
    let (frames, _data) = play(&mut s, 100, 1000, 10_000_000_000, 480, 0).unwrap();
    assert_eq!(frames, 480);
}

#[test]
fn stalled_video_clock_makes_diffs_bad() {
    let mut s = state();
    // Call 1: an in-sync block at video ts 5000 (prev_video_ts = 5000).
    play(&mut s, 100, 5000, 5000, 480, 0).unwrap();
    // Call 2: the video clock STALLS at 5000; the audio is 200 ms ahead
    // (would be rushing) — but time_since_prev (200 ms of audio at 48 kHz
    // = 200 ms) exceeds 100 ms → bad_diff → the block plays.
    let (frames, _data) = play(&mut s, 200, 5000, 5000 + 200_000_000, 9600, 0).unwrap();
    assert_eq!(frames, 9600);
}

#[test]
fn video_advance_resets_time_since_prev() {
    let mut s = state();
    // prev_video_ts takes the first last_frame_ts ...
    play(&mut s, 100, 5000, 5000, 480, 0).unwrap();
    assert_eq!(s.prev_video_ts, 5000);
    // ... the video stalled: time_since_prev accumulates (480 frames @
    // 48 kHz = 10 ms).
    play(&mut s, 200, 5000, 5000, 480, 0).unwrap();
    assert_eq!(s.time_since_prev, 10_000_000);
    // ... the video advances: the accumulation resets — and prev_video_ts
    // is NEVER updated again (the C's bookkeeping, pinned as written).
    play(&mut s, 300, 9000, 9000, 480, 0).unwrap();
    assert_eq!(s.time_since_prev, 0);
    assert_eq!(s.prev_video_ts, 5000);
    // A stall back at the ORIGINAL ts accumulates again (prev is still
    // 5000).
    play(&mut s, 400, 5000, 5000, 480, 0).unwrap();
    assert_eq!(s.time_since_prev, 10_000_000);
}

// ----------------------------------------------------------- sync_offset

#[test]
fn sync_offset_shifts_the_block_ts() {
    let d = block(480, 0.5);
    // A block 900 ms ahead of the video clock: rushing (held).
    let mut s = DelayState::new(RATE, CH);
    assert!(
        s.process_audio_delay(100, 100_000_000, 0, 1_000_000_000, 480, &d, 0)
            .is_none()
    );
    // The same block with sync_offset = -900 ms: in sync → plays (the C
    // adds the source's sync_offset to the block ts before the loop).
    let mut s = DelayState::new(RATE, CH);
    let out = s
        .process_audio_delay(100, 100_000_000, -900_000_000, 1_000_000_000, 480, &d, 0)
        .unwrap();
    assert_eq!(out.frames, 480);
}

// -------------------------------------------------------------------- pad

#[test]
fn pad_pulls_the_front_ts_back() {
    let d = block(480, 0.5);
    // The block is 100 ms ahead of the video clock: rushing without the
    // pad ...
    let mut s = DelayState::new(RATE, CH);
    assert!(
        s.process_audio_delay(100, 100_000_000, 0, 200_000_000, 480, &d, 0)
            .is_none()
    );
    // ...but with the client's 50 ms of padding applied (2400 frames @
    // 48 kHz), front_ts moves back 50 ms → diff 50 ms → in sync → plays.
    let mut s = DelayState::new(RATE, CH);
    let out = s
        .process_audio_delay(100, 100_000_000, 0, 200_000_000, 480, &d, 2400)
        .unwrap();
    assert_eq!(out.frames, 480);
}

// ------------------------------------------------------------ free_buffers

#[test]
fn free_buffers_clears_the_queue_but_not_the_bookkeeping() {
    let mut s = state();
    // Hold a block (rushing) ...
    assert!(play(&mut s, 0, 1000, 1_000_001_000, 480, 0).is_none());
    // ... the reconnect teardown (R11) frees the queue + scratch but keeps
    // the staleness bookkeeping (the C does not reset it).
    s.free_buffers();
    // The next call pushes fresh — the held block is gone (its 480-frame
    // data would play if it were still queued; 240 proves the clear).
    let (frames, _data) = play(&mut s, 100, 1_000_001_000, 1_000_001_000, 240, 0).unwrap();
    assert_eq!(frames, 240);
    assert_eq!(s.last_recv_time, 100);
}
