# Test matrix: obs-media-io swresample wrapper (P2-06.2)

- Test file: `crates/obs-media-io/tests/resampler_swresample.rs`
- Harness: `test/swresample-ref/swr_ref.c` + `test/swresample-ref/run-compare.sh`
  (the C reference dumper — compiles the pinned
  `libobs/media-io/audio-resampler-ffmpeg.c` unmodified — and the
  one-shot comparison runner)
- Task: P2-06.2 (the swresample wrapper: the `audio-resampler-ffmpeg.c`
  port onto the P2-06.1 `Resampler` trait seam); P2-06.1 delivered the
  trait (`src/resampler.rs`), P2-06.3 the mix tables.
- Golden files: none committed — the Done-when is a **host-local**
  Rust-vs-C comparison (both sides FFmpeg 7.1.5 on this host); resampled
  output is FFmpeg-version-specific, so any committed golden would carry
  the same version/arch caveat as P2-03.2's (kept out of CI's default
  tests — the example-not-test decision). The `# media/resampler`
  section of `test/golden/ref-dump/media.golden` (P2-06.3) stays the
  table golden.

Spec: S-032 R02 (the resampler is a trait; the conformance harness uses
a zero-order-hold stand-in) + S-044 R76 (the avio creation site).
Crate: `crates/obs-media-io`, module `resampler_swresample`
(`src/resampler_swresample.rs`, behind the `swresample` Cargo feature —
OFF by default; `build.rs` pkg-configs libswresample + libavutil only
when it is on).

## The 1-LSB definition (the Done-when's comparison)

Per-sample max absolute deviation ≤ **1 code of the destination sample
format**: s16 → 1 (≈ 1/32768 of full scale), s32 → 1 (≈ 1/2^31),
u8 → 1 code, f32 → 2^-23 (≈ 1.19e-7, 1 ULP at full scale; the inputs
stay in [-1, 1]). `frames` and `ts_offset` must match **exactly**
(integer arithmetic copied verbatim from C). Result on this host:
**byte-identical** (max deviation 0 on every sample of every
conversion — both sides call the same libswresample 7.1.5 with
identical parameters); the test reports which it actually is.

## The 5 conversions (the Done-when axes)

The conversion table is mirrored bit-for-bit between the dumper
(`swr_ref.c` `convs`) and the Rust test (`CONVS`); the dumper prints its
`spec` line and the test asserts it equals its own table — the two sides
cannot drift silently. Input: xorshift64 (seed 0x2545F4914F6CDD1D), one
draw per sample (frame-major, then channel); f32 inputs are bit-built
then exactly halved (no rounding-sensitive arithmetic; the dumper is
compiled `-ffp-contract=off`).

