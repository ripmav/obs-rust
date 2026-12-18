# Test matrix: `obs-encoder-output` pause/resume vectors (P2-22.2)

- Test file / issue: `crates/obs-encoder-output/tests/pause_vectors.rs`
  (the shared harness `crates/obs-encoder-output/tests/common/mod.rs` is a
  helper dir, no cases of its own); the unit tests live inline in
  `crates/obs-encoder-output/src/pause.rs` (out of the checker's mechanical
  scope, listed here for completeness)
- Task: P2-22.2 (spec S-041 §5.1 R08 + R05/R06(b); pause/unpause is
  explicitly NOT specified — §1.2/§11 — ported by reading the C)
- Golden files: `test/conformance/vectors/encoutput/enc_pause_resume.expected`
  (C-generated: `test/conformance/run.sh generate encoutput`; the script
  drives the real `obs_output_pause`/`video_pause_check`/`pause_reset` and
  the runner's `pause`/`pausestate`/`pausecheck`/`pausereset`/`emit_ts`
  commands added with P2-22.2)

| Case                                  | Input                                                                                                         | Expected                                                                                                                                                                                    | Platforms                          | Status |
| ------------------------------------- | ------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ---------------------------------- | ------ |
| `enc_pause_resume` replay (done-when) | the script's timeline through the ported pause logic + the harness's `obs_output_pause` model                 | the vector's `pause`/`pausestate`/`pausecheck`/`pausereset`/`emit_ts`/pkt/`echo` lines byte-for-byte, in order                                                                              | linux-x86_64, linux-aarch64 (LP64) | pass   |
| `ts_start` placement                  | `pause vo 1` at clock 1100000000, `last_video_ts=0`, 30 fps interval 33333333                                 | `ts_start = 0 + ((1100000000 + 2·33333333)/33333333)·33333333 = 1166666655` (`get_closest_v_ts`, obs-output.c:656)                                                                          | linux-x86_64, linux-aarch64 (LP64) | pass   |
| `video_pause_check` branches (R06(b)) | `pausecheck` at ts < ts_start / ts ≥ ts_start / ts == ts_end / not paused                                     | deliver / hold / deliver + clear (`ts_start = ts_end = 0`) / deliver; `last_video_ts` updates on EVERY check                                                                                | linux-x86_64, linux-aarch64 (LP64) | pass   |
| `ts_offset` accumulation              | unpause at clock 1166666666 (`end_pause`, obs-output.c:648)                                                   | `ts_end = 1233333332`, `ts_offset += ts_end - ts_start = 66666677`; a mid-pause packet has `sys == dts` (the offset lands at the UNPAUSE); a post-unpause packet: `sys_usec = usec + 66666` | linux-x86_64, linux-aarch64 (LP64) | pass   |
| second pause cycle                    | `pause vo 1` / `pause vo 0` with the clock advanced between                                                   | `ts_start = 1333333331`, `ts_end = 1366666664`, `ts_offset = 100000010` (accumulates across cycles)                                                                                         | linux-x86_64, linux-aarch64 (LP64) | pass   |
| `pause_reset` (R05)                   | `pausereset` after the cycles; the harness also resets at `start` (first callback)                            | all four fields zero; post-reset packets carry no offset shift                                                                                                                              | linux-x86_64, linux-aarch64 (LP64) | pass   |
| `obs_output_pause` guards             | the harness models CAN_PAUSE + active + already-in-state (obs-output.c:825–838)                               | a non-pausable/inactive output returns false; a repeat pause/unpause is a true no-op                                                                                                        | linux-x86_64, linux-aarch64 (LP64) | pass   |
| pause-state unit tests                | `PauseData` field maths (`reset`/`video_pause_check(_internal)`/`end_pause`/`pause_can_*`/`get_closest_v_ts`) | the C semantics field for field (obs-encoder.c:799/1510/1528, obs-output.c:648/656/665/670); `interval == 0` panics (the C SIGFPEs)                                                         | linux-x86_64, linux-aarch64 (LP64) | pass   |

Notes:

- C-parity source of truth: `libobs/obs-encoder.c` (`pause_reset` 799,
  `video_pause_check_internal` 1510, `video_pause_check` 1528, the R08
  timestamp pair 1404–1414) and `libobs/obs-output.c` (`end_pause` 648,
  `get_closest_v_ts` 656, `pause_can_start`/`pause_can_stop` 665/670,
  `obs_encoded_output_pause` 705, `obs_output_pause` 825) — pause/unpause is
  explicitly not specified (S-041 §1.2/§11), so the C is the only source.
- `encoder->paused` (the output-side flag) is fake input in the P2-22
  traces (the subtask's note — P4-23 owns the real wiring); the harness
  models the output's per-encoder `paused` flag exactly as
  `obs_encoded_output_pause` sets it.
- The fake core's `video_frame_interval_ns` (the stub fix mirrors obs.c:697,
  `util_mul_div64(1e9, fps_den, fps_num)`) is what `get_closest_v_ts`
  divides by; without it the C reference SIGFPEs on the pause path.
- The vector's remaining lines (creation logs, signals, the stop sequence)
  are the output object surface — P4-23. The audio-side pause
  (`audio_pause_check`/`pause_audio`/`unpause_audio`, obs-encoder.c:1771–1835)
  belongs to the audio buffering path — P4-22 (R07).
