# Test matrix: obs-audio-monitor-wasapi delay (P2-15.3)

- Test files: `crates/obs-audio-monitor-wasapi/tests/delay.rs`
- Task: P2-15.3
- Golden files: none (expected values are the **C behaviour as written** in
  `process_audio_delay`, `libobs/audio-monitoring/win32/wasapi-output.c` —
  there are no conformance vectors for this backend yet, S-065 §8)

Spec: S-065 §4.4 R10a (the A/V delay loop) + §4.2 (the monitor struct's
bookkeeping fields) + §6 (Q-3 — the dead fields are deleted). Crate:
`crates/obs-audio-monitor-wasapi`. The tests drive
\[`DelayState::process_audio_delay`\] directly — the pure-logic core of the
WASAPI playback path (the C reads the clock / video ts / pad off the
monitor, source and client; the port makes them explicit parameters) —
runnable on **every** platform. The COM path around it (GetCurrentPadding /
GetBuffer / the render write) is CI-verified; the "plays a tone" Done-when
is the user's manual gate (S-065 §8).

## `tests/delay.rs` (integration, pure state machine)

Test device mix format: 48 kHz stereo (`RATE`/`CH`); all times in ns unless
a frame count is stated.

| Case                                                    | Input                                                                                                 | Expected                                                                                                                                                                                | Platforms             | Status |
| ------------------------------------------------------- | ----------------------------------------------------------------------------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | --------------------- | ------ |
| `first_block_plays_when_in_sync`                        | one 1000-frame block, ts == video ts, pad 0                                                           | plays with its own frames + data; `prev_video_ts` takes the first `last_frame_ts` (R10a)                                                                                                | Linux, Windows, macOS | pass   |
| `rushing_block_is_held_and_plays_in_order`              | block ~1 s ahead of the video clock (diff > 75 ms, \|diff\| < 5 s, no stall)                          | held (`None` — the block stays queued); when the video catches up, the held block plays first (the loop examines the front)                                                             | Linux, Windows, macOS | pass   |
| `held_blocks_accumulate_and_play_front_to_front`        | two blocks held behind each other, then the video catches up                                          | they play in order (front first, each with its own data); later blocks accumulate behind the held front (R10a rushing shape)                                                            | Linux, Windows, macOS | pass   |
| `dragging_last_block_is_kept`                           | one block ~1 s behind the video clock (diff < -75 ms), alone in the buffer                            | **kept** (the `delay_buffer.size > 0` condition — the audio ends up slightly late rather than cut at the very end, R10a)                                                                | Linux, Windows, macOS | pass   |
| `dragging_block_is_dropped_when_another_follows`        | a held block, then the video clock jumps ~1 s ahead (the block now drags) with a newer block queued   | the dragged block is **dropped**, the next one examined and played (its own frame count)                                                                                                | Linux, Windows, macOS | pass   |
| `stale_audio_is_cut_before_the_push`                    | a held block, then > 1 s of silence (`now - last_recv_time > 1 s`)                                    | the leftover audio is cut **before** the push (the fresh block plays — its frame count proves the cut; the C's cut runs first)                                                          | Linux, Windows, macOS | pass   |
| `staleness_uses_unsigned_wrap`                          | a clock "before" the last recv (impossible on a monotonic clock — the C's unsigned subtraction wraps) | the wrapped difference reads as > 1 s → the cut runs (the held block is cut, the fresh one plays)                                                                                       | Linux, Windows, macOS | pass   |
| `no_video_frame_yet_plays_immediately`                  | `last_frame_ts == 0`, block "rushing" (diff 5 s)                                                      | `bad_diff` (`!last_frame_ts`) → plays immediately (no rushing/dragging gate)                                                                                                            | Linux, Windows, macOS | pass   |
| `huge_diff_is_bad_and_plays`                            | \|diff\| > 5 s                                                                                        | `bad_diff` → plays                                                                                                                                                                      | Linux, Windows, macOS | pass   |
| `stalled_video_clock_makes_diffs_bad`                   | video ts stalls; the audio is 200 ms ahead; `time_since_prev` (200 ms of audio) > 100 ms              | `bad_diff` (`time_since_prev > 100 ms`) → plays despite the rushing diff                                                                                                                | Linux, Windows, macOS | pass   |
| `video_advance_resets_time_since_prev`                  | stall (accumulate 10 ms), then the video advances, then stalls back at the original ts                | the accumulation resets when the video advances; `prev_video_ts` is **never updated again** (the C's bookkeeping, pinned as written); a stall back at the original ts accumulates again | Linux, Windows, macOS | pass   |
| `sync_offset_shifts_the_block_ts`                       | a block 900 ms ahead; `sync_offset = -900 ms`                                                         | rushes without the offset; plays with it (the C adds the source's `sync_offset` to the block ts before the loop)                                                                        | Linux, Windows, macOS | pass   |
| `pad_pulls_the_front_ts_back`                           | block 100 ms ahead; pad = 2400 frames @ 48 kHz (50 ms)                                                | rushes without the pad; plays with it (`front_ts = cur_ts - pad_ns` — R10a)                                                                                                             | Linux, Windows, macOS | pass   |
| `free_buffers_clears_the_queue_but_not_the_bookkeeping` | a held block, then `free_buffers()` (the R11 reconnect teardown)                                      | the queue + scratch are freed; `last_recv_time` / `prev_video_ts` / `time_since_prev` are **not** reset (as in C); the next call pushes fresh                                           | Linux, Windows, macOS | pass   |

Notes: the tests run on every platform (the delay module is portable — the
COM path is `#[cfg(windows)]`). The expectations pin the C behaviour as
written, quirks included: the `prev_video_ts` bookkeeping (only ever set
while 0 — the C never updates it afterwards), the dragging-last-block keep,
the unsigned staleness cut, the rushing block staying queued (later blocks
accumulate behind it). Q-3: the C's dead fields (`lowest_audio_offset`,
`delay_size`) are deleted from the port — nothing to pin. The resampler is
a seam (its numerics are out of scope — S-065 §4); the delay loop consumes
its output through the playback path, which is CI-verified only.
