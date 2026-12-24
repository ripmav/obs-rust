# Test matrix: obs-audio-monitor-coreaudio buffering (P2-15.4)

- Test files: `crates/obs-audio-monitor-coreaudio/tests/buffering.rs`
- Task: P2-15.4
- Golden files: none (expected values are the **normative** S-065 §5.3
  state-machine outcomes — there are no conformance vectors for this
  backend yet, S-065 §8)

Spec: S-065 §5.3 (R26 playback refill, R27 fill loop, R28 completion /
starvation pause), §5.4 (R25 pause discard), §6 (D-1 — the required
deviation). Crate: `crates/obs-audio-monitor-coreaudio`. These tests drive
the portable [`buffering`](../../../crates/obs-audio-monitor-coreaudio/src/buffering.rs)
state machine through a fake `QueueActions` (the real AudioToolbox side
lives in the macOS-only `output` module); they run on **every** platform.

## `tests/buffering.rs` (integration, pure logic)

| Case                                        | Input                                                         | Expected                                                                                                                                                                                                                                                                                                                                                       | Platforms             | Status |
| ------------------------------------------- | ------------------------------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | --------------------- | ------ |
| `initial_wait_size_is_3x_buffer_size`       | `QueueBuffering::new(100)` + the three init-allocated buffers | `wait_size = 3 × buffer_size`; not paused; the buffers arrive via `push_empty_buffer` as the init allocates them (R24 steps 3/9)                                                                                                                                                                                                                               | Linux, Windows, macOS | pass   |
| `first_playback_fills_immediately`          | pushes of 150 + 150 + 100 bytes at `buffer_size` 100          | below `wait_size` nothing enqueues (the data accumulates); at `≥ wait_size` the refill runs, `wait_size` drops to **0** and all three buffers fill; from then on `wait_size` stays 0 (R26/R28) — pushes refill immediately, data accumulates with no empty buffers                                                                                             | Linux, Windows, macOS | pass   |
| `fill_buffer_threshold_and_payloads`        | 63 / 64 queued bytes through the completion side              | no fill below `buffer_size`; the fill payload is exactly one `buffer_size` chunk per enqueue (R27)                                                                                                                                                                                                                                                             | Linux, Windows, macOS | pass   |
| `starvation_pauses_and_resets_wait_size`    | fill 3 buffers, complete all 3 back, push 250 + 50            | all three back → `paused = true`, `wait_size = 3 × buffer_size`, one `pause` (R28); below the threshold the monitor stays paused; at the threshold the refill + one `start` run (R26 unpause)                                                                                                                                                                  | Linux, Windows, macOS | pass   |
| `pause_discards_new_data`                   | queue 300 bytes (one buffer enqueued), `discard_new_data`     | `new_data` empties (R25 — `deque_free(&new_data)`); the enqueued buffers are untouched; the queue itself is **not** paused                                                                                                                                                                                                                                     | Linux, Windows, macOS | pass   |
| `enqueue_failure_stops_and_drops_new_audio` | a failing fake enqueue at the refill threshold                | the failure is recorded (`enqueue_failed`), one `stop` (R27's `AudioQueueStop(queue, false)` — the two log lines live in the macOS module); the un-enqueued bytes stay queued; **further pushes are dropped** — `new_data` does not grow (the **D-1 deviation**: the C's unbounded growth is not reproduced); the failure is sticky until the state is rebuilt | Linux, Windows, macOS | pass   |
| `completion_after_failure_does_not_restart` | a completion after a failed enqueue                           | no re-enqueue attempt after the failure (the port stays stopped — the C's queue never restarts either, D-1); one buffer back ≠ starvation (3 needed) → no pause                                                                                                                                                                                                | Linux, Windows, macOS | pass   |

Notes: the fake `QueueActions` records the `enqueue` / `start` / `pause` /
`stop` side effects; the macOS `output` module implements the same trait
over the real `AudioQueue*` calls (+ the R27 log lines via
`mac-helpers.h`'s `success` shape). The D-2 reset serialisation and the
callback paths need the real queue — they are CI-verified (the macOS job
compiles them); the tone test is the user's manual gate (S-065 §8).
