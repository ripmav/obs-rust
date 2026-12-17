# Test matrix: obs-audio-mix volmeters (P2-14.2/.3/.4)

- Test file / issue: `crates/obs-audio-mix/tests/audiomix_vectors.rs` (the
  shared harness `crates/obs-audio-mix/tests/common/mod.rs` is a helper dir,
  no cases of its own); the unit tests live inline in
  `crates/obs-audio-mix/src/volmeter.rs` / `crates/obs-audio-mix/src/source.rs`
  (out of the checker's mechanical scope, listed here for completeness)
- Task: P2-14.2 (volmeter peak) + P2-14.3 (true peak) + P2-14.4 (goldens)
- Golden files: none — the goldens are the committed C-generated conformance
  vectors `test/conformance/vectors/audiomix/5[0-6]_*.expected` (produced by
  `test/conformance/gen/audiomix_runner.c` against the pinned OBS 33.0.1
  checkout; `run.sh check audiomix` re-verifies them in CI)

Spec: S-032 §5.8 R50–R55 + §6.2 (true peak) (+ §8 Q-4, D-1). Crate:
`crates/obs-audio-mix`, module `volmeter` (the `obs_volmeter` API: the
sample-peak / true-peak + magnitude processing), with the audio-capture
callbacks (R14) + `source_muted` (R22) and the `"volume"`/`"destroy"`
signal connections in `source`.

The integration cases replay the audiomix script language (a Rust port of
the C runner's loop — `tests/common/mod.rs`) through the real production
code and compare **byte-for-byte** against the committed vectors. Float
formatting reproduces the runner's `pf` (`%.9g` + the `nan`/`inf` classes).

| Case                                                | Input                                                                                                               | Expected                                                                                                                                                                                                                              | Platforms             | Status |
| --------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | --------------------- | ------ |
| `vector_50_volmeter_basic`                          | vector `50_volmeter_basic` (a sine source through `output`; volume + user-mute changes)                             | the C vector byte-exact: the sine done-when — `mag -9.02014446 / peak -6.02060032` (ch0, volume 1), the `-6.02`-scaled second block, the user-mute block unscaled, the silent block's stale history peak (**Q-4**), `ip` never scaled | Linux, Windows, macOS | pass   |
| `vector_51_volmeter_peak_types`                     | vector `51_volmeter_peak_types` (impulse pair + 11 kHz sine, sample vs true peak)                                   | the C vector byte-exact: the true-peak done-when — the impulse reading unchanged (the interpolated points below the sample value), the sine's inter-sample peak `peak -0.4968611` above the `-1.93820012` sample peak                 | Linux, Windows, macOS | pass   |
| `vector_52_volmeter_framecount`                     | vector `52_volmeter_framecount` (frame counts 5/3/1/2/4/7/0)                                                        | the C vector byte-exact: only `floor(n/4)*4` samples feed the block's own peak, the trailing samples surface via the 4-sample history, `frames 0 → mag nan` (**Q-4**/R54)                                                             | Linux, Windows, macOS | pass   |
| `vector_53_volmeter_channels`                       | vector `53_volmeter_channels` (1/2/8-plane feeds, channel clamp, re-init)                                           | the C vector byte-exact: `meter_channels` 0→2→0→6, the stale magnitudes beyond the plane count (`mag[2..7]` kept while `peak[2..7] → -inf`) (**Q-4**)                                                                                 | Linux, Windows, macOS | pass   |
| `vector_54_volmeter_callbacks`                      | vector `54_volmeter_callbacks` (two meters on one source, removal, detach, destroy)                                 | the C vector byte-exact: capture callbacks newest-first (`other`, then `second`, `first`), the removed/detached/destroyed meters stop firing                                                                                          | Linux, Windows, macOS | pass   |
| `vector_55_volmeter_muted_flag`                     | vector `55_volmeter_muted_flag` (direct feed, `muted` flag with/without `user_muted`)                               | the C vector byte-exact: `muted && !user_muted → mul 0` (`mag/peak -inf`, `ip -6.02060032`), the user mute unscaled (R51)                                                                                                             | Linux, Windows, macOS | pass   |
| `vector_56_volmeter_unaligned_quirk`                | vector `56_volmeter_unaligned_quirk` (**D-1**: one plane at `buf+1`)                                                | the C vector byte-exact: only `meter_attach ret=1` (the runner suppresses the call's stdout; the port treats the plane as aligned — the spec allows it, the vector does not compare the values)                                       | Linux, Windows, macOS | pass   |
| `sine_input_yields_expected_db`                     | unit: the P2-14.2 done-when — 1 kHz / 0.5 sine, 1024 frames, both channels, volume 1 then 0.5                       | `mag -9.02014446 / -11.518919`, `peak -6.02060032 / -8.51937485`, `ip` unscaled; the volume-0.5 block `-15.0794897 / -12.0412006`                                                                                                     | Linux, Windows, macOS | pass   |
| `true_peak_test_signal_reading`                     | unit: the P2-14.3 done-when — the `51` test signals (16-frame impulse, 11 kHz / 0.8 sine), both peak modes          | the impulse reading `peak 0 / -2.49877477` (sample peak dominates); the sine's true peak `-0.4968611 / -2.99563622` above the `-1.93820012` sample peak; the §6.2 coefficients reproduce the C bit-exact                              | Linux, Windows, macOS | pass   |
| `frame_count_and_history_quirks`                    | unit: the `52` trace (ramp 5, const 3/1/2/4/7/0)                                                                    | the per-block peaks `-7.95880032 → -6.02060032 → …`, the NaN magnitude at 0 frames, the unchanged history (**Q-4**/R54)                                                                                                               | Linux, Windows, macOS | pass   |
| `magnitudes_beyond_plane_count_are_stale`           | unit: **Q-4** — 8-plane feed then a 2-plane feed                                                                    | channels `2..7` keep the stale magnitudes (`-12.0412006 …`), their peaks are zeroed (`-inf`)                                                                                                                                          | Linux, Windows, macOS | pass   |
| `muted_flag_semantics`                              | unit: R51 — `muted` with/without `user_muted`                                                                       | `mul 0 → mag/peak -inf`, `ip` unscaled; the user mute unscaled                                                                                                                                                                        | Linux, Windows, macOS | pass   |
| `nr_channels_clamping`                              | unit: R50 — `get_nr_channels` unattached / no packet / stereo / 5.1                                                 | `0 / 0 / 2` and the 5.1-source clamp to the output (`2` stereo, `6` 5.1)                                                                                                                                                              | Linux, Windows, macOS | pass   |
| `callback_order_and_removal`                        | unit: R55/R48 — two callbacks, removal                                                                              | newest registration first (`second`, `first`); removal erases the first matching param                                                                                                                                                | Linux, Windows, macOS | pass   |
| `unaligned_planes_treated_as_aligned`               | unit: **D-1** — the documented deviation                                                                            | the port's planes are always aligned: `peak 0` (not the C's `1.0`), the history **is** updated                                                                                                                                        | Linux, Windows, macOS | pass   |
| `capture_path_through_output_audio`                 | unit: R14/R22 — `output_audio` fires the registered capture callback                                                | the sine block through the source (`-9.02014446 / -6.02060032`); a user mute leaves the levels unscaled (R51)                                                                                                                         | Linux, Windows, macOS | pass   |
| `cross_source_reattach_displaces_old_registrations` | unit: P2-14 fix round — re-attach to a *different* source (latent edge; no committed vector re-attaches)            | the displaced registration is inert: the old source's audio does not meter, its volume signal does not move `cur_db`, and destroying the old source does not clobber the new attachment                                               | Linux, Windows, macOS | pass   |
| `short_plane_clamped_to_its_length`                 | unit: P2-14 fix round — a plane shorter than the declared frame count (latent edge; the C reads out of bounds — UB) | no panic: the peak is the history max, the history shifts by the samples that exist, the magnitude keeps the `take` semantics (mirrors the ingestion path's `src.len().min(frames)` guard)                                            | Linux, Windows, macOS | pass   |

Notes:

- **Scope / deferrals.** The volmeter surface is complete for the
  conformance vectors: `create`/`attach_source`/`add_callback`/
  `set_peak_meter_type` (R50–R55), the sample-peak + magnitude processing
  (R52/R53/R54) and the §6.2 true-peak interpolation. The capture-callback
  list + `source_muted` (R14/R22 — nominally P4-05 surface) are ported here
  because the volmeter's capture path *is* the P2-14.2 done-when
  (a deliberate, documented overlap; P4-05's object model integration
  untouched).
- **Q-4** (spec §8): channel magnitudes beyond the current plane count are
  never cleared (peaks are); each peak includes the 4-sample history (a
  silent block after a loud one still reports the old peak); frames `% 4`
  trailing samples are not part of the block's own peak — pinned by
  `vector_50_volmeter_basic` (last tick), `vector_52_volmeter_framecount`,
  `vector_53_volmeter_channels` + the two unit tests.
- **True peak (§6.2)**: the C comments disagree on 4× vs 5× oversampling —
  the port reproduces the coefficient vectors **exactly** as the C has them
  (`m3/m1/p1/p3`, the scalar accumulation order of §6.2's normative form);
  the goldens decide (`vector_51_volmeter_peak_types` +
  `true_peak_test_signal_reading` are byte-exact against the C build).
- **D-1** (misaligned planes): the reference prints a pointer diagnostic
  and reports `peak = 1.0` (skipping the history update). The port's planes
  are `Vec<f32>`s — always aligned — and the spec explicitly allows
  treating every plane as aligned ("the vector does not compare the
  values"): the misaligned path is **not** reproduced; the harness's
  `meter_misaligned` feeds the same 8 zero frames as an aligned plane and
  suppresses the call's output exactly like the runner (the vector's
  observable content is just `meter_attach ret=1`).
- **Tolerances:** none — every comparison is byte-exact (the spec's float
  tolerances are subsumed). The §6.2 note about the SIMD reference's
  different association order does not bite: the port's scalar order is
  §6.2's normative form and the C build (simde-emulated on this target)
  agrees bit-exact.
- **Shared-process safety:** every script gets a fresh `Harness` (no
  process-global state — the C runner relies on fork-per-script); the
  fader/meter registries are per-`Harness` (C: the runner's per-process
  `faders[MAXN]`/`meters[MAXN]` statics). Verified with 10 iterations of
  `cargo test --tests -p obs-audio-mix` plus `cargo nextest run --workspace`
  (939/939).