| #   | Conversion                                             | Axes covered                                                                                                                                                                     |
| --- | ------------------------------------------------------ | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| 1   | mono→stereo, S16→S16, 44100→48000, 1024 frames         | the speaker-layout → swr channel mapping + the mono-upmix matrix row 1 + the rate-up path                                                                                        |
| 2   | stereo→5.1, FLT→FLT, 48000→44100, 1024 frames          | the default rematrix (stereo upmix to 5.1) + the rate-down path (filter delay → `ts_offset`)                                                                                     |
| 3   | stereo→5.1, S16→S16P, 44100→48000, 1024 frames         | the **planar** destination geometry (6 planes) + the format mapping + rate-up                                                                                                    |
| 4   | mono→4.1, S16→S16, 48000→48000, 1024 frames            | the `AV_CHANNEL_LAYOUT_4POINT1` override (the new-API path's quirk) + upmix row 4 (LFE zeroed)                                                                                   |
| 5   | stereo→stereo, S32→FLT, 22050→44100, **3 calls** × 512 | the rate-up path + the int→float format conversion + multi-call delay / `ts_offset` accumulation (`swr_get_delay` across calls — calls 1–2 report 725624 ns, matching C exactly) |

## Cases

| Case                                                                                         | Input                                                                                          | Expected                                                                                                                                                                                                                                                                                                                                                                | Platforms                         | Status                |
| -------------------------------------------------------------------------------------------- | ---------------------------------------------------------------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | --------------------------------- | --------------------- |
| `creation_shape_is_destination_first_and_info_round_trips`                                   | `(dst, src)` = (48000 FLT 5.1, 44100 S16 stereo) + the swapped `(src, dst)`                    | `sample_info()` returns the `src` argument; the same 512-frame stereo S16 input through both resamplers produces **different** frame counts (the destination-first shape is observable — C `audio_resampler_create(dst, src)`, both C call sites)                                                                                                                       | Linux (feature on)                | pass                  |
| `planar_destination_geometry`                                                                | conv 3's src geometry → 48000 S16P 5.1                                                         | 6 non-empty planes (frame-count × 2 bytes each); entries beyond the dst plane count are empty (the P2-06.1 `ResampleOutcome` contract — stronger than the C's NULL tail)                                                                                                                                                                                                | Linux (feature on)                | pass                  |
| `mono_upmix_row_one_reproduces_a_constant_input`                                             | mono→stereo, **same rate** 48000, constant s16 = 10000                                         | every output sample within 1 LSB of 10000 on both channels (upmix row 1 = {1, 1}; the C's guard `input == mono && output_ch > 1`)                                                                                                                                                                                                                                       | Linux (feature on)                | pass                  |
| `four_point_one_override_zeroes_lfe`                                                         | mono→4.1, same rate 48000, constant s16 = 10000                                                | the LFE channel (index 3 in the 4.1 native order FL/FR/FC/LFE/BC) is **exactly 0** (upmix row 4 = {1,1,1,0,1}); the other channels within 1 LSB of 10000                                                                                                                                                                                                                | Linux (feature on)                | pass                  |
| `unknown_speakers_creation_fails_like_c`                                                     | dst speakers `Unknown` (0 channels)                                                            | `Err(ResamplerError::Create)` — the typed C `NULL` (`swr_init` rejects the 0-channel layout; the C logs `avresample_open failed` and returns NULL)                                                                                                                                                                                                                      | Linux (feature on)                | pass                  |
| `interleaved_destination_has_one_plane`                                                      | conv 1's geometry, 256 frames                                                                  | plane 0 non-empty; every other entry of the 8-entry array empty                                                                                                                                                                                                                                                                                                         | Linux (feature on)                | pass                  |
| `five_conversions_match_the_c_reference_within_one_lsb`                                      | the 5 conversions above, deterministic xorshift64 input                                        | per conversion: `frames` and `ts_offset` **exact**; per-sample max deviation ≤ 1 LSB of the dst format (the definition above). Skips with a notice when the dumper is unavailable (no `SWR_REF_DUMP`, no OBS checkout via `SWR_OBS_SOURCE` or the repo-root `libobs` link) — on this host it runs for real via `run-compare.sh`                                         | Linux + FFmpeg 7.1.5 (feature on) | pass (byte-identical) |
| `constants_match_the_installed_headers` (inline, `src/resampler_swresample.rs` `ffi::tests`) | the transcribed `AV_SAMPLE_FMT_*` / `AV_CHANNEL_ORDER_NATIVE` / mask / `AV_ROUND_UP` constants | checked against the **linked** library at runtime: `av_get_sample_fmt_name` round-trip for all 9 formats; `av_channel_layout_default(1)` == `AV_CHANNEL_LAYOUT_MONO` and describes as "mono"; `AV_CHANNEL_LAYOUT_4POINT1` describes as "4.1"; `av_rescale_rnd(1,1,2,AV_ROUND_UP)` rounds 0.5 up (the P2-03.2 `ffmpeg_pixel_format_constants_match_the_headers` pattern) | Linux (feature on)                | pass                  |
| `convert_audio_format_matches_the_c_table` (inline)                                          | the 9 `AudioFormat` enumerators                                                                | the C `convert_audio_format` table verbatim (Unknown/Bit16→S16, U8Bit→U8, Bit32→S32, Float→FLT, the four planar mappings)                                                                                                                                                                                                                                               | any (feature on)                  | pass                  |
| `plane_geometry_helpers` (inline)                                                            | the mapped AV sample formats                                                                   | planar flag + bytes-per-sample of the mapped AV format (the buffer geometry av_samples_alloc derives)                                                                                                                                                                                                                                                                   | any (feature on)                  | pass                  |

Notes:

- **Feature gate:** every case above requires `--features swresample`;
  the default build (feature off) does not compile the module and stays
  green on a libswresample-less machine (`cargo nextest run --workspace`).
- **Why no committed golden:** like P2-03.2, resampled output is
  FFmpeg-version-specific; the Rust-vs-C comparison on this host (both
  7.1.5) is valid here, and the CI/version alignment is a follow-up
  decision (the `run-compare.sh` harness is the replay entry point).
- **build.rs overlap:** the `swresample` feature block is
  self-contained (early-return when off; pkg-config `--libs` →
  `cargo:rustc-link-*` when on) so it reconciles trivially with the
  in-flight P2-03.2 `swscale` build.rs (PR #177) at merge time.
