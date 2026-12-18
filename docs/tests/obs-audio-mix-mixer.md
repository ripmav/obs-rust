# Test matrix: obs-audio-mix audio mixer (P2-13)

- Test file / issue: `crates/obs-audio-mix/tests/audiomix_vectors.rs` (the
  shared harness `crates/obs-audio-mix/tests/common/mod.rs` is a helper dir,
  no cases of its own); the unit tests live inline in
  `crates/obs-audio-mix/src/mixer.rs` / `crates/obs-audio-mix/src/source.rs`
  (out of the checker's mechanical scope, listed here for completeness)
- Task: P2-13.1/.2/.3/.4/.5
- Golden files: none — the goldens are the committed C-generated conformance
  vectors `test/conformance/vectors/audiomix/*.expected` (produced by
  `test/conformance/gen/audiomix_runner.c` against the pinned OBS 33.0.1
  checkout; `run.sh check audiomix` re-verifies them in CI)

Spec: S-032 §5.6 R30–R44 (+ §6.1, §8 Q-1/Q-2/Q-8, D-3). Crate:
`crates/obs-audio-mix`, modules `mixer` (the `audio_callback` port) and
`source` (the fake source: render dispatch, volume/actions, the ingestion
stand-in).

The integration cases replay the audiomix script language (a Rust port of
the C runner's loop — `tests/common/mod.rs`) through the real production
code and compare **byte-for-byte** against the committed vectors, including
the `log <level> <message>` lines (the port reproduces the C format strings
exactly — stricter than the spec's level-only log tolerance). Float
formatting reproduces the runner's `pf` (`%.9g` + the `nan`/`inf` classes).

| Case                                        | Input                                                                                              | Expected                                                                                                                          | Platforms             | Status |
| ------------------------------------------- | -------------------------------------------------------------------------------------------------- | --------------------------------------------------------------------------------------------------------------------------------- | --------------------- | ------ |
| `vector_10_basic_mix`                       | vector `10_basic_mix` (48 kHz stereo, 1 source, 3 sine blocks, `run 3`)                            | the C vector byte-exact: state lines (`audio_ts=1064000000`, `buf=3072`→`0`), tick lines, `mix … sum=15.0852089 peak=0.5`, `dump` | Linux, Windows, macOS | pass   |
| `vector_12_start_offset`                    | vector `12_start_offset` (a source 10 ms into the tick; a second source mid-tick in the next tick) | the C vector byte-exact (`start_point` = 480 then 416 frames; `audio_ts` = the tick end after the discard)                        | Linux, Windows, macOS | pass   |
| `vector_13_two_sources`                     | vector `13_two_sources` (two sources, the second mix-1-only via `mixers=2`)                        | the C vector byte-exact (mix 0 = a only; mix 1 = a+b; `run 0` no-op tick)                                                         | Linux, Windows, macOS | pass   |
| `vector_14_render_order`                    | vector `14_render_order` (composite scenes, shared child, inactive/removed, `mix_audio=0` view)    | the C vector byte-exact: `order a* b scene e scene2 c \| roots scene a a` (+ the removed-source tick)                             | Linux, Windows, macOS | pass   |
| `vector_18_ignore_audio_no_ts`              | vector `18_ignore_audio_no_ts` (forced `audio_ts`, max buffering 1 tick)                           | the C vector byte-exact: the buffering INFO/WARNING lines, `ts lag after ignoring: 957333333`, the restart state (`timing_set=0`) | Linux, Windows, macOS | pass   |
| `vector_19_double_root`                     | vector `19_double_root` (one source, three roots — Q-2)                                            | the C vector byte-exact: `roots a a a`, `sum=768 peak=0.75` (amplitude ×3)                                                        | Linux, Windows, macOS | pass   |
| `vector_20_buffering_dynamic`               | vector `20_buffering_dynamic` (a source 30 ms behind — Q-8)                                        | the C vector byte-exact: `adding 42 milliseconds …`, `out_ts=957333334`, `wait` 2→1→0, the final `buf=607`                        | Linux, Windows, macOS | pass   |
| `vector_21_buffering_fixed`                 | vector `21_buffering_fixed` (fixed mode, max 4 ticks)                                              | the C vector byte-exact: `Enabling fixed audio buffering … 85 milliseconds`, the 4 delayed `out_ts` windows                       | Linux, Windows, macOS | pass   |
| `vector_22_buffering_maxed`                 | vector `22_buffering_maxed` (dynamic, max 2, a 4096-frame block 100 ms behind)                     | the C vector byte-exact: the maxed WARNING, `ts lag after ignoring: 1`, the resync + the final restart state                      | Linux, Windows, macOS | pass   |
| `vector_23_discard_stopped`                 | vector `23_discard_stopped` (1500-frame partial buffer, audio stops)                               | the C vector byte-exact: the pending-stop trick clears the FIFO, final `audio_ts=0 pending=1`                                     | Linux, Windows, macOS | pass   |
| `vector_24_tasks`                           | vector `24_tasks` (two queued tasks)                                                               | the C vector byte-exact: tasks run only on `ret=1` ticks, FIFO order (`first`, `second`, `third`)                                 | Linux, Windows, macOS | pass   |
| `vector_37_monitoring`                      | vector `37_monitoring` (monitor-only + an unmuted dup source — Q-1)                                | the C vector byte-exact: tick 1 silent (stale `muted` copy), tick 2 through, the monitor-only store state                         | Linux, Windows, macOS | pass   |
| `vector_60_golden_8x6_10s`                  | vector `60_golden_8x6_10s` (8 sources × 6 mixes × 469 ticks = 10 s at 48 kHz)                      | the C vector byte-exact: every tick/order/mix line and all 469 `hashmix` lines                                                    | Linux, Windows, macOS | pass   |
| `golden_8x6_10s_hashes`                     | the same golden scenario, hash lines extracted                                                     | all 469 per-tick FNV-1a-64 PCM hashes equal the C build's (the P2-13.5 done-when, asserted explicitly)                            | Linux, Windows, macOS | pass   |
| `ingest_place_then_append`                  | unit: 3 × 1024-frame packets at the tick grid, fixed clock                                         | `audio_ts=1e9`, `buf=3072`, `next_ts_min=1063999999` (the 10_basic_mix ingestion shape)                                           | Linux, Windows, macOS | pass   |
| `get_source_volume_bands`                   | unit: R21 volume bands                                                                             | `1.0` / `0.5` / `0.0` at the 1e-4 dead bands; mute + disable → `0.0`                                                              | Linux, Windows, macOS | pass   |
| `mute_action_applies_at_frame`              | unit: a MUTE action 10 ms into the tick (frame 480)                                                | the audio-thread `muted` copy applies only inside R29 (Q-1); the ramp zeroes frames 480.. on every masked mix                     | Linux, Windows, macOS | pass   |
| `drop_arithmetic_direction`                 | unit: the R39 mul_div operands                                                                     | `drop` uses (rate, 1e9), the ts advance (1e9, rate): `48000` / `42666666` (the 18_ignore_audio_no_ts lag base)                    | Linux, Windows, macOS | pass   |
| `render_order_build`                        | unit: the 14_render_order scene graph                                                              | `order [a*, b, scene, e, scene2, c]`, `roots [scene, a, a]`                                                                       | Linux, Windows, macOS | pass   |
| `double_root_mixed_thrice`                  | unit: Q-2 (one source, three roots)                                                                | mixed 3× — peak `0.75` on channel 0                                                                                               | Linux, Windows, macOS | pass   |
| `dynamic_buffering_two_ticks`               | unit: the 20_buffering_dynamic trace                                                               | `out_ts` 957333334 → 978666667 → 1e9, `wait` 2→1→0, `total=2`, the INFO line, tick 2 mixes                                        | Linux, Windows, macOS | pass   |
| `discard_stopped_trick`                     | unit: the 23_discard_stopped trace                                                                 | final `audio_ts=0`, `pending=1`, empty FIFOs, `pending_stop=0`                                                                    | Linux, Windows, macOS | pass   |
| `maxed_is_equality`                         | unit: R36 (max 2, a 5-tick lag)                                                                    | `total_buffering_ticks` clamped to 2 (equality, not `>=`), the maxed WARNING                                                      | Linux, Windows, macOS | pass   |
| `monitoring_silence_uses_audio_thread_copy` | unit: the Q-1 render-order latency                                                                 | tick 0: `a` silenced (stale `cap.muted`), `cap` mixes; after the mute action: `cap` silent, `a` still silenced that tick          | Linux, Windows, macOS | pass   |
| `ignore_audio_lag_restart`                  | unit: the 18_ignore_audio_no_ts trace                                                              | `ts lag after ignoring: 957333333`, the restart (`audio_ts=0`, `pending=1`, `timing_set=0`), `out_ts` 978666667 → 1e9             | Linux, Windows, macOS | pass   |
| `zero_rate_rejected`                        | unit: `AudioMixer::new` with rate 0                                                                | `Err(ZeroSampleRate)` (C: SIGFPE — the typed deviation)                                                                           | Linux, Windows, macOS | pass   |
| `harness_set_float_property`                | harness smoke: `set volume 0.5` / `mute 1` / `sync_offset -1` + `render`                           | the C `strtod`/`strtoll` prefix semantics do not panic the sibling parse; the user copies update                                  | Linux, Windows, macOS | pass   |

Notes:

- **Scope / deferrals.** The 13 replayed vectors are the P2-13 done-when
  set. The fader/volmeter vectors (`40–46`, `50–56`) landed with P2-14 —
  they are replayed through the same harness but documented in
  `docs/tests/obs-audio-mix-fader.md` / `docs/tests/obs-audio-mix-volmeter.md`
  (the harness gained the `fader_*`/`meter_*`/`sig_halve` commands). The
  remaining audiomix scripts are **deferred**, each with the owning
  subtask: `30–33`, `39` (ingestion timing/resampler/stale-packet —
  P4-05 owns `obs_source_output_audio`; the fake source ports the R07–R16
  shape but not the R02/R03 numerics), `34` (the resampler hook numerics —
  P2-06.2), `35` (balance/force-mono — P2-16), `36` (filters — P2-16/
  P4-05), `38` (push-to-talk hotkeys — P4-05), `11`/`15`/`17` (the
  volume/mute/render-command vectors — the P2-16 kernels; the action
  machinery they need *is* ported here for Q-1), `16` (submix — the
  P4-05 ingestion feedback). The harness rejects the still-out-of-scope
  commands (`filter`, `resampler`, `hotkey`, `db`) rather than faking them.
- **The golden** (`60_golden_8x6_10s`, P2-13.5): generated by
  `test/conformance/scripts/audiomix/gen_golden_8x6_10s.py` (deterministic;
  8 sources × 6 `mix_audio` views × 469 ticks of 1024 frames = 480256 frames
  ≥ 480000 = 10 s at 48 kHz; exact-binary const/ramp/impulse data — no
  libm dependence; the sine path is pinned by `10_basic_mix`). The C side:
  `gen/audiomix_runner.c`'s `hash_mixes` command (FNV-1a-64 over the active
  mix region, little-endian float bytes) — the expected file is the runner's
  output (`run.sh check audiomix`: 41/41 — the 40 P2-13 vectors plus the
  P2-14 `46_fader_curve_1001` golden). The Rust side hashes the same
  bytes (`tests/common/mod.rs::cmd_hash_mixes`).
- **Tolerances:** none — every comparison is byte-exact (the spec's float
  tolerances are subsumed; the log comparison is the full text, stricter
  than the spec's level-only rule). `-0` equals `0` in the runner's `pf`
  (reproduced).
- **Shared-process safety:** every script gets a fresh `Harness` (no
  process-global state — the C runner relies on fork-per-script); verified
  with 10 iterations of `cargo test --tests -p obs-audio-mix` plus
  `cargo nextest run --workspace` (907/907).
- **Q-1/Q-2/Q-8** (spec §8) are pinned by `vector_37_monitoring` +
  `monitoring_silence_uses_audio_thread_copy` + `mute_action_applies_at_ frame` (Q-1), `vector_19_double_root` + `double_root_mixed_thrice` (Q-2)
  and `vector_20_buffering_dynamic` + `dynamic_buffering_two_ticks` (Q-8).
  D-3 (`ticks == 0` leaves `ts` unchanged) is implemented but not
  vector-reachable (the spec marks it unreachable through the vectors).
