# Test matrix: obs-media-io audio resampler (P2-06.1/.3)

- Test file: `crates/obs-media-io/tests/resampler_mix_tables.rs`
- Test file: `crates/obs-media-io/src/resampler.rs` (inline `#[cfg(test)] mod tests`)
- Task: P2-06.1 (the `Resampler` trait) + P2-06.3 (the mix tables)
- Golden files: `test/golden/ref-dump/media.golden`, section
  `# media/resampler` (P2-06.3 — the mono-upmix matrix + the
  speaker-layout mapping). The trait contract itself has no golden
  (P2-06.1 — contract only, like `media-scaler.md`). The general
  up/down-mix coefficients (swresample-computed) are goldened separately:
  `test/swr-mix-ref/mix-coefficients.golden` (P2-06.3 follow-up — see
  `media-resampler-mix-coefficients.md`).

Spec: S-032 §5.1 R02/R03 + §9 (the resampler is a trait returning
`(frames, ts_offset)`; the conformance harness uses a zero-order-hold
stand-in), S-044 R76 (the audio-io creation site). Crate:
`crates/obs-media-io`, module `resampler`. Reference:
`libobs/media-io/audio-resampler.h` + `audio-resampler-ffmpeg.c` (pinned
33.0.1, read-only).

| Case                                             | Input                                                                                                                   | Expected                                                                                                                                                                                                   | Platforms             | Status |
| ------------------------------------------------ | ----------------------------------------------------------------------------------------------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | --------------------- | ------ |
| `trait_is_object_safe_with_a_fake`               | a hold fake behind `dyn Resampler` (unsized coercion = the object-safety proof) resamples 2 frames of 1.0f32 mono input | the trait is object-safe; `sample_info()` returns the creation `src` info; the outcome carries 1 plane of 2 held frames, `frames = 2`, `ts_offset = 0`, the remaining planes empty                         | Linux, Windows, macOS | pass   |
| `mono_upmix_coefficients_match_the_c_call_shape` | `mono_upmix_coefficients` for output_ch {0, 1, 2, 3, 4, 5, 6, 8, 9, u32::MAX}                                           | the C call shape: row `output_ch - 1` truncated to `output_ch` entries; `None` outside 2..=8 (the C `output_ch > 1` guard); pins the 5.1 LFE quirk (row 5 index 3 = 1.0) and the zeroed LFE rows (2, 4, 7) | Linux, Windows, macOS | pass   |
| `mono_upmix_matrix_matches_c_golden_bit_for_bit` | all 8 `matrix` rows of `# media/resampler` + the helper truncation for stereo..7.1                                      | every coefficient equal to the C golden bit for bit (exact 0/1 doubles); rows in order 0..=7; the helper reproduces the truncated golden row for every reachable OBS layout                                | Linux (local + CI)    | pass   |
| `speaker_layout_mapping_matches_c_golden`        | all 8 `layout` lines of `# media/resampler`                                                                             | the Rust table equals the golden exactly: the defined layouts in enum order (the enum skips 7); quirks as-is (`Point21` → `SURROUND`, `Point51` → `5POINT1_BACK`); `UNKNOWN` → `None` (C returns 0)        | Linux (local + CI)    | pass   |

Notes:

- **P2-06.2 landed 2026-12-25** (the `swresample` wrapper,
  `resampler_swresample.rs`, behind the feature — host-local 1-LSB
  comparison, no committed golden; see `media-resampler-swresample.md`).
  The general up-/down-mix coefficients (stereo↔5.1↔7.1 etc.) are
  computed inside libswresample's default rematrixing — they are **not**
  present in the pinned C source and are deliberately not tabulated here
  (faking them was explicitly out of scope); the P2-06.3 follow-up
  (2026-12-26) goldened them observationally: see
  `media-resampler-mix-coefficients.md`.
- The dumper cannot compile `audio-resampler-ffmpeg.c` (it needs the
  libswresample/libavutil headers), so the `# media/resampler` section is
  a **verbatim copy** of the file-local mono-upmix matrix constant + a
  name-mirror of `convert_speaker_layout` (the C returns `AV_CH_LAYOUT_*`
  masks; the golden holds the mask symbols the C switch names — the
  OBS-side mapping is what is pinned; the mask values are FFmpeg's). Same
  verbatim-copy precedent as the `mix_audio` section
  (`docs/tests/ref-dump.md`).
- Golden regeneration: `test/ref-dump/build.sh` then
  `obs-ref-dump media > test/golden/ref-dump/media.golden` (the
  conformance CI job regenerates and diffs — P0-14.5); the rebuild of the
  unmodified dumper reproduces the committed golden byte-for-byte, so the
  P2-06.3 regen diff is purely additive.
- The documented contract — the creation shape `(dst, src)` (destination
  first), the output geometry, the `convert_audio_format` /
  `convert_speaker_layout` mappings, the `ts_offset` (ns) semantics and
  both consumers, the `ResamplerError` type — is the P2-06.1 Done-when:
  documented on the module, not tested (there is no implementation yet).
- `ResampleInfo` (C `struct resample_info`, audio-resampler.h) is mirrored
  in `enums.rs` with its LP64 layout assertion (12 bytes; offsets 0/4/8)
  — covered by the `enums` module's own layout tests.
