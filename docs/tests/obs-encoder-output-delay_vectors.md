# Test matrix: `obs-encoder-output` delay vectors (P2-23.1/.2)

- Test file / issue: `crates/obs-encoder-output/tests/delay_vectors.rs`
  (the shared harness `crates/obs-encoder-output/tests/common/delay.rs`
  is a helper dir, no cases of its own; the unit tests live inline in
  `crates/obs-encoder-output/src/delay.rs`, out of the checker's
  mechanical scope, listed in the behaviour matrix for completeness)
- Task: P2-23.1 + P2-23.2 (spec S-041 §5.6 R70–R75, §12 R77; the
  pitfalls Q-7/Q-8/Q-9)
- Golden files: `test/conformance/vectors/encoutput/dl_start.expected`,
  `dl_stop_drop.expected`, `dl_force_stop.expected`,
  `dl_reconnect_preserve.expected`, `dl_reconnect_nopreserve.expected`
  (C-generated: `test/conformance/run.sh generate encoutput` — the
  scripts pre-existed the rewrite's Rust port and drive the real
  `obs-output.c` + `obs-output-delay.c` through
  `test/conformance/gen/encoutput_runner.c` + the fake core
  `gen/encoutput_stubs.c`/`gen/encoutput_out.c`)

| Case                                              | Input                                                                                                               | Expected                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                | Platforms                          | Status |
| ------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ---------------------------------- | ------ |
| `dl_start` replay (P2-23.1)                       | the script's timeline through the real `DelayOutput` + the harness's fake core (the runner's in-scope command loop) | the vector **in full**, byte-for-byte, in order: the release rule's boundaries — at `t = 3000000000` (elapsed == delay exactly) nothing releases (`delay_capturing=0`, the START message held), one nanosecond later the START releases (the plugin `start` + `begin_data_capture -> 1` lines land after the `--- one nanosecond more` echo), `refs` 1 → 0 across `actual_start`, the `info` line `delay=2 active_delay=2`; R70's `set_delay` line; **and** the interleaver's lines (the V0 delivery at the equal-`dts_usec` tie-break, the post-delivery `state` lines + the interleaved `queue` list — P2-24's interleaver, now real) | linux-x86_64, linux-aarch64 (LP64) | pass   |
| `dl_stop_drop` replay (P2-23.1, Q-9/R73)          | the script's timeline (stop at 3.0 s, packets at 3.6 s, drain at 5.5 s+)                                            | the vector **in full**, byte-for-byte: `stop` only queues the STOP message + `signal o stopping` (nothing else — Q-9); the packets behind the STOP (`queue o n=0 delayq=7:`); at 5.5 s+1 ns the STOP releases and the plugin `stop` receives the STOP REQUEST's timestamp (`plugin out o stop ts=3500000000`); the end thread's `cleanup_delay` drops the behind-STOP packets (the final `info` line `active_delay=0`); **and** the interleaver's lines (the V0 delivery + the `Total frames output: 1` line + the final state lines — P2-24's interleaver, now real)                                                                   | linux-x86_64, linux-aarch64 (LP64) | pass   |
| `dl_force_stop` replay (P2-23.1, R74/Q-8/Q-7)     | the script's timeline (force at 2 s+1 ns, restart at 10 s)                                                          | the vector **in full**, byte-for-byte (the script never delivers): the queue dropped (`delayq` 2 → 0), the plugin `stop ts=0`, **Q-8: `signal o stop code=0 last_error=-` twice** (the core's `end_data_capture` + the plugin's autoend `end_data_capture`), the restart with the accumulated batch size (Q-7: `batch=5` → `batch=10`, the `Maximum interleaver batch size … 10 packets` log), `refs=1 delay_capturing=0` after the restart's `delay_start`                                                                                                                                                                             | linux-x86_64, linux-aarch64 (LP64) | pass   |
| `dl_reconnect_preserve` replay (P2-23.2, R72/R75) | the script's timeline (drop at 2.1 s, outage packets at 6 s, `fire`)                                                | the vector **in full**, byte-for-byte: `signal_stop -5` → `delay_restart_refs` 0 → 1, `delay_capturing` → 0, `reconnecting=1`, `stop_code=-5`, `retries=1 cur_ms=1000`, the `Reconnecting in 1.00 seconds..` log + `reconnect timeout_sec=1`; during the outage the front is NOT released and `delay_ns` = now − front.ts = 3999999999 (`active_delay=3`); `fire` → `reconnect_success`, `delay_capturing=1`, `refs` 1 → 0, the buffer intact                                                                                                                                                                                           | linux-x86_64, linux-aarch64 (LP64) | pass   |
| `dl_reconnect_nopreserve` replay (P2-23.2, R75)   | the same timeline without the PRESERVE flag                                                                         | the vector **in full**, byte-for-byte: the active delay stays at the configured 2000000000 (`active_delay=2`) while reconnecting; the outage packets are consumed-and-dropped (no delivery — `delay_capturing=0`); the restart restores capturing                                                                                                                                                                                                                                                                                                                                                                                       | linux-x86_64, linux-aarch64 (LP64) | pass   |

Notes:

- C-parity source of truth: `libobs/obs-output-delay.c` (the whole file —
  `push_packet` 49, `process_delay_data` 67, `obs_output_cleanup_delay`
  83, `pop_packet` 100, `process_delay` 135, `obs_output_delay_start`
  148, `obs_output_delay_stop` 183, `obs_output_set_delay` 195) + the
  delay branches of `libobs/obs-output.c` (`obs_output_start` 397,
  `actual_start` 359, `actual_stop` 472 — the force branch 492–499 (Q-8),
  `obs_output_stop` 527, `force_stop` 549, `hook_data_capture` 2488 —
  the delay wiring 2502–2506, `begin_delayed_capture` 2652,
  `begin_data_capture` 2758, `end_data_capture_internal` 2875 — the
  delay branch 2891–2901 (R75), `end_data_capture_thread` 2837,
  `signal_stop` 3019 (R75), `can_reconnect` 3008, `output_reconnect`
  2957, `log_frame_info` 424, `calculate_batch_size` 2711 — R50/Q-7) and
  `libobs/obs-internal.h` (`delay_data` 1162, the delay fields
  1298–1307).
- **The interleaver (P2-24) is now wired:** the released packets route to
  the production `crate::interleave::Interleaver` behind the
  `delay_callback` seam, so the delivery lines (`plugin out … pkt`), the
  `total_frames` counter, the `state` line's interleaver fields
  (`queued`/`recv_*`/`hi_*`/`voff`/`aoff`/`batch`) and the `queue` line's
  interleaved list are all real — `dl_start`/`dl_stop_drop` replay **in
  full** now (the P2-23 exclusions are gone: the V0 delivery at the
  equal-`dts_usec` tie-break, the post-delivery `state` lines, the
  interleaved `queue` list and the `Total frames output: 1` line all
  compare byte-for-byte against the C oracle). `dl_force_stop`/
  `dl_reconnect_*` never deliver → the interleaver stays at the reset
  state (R40) → full byte-for-byte replays. The interleaver's own vectors
  (`il_*`) replay in `obs-encoder-output-interleave_vectors.md`.
- The fake core's thread model (the port is single-threaded): the
  end-of-capture thread runs at the settle point (the C fake core holds
  it back — `gen/encoutput_out.c`'s `tramp_main`/`eo_release`, the
  runner's `settle()`), the reconnect attempt's timer expires at `fire`
  (the C fake core's `eo_gate`). The runner's per-command `settle()`
  runs after every script line in the replays.
- The plugin shape is the runner's fake plugin (`fout_start` autobegin:
  `can_begin_data_capture` + `initialize_encoders` +
  `obs_output_begin_data_capture`; `fout_stop` autoend=1 default — Q-8's
  second stop signal needs it). `encoder->paused`/the audio pipeline/the
  frame-timing records (R09) are out of the `dl_*` scope (as in the
  P2-22 matrices).
- The vectors' remaining lines (the output object's lifecycle surface —
  creation/destroy, the signal-handler wiring, the reconnect thread
  backoff beyond the first attempt) are P4-23's; the `rc_*` vectors
  (R60–R63) are not replayed here (the first-attempt scheduling the
  `dl_reconnect_*` scripts observe is).
- The P2-23.3 smoke (20 s delay recording) is deferred with reason —
  see `docs/tests/obs-encoder-output-delay_behavior.md` + the task
  report; the delay behaviour is pinned by these vectors + the
  behaviour tests instead.
