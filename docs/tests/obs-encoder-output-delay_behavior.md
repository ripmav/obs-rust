# Test matrix: `obs-encoder-output` delay behaviour (P2-23.1/.2/.3)

- Test file / issue: `crates/obs-encoder-output/tests/delay_behavior.rs`
  (the shared harness `crates/obs-encoder-output/tests/common/delay.rs`
  is a helper dir, no cases of its own); the queue-mechanics unit tests
  live inline in `crates/obs-encoder-output/src/delay.rs`
  (`release_is_strictly_greater_than_the_delay`,
  `drain_only_on_packet_arrival`, `delayed_stop_needs_a_later_packet`,
  `preserve_grows_the_delay_with_the_outage`,
  `no_preserve_drops_outage_packets`,
  `force_stop_drops_the_queue_and_calls_stop`,
  `force_stop_before_start_release_skips_plugin_stop`,
  `delay_start_guards`, `set_delay_warns_on_non_encoded`,
  `active_delay_truncates` — out of the checker's mechanical scope,
  listed here for completeness)
- Task: P2-23.1 + P2-23.2 + P2-23.3 (the done-whens; spec S-041 §5.6
  R70–R75; pitfalls Q-8/Q-9)
- Golden files: none (the value-wise pins drive the production code
  through the conformance fake core; the vector pins are in
  `docs/tests/obs-encoder-output-delay_vectors.md`)

| Case                                                                                                                                                | Input                                                                                                 | Expected                                                                                                                                                                                                                                                                                                                                                         | Platforms                          | Status |
| --------------------------------------------------------------------------------------------------------------------------------------------------- | ----------------------------------------------------------------------------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ---------------------------------- | ------ |
| `delay_of_20_seconds_measured` (P2-23.1 done-when: **delay of N seconds measured**; N = 20 — the smoke's number, the clock injected, no real sleep) | 20 s delay; START at t0 = 1 s; P1 at t0; arrivals at t0+20 s / +1 ns / t0+40 s / +1 ns                | at elapsed == 20 s exactly: held (strictly greater — R72); one ns later: the START releases + P1 delivers — measured release delay = 20 s + 1 ns; P2 measures the same at the next post-20 s arrival; `get_active_delay()` = 20 throughout                                                                                                                       | linux-x86_64, linux-aarch64 (LP64) | pass   |
| `delayed_stop_never_completes_without_packets` (Q-9/R73)                                                                                            | stop at 3 s; an hour passes (simulated); a packet arrives at 3600 s                                   | `stop` only queues the STOP + `signal o stopping`; no timer — after a simulated hour nothing completes; the later packet releases the STOP with the STOP REQUEST's stamp (`plugin out o stop ts=3000000000`)                                                                                                                                                     | linux-x86_64, linux-aarch64 (LP64) | pass   |
| `force_stop_emits_stop_signal_twice` (Q-8/R74)                                                                                                      | force_stop with the delayed START released (capturing)                                                | `signal o stop code=0 last_error=-` exactly twice (the core's `end_data_capture` + the plugin's autoend `end_data_capture`); the plugin `stop ts=0`; the queue dropped (`delayq` 0, `delay_ns` 0, both delay flags cleared)                                                                                                                                      | linux-x86_64, linux-aarch64 (LP64) | pass   |
| `force_stop_before_start_release_skips_plugin_stop` (R74)                                                                                           | force_stop before any packet (the START still queued, `delay_capturing=0`)                            | `call_stop = delay_capturing = false` → the plugin `stop` is skipped (and with it Q-8's second signal — one stop signal only); the queue is still dropped                                                                                                                                                                                                        | linux-x86_64, linux-aarch64 (LP64) | pass   |
| `preserve_grows_the_active_delay_with_the_outage` (P2-23.2 done-when: **test**)                                                                     | 2 s + PRESERVE; reconnect configured; drop at 2.1 s; outage packets at 6 s/8 s; `fire`; drain at 10 s | during the outage the front is NOT released and `active_delay_ns` = now − front.ts (3999999999 → 5999999999 — grows with the outage; `get_active_delay()` 3); `refs` 1 → 0 across the restart; `reconnect_success`; the buffer intact; after the restart the front drains (elapsed 7.999… s > the grown 5.999… s — PRESERVE's point: no flush during the outage) | linux-x86_64, linux-aarch64 (LP64) | pass   |
| `no_preserve_keeps_delay_and_drops_outage_packets` (P2-23.2, R75)                                                                                   | the same without PRESERVE                                                                             | the active delay stays at the configured 2000000000 (`active_delay` 2); the outage packet is consumed-and-dropped (no delivery — `delay_capturing=0`); after the restart the buffer drains normally                                                                                                                                                              | linux-x86_64, linux-aarch64 (LP64) | pass   |

Notes:

- **P2-23.3 (the 20 s delay recording smoke) — deferred with reason.**
  The smoke needs the full output/recording pipeline: the output object
  (`obs-output.c` — P4-23), a real file/mux output (the ffmpeg outputs —
  P5), the encoder pipeline and the real clock. Building a 20 s
  real-recording harness is outside P2-23's scope (the same deferral
  pattern as P2-22's `enc_flow_sync`). The delay behaviour the smoke
  would observe is pinned instead by: `delay_of_20_seconds_measured`
  above (the 20 s delay measured through the injected clock — the smoke's
  substance, without the recording pipeline or a real sleep), the five
  `dl_*` conformance vectors (C-oracle replays —
  `docs/tests/obs-encoder-output-delay_vectors.md`) and the inline
  queue-mechanics unit tests. The recording-pipeline smoke lands with
  P4-23/P5 (the output object).
- The clock is injected throughout (the harness's `clock` command — the
  fake `os_gettime_ns`): **no test sleeps real time** (the 20 s delay is
  simulated; the tests run in microseconds). The delay queue is
  timer-free by design (drain only on packet arrival — R72/Q-9): no
  timer thread exists in the port or the tests.
- C-parity source of truth: `libobs/obs-output-delay.c` + the delay
  branches of `libobs/obs-output.c` (the line map is in the vectors
  matrix). The done-when tests drive the same production code
  (`DelayOutput`) as the vector replays, against the same fake core
  (`tests/common/delay.rs`'s `FakeOutputHost` — the port of
  `gen/encoutput_runner.c`'s fake core), minus the script layer.
- The `actual_start` stopping-event invariant (the C blocks on
  `os_event_wait`; every delay flow has the event signalled there —
  asserted, never hit): the conformance fake core's held-back threads
  make the C's ordering deterministic; the port models the threads as
  pending work (`settle`/`reconnect_fire`).
- Residual scope (with the owning subtasks, as in the crate's lib docs):
  the interleaver behind the `delay_callback` seam (P2-24), the output
  object's threads/signals/lifetimes (P4-23), the reconnect retry loop
  beyond the first attempt (R61/R62, D-3 — the `rc_*` vectors, P4-23).
