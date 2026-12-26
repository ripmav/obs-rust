# Test matrix: obs-media-io general up/down-mix coefficients (P2-06.3 follow-up)

- Test file: `crates/obs-media-io/tests/resampler_mix_coefficients.rs`
- Harness: `test/swr-mix-ref/swr_mix_ref.c` + `test/swr-mix-ref/run-compare.sh`
  (the C-side golden generator — impulse-probes swr contexts configured
  exactly like the delivered resampler and grid-resolves the
  `swr_build_matrix2` parameters empirically; `--regen` rewrites the
  golden, `--check` diffs a fresh generation against the committed one)
- Task: P2-06.3 follow-up — the general stereo↔5.1↔7.1 up/down-mix
  coefficients swresample computes (the part of P2-06.3 the fixed
  `MONO_UPMIX_MATRIX` cannot cover: the general conversions go through
  swr's internal default rematrix, which is not present in the pinned OBS
  C source). P2-06.2 (landed behind the `swresample` feature) unblocked it.
- Golden files: `test/swr-mix-ref/mix-coefficients.golden` (the six pairs'
  coefficients + the provenance header: generating FFmpeg release, linked
  library versions, the three layouts with masks + describe strings, the
  winning `swr_build_matrix2` parameter values, the tolerance, the
  coefficient-line convention).

Spec: S-032 R02 (the resampler is a trait) + S-044 R76 (the avio creation
site). Crate: `crates/obs-media-io`, module `resampler_swresample` (the
DELIVERED resampler under test — behind the `swresample` Cargo feature,
OFF by default; the whole file skips without it).

## The method (behavioral truth, not recalled constants)

Every coefficient is observed from the library:

1. **Impulse probe (C side)** — per pair, `swr_alloc_set_opts2` +
   `swr_init` with the delivered resampler's exact setup
   (`av_channel_layout_default` layouts — stereo 2ch / 5.1 6ch / 7.1 8ch,
   no 4.1 override applies; f32→f32 at one equal rate — no resampling
   filter), one-hot f32 impulses through `swr_convert`; the response is
   asserted confined to frame 0 (`swr_get_delay` == 0) and holds the pure
   remix weights.
1. **`swr_build_matrix2` grid search (C side)** — the public matrix
   builder ("the one used internally by libswresample", swresample.h) is
   called over a 128-combo parameter grid (center/surround/lfe mix levels
   {0, 0.5, √½, 1} × maxval {1, INT_MAX} × volume {1} × encoding {NONE});
   a combo wins only when it reproduces the impulse-probed effective
   matrix on ALL six pairs. Winner on FFmpeg 7.1.5:
   center=surround=0.7071067811865476, **lfe=0**, maxval=INT_MAX,
   volume=1, encoding=NONE — **1/128 winners** (every parameter
   identifiable). The two derivations agree to **1.21e-08** (f32 probe
   rounding; the golden's tolerance is **1e-6**, >80× headroom).
1. **Rust replay** — the version-gated test below compares BOTH the FFI
   `swr_build_matrix2` output (bit-exact) AND impulse probes through the
   DELIVERED resampler (within the golden's tolerance) against the golden.

The golden stores the `swr_build_matrix2` doubles (`%.17g`, round-trips
exactly). The output-buffer sizing is part of the contract: the library's
normalization loops write up to `stride*63 + 63` entries (`SWR_CH_MAX` =
64, `swresample_internal.h`) — NOT `in_ch * out_ch` (an under-sized buffer
corrupts the heap; found with ASAN during development; the test + harness
both allocate `64*64 + 64`).

## The version gate (the #181 pattern)

The coefficients are FFmpeg-version-specific. All three library-comparing
tests run only on an **exact version match** (runtime-linked
`av_version_info()` / `swresample_version()` / `avutil_version()` vs the
golden's provenance header) and **loud-skip** otherwise (eprintln stating
the recorded and linked versions + pass — never a failure, never a silent
skip). `golden_scope_is_exactly_the_six_pairs` is pure golden parsing (no
library) and runs everywhere the feature is on.

## Cases

| Case                                                | Input                                                                                                                                                                                                    | Expected                                                                                                                                                                                                                                                       | Platforms                                                    | Status |
| --------------------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------ | ------ |
| `golden_scope_is_exactly_the_six_pairs`             | the committed golden's structure                                                                                                                                                                         | exactly the six directed pairs (stereo→5.1, 5.1→stereo, stereo→7.1, 7.1→stereo, 5.1→7.1, 7.1→5.1) in the generator's order; exactly the three recorded layouts; every pair block full (out_ch rows × in_ch coefficients); the tolerance is the documented 1e-6 | Linux (feature on; any FFmpeg version — no library involved) | pass   |
| `recorded_layouts_match_the_delivered_construction` | the golden's three layout records vs `av_channel_layout_default` (the delivered factory's construction) on this host                                                                                     | NATIVE order; the recorded channel counts (2/6/8); the recorded masks (0x3 stereo / 0x3f 5POINT1_BACK / 0x63f 7POINT1); the recorded describe strings ("stereo"/"5.1"/"7.1")                                                                                   | Linux (feature on, exact version match; loud-skip otherwise) | pass   |
| `swr_build_matrix2_matches_the_golden_bit_for_bit`  | raw FFI `swr_build_matrix2` (swresample.h:396-401) with the golden's recorded parameters, per pair                                                                                                       | return 0; every coefficient **bit for bit** equal to the golden (same library + same parameters → identical doubles)                                                                                                                                           | Linux (feature on, exact version match; loud-skip otherwise) | pass   |
| `delivered_resampler_impulses_match_the_golden`     | one-hot f32 impulses (1.0 at frame 0, one channel) through `audio_resampler_create` + `resample` (Float/Float 48000→48000 — the golden's probe geometry), 32 impulse runs (one per pair × input channel) | `frames` == 64, `ts_offset` == 0 (equal-rate context, no delay); the response confined to frame 0 (frames 1..63 exactly zero); frame 0's output weights equal the golden coefficients within 1e-6                                                              | Linux (feature on, exact version match; loud-skip otherwise) | pass   |

Notes:

- **Parameter-resolution evidence**: the winning parameter values are the
  grid search's unique winner (compiled probes on FFmpeg 7.1.5 /
  libswresample 5.3.100 — never transcribed from memory or blogs); the
  golden's provenance header records them + the grid + the agreement
  deviation. The swr context stores the mix levels as `float` and widens
  them — the grid's double values reproduce the context's effective
  matrix within the probe's f32 precision (1.21e-08); the recorded values
  are what the Rust FFI check replays (bit-exact).
- **maxval=INT_MAX** is the f32-context path: swr's `auto_matrix` picks
  1.0 for integer formats (overflow normalization) and INT_MAX when both
  ends are ≥ FLT — so these coefficients pin the **Float** sample-format
  geometry (an integer-format context would normalize differently; the
  golden's probe line records f32→f32).
- **lfe=0**: the effective default drops LFE on downmix (5.1→stereo /
  7.1→stereo show zero LFE weights) — the grid identifies it uniquely
  (the other grid values produce measurable differences).
- **Upmix is passthrough**: stereo→5.1 / stereo→7.1 / 5.1→7.1 are
  diagonal-only (the channels present in both layouts pass; the channels
  absent from the input get nothing) — FFmpeg's `unaccounted` logic only
  adds mix terms for input channels absent from the output (downmix
  direction). Tabulated as observed, not as recalled.
- Regen: `test/swr-mix-ref/run-compare.sh --regen` (diff-clean on the
  generating host — verified; `--check` diffs without writing).
- Adjacent gap (NOT built, noted per the brief): swresample-computed
  X→mono downmixes (e.g. stereo→mono) are absent from every golden — the
  fixed `MONO_UPMIX_MATRIX` covers mono *upmix* only.
