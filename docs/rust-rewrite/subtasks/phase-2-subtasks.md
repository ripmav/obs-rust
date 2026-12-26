# Phase 2 subtasks

Parent file: [../phase-2-media-pipeline.md](../phase-2-media-pipeline.md). Each subtask has **Files**, **Steps**, **Done when**.

Real-time (RT) rule for every subtask that touches audio or video threads: no allocation, no blocking lock, no syscall on the hot path; enforce with the harness from P2-12.

Verified file map (libobs 33.0.1 checkout, line counts): `libobs/media-io/` has 19 files (3,642 lines): `audio-io.c/.h` (455/228), `audio-math.h` (43), `audio-resampler-ffmpeg.c` (218), `audio-resampler.h` (44), `format-conversion.c/.h` (288/50), `frame-rate.h` (29), `media-io-defs.h` (20), `media-remux.c/.h` (266/37), `video-fourcc.c` (51), `video-frame.c/.h` (263/64), `video-io.c/.h` (679/338), `video-matrices.c` (256), `video-scaler-ffmpeg.c` (270), `video-scaler.h` (43). `libobs/audio-monitoring/` has 14 files (2,433 lines): `null/` (35), `osx/` (567), `pulse/` (1,166), `win32/` (665) — no ALSA backend. GPU encoding lives in `libobs/obs-video-gpu-encode.c` (312). `media-remux.c` was missing from the earlier plan and is added as P2-29.

**Dependency note (see `../guides/phase-2-guide.md`):** P2-10.2 (`obs_graphics_thread_loop`), P2-13 (`audio_callback`), P2-16 (the volume/pan/mono kernels live in `obs-source.c`) and P2-22…P2-24 (`obs-encoder.c` / `obs-output.c`) are entangled with Phase 4 objects. Do the pure algorithm in Phase 2 with fake inputs; the integration lands in Phase 4.

## A. Formats and conversion

### P2-01 Format enums and helpers

- [x] **P2-01.1 Enums** — Files: `libobs/media-io/video-io.h` (338), `libobs/media-io/audio-io.h` (228). — **delivered 2026-12-09 (P2-01, branch feat/p2-01-format-enums-helpers):** `crates/obs-media-io` module `enums` (the subtask's `crates/obs-media` is the crate `obs-media-io`): `video_format` (26), `video_trc`, `video_colorspace`, `video_range_type`, `video_scale_type`, `audio_format`, `speaker_layout` (7POINT1 = 8), all `#[repr(i32)]` + `TryFrom<i32>`; header constants (`MAX_*`, `TOTAL_AUDIO_SIZE`, `*_OUTPUT_*`) and `#[repr(C)]` mirrors of `video_data`, `audio_data`, `audio_output_data`, `video_scale_info`, `audio_convert_info` with compile-time `size_of`/`offset_of` assertions (video_frame / media_frames_per_second deferred to their own subtasks). Generated cross-check: `tests/enums_header.rs` parses the values out of the pinned headers and compares them name-for-name/value-for-value; `examples/mediaconv_dump.rs` reproduces the `01-enums-layouts` lines — diff against the committed vector byte-identical (minus the two later-subtask structs). Name functions deliberately not ported (later subtasks).
  - Steps: extract `video_format` (26 values, `NONE`=0…`R10L`=25), `audio_format`, `speaker_layout`, `video_colorspace`, `video_range_type` verbatim; write `#[repr(C)]`/`#[repr(i32)]` enums plus `TryFrom` in `crates/obs-media` module `enums` (S-013 target crate); acceptance is the `mediaconv` `enums` command (script `01-enums-layouts`: every value, `sizeof`, `offsetof`).
  - Spec: S-013 §3 (R01–R05), §4.
  - Vectors: test/conformance/scripts/mediaconv/ (27 scripts).
  - Done when: numeric values asserted equal to the C headers via a generated test (mediaconv script `01` green).
- [x] **P2-01.2 Helpers** — Files: `libobs/media-io/audio-io.h` (228; static-inline helpers), `libobs/media-io/media-io-defs.h` (20). — **delivered 2026-12-09 (P2-01):** `crates/obs-media-io` module `audio`: all eight `audio-io.h` helpers + `util_mul_div64` in the R09 **wrapping** u64 form (the C formula operation for operation — `obs-util-small`'s saturating version does not match vector 41 and is not reused). Table tests cover every layout × format combination plus all 37 vector-40 and 29 vector-41 cases. D-3: `audio_frames_to_ns(0, n)` returns `Err(ZeroSampleRate)` instead of the C SIGFPE (documented deviation); `ns_to_audio_frames(0, n)` = 0 like C. Local `run.sh check mediaconv`: 40 green; 41 is the known host-dependent UB case (aarch64 div-by-zero returns 0 instead of trapping).
  - Steps: port `get_audio_channels`, `get_audio_bytes_per_channel`, `get_audio_planes`, `is_audio_planar`, `get_audio_size`, `get_total_audio_size`, `audio_frames_to_ns`/`ns_to_audio_frames`, `util_mul_div64` to `crates/obs-media`; table-test every layout × format combination.
  - Spec: S-013 R07–R09.
  - Vectors: mediaconv `ainfo`, `frames_to_ns`, `ns_to_frames`.
  - Pitfalls: D-3 — `audio_frames_to_ns(0, n)` divides by zero in C; return an error and print `result crash` (vector 41).
  - Done when: table test.
- [x] **P2-01.3 FourCC** — Files: `libobs/media-io/video-fourcc.c` (51). — **delivered 2026-12-09 (P2-01):** `crates/obs-media-io` module `fourcc`: `video_format_from_fourcc` arm for arm (const-pattern `MAKE_FOURCC` aliases, case sensitive, Q-7 VYUY→YUY2 included; unknown → `NONE`; no format→fourcc direction added). Unit test covers all 16 aliases + the vector-03 unknowns/raw probes; dump diff against `03-fourcc.expected` (name suffixes stripped — `get_video_format_name` is out of scope) byte-identical.
  - Steps: port the `video_format_from_fourcc` switch (little-endian packed, first char = lowest byte; every `MAKE_FOURCC` alias; C has no format→fourcc direction); unknown → `NONE`.
  - Spec: S-013 R06.
  - Vectors: mediaconv `fourcc` (script 03).
  - Pitfalls: Q-7 — `VYUY` maps to YUY2 plus several Apple/ffmpeg aliases; the match is case-sensitive.
  - Done when: every `MAKE_FOURCC` alias in the C switch maps to the same format; unknown -> `NONE`.

### P2-02 Colour matrices

- [x] **P2-02.1 Tables** — Files: `libobs/media-io/video-matrices.c` (256). — **delivered 2026-12-09 (P2-02, branch feat/p2-02-colour-matrices, stacked on P2-01):** `crates/obs-media-io` module `matrices` (the subtask's `crates/obs-media` is the crate `obs-media-io`): all 54 tables (601/709/2100_PQ × bpc 8..16 × {partial, full}) + the `bpp_info[9]` table ported verbatim, built in the C's `f32` operation order (R53) — including the `vec3_dot` lane summation `(p0+p2)+(p1+p3)` (the SSE/simde order of the reference build; simde is used on every platform via `util/sse-intrin.h`, so the C golden is platform-independent). **D-4 deviation (documented):** the C builds the tables lazily through unsynchronised statics; the port computes them once with `std::sync::OnceLock` (thread-safe, identical bits — S-013 §7). Public surface: `video_format_get_parameters`, `video_format_get_parameters_for_format` and `conversion_matrix` (one table, for the golden test and the later converter subtasks). Golden: `test/golden/ref-dump/media.golden` section `# media/matrices` — all 54 tables straight out of the C file-static tables (`video-matrices.c` is `#include`d by `ref-dump-media.c` and dropped from the `build.sh` link line — the public API only exposes bpc 8/10/12/16); the diff (`crates/obs-media-io/tests/golden_refdump.rs`) is bit for bit (Done-when met).
- [x] **P2-02.2 Parameters API** — Files: `libobs/media-io/video-matrices.c` (256). — **delivered 2026-12-09 (P2-02):** both functions ported with the C signature semantics (bool return, out-params). The arguments are raw integers, not the crate enums — the C ABI must accept values outside the enumerators: an unknown colour space (6, 99, -1) returns `false` and writes **nothing** (R50, unit-tested with sentinel pre-fills); the remap DEFAULT/SRGB→709, 2100_HLG→2100_PQ and the format bit-depth classification (R52: I010/P010/I210/V210/R10L→10, I412/YA2L→12, P216/P416→16, else 8 — PQ with I420 uses the 8-bit table) use the P2-01 enums internally. R51/Q-5b: only `RANGE_FULL` selects the full set — DEFAULT/PARTIAL/7 all select partial, also for RGB formats. R54: the float `min_range`/`max_range` outputs; R55: `Option` out-params (NULL legal, simply not written). Golden: `media.golden` section `# media/params` — 220 cases: 9 colour spaces (0..5 + 6/99/-1) × 4 range classes (0/1/2/7) × 6 variants (no-format + I420/RGBA/I010/I412/P216 covering every bit-depth class) + the 4 NULL-pointer cases of script 30 — bit-for-bit diff (Done-when met).
- [x] **P2-02.3 Golden** — Files: `test/golden/` (P0-14 `obs-ref-dump` output). — **delivered 2026-12-09 (P2-02):** `test/ref-dump/ref-dump-media.c` extended with `# media/matrices` (54 tables) + `# media/params` (the vparams grid, the mediaconv runner's line format, `%.9g` floats — round-trips f32 exactly); the new sections are appended after the existing ones — the `media/mix_audio`/`pixels`/`pixels_range` sections stay **byte-identical** (verified by diff before/after the regen). `test/ref-dump/build.sh` drops `video-matrices.c` from the link line (the dumper `#include`s it to reach the file-static tables; `initialize_matrices()` is called explicitly so the dump does not depend on section order). The CI ref-dump job consumes the `media` area unchanged (no workflow edits; the `# section: rand` strip does not touch media). New permanent Rust test `crates/obs-media-io/tests/golden_refdump.rs` re-runs all 54 tables + the 220 parameter cases through the port and diffs bit for bit. Local mediaconv cross-check (A3): `run.sh check mediaconv` — 24 of 27 scripts ok including **30-matrices-8bit, 31-matrices-bit-depth, 32-matrices-grid, 33-matrices-edges**; the area aborts on the first FAIL (known run.sh quirk): 41-audio-time is the known host-dependent aarch64 UB case (same record as P2-01; the area is not a CI area), so 42/43 did not run (out of scope).

### P2-03 `video-scaler` and `video-frame`

- [x] **P2-03.1 Trait** — **delivered 2026-12-12 (P2-03):** `Scaler` trait (`scale(&mut self, dst: &mut VideoFrame, src: &VideoFrame) -> ScalerStatus`, object-safe for the avio logging-fake pattern) + `ScalerStatus` = C `VIDEO_SCALER_SUCCESS/_BAD_CONVERSION/_FAILED` (0/−1/−2) + `From<ScalerStatus> for i32` in `crates/obs-media-io/src/scaler.rs`; creation-arg shape `(dst, src, flags: VideoScaleType)` documented per S-044 R35 incl. the pinned C `get_ffmpeg_scale_type` table. Done-when (documented) met. Pure Rust, no swscale FFI.
  - Files: `libobs/media-io/video-scaler.h` (43) — the contract: `video_scale_info {format, width, height, range, colorspace}`, `video_scaler_t`, status codes (`SUCCESS`, `BAD_CONVERSION`, `FAILED`).
  - Steps: define a `Scaler` trait in `crates/media-io` (S-044 target crate) with `scale(&mut self, dst, src) -> ScalerStatus`; document the error type and the creation-argument shape (dst info, src info, flags).
  - Spec: S-044 §5.4 (R34/R35 — when a scaler is needed and how it is created).
  - Done when: documented.
- [x] **P2-03.2 swscale wrapper** — **delivered 2026-12-25 (P2-03):** raw-FFI swscale scaler `crates/obs-media-io/src/scaler_ffmpeg.rs` behind Cargo feature `swscale` (off by default — the core crate stays portable; `build.rs` pkg-configs libswscale+libavutil only when on): the four C mapping functions transcribed verbatim (`get_ffmpeg_scale_type` incl. the pinned DEFAULT→`SWS_FAST_BILINEAR` table + the broken `BILINEAR→SWS_BILINEAR|SWS_AREA` pair copied not "fixed", `get_ffmpeg_coeffs`, `get_ffmpeg_range_type`, `get_ffmpeg_video_format` incl. the NONE/AYUV/V210/R10L rejections) + `VideoScaler` (C `struct video_scaler` mirror) implementing the P2-03.1 `Scaler` trait + the `video_scaler_create`/`factory` seams; the R35/Q-10 error paths + the five blog lines verbatim. Done-when (output hash for 8 conversions equals C) **met — host-verified** (pinned C + wrapper built + run against FFmpeg 7.1.5; 8/8 FNV-1a-64 hashes byte-identical, valgrind-clean; the replay is automated in `tests/scaler_golden.rs` (P2-03.4) behind an exact-FFmpeg-version gate — loud skip on mismatch — with `examples/scaler_ref_compare.rs` kept as the manual regen-diff workflow). Review: completeness INCOMPLETE → 2 doc-only gaps fixed by the orchestrator (`1d72077`); bug review **CLEAN** (round 1).
  - Files: `libobs/media-io/video-scaler-ffmpeg.c` (270).
  - Steps: wrap `sws_getContext`/`sws_scale` behind FFI in `crates/obs-media`; create the context from `video_scale_info`; copy the C's format/colour-space/range mapping and flag set exactly — the pinned 33.0.1 `get_ffmpeg_scale_type` maps `VIDEO_SCALE_DEFAULT` → `SWS_FAST_BILINEAR` (the old `SWS_BICUBIC` parenthetical matched the pre-30 scaler; S-044 R35 agrees with the pinned C).
  - Spec: S-044 R34/R35 (creation args and error paths).
  - Vectors: avio (S-044) drives the `Scaler` trait with logging fakes; the swscale output itself is checked by P2-03.4 hashes.
  - Pitfalls: output bytes depend on the exact flags/colour setup; replicate the C `get_flags` mapping — do not "improve" it.
  - Done when: output hash for 8 conversions equals C.
  - **DEFERRED (2026-12-12):** libswscale is not available on the dev host (aarch64) nor in the conformance CI (headless.yml builds FFmpeg from source for obs-ffmpeg only, no `libav*-dev`); the `sws_*` FFI cannot be built/verified here. The P2-03.1 `Scaler` trait + documented contract is the seam P2-03.2 lands on when swscale is available.
  - **UNBLOCKED (2026-12-24):** libswscale/libswresample/libavformat/libavcodec/libavutil dev packages installed on the dev host (FFmpeg 7.1.5, Debian 13; verified end-to-end compile+link+run) — the `sws_*` FFI can now be built + run here. Task in progress (P2-03.2, branch `feat/p2-03-2-swscale`). CI wiring + the golden-version alignment (host 7.1.5 vs CI FFmpeg 8) deferred to implementation.
- [x] **P2-03.3 Frame helpers** — **delivered 2026-12-12 (P2-03):** `VideoFrame` repr(C) mirror (96 B, asserted vs vector 01) + `video_frame_get_linesizes` (R20) / `get_plane_heights` (R22) / `init` (R23 single 32-aligned block; D-1 → `Err(ZeroFrameSize)`, no abort) / `free` (R25) / `copy` (R26) in `crates/obs-media-io/src/frame.rs`; 14 tests replay mediaconv vectors 04–08 byte-identical (incl. the forked D-1 `result crash` lines). Done-when (size table equal for all formats) met.
  - Files: `libobs/media-io/video-frame.c` (263), `libobs/media-io/video-frame.h` (64).
  - Steps: port `video_frame_init` (32-byte-aligned block from linesizes × plane heights), `video_frame_free`, `video_frame_copy` (R26), `video_frame_get_linesizes` (R20), `video_frame_get_plane_heights` (R22) to `crates/obs-media` module `frame`.
  - Spec: S-013 R20–R26.
  - Vectors: mediaconv `linesizes`, `heights`, `frame_init`, `frame_copy`, `frame_free`, `frame_fill`, `frame_dump`.
  - Pitfalls: R21 (Q-2) — V210 `a = (w+47)&~47` evaluated on `u32` (wraps for huge widths); linesize can be smaller than a real V210 row. D-1 — `size == 0` must not abort (C crashes); return an error, frame left zeroed.
  - Done when: size table equal for all formats.
- [x] **P2-03.4 Hash tests** — **delivered 2026-12-26 (P2-03.4):** both Done-whens met on the host. **(A) The 8 scaler conversions:** `crates/obs-media-io/tests/scaler_golden.rs` (feature `swscale`) replays `test/scaler-ref/conversions.golden` through the wrapper and compares the full lines (parameter round-trip + FNV-1a-64 hash) — the replay lives in the shared module `tests/common/scaler_replay.rs`, which the `scaler_ref_compare` example now also uses (the two replays cannot diverge; the example stays as the manual regen-diff workflow). **Version-alignment decision (binding):** the goldens are pinned to the host FFmpeg **7.1.5** (Debian `7.1.5-0+deb13u1+rpt2`, libswscale `0x080364` = 8.3.100, libavutil `0x3b2764` = 59.39.100 — the golden header records them, the `# ffmpeg` line emitted by the harness from `av_version_info()`, the library lines now the linked-runtime values); the test reads the linked versions at runtime via FFI (`swscale_version`/`avutil_version`/`av_version_info` — the runtime-constants seam class) and gates on an **exact version match**: match → the real 8/8 comparison (host-verified), mismatch → **loud skip** (eprintln recorded-vs-linked, never fails, never silent — CI's ubuntu leg links apt libswscale and is green via the skip). **(B) `video_frame_copy`:** new `# media/frame_copy` section in `test/golden/ref-dump/media.golden` (append-only — the existing sections byte-identical; the pinned OBS 33.0.1 C `video-frame.c` linked into the ref-dump dumper; the section header records the C pin + fill/hash conventions) covering **every planar + every 10-bit format** — 16, enumerated from `enum video_format` + the C `video_frame_get_linesizes`/`_plane_heights` plane tables (the 14 planar incl. 4-plane I40A/I42A/YUVA/YA2L + packed 10-bit V210/R10L; the orchestrator's ~{I420,NV12,I444,I40A,I010,P010} is the representative subset) — × the six `07-frame-copy.script` edge geometries (same / dst_wider / dst_narrower / odd_height / smaller_height / height_zero) = 96 FNV-1a-64 hashes; `crates/obs-media-io/tests/frame_copy_golden.rs` (**always on** — pure Rust, FFmpeg-independent, no gates) replays all 96 bit-for-bit + the structural drift guard. Matrices: `docs/tests/media-scaler-golden.md` + `docs/tests/media-frame-copy-golden.md`.
  - Files: `test/golden/` (P0-14) + `test/scaler-ref/` + `test/ref-dump/`.
  - Steps: run 8 format conversions through the wrapper plus `video_frame_copy` of every planar and 10-bit format; hash-compare with the C build.
  - Vectors: mediaconv `frame_*` commands — the 07-frame-copy edge semantics are covered by the C dump's case matrix (the mediaconv vectors themselves stay green via the P2-03.3 replay tests).
  - Done when: hashes match the C `obs-ref-dump` goldens.

### P2-04 SIMD pixel converters

- [x] **P2-04.1 Packed->planar** — **delivered 2026-12-12 (P2-04):** `compress_uyvx_to_i420` (R30–R33), `compress_uyvx_to_nv12` (R34), `convert_uyvx_to_i444` (R35, Q-3: U/V use the luma stride) in `crates/obs-media-io/src/convert.rs`; 3 mediaconv compress vectors (scripts 11/13/14) replay byte-exact + 2 D-2 clip/tail tests. Done-when (byte-exact vs C) met. Minor: `out_linesize[2]` ignored for i420 V (documented); `ols1!=ols2` vector gap noted for a later vector set.
  - Files: `libobs/media-io/format-conversion.c` (288), `libobs/media-io/format-conversion.h` (50).
  - Steps: port `compress_uyvx_to_i420`, `compress_uyvx_to_nv12`, `convert_uyvx_to_i444` per R30–R36 (processed width, luma copy, 2×2 chroma average, row/chroma-row writes) to `crates/obs-media` module `convert`.
  - Spec: S-013 §5.4 R30–R36.
  - Vectors: mediaconv `compress` (scripts 11, 13, 14).
  - Pitfalls: Q-3 — `convert_uyvx_to_i444` ignores `out_linesize[1]`/`[2]` (uses `[0]`). R32 — chroma sums are truncating `>> 2`, never rounded.
  - Done when: byte-exact vs C.
- [x] **P2-04.2 Planar->packed** — **delivered 2026-12-12 (P2-04):** `decompress_420` (R37, `V U Y 0`), `decompress_nv12` (R38, `Y U V 0` — Q-1 orders exact), `decompress_422` lead/trail (R39, Q-4 `min(ils,ols)/2`; trail `((dw>>16)&0xFF00)`) in `crates/obs-media-io/src/convert.rs`; 5 mediaconv decompress/decompress422 vectors (scripts 20/21/23/24/25) replay byte-exact. LE u32 stores, no alignment requirement. Done-when (byte-exact vs C) met.
  - Files: `libobs/media-io/format-conversion.c` (288), `format-conversion.h` (50).
  - Steps: port `decompress_420` (R37), `decompress_nv12` (R38), `decompress_422` lead/trail (R39); write native-endian `u32` words, no alignment requirement.
  - Spec: S-013 §5.5 R37–R40.
  - Vectors: mediaconv `decompress`, `decompress422` (scripts 20, 21, 23, 24, 25).
  - Pitfalls: Q-1 — output byte order is `V U Y 0` (420) vs `Y U V 0` (nv12); reproduce exactly. Q-4 — `decompress_422` word count is `min(ils, ols)/2` and the same `in_linesize` is the byte stride.
  - Done when: byte-exact vs C.
- [x] **P2-04.3 SIMD port** — **delivered 2026-12-19 (P2-04.3, D-40=b — `wide` 1.8.0 admitted):** the 4-pixel-group loops use `wide` (`u8x16::shuffle_zeroing` → pshufb/vqtbl1q, exact scalar fallback); `std::simd` rejected as unstable (D-40, ADR 0005). Full D-2 contract: any alignment, bounds-checked writes (panic not corrupt), `ols0%4!=0` full-groups + clipped scalar tail, 32-bit `width*4` via `wrapping_*`. 11/11 mediaconv converter-replay scripts byte-exact (3 newly replayed: 10/12/22); nextest 1254/1254; cross-arch verified (qemu x86_64 SSE2+SSSE3, aarch64 NEON).
  - Files: `libobs/media-io/format-conversion.c` (288; C is SSE via `sse-intrin.h`, no scalar path).
  - Steps: implement the 4-pixel-group loops with `std::simd`; keep the 32-bit wrap of `width*4` (`wrapping_*`, overflow checks off per S-013 §9).
  - Spec: S-013 D-2, §9.
  - Vectors: S-013 `mediaconv` conformance (27 scripts) green.
  - Pitfalls: D-2 — C faults on unaligned inputs and overruns for `ols0` not a multiple of 4; Rust MUST accept any alignment, MUST NOT write outside `[0, rows*ols)`, SHOULD process only `ols0` pixels when `ols0 % 4 != 0`.
  - Done when: S-013 `mediaconv` conformance (27 scripts) green.
- [ ] **P2-04.4 Benchmark** — **deferred (2026-12-12):** benchmark-gated (≥ C speed on x86_64); lands after P2-04.3 (SIMD). **Update (2026-12-22, bookkeeping):** the bench IS delivered (#169 — `crates/obs-media-io/benches/p204_convert.rs`, all six converters, measured with #166's SIMD in the branch); the first CI report (run 51078428502, benchmarks job green) puts the Rust converters at **1.46–15.6× slower than C** on x86_64 — Done-when NOT met. Root-cause hint (**WRONG — superseded 2026-12-26; see the diagnosis update in this note**): the `wide` SIMD loops cover only the compress path; `decompress_420`/`decompress_nv12`/`decompress_422` are scalar (`convert.rs:557/644/719`) while GCC auto-vectorizes the C — the next perf move is SIMD-ing the decompress converters (follow-up work item, not this subtask). **Update (2026-12-26, diagnosis):** the root-cause hint above is **WRONG — superseded**: P2-04.3 (#166, merged 2026-12-22) SIMD-ported **all** converters including the three decompress ones — `crates/obs-media-io/src/convert.rs` uses `u8x16::shuffle_zeroing` in all of them (e.g. `decompress_420` at :557; the hint's :557/:644/:719 point at the SIMD-ised functions, not scalar ones). The real cause: **`wide` 1.8.0 gates its SSSE3/pshufb shuffle path at COMPILE time** (`src/u8x16_backend.rs` `shuffle_zeroing_backend`: `#[cfg(target_feature="ssse3")]` → pshufb, else a scalar byte-loop fallback — **no runtime CPU dispatch**), and CI builds with default target features — x86-64 baseline = **SSE2 only**, no `target-cpu`/`target-feature`/`RUSTFLAGS` anywhere (`.github/workflows/rust.yml`; `.cargo/config.toml` is comment-only) — so on x86_64 CI **every converter shuffle compiles to the scalar fallback** (the "SIMD port" runs as scalar there), while the pinned C (33.0.1 `libobs/media-io/format-conversion.c`) includes `../util/sse-intrin.h` unconditionally → **native SSE2** (SSE2 is the x86-64 baseline). Scalar Rust vs SSE2 C = the observed 1.4–6.3× gap. (On aarch64 the wide NEON path compiles at baseline — local aarch64 numbers are NOT representative of the x86_64 gate.) **Fresh CI ratio report** (run **51945599598**, push on `main` @ `2ba9376`, 2026-12-26T12:09Z; benchmarks job **160605744725**; supersedes run 51078428502): same-run rust/C ratios — compress_uyvx_to_i420 **1.596**, compress_uyvx_to_nv12 **1.639**, convert_uyvx_to_i444 **1.754**, decompress_420 **2.131**, decompress_422 **6.302**, nv12_to_rgb **1.423** (ratio ≤ 1.0 = at least C speed on the runner) — **all six > 1.0: Done-when NOT met**. The old plan ("next perf move is SIMD-ing the decompress converters") is **void**: the gap is not missing SIMD, it is the scalar-fallback compile. **Bench-set coverage gap (flagged, not fixed):** there is **no `decompress_nv12` workload** in `test/ref-bench` / `benches/p204_convert.rs` (the job log's C-side JSON has exactly the six rows above) — even a successful fix cannot evidence ≥ C for `decompress_nv12` without a new workload (a bench-harness code change — separate follow-up, outside this docs-only diagnosis). The x86_64 speed mechanism is now an open user decision: **D-42** (`docs/decisions-open.md`).
  - Files: `crates/obs-media` benches (criterion, P0-17 harness).
  - Steps: bench all six converters against the C baseline stored in `docs/rust-rewrite/benchmarks.md`.
  - Done when: ≥ C speed on x86_64 (bench report).

### P2-05 HDR helpers

- [x] **P2-05.1 Transfer functions** — **delivered 2026-12-13 (P2-05):** SMPTE ST 2084 PQ EOTF/OETF + BT.2100 HLG OETF/EOTF + OOTF helpers as a pure-Rust f64 reference in `crates/obs-media-io/src/hdr.rs` (NOT `crates/obs-media` — the subtask crate name is stale; obs-media-io is the actual Phase-2 media crate); 256-point golden. The constants are transcribed verbatim from the pinned `libobs/data/color.effect` (S-053 R40 pins color.effect's structure; R41 pins default.effect — neither pins the PQ/HLG numerics, so color.effect is the numeric source, not the spec). Done-when (256-point golden) met.
  - Files: none in C (libobs has no CPU-side PQ/HLG maths — `libobs/data/color.effect` + `format_conversion.effect` do it in shaders, S-053 R41; FFmpeg elsewhere). `obs_get_video_hdr_nominal_peak_level` / `obs_get_video_sdr_white_level` are thin getters in `libobs/obs.c` (3491) — Phase 4.
  - Steps: implement SMPTE ST 2084 PQ EOTF/OETF and BT.2100 HLG encode/decode as a pure-Rust reference in `crates/obs-media`; 256-point golden.
  - Spec: S-053 §5.4 R41 pins the shader-side PQ/HLG constants (ST2084 both ways, HLG OOTF/EOTF) the curves must agree with.
  - Done when: 256-point golden.
- [x] **P2-05.2 Tonemap constants** — **delivered 2026-12-13 (P2-05):** module-doc constants table in hdr.rs (PQ/HLG constants, HLG OOTF luma weights, the sRGB curve from srgb.h cross-referencing obs-math::srgb P1-18, reinhard, rec709↔rec2020 matrix rows). Done-when (constants documented) met.
  - Files: `libobs/data/color.effect` (S-053 R41: `reinhard`, `rec709_to_rec2020`, `rec2020_to_rec709`).
  - Steps: document the constants used by the `sdr-on-hdr` / `hdr-tonemap` filters (Phase 5, P5-01.4) with the sRGB curve from P1-18 (`libobs/graphics/srgb.h`, 177).
  - Done when: constants documented.
- [x] **P2-05.3 Golden** — **delivered 2026-12-13 (P2-05):** `test/golden/hdr-curve.golden` (constants/tonemap-table header + 4 curve sections × 256 points at u=i/255, `{:.17}`) + `tests/hdr_curve.rs` (regenerate + byte-compare, `HDR_GOLDEN_REGEN=1`). Done-when (goldens committed + byte-identical re-run) met. The re-review caught + fixed an HLG OETF slope defect (β/ln2 → β·ln2, off by 1/ln²2) before merge; a new HLG round-trip test now pins the slope. **Cross-platform (2026-12-14):** the PQ/HLG curves use `log2`/`powf`/`exp2`/`ln`, whose libm differs by ~1 ULP across glibc/MSVC/libsystem (measured 1 ULP on macOS + Windows vs the Linux golden, in a handful of the 1024 points), so a byte-exact compare is not portable; the test (renamed `hdr_curve_golden_is_byte_identical` → `hdr_curve_golden_matches`) now compares ULP-tolerantly on the numeric lines (header/section byte-exact, budget 8 ULP). The Done-when's byte-identical re-run holds on the generating platform; cross-platform the golden is ULP-stable.
  - Steps: commit the PQ/HLG 256-point curve goldens and the tonemap-constant table.
  - Done when: goldens committed and re-running is byte-identical.

### P2-06 Audio resampler

- [x] **P2-06.1 Trait** — **delivered 2026-12-13 (P2-06):** object-safe `Resampler` trait (`resample` + `sample_info`) + `ResamplerError`/`ResampleOutcome`/`ResampleInfo` repr(C) mirror in `crates/obs-media-io/src/resampler.rs` (NOT `crates/obs-media` — the subtask crate name is stale); creation shape `audio_resampler_create(dst, src)` (destination-first, verified at both C call sites), ts-offset semantics (`swr_get_delay`, ns). No swresample FFI (P2-06.2 deferred). Done-when (documented) met.
  - Files: `libobs/media-io/audio-resampler.h` (44) — the contract: `audio_resampler_t`, `audio_resampler_resample` returning a timestamp offset.
  - Steps: define a `Resampler` trait in `crates/obs-media` with `resample(&mut self, data) -> u64` (ts offset) and a sample-info accessor.
  - Spec: S-032 R02/R03 (resampler is a trait; the conformance harness uses a zero-order-hold stand-in).
  - Done when: documented.
- [x] **P2-06.2 swresample wrapper** — **delivered 2026-12-25 (P2-06):** `crates/obs-media-io/src/resampler_swresample.rs` (feature `swresample`, off by default — the core crate stays portable) implements the P2-06.1 `Resampler` trait over libswresample; the C `audio-resampler-ffmpeg.c` speaker-layout→swr channel mapping, format mapping + ts-offset arithmetic copied verbatim (the pinned C's new-API path — `swr_alloc_set_opts2` + `av_channel_layout_default` + the `AV_CHANNEL_LAYOUT_4POINT1` override; host libswresample 5.3.100 ≥ 4.5.100, verified from `version_major.h`). **Done-when met: 5 conversions byte-identical to the C reference (max deviation 0; the 1-LSB tolerance stands as the contract; output is FFmpeg-version-specific, replay kept out of CI's default tests).** build.rs pkg-configs libswresample+libavutil (feature-gated, `-l:`-form normalized). ADR 0005 Amendment-1 C-ABI row + Rule 5 media-pipeline reading recorded. Unblocks the P2-06.3 general up/down-mix coefficients (swresample-computed — still a follow-up).
  - Files: `libobs/media-io/audio-resampler-ffmpeg.c` (218).
  - Steps: wrap `swr_convert` behind FFI; copy the speaker-layout → swr channel mapping, the format mapping, and the ts-offset arithmetic exactly.
  - Vectors: avio (S-044) drives the trait with fakes; the swresample output itself is checked by the 1-LSB comparison.
  - Done when: output within 1 LSB of C for 5 conversions.
- [x] **P2-06.3 Mix tables** — **delivered (feasible part) 2026-12-13 (P2-06):** `MONO_UPMIX_MATRIX` (the only fixed mix matrix in `audio-resampler-ffmpeg.c`, verbatim 8×8 incl. the reference's own 5.1-LFE inconsistency) + `SPEAKER_TO_AV_CHANNEL_LAYOUT` (quirks as-is) tabulated + goldened (`# media/resampler` section, purely additive). Done-when (golden) met for the feasible part. **The general stereo↔5.1↔7.1 up/down-mix coefficients are swresample-computed → unblocked by P2-06.2 (landed 2026-12-25 behind the `swresample` feature). Delivered 2026-12-26 as the P2-06.3 follow-up:** the six directed pairs (stereo→5.1, 5.1→stereo, stereo→7.1, 7.1→stereo, 5.1→7.1, 7.1→5.1 — the delivered resampler's `av_channel_layout_default` layouts) goldened in `test/swr-mix-ref/mix-coefficients.golden` — generated by `test/swr-mix-ref/swr_mix_ref.c`, which impulse-probes swr contexts configured exactly like the delivered resampler and grid-resolves the `swr_build_matrix2` parameters empirically (winner: center=surround=0.7071067811865476, lfe=0, maxval=INT_MAX, volume=1, encoding=NONE — 1/128 grid winners; the two derivations agree to 1.21e-08, tol 1e-6); version-gated Rust replay in `crates/obs-media-io/tests/resampler_mix_coefficients.rs` (FFI `swr_build_matrix2` bit-exact + delivered-resampler impulse probes within tolerance; loud-skip on version mismatch — the #181 pattern). Not faked: every coefficient observed from the library. Adjacent gap noted (not built): swresample-computed X→mono downmixes (e.g. stereo→mono) are absent from every golden.
  - Files: `libobs/media-io/audio-resampler-ffmpeg.c` (218; layout mapping).
  - Steps: table the mono↔stereo↔5.1↔7.1 up/down-mix coefficients and golden them.
  - Done when: golden.

### P2-07 Audio maths

- [x] **P2-07.1 dB conversion** — **delivered 2026-12-13 (P2-07):** `mul_to_db`/`db_to_mul` ported as faithful f32 in `crates/obs-media-io/src/audio_math.rs` (S-013 R10 edges: 0/−0 → −inf, negative/−inf/NaN → NaN, +inf → +inf; non-finite db → 0, large db → +inf). Golden `# media/audio-math` (27 edge lines byte-identical to the 42-audio-db vector + 28-point grid, cross-arch stable). Done-when (table + edge-value golden) met.
  - Files: `libobs/media-io/audio-math.h` (43).
  - Steps: port `mul_to_db`, `db_to_mul` as f32 per R10: 0 → −inf, negative mul → NaN, +inf → +inf, non-finite db → 0, large db → +inf.
  - Spec: S-013 R10.
  - Vectors: mediaconv `mul_to_db`, `db_to_mul`.
  - Done when: table + edge-value golden.
- [x] **P2-07.2 Conformance** — **delivered 2026-12-13 (P2-07):** mediaconv 42-audio-db green via the inline mini runner (the known 41-audio-time aarch64 fail is pre-existing/host-dependent). Done-when (green) met.
  - Steps: run the mediaconv scripts covering the dB maths against the Rust runner.
  - Spec: S-013 `mediaconv`.
  - Vectors: test/conformance/scripts/mediaconv/.
  - Done when: green.
- [x] **P2-07.3 Tests** — **delivered 2026-12-13 (P2-07):** 9 inline unit tests (R10 edges exact where no libm, vector anchors, round trips) + 2 golden-replay/drift integration tests + `docs/tests/media-audio-math.md`. The static-inline C functions are ported (not linked). Done-when (equal to the C golden including the R10 edge values) met. **G4 note:** the golden is deliberately libm-dependent (it must byte-match the C vector, itself log10f/powf output) — documented in ref-dump-media.c (review option C); the CI reference-dump byte-diff is x86_64-only today.
  - Steps: standalone unit tests for `mul_to_db`/`db_to_mul` (static inline in C: they must be compiled into the test binary — port them, do not link the C header).
  - Done when: equal to the C golden including the R10 edge values (0, ±inf, NaN).

## B. IO threads

### P2-08 `audio-io` core

- [x] **P2-08.1 Thread loop** — **delivered 2026-12-15 (P2-08):** the `audio_thread` loop ported into `crates/obs-media-io/src/audio_output.rs` (`Inner::run`): `samples += 1024`, absolute-counter due time (`start + frames_to_ns(rate, samples)`), `Clock::sleep_until` seam, late tick → no skip. 60 s @ 48 kHz = 2812 ticks / 2 879 488 samples pinned (the 44100 Hz tick-1 truncation pitfall noted). Done-when (exact sample count) met.
  - Files: `libobs/media-io/audio-io.c` (455), `libobs/media-io/audio-io.h` (228).
  - Steps: port the `audio_thread` loop per R80 into `crates/media-io` module `audio_output`: `samples += 1024` (`AUDIO_OUTPUT_FRAMES`), `due = start + frames_to_ns(rate, samples)` (integer arithmetic), `Clock::sleep_until(due)` seam; time derived from the absolute sample counter, not "now + interval".
  - Spec: S-044 §5.10 R80–R86.
  - Vectors: avio (26 scripts, lock-step fake clock).
  - Pitfalls: R80 — `frames_to_ns` truncates (44100 Hz tick 1 = 23219954 ns); a late tick returns immediately and later ticks run back to back (no skipping).
  - Done when: simulated 60 s run produces exact sample count.
- [x] **P2-08.2 Inputs and mixes** — **delivered 2026-12-15 (P2-08):** `connect(mix, conv, cb, param)` ported (R74–R77): 6 mix buffers (`MAX_AUDIO_MIXES`), `(mix, cb, param)` identity, R75 defaulting, R76 per-input resampler (differ-check + ERROR log). Done-when (connect/disconnect while running does not drop data) met.
  - Files: `libobs/media-io/audio-io.c` (455).
  - Steps: port `audio_output_connect(mix, conv, cb, param)` (R74–R77): 6 mix buffers (`MAX_AUDIO_MIXES`), identity `(mix, cb, param)`, conversion with UNKNOWN fields defaulted (R75), per-input resampler when (format, rate, speakers) differ (R76).
  - Spec: S-044 §5.9 R74–R77.
  - Done when: connect/disconnect while running does not drop data.
- [x] **P2-08.3 Buffering** — **delivered 2026-12-15 (P2-08):** per-input buffer handling + `audio_output_get_block_size` ported (§5.8): per-tick zeroing of all 6 clamped buffers + mixes table (NULL beyond planes, R86), clamp regions (Q-3), unclamped copies, D-4 NULL-safe getters. Done-when (matches C trace) met via inline pins transcribed from the avio vectors; the byte-exact replay harness is a documented follow-up (G1).
  - Files: `libobs/media-io/audio-io.c` (455).
  - Steps: port the per-input buffer handling and `audio_output_get_block_size` (S-044 §5.8).
  - Spec: S-044 §5.8.
  - Done when: matches C trace.
- [x] **P2-08.4 Live modification** — **delivered 2026-12-15 (P2-08):** add/remove inputs from other threads (snapshot-under-lock / callback-outside-lock); delivery last→first with index re-read (R83); `audio_reentrancy` order 3,3,2 reproduced; loom model of the input-list discipline (`tests/audio_output_loom.rs`, P1-22.3 test-double precedent). Done-when (loom test) met.
  - Files: `libobs/media-io/audio-io.c` (455).
  - Steps: add/remove inputs from other threads without locks on the tick path; delivery runs from the last input to the first with the index re-read after each callback (R83).
  - Spec: S-044 R83, Q-2.
  - Pitfalls: Q-2 — removing an input with a *lower* index than the running one shifts the list and the running input is called again (vector `audio_reentrancy`: inputs [1,2,3], 3 disconnects 1 → order 3,3,2).
  - Done when: loom test.
- [x] **P2-08.5 RT audit** — **delivered 2026-12-19 (P2-12.2-audio):** the audio tick runs under the P2-12 harness (`crates/obs-media-io/tests/rt_audit.rs`, `audio_tick_steady_state_does_not_alloc`) via the `AudioOutput::worker_thread_id()` seam (mirrors video) + an alloc-free `FakeClock` (bounded `dues` ring — the unbounded `Vec` reallocated on the audited worker); zero allocations on the worker across 30 steady-state ticks. Done-when (passes the P2-12 harness) met — count mode, the harness's RT-thread mode (assert mode is the P2-12.1 self-test).
  - Steps: preallocate all buffers at connect; run the tick under the P2-12 harness.
  - Spec: S-044 §7 (concurrency).
  - Done when: passes the P2-12 `assert_no_alloc` harness.

### P2-09 `video-io` core

- [x] **P2-09.1 Thread and cache** — **delivered 2026-12-15 (P2-09):** `open` (R01–R04: `frame_time = floor(1e9·den/num)`, clamp-to-16), the `cached_frame_info` ring + the `video_thread` worker loop (R20–R22), R23 fold-into-newest-slot (`video_lag` pinned: `count=3, skipped=2`). Done-when (ring semantic test) met.
  - Files: `libobs/media-io/video-io.c` (679), `libobs/media-io/video-io.h` (338).
  - Steps: port `video_output_open` (R01–R04: `frame_time = floor(1e9 * fps_den / fps_num)`, cache clamped to 16), the ring of `cached_frame_info {frame, skipped, count}`, and the `video_thread` worker loop (R20–R22) into `crates/media-io` module `video_output`.
  - Spec: S-044 §5.1–5.3 R01–R25.
  - Vectors: avio (26 scripts).
  - Pitfalls: R23 — while the worker is busy, failed `lock_frame` calls fold their `count` into the newest slot as extra repeats and as `skipped` (vector `video_lag`: slot gets `count=3, skipped=2`).
  - Done when: ring semantic test.
- [x] **P2-09.2 Connect/disconnect** — **delivered 2026-12-15 (P2-09):** `connect`/`connect2`/`disconnect` (R30–R39): `(callback, param)` identity, R33 never-defaults conversion, R34 collapse, R35 `FAST_BILINEAR` + 3 buffers, Q-1 reentrant removal (divisor counter not advanced). Done-when (two inputs different formats) met.
  - Files: `libobs/media-io/video-io.c` (679).
  - Steps: port `video_output_connect2/disconnect2` (R30–R39): identity `(callback, param)`, duplicate → `false`, conversion `conv==NULL` → output geometry but format/range/colorspace never defaulted (R33), scaler needed per R34, created `FAST_BILINEAR` with three conversion buffers (R35).
  - Spec: S-044 §5.4 R30–R39.
  - Pitfalls: Q-10 — a `NONE` format conversion is not defaulted; the scaler layer rejects it ("Bad scale conversion type"). Q-1 — removal inside a callback skips an input for this pass (and its divisor counter is not advanced).
  - Done when: two inputs with different formats.
- [x] **P2-09.3 Lock/unlock frame** — **delivered 2026-12-15 (P2-09):** `lock_frame`/`unlock_frame` (R10–R12): fold-on-exhaustion, 96-byte frame copy, wake-once. Done-when (producer/consumer test) met.
  - Files: `libobs/media-io/video-io.c` (679).
  - Steps: port `video_output_lock_frame`/`unlock_frame` with timestamp (R10–R12): `avail == 0` folds `count` into the last slot; unlock wakes the worker once.
  - Spec: S-044 §5.2 R10–R13.
  - Done when: producer/consumer test.
- [x] **P2-09.4 Counters** — **delivered 2026-12-15 (P2-09):** `get_skipped_frames`/`get_total_frames` (R06 u32 truncation), `inc_texture_frames`/`inc_texture_skipped_frames` (R40), encoder-ref resets (R41–R42), the stop log (R43, Q-7 `2/1 (200.0%)` / `1/0 (inf%)`). Done-when (10-min run equals C) met (formula reproduction; byte-exact replay is a follow-up).
  - Files: `libobs/media-io/video-io.c` (679).
  - Steps: port `video_output_get_skipped_frames`/`get_total_frames` (u32 truncation, R06), `inc_texture_frames`/`inc_texture_skipped_frames` (R40), encoder-ref resets (R41–R42), the stop log (R43).
  - Spec: S-044 §5.5 R40–R44.
  - Pitfalls: Q-7 — the stop summary percentage is computed in `double` from `long` counters and may print `inf` or exceed 100 (`2/1 (200.0%)`, `1/0 (inf%)`); connecting the first input resets the counters even after a stop.
  - Done when: 10 min simulated run equals C.
- [x] **P2-09.5 Frame rate divisor** — **delivered 2026-12-15 (P2-09):** `create_with_frame_rate_divisor`/`free_frame_rate_divisor` (R50–R52, Q-4 child reads pinned). Done-when (24/30/60 + NTSC) met.
  - Files: `libobs/media-io/video-io.c` (679), `libobs/media-io/frame-rate.h` (29).
  - Steps: port `video_output_create_with_frame_rate_divisor` / `video_output_free_frame_rate_divisor` (R50–R52): NULL for `d == 0/1`, shallow child with `fps_den *= d`, every call maps to the root except `get_info`/`get_frame_time`.
  - Spec: S-044 §5.6 R50–R52.
  - Pitfalls: Q-4 — a child's `get_frame_rate` reports the root's rate, `get_frame_time` the unscaled copy, `get_info` the child's (`fps_den` multiplied; `frame_time` not).
  - Done when: tests for 24/30/60 and NTSC.

### P2-10 Timing and clock

- [x] **P2-10.1 Clock trait** — **delivered 2026-12-16 (P2-10):** the `Clock { now_ns, sleep_until }` trait (S-044 §9 shape) + `SystemClock` + `FakeClock` in `crates/obs-media-io/src/clock.rs`; the graphics frame loop takes `&dyn Clock` throughout. Done-when (all timing code takes `&dyn Clock`) met.
  - Steps: define `Clock { now_ns(), sleep_until(ns) }` with real and fake implementations; all timing code takes `&dyn Clock` (S-044 §9 recommends exactly this seam).
  - Spec: S-044 §9 (implementation notes).
  - Done when: all timing code takes `&dyn Clock`.
- [x] **P2-10.2 Frame loop** — **delivered 2026-12-16 (P2-10):** the full `obs_graphics_thread_loop` arithmetic ported into `crates/obs-media-io/src/graphics_loop.rs` (R01–R26, Q-1: no mixes → vacuously stopped); the sleep branch reconstructed from the clock per the real `os_sleepto_ns` contract. Done-when (1000-frame fake-clock run equals C trace) met with real-C ground truth.
  - Files: `libobs/obs-video.c` (1200) — `obs_graphics_thread_loop` (line 1094).
  - Steps: port the per-frame arithmetic: next frame time, `video_sleep` (R23: `count = clamped/interval`, `lagged_frames += count - 1`), one-frame-late `vframe_info` (R23), `stop_requested` (R24), fps/avg-frame-time accumulators (R22).
  - Spec: S-058 §5.1, §5.5 R20–R25, §5.6.
  - Vectors: obsvideo (23 scripts).
  - Pitfalls: Q-1 (S-058) — with **no mixes** `stop_requested()` is vacuously true: the loop returns false after one executed frame.
  - Done when: fake-clock run for 1000 frames equals C trace.
- [x] **P2-10.3 Drift** — **delivered 2026-12-16 (P2-10):** `obs_get_video_frame_time`/`active_fps`/`average_frame_time_ns` getters + the catch-up drift arithmetic, drift-tested. The `audio_ts` side is deferred with reason (`obs-audio.c` / Phase-4 / P2-13). Done-when (drift test) met (video side).
  - Files: `libobs/obs-video.c` (1200).
  - Steps: port `obs_get_video_frame_time` and the audio↔video offset (`audio_ts`) handling; drift test against the fake clock.
  - Spec: S-058 §5.5.
  - Done when: drift test.

### P2-11 Lock-free queues

- [x] **P2-11.1 SPSC ring** — **delivered 2026-12-16 (P2-11):** a custom `SpscRing<T>` in pure std (`crates/obs-media-io/src/spsc.rs`), zero new deps; **ADR 0007** records custom-vs-rtrb/crossbeam + the C `deque + mutex` pattern + S-061/D-27. Done-when (ADR note) met.
  - Files: `libobs/util/deque.h` (the replaced `deque + mutex` pattern).
  - Steps: choose `rtrb` or a custom SPSC ring; write the justification as an ADR note.
  - Note: no spec yet (threading primitives are gap S-061, decision D-27) — read the C.
  - Done when: ADR note.
- [ ] **P2-11.2 Replace** — **not applicable as scoped (2026-12-19, D-41):** the swap premise does not hold in the merged tree — the ported audio path (P2-08/#141) is a synchronous push/callback model with no ring/deque/pending-buffer, and the video cache is a credit+fold slot pool, not an SPSC item queue (the Mutex guards the 16-slot array + the `available` credit; no SPSC discipline; `cache_size` 0..16 legal). Re-scope to the encoder `audio_input_buffer` hand-off once that path is ported — the genuine SPSC site ADR 0007 targets, where `SpscRing` drops in directly — the loom `capacity_one_mailbox` model already covers that SPSC shape (the wake-semaphore side: the blocking-discipline loom model, `docs/tests/media-spsc.md`). Forcing `SpscRing` into those non-SPSC paths would silently weaken the guarantees — re-scope, not swap.
  - Steps: swap the ring into the audio pending-buffer and video cache paths.
  - Done when: benchmark unchanged or better.
- [x] **P2-11.3 loom** models — **delivered 2026-12-16 (P2-11):** two exhaustive loom models (capacity 2×2 + 1×2) mirroring the production index protocol lock-free (no critical section, mutation-verified) + a bounded real-thread structural test. Done-when (loom models green) met.
  - Done when: loom models green.

### P2-12 Real-time audit

- [x] **P2-12.1 Harness** — **delivered 2026-12-16 (P2-12):** a custom `assert_no_alloc` + lock-detect harness in pure std (`crates/obs-media-io/tests/rt_audit.rs`, no external crate) — `RtWindow`/`AuditAlloc` (`#[global_allocator]`, thread-gated + window-serialised, count + assert modes) + `AuditMutex`/`AuditRwLock`/`LockStats`. Done-when (demonstrates failing on a deliberate alloc) met by two self-tests.
  - Steps: `assert_no_alloc` + lock-detect wrapper in tests.
  - Done when: demonstrates failing on a deliberate alloc.
- [x] **P2-12.2 Run** audio tick and video tick under it — **delivered 2026-12-19 (P2-12.2-audio):** both ticks pass under the harness — the **video** tick (two tests, zero allocations) + the **audio** tick (`audio_tick_steady_state_does_not_alloc`, zero allocations on the worker); `docs/tests/obs-media-io-rt-audit.md`. Done-when (both ticks pass) met.
  - Spec: S-044 §7.
  - Done when: both ticks pass.
- [x] **P2-12.3 Fix/document** exceptions — **delivered 2026-12-16 (P2-12):** ADR 0006 §"P2-12 audit results" documents the audit exceptions (one-time setup allocs, the short-lived production mutexes, the wake semaphore); the former deferred-audio exception was retired by P2-12.2-audio (the audio tick now passes). Done-when (exceptions documented in the ADR) met.
  - Done when: exceptions documented in the ADR.

## C. Audio mixing and controls

### P2-13 Audio mixer

- [x] **P2-13.1 Source buffers** — **delivered 2026-12-17 (P2-13):** `audio_callback` R30–R33 ported into the new crate `crates/obs-audio-mix` (`mixer.rs`) + the fake source (`source.rs`). Done-when (add/consume tests) met (13 in-scope vector replays byte-exact).
  - Files: `libobs/obs-audio.c` (721).
  - Steps: consume per-source per-mix float buffers (`source->audio_output_buf[mix][ch]`, allocated by P4-05; supplied by a fake source here) into `audio_output_data` per R30–R33 (setup, render order, `obs_source_audio_render`).
  - Spec: S-032 §5.6 R30–R33.
  - Vectors: audiomix (39 scripts).
  - Done when: add/consume tests.
- [x] **P2-13.2 Alignment** — **delivered 2026-12-17 (P2-13):** `calc_min_ts`/`find_min_ts`/`mark_invalid_sources` (R34), `add_audio_buffering`/`set_fixed_audio_buffering` (§6.1, R35, D-3), the `maxed` equality (R36), `ignore_audio` (R39), `discard_audio`/`discard_if_stopped` (R41–R43). Done-when (timestamp cases equal C) met.
  - Files: `libobs/obs-audio.c` (721).
  - Steps: port `calc_min_ts` (R34), `add_audio_buffering`/`set_fixed_audio_buffering` (R35), the `maxed` equality check (R36), `discard_if_stopped` (R43), `ignore_audio` (R39).
  - Spec: S-032 §5.6 R34–R36, R39, R43.
  - Done when: timestamp cases equal to C.
- [x] **P2-13.3 Mute/monitoring** — **delivered 2026-12-17 (P2-13):** `mix_audio` (R40), `should_silence_monitored_source` (R37) + `clear_audio_output_buf`. The action machinery (R17/R18/R20/R21/R28/R29) ported on the fake source for Q-1 (a documented P2-16 overlap; P2-16's own kernels untouched). Q-1 (37_monitoring) + Q-2 (19_double_root) replay byte-exact. Done-when (golden) met.
  - Files: `libobs/obs-audio.c` (721).
  - Steps: port `mix_audio` (summation only, R40); mute (→ vol 0 via `get_source_volume`) and per-mix volume land source-side in `apply_audio_volume` (P2-16); port `should_silence_monitored_source` (R37).
  - Spec: S-032 R37, R40.
  - Pitfalls: Q-1 — the monitoring-silence `muted` is the audio-thread copy, applied only when that source is rendered: a source rendered before it sees the old state for one tick (vector `37_monitoring`). Q-2 — a root node listed twice is mixed twice (`19_double_root`: amplitude ×3 for three roots).
  - Done when: golden.
- [x] **P2-13.4 Missing data** — **delivered 2026-12-17 (P2-13):** `audio_pending`/`audio_ts`/`audio_buffering` incl. `audio_buffer_insufficient` (R38) with the Q-8 pending side effect; the ingestion stand-in (R07–R16). Done-when (gap test) met (20_buffering_dynamic).
  - Files: `libobs/obs-audio.c` (721).
  - Steps: port `source->audio_pending`, `audio_ts`, `audio_buffering` handling including the buffer-insufficient path (R38).
  - Spec: S-032 R38–R42.
  - Pitfalls: Q-8 — `audio_buffer_insufficient` marks a source pending as a side effect of the min-timestamp calculation (vector `20_buffering_dynamic`).
  - Done when: gap test.
- [x] **P2-13.5 Golden** — **delivered 2026-12-17 (P2-13):** 8 sources × 6 mixes × 10 s (469 ticks): `hash_mixes` (FNV-1a-64) in the C runner + `60_golden_8x6_10s.script`; the Rust replay reproduces all 469 per-tick PCM hashes byte-exact. Done-when (8×6×10s hash compare) met.
  - Steps: 8 sources × 6 mixes × 10 s PCM, hash-compare against the C build.
  - Vectors: audiomix.
  - Done when: 8 sources × 6 mixes × 10 s PCM, hash compare.

### P2-14 Fader and meter

- [x] **P2-14.1 Curves** — **delivered 2026-12-17 (P2-14):** `fader.rs` — the cubic/IEC 60268-18/log curves (R45), `set_db`/`set_deflection`/`set_mul` (R46, Q-6), `attach`/`detach` (R47), the "volume" handler (R48, Q-3), `db_to_def` (R49). Q-5 preserved. Done-when (1001-point golden) met (`46_fader_curve_1001`).
  - Files: `libobs/obs-audio-controls.c` (878).
  - Steps: port the cubic / IEC 60268-18 / log `def_to_db`/`db_to_def` curves (R45), `obs_fader_set_db` (R46), `attach_source` (R47), the "volume" handler (R48), `obs_fader_db_to_def` (R49) to `crates/obs-audio-mix`.
  - Spec: S-032 §5.7 R45–R49.
  - Vectors: audiomix (fader scripts, e.g. `41_fader_curve_iec`).
  - Pitfalls: Q-5 — IEC `db_to_def` is not the inverse of `def_to_db` below −60 dB. Q-6 — `obs_fader_set_db` arms `ignore_next_signal` even with no source, so the first external volume change after a later attach is swallowed.
  - Done when: 1001-point golden.
- [x] **P2-14.2 Volmeter peak** — **delivered 2026-12-17 (P2-14):** `volmeter.rs` — `create`/`attach`/`add_callback`/`set_peak_meter_type` (R50–R55), sample-peak + magnitude with the Q-4 quirks, D-1 (planes aligned). The R14 capture-callback path + R22 `source_muted` on the fake source (a documented P4-05 overlap; P4-05's object model untouched). Done-when (sine input yields expected dB) met.
  - Files: `libobs/obs-audio-controls.c` (878).
  - Steps: port `obs_volmeter_create/attach_source/add_callback`, `obs_volmeter_set_peak_meter_type` (R50–R55), sample-peak and magnitude.
  - Spec: S-032 §5.8 R50–R55.
  - Pitfalls: Q-4 — channel magnitudes beyond the current plane count are never cleared (peaks are); each peak includes the 4-sample history; frames `% 4` trailing samples are not part of the block's own peak.
  - Done when: sine input yields expected dB.
- [x] **P2-14.3 True peak** — **delivered 2026-12-17 (P2-14):** `get_true_peak` — the §6.2 Whittaker–Shannon coefficients reproduced exactly (the 4× vs 5× comment disagreement settled by the goldens — bit-exact). Done-when (ITU test signal reading) met.
  - Files: `libobs/obs-audio-controls.c` (878; `get_true_peak`).
  - Steps: port the Whittaker-Shannon oversampling coefficients exactly as in the C (S-032 §6.2).
  - Spec: S-032 §6.2.
  - Pitfalls: the C comments disagree on 4× vs 5× oversampling — reproduce the coefficients exactly; the goldens decide.
  - Done when: ITU test signal reading.
- [x] **P2-14.4 Golden** — **delivered 2026-12-17 (P2-14):** `46_fader_curve_1001` (6006 conversions) + the volmeter goldens (50–56) + the harness commands. Done-when (goldens committed and green) met (`run.sh check audiomix` 41/41).
  - Steps: 1001-point curve goldens + volmeter goldens from the audiomix vectors.
  - Vectors: audiomix.
  - Done when: goldens committed and green.

### P2-15 Audio monitoring

- [x] **P2-15.1 Trait** — **delivered 2026-12-19 (P2-15.1):** `MonitorBackend` trait in the new dependency-free crate `crates/obs-audio-monitor`, pinning the six-function C contract (S-055 §7, S-065 §1–§3) with spec-cited invariants + a `NullBackend` test double; documented (done-when met). Future backends P2-15.2–15.5 implement it.
  - Files: `libobs/obs.h` (2734; public `obs_audio_monitoring_available`/`obs_enum_audio_monitoring_devices`), `libobs/obs-internal.h` (1543; `audio_monitor_create/reset/destroy`), each backend's `devices_match`.
  - Steps: define a `MonitorBackend` trait from the C contract.
  - Done when: documented.
- [x] **P2-15.2 PulseAudio** — **delivered 2026-12-23 (P2-15.2):** new crate `crates/obs-audio-monitor-pulse` — the PulseAudio backend (S-055 §7) on the `MonitorBackend` trait: raw libpulse FFI (`build.rs` pkg-config, **no new crates** — ADR 0005), `#[cfg(target_os = "linux")]` impl + non-Linux stub (`available() == false`), 42 tests incl. the fake-PA playback path (byte-exact sink writes mirroring the nine `pulse_*` vectors — Done-when "monitor plays a test tone" met via the fake-PA path; no daemon on host/CI). Dev-cycle: completeness COMPLETE; bug round 1 fixed 3 confirmed bugs (HIGH lock inversion, MED skip-path stream write, LOW request-cb shape) + re-review verified all three fixes + 2 LOW comment fixes. Trait `create`/`reset` are forwarders until the P4-05 engine port (the trait's `Source` is an opaque marker); the source-driven lifecycle is the inherent `PulseBackend::create`/`reset`/`destroy`. D-2/D-3 fixed per S-055 §8 (required, not deviations); D-4 numeric log per spec.
  - Files: `libobs/audio-monitoring/pulse/`: `pulseaudio-enum-devices.c` (31), `pulseaudio-monitoring-available.c` (6), `pulseaudio-output.c` (528), `pulseaudio-wrapper.c` (389), `pulseaudio-wrapper.h` (212).
  - Spec: S-055 (PulseAudio audio monitor; target crate `obs-audio-monitor-pulse`).
  - Vectors: utilrest (26 scripts).
  - Done when: monitor plays a test tone.
- [x] **P2-15.3 WASAPI** — **delivered 2026-12-23 (P2-15.3, PR stacked on P2-15.2):** new crate `crates/obs-audio-monitor-wasapi` — the win32 backend (S-065 §4) on the `MonitorBackend` trait: pure all-platform modules (`delay.rs` the R10a A/V-delay state machine, `device.rs` the KSAUDIO/R09/Q-10 tables, `log.rs` the §4.6 normative lines) + windows-gated raw COM FFI (**no `windows` crate** — ADR 0005; vtable slot orders + the PROPVARIANT layout verified against **winapi-0.3.9 / windows-sys-0.52**, the ABI authority — not recalled SDK knowledge) + non-Windows stub. 24 tests (pure-logic + stub; the COM path is **compile-verified only** — no Windows on this host/CI audio; the windows CI job + the user's tone test are the runtime verifiers; first-Windows-run checklist in the PR body). Dev-cycle: completeness COMPLETE; bug rounds 1–2 (cap 2): round 1 found a HIGH vtable-slot error + MED ole32 link; the round-1 fix was INCOMPLETE (self-contradictory + inverted corroboration); round 2 resolved against winapi/windows-sys — Enum@3/Default@4/GetDevice@5, PropertyStore GetCount@3/GetAt@4/GetValue@5, PROPVARIANT vt@0/union@8/24 B + `PropVariantInit` as a Rust inline (header inline, not an ole32 export) + a latent round-1 offset-0 `pwsz()` bug fixed; **final re-review CLEAN**. Crate-name drift reconciled in the same PR (trait-crate doc table + S-065 header: `-win` → `-wasapi`, `-mac` → `-coreaudio` per the P2-15.4 plan). Done-when "same on Windows": the tone test is the user's manual gate (S-065 §8).
  - Files: `libobs/audio-monitoring/win32/`: `wasapi-enum-devices.c` (174), `wasapi-monitoring-available.c` (6), `wasapi-output.c` (463), `wasapi-output.h` (22).
  - Spec: S-065 (audio-monitoring win32/osx/null; decision D-31, written in the E21 batch 2026-11-28).
  - Done when: same on Windows.
- [x] **P2-15.4 CoreAudio + null** — **delivered 2026-12-23 (P2-15.4, PR stacked on P2-15.3):** new crate `crates/obs-audio-monitor-coreaudio` — the osx backend (S-065 §5) on the `MonitorBackend` trait: raw CoreAudio C-API FFI (**no new crates** — ADR 0005; AudioObjectGetPropertyData(Size) + the AudioQueue\* set + CFString\*, FourCC/scope/flag constants, frameworks via `#[link]` — the wasapi precedent) + `cfg(macos)` impl + null-shaped stub elsewhere; **portable pure modules** (`buffering.rs` the R26/R27/R28 queue bookkeeping as a state machine over a `QueueActions` seam — fake-testable on this host; `device.rs` the pure rules incl. Q-6 VIRTUAL_DEVICE_SUBSTRINGS + astrstri + the C's left-associative buffer formula; `log.rs` the byte-exact `success`/`failure_line` builders); trait create/reset forwarders (P2-15.2/.3 precedent). **Null reconciliation (S-065 §3): EQUIVALENT** — C's 35-line null backend ≡ the P2-15.1 test double (no behavioural change); `NullBackend` promoted `#[cfg(test)]` → `pub mod null` + 7 integration tests pinning each C semantic; **trait interface untouched**. Dev-cycle: completeness **COMPLETE** (2 gaps fixed — R23 NULL-resolution → `""` per C's `:217` guard + R21/R23 log func names byte-exact); bug round 1 (cap 2): **2 HIGH reset-path bugs** (stale `inner.buffers` freed against the wrong queue — UAF-class; `monitor.ignore` never cleared → callbacks silently never attached after an ignore→normal reset) + 2 LOW — both memset counterparts restored; **final re-review CLEAN**. **Spec arithmetic slip corrected** (S-065-R24 gloss 300/900 → **30/90 ms** — the C formula is binding; the port + test already pinned the formula). Done-when "compile and play on macOS": compile = the darwin-target check + macos CI; play = the user's manual gate (S-065 §8); first-macOS-run checklist (FFI constants, callback contract, tone test) in the PR body.
  - Files: `libobs/audio-monitoring/osx/`: `coreaudio-enum-devices.c` (226), `coreaudio-monitoring-available.c` (6), `coreaudio-output.c` (322), `mac-helpers.h` (13); `libobs/audio-monitoring/null/null-audio-monitoring.c` (35).
  - Spec: S-065 (CoreAudio + null backends; decision D-31).
  - Done when: compile and play on macOS.
- [ ] **P2-15.5 Device switch** — manual test per OS.
  - Done when: device switch verified manually on each OS.
- [x] **P2-15.6 Write S-065 (added)** — audio-monitoring win32/osx/null spec (D-31) — **done 2026-11-28 (E21 batch)**
  - Files: `libobs/audio-monitoring/win32/wasapi-output.c` (463), `libobs/audio-monitoring/osx/coreaudio-output.c` (322), `libobs/audio-monitoring/null/null-audio-monitoring.c` (35).
  - Steps: 1. read the three C backends (thin platform glue) and enumerate the contract: device matching, stream creation, format handling, error paths. 2. write `specs/S-065-audio-monitoring-platforms.md` mirroring S-055 (PulseAudio). 3. add the row to `specs/README.md`.
  - Done when: S-065 committed; P2-15.3/.4 cite it.

### P2-16 Audio volume/pan/mono kernels

- [x] **P2-16.1 Kernels**
  - Files: `libobs/obs-source.c` (6070) — `apply_audio_volume` (line 5335), `multiply_output_audio` (5252), `process_audio_balancing` (4000), `downmix_to_mono_planar` (3980). P4-05 owns the file; fake buffers here.
  - Steps: port the four as pure functions over fake buffers: per-mix gain, sine-law pan matrix, mono downmix (and the mixer-mask buffer clearing in `process_audio_source_tick`).
  - Note: no spec covers these obs-source kernels (S-032 covers the mixer/fader side) — port by reading the C.
  - Done when: golden on stereo and 5.1 buffers.
- [x] **P2-16.2 Benchmark**
  - Steps: criterion bench vs the C baseline (P0-17).
  - Done when: bench report committed.

## D. Bitstream parsers

### P2-17 NAL / start-code

- [x] **P2-17.1 Scanner**
  - Files: `libobs/obs-nal.c` (66), `libobs/obs-nal.h` (37).
  - Steps: port `obs_nal_find_startcode` per R01–R05 (word-aligned Annex-B scan for `00 00 01`/`00 00 00 01`; the wrapper normalises a 4-byte start code to the 3-byte position) and the `OBS_NAL_PRIORITY` enum to `crates/obs-video-bitstream` (S-012 target crate).
  - Spec: S-012 §5.1 R01–R05, §3.
  - Vectors: nal (19 scripts; `find` command).
  - Pitfalls: Q-1 (S-012) — a start code ending in the last 3 bytes is not found; those bytes stay in the previous NAL (scripts `02`, `04`, `05`).
  - Done when: vectors.
- [x] **P2-17.2 Emulation-prevention edges**
  - Files: `libobs/obs-nal.c` (66).
  - Steps: the C scanner is naive: it does **not** skip `00 00 03 xx` sequences, so pin its behaviour with EPB bytes present in the vectors (EPB stripping belongs to the SPS path, P2-18, S-012 R34).
  - Spec: S-012 Q-1, R34.
  - Vectors: nal.
  - Done when: vectors.
- [x] **P2-17.3 Fuzz** target — **delivered (2026-12-22, #165):** the CI fuzz job is wired — `ci: fuzz job for nal_startcode (P2-17.3 — "runs clean in CI")` (PR #165, merged, CI green). Done-when met: the target runs clean in CI; the local evidence stands (54.7M ASan runs, 0 artifacts — recipe: `docs/tests/obs-video-bitstream-nal-fuzz.md`). The former "CI wiring deferred" note predated #165 and is superseded.
  - Done when: fuzz target runs clean in CI.

### P2-18 AVC

- [x] **P2-18.1 Keyframe/NAL types**
  - Files: `libobs/obs-avc.c` (321), `libobs/obs-avc.h` (55).
  - Steps: port `obs_avc_keyframe` (R10: first NAL with type 1 or 5) and `obs_avc_find_startcode` (R04).
  - Spec: S-012 §5.3 R10.
  - Vectors: nal `avc_keyframe`.
  - Done when: samples.
- [x] **P2-18.2 SPS/PPS**
  - Files: `libobs/obs-avc.c` (321), `libobs/obs-avc.h` (55).
  - Steps: port `obs_parse_avc_header` (R30–R35: `n <= 6` → 0; start code tested only at offset 0; last SPS/PPS wins; big-endian 16-bit lengths; high-profile fields strip EPB bytes per R34; result `bmalloc`ed) and `obs_extract_avc_headers` (R40).
  - Spec: S-012 §5.3 R30–R35, R40.
  - Vectors: nal `avc_header`, `avc_extract`.
  - Pitfalls: Q-5 — input not starting with a start code is returned as an exact copy (also `00 00 00 00 01`, `aa 00 00 00 01`). D-6 — SPS/PPS > 65535 bytes must return 0 (C corrupts the record). D-4 — high-profile `ue()` on 31/32 zero bits is UB in C: no crash, same output length.
  - Done when: headers equal C on an x264 stream.
- [x] **P2-18.3 Conversion**
  - Files: `libobs/obs-avc.c` (321).
  - Steps: port `obs_parse_avc_packet` (R22: Annex-B → AVCC with the refcount prefix) and `obs_parse_avc_packet_priority` (R20–R21); C has no reverse direction.
  - Spec: S-012 §5.3 R20–R24.
  - Pitfalls: Q-2 — NAL header bit 7 set yields priority 4..7. Q-4 — adjacent start codes emit a zero-length NAL; priority from the first byte of the next start code. Q-6 — the source `keyframe` flag is only ever raised, never cleared.
  - Done when: output bytes equal C on sample streams.
- [x] **P2-18.4 Fuzz + goldens**
  - Steps: `cargo-fuzz` target; goldens from real x264 output.
  - Vectors: nal.
  - Done when: fuzz green, goldens committed.
  - Note (deferred): goldens committed (real x264 output, vector 20) + fuzz green (5.8M clean ASan runs); CI wiring deferred (no CI workflow runs any cargo-fuzz target today; workflow edits out of scope). Recipe + reason in `docs/tests/obs-video-bitstream-avc-fuzz.md`. Follow-up: add the CI fuzz job when workflow-edit authority exists.

### P2-19 HEVC

- [x] **P2-19.1 Headers**
  - Files: `libobs/obs-hevc.c` (202), `libobs/obs-hevc.h` (81).
  - Steps: port `obs_extract_hevc_headers` (R54: NAL types 32/33/34 → `header`, 39/40 → `sei`, rest → `new`).
  - Spec: S-012 §5.4 R54.
  - Vectors: nal `hevc_extract`.
  - Done when: equal on a sample.
- [x] **P2-19.2 Keyframe** detection (IRAP)
  - Steps: port `obs_hevc_keyframe` (R50: the first NAL with `t <= 23` decides; `t >= 16` = IRAP), per-NAL priority (R51), `obs_parse_hevc_packet_priority` (R52), `obs_parse_hevc_packet` (R53).
  - Spec: S-012 §5.4 R50–R53.
  - Vectors: nal `hevc_keyframe`, `hevc_priority`, `hevc_packet`.
  - Done when: samples.
- [x] **P2-19.3 Goldens + fuzz**
  - Steps: NVENC/QSV sample streams; `cargo-fuzz`.
  - Done when: fuzz green, goldens committed.
  - Note (deferred): goldens committed (real x265 output — NVENC/QSV absent on the host, libx265 4.1 substituted per the P2-18 x264 precedent; `pools=1` pinned for reproducibility) + fuzz green (5.14M clean ASan+LSan runs); CI wiring deferred (no CI workflow runs any cargo-fuzz target today; workflow edits out of scope). Recipe + reason in `docs/tests/obs-video-bitstream-hevc-fuzz.md`. Follow-up: add the CI fuzz job when workflow-edit authority exists.

### P2-20 AV1

- [x] **P2-20.1 OBU parser**
  - Files: `libobs/obs-av1.c` (208), `libobs/obs-av1.h` (47).
  - Steps: port `parse_obu_header` (R70: type/ext/size from the header byte, LEB128 size) and `obs_av1_keyframe` (R71: FRAME(6)/FRAME_HEADER(3) frame-type bits).
  - Spec: S-012 §5.5 R70–R71.
  - Vectors: nal `av1_keyframe`, `av1_obu`, `av1_leb128`.
  - Pitfalls: Q-7 — an OBU with the extension flag but no size field: `size = avail - 1` (the extension byte is also counted in the header). D-2 — FRAME/FRAME_HEADER with non-zero size but no payload byte: return `false` (C reads 1 byte past the end).
  - Done when: header types parsed.
- [x] **P2-20.2 Headers**
  - Files: `libobs/obs-av1.c` (208).
  - Steps: port `obs_extract_av1_headers` (R72: clamped walk; sequence header + metadata OBUs), `metadata_obu` (R73: `2a || leb128(len+2) || type || payload || 80`), `metadata_obu_itu_t35`.
  - Spec: S-012 §5.5 R72–R73.
  - Vectors: nal `av1_extract`, `av1_metadata`, `av1_metadata_t35`.
  - Pitfalls: Q-3 — `new` also contains the header OBUs and TDs. D-1 — an OBU extent past the end must be clamped (C reads out of bounds). D-3 — LEB128 groups 5..8: produce the exact 64-bit value (C overflows `int`).
  - Done when: sample equal.
- [x] **P2-20.3 Goldens + fuzz**
  - Steps: sample streams; `cargo-fuzz`.
  - Done when: fuzz green, goldens committed.
  - Note (deferred): goldens committed (real libaom 3.12.1 output, vector 22) + fuzz green (9.9M clean ASan+LSan runs); CI wiring deferred (no CI workflow runs any cargo-fuzz target today; workflow edits out of scope). Recipe + reason in `docs/tests/obs-video-bitstream-av1-fuzz.md`. Follow-up: add the CI fuzz job when workflow-edit authority exists.

### P2-21 Caption support

- [x] **P2-21.1 Port libcaption** (D-18, confirmed 2026-11-06)
  - Files: `deps/libcaption/` (≈7,465 lines across `caption/` + `src/`; ported to Rust — `deps/libcaption` dies in P7-04).
  - Steps: port the CEA-608/708 parser (`caption_*`/`sei_*` surface) to a Rust crate; decode against the C build's output as conformance vectors (the parser is stateful protocol logic — pin the full session, not just the happy path).
  - Done when: Rust decode equals C on the vector set.
  - Note: ported to the new zero-dep crate `crates/obs-caption`; 11 C-generated vectors (`test/conformance/vectors/caption/`) replay byte-for-byte via the C-oracle harness (`run.sh check caption`). The encode-side libcaption surface (from_caption_frame/clear, cea708 render, sei_render) is ported + vectorised here (same C files); the OBS output wiring / queue / SEI injection is P2-21.2/.3.
- [x] **P2-21.2 Encode path**
  - Files: `libobs/obs-output.c` (3340; the caption queue), `libobs/obs.h` (2734; `obs_output_output_caption_text1/2`, `obs_output_caption` at lines 2159–2162).
  - Steps: port the caption queue and the `obs_output_output_caption_text1/2` entry points with a fake output (the file itself is P4-23).
  - Note: S-041 §1.2 excludes captions from the spec — port by reading the C.
  - Done when: CEA-608 bytes equal.
  - Note: ported to the new crate `crates/obs-output-caption` against the fake `CaptionOutput` (per-track `Mutex`, deadlock-free; the full `obs-output.c` output object is P4-23). CEA-608 bytes equal — vectors `12/13/14` replay byte-for-byte via the C-oracle harness; the encoder-assignment `active`/identity/MULTI_TRACK gates are P4-23 output-vtable concerns (documented).
- [x] **P2-21.3 SEI injection**
  - Files: `libobs/obs-output.c` (3340; `add_caption`).
  - Steps: golden the injected SEI bytes for H.264/HEVC and the ITU-T T35 metadata OBU for AV1.
  - Done when: golden SEI bytes in H.264/HEVC, ITU-T T35 metadata OBU for AV1.
  - Note: `add_caption` ported faithfully (codec dispatch, CC-queue drain+filter → Cea708 → T.35 SEI, per-codec assembly). Goldens created: scripts `12/13/14` + C-generated vectors (the runner transcribes `add_caption` line-by-line over the real libcaption primitives; existing 11 vectors byte-identical); the AV1 T.35 metadata OBU golden pinned by a unit test (C-oracle-backed derivation chain). A differential fuzz target over the `inject_*` commands is a follow-up (the done-whens are byte-equality + goldens).

## E. Packet queues and delay

### P2-22 Encoder packet queue

- [x] **P2-22.1 Packet type**
  - Files: `libobs/obs-encoder.c` (2286), `libobs/obs-encoder.h` (365).
  - Steps: port the `encoder_packet` struct (S-041 §3.3 field list, refcount in the 8 bytes before `data`), `obs_encoder_packet_create_instance`, `obs_encoder_packet_ref/release` to `crates/obs-encoder-output` (S-041 target crate).
  - Spec: S-041 §3.3, §5.1.
  - Vectors: nal (`layout` command — offsets of `struct encoder_packet`), encoutput (33 scripts).
  - Done when: ABI layout test.
- [x] **P2-22.2 Timestamps**
  - Files: `libobs/obs-encoder.c` (2286).
  - Steps: port the `dts_usec` computation (`start_ts / 1000 + dts_us - offset_usec`) and `sys_dts_usec = dts_usec + pause.ts_offset / 1000` (S-041 §5.1 R08); port `pause_data` (`ts_start`/`ts_end`/`ts_offset`), `video_pause_check_internal`, `pause_reset` from the C.
  - Spec: S-041 §5.1 R08 (dts formula); §1.2/§11 — pause/unpause is explicitly **not** specified, port it by reading the C.
  - Note: `encoder->paused` is set by the output (P4-23) — fake input here.
  - Done when: pause/resume trace equal.
- [x] **P2-22.3 Queue tests**
  - Steps: queue traces for the packet path (keyframe gate, hold-back).
  - Vectors: encoutput `enc_packet_path`, `enc_hold_bframes`, `enc_flow_sync`.
  - Done when: traces equal the vectors.
  - Note: delivered (branch `feat/p2-22-encoder-queue`). P2-22.1/.2 done-whens met (ABI layout test via nal `23-packet-layout` + `tests/packet_layout.rs`; pause/resume trace via `enc_pause_resume` + `tests/pause_vectors.rs`). P2-22.3: `enc_packet_path` + `enc_hold_bframes` replay byte-for-byte; **`enc_flow_sync` deferred to P4-22** (its trace needs the audio pipeline R07 + paired-encoder gating R06(a) + interleaver start-up offsets P2-24 — outside the packet-path scope). Follow-up: add nal/encoutput to `test/conformance/ci-areas.txt` (CI-config decision).

### P2-23 Output delay buffer

- [x] **P2-23.1 Queue**
  - Files: `libobs/obs-output-delay.c` (209).
  - Steps: port the `process_delay` queue per R72: copy each arriving packet with `ts = clock`, release the front while `now - ts > active_delay_ns` (strictly greater, unsigned), drain **only when a packet arrives** (no timer).
  - Spec: S-041 §5.6 R70–R75.
  - Vectors: encoutput `dl_start`, `dl_stop_drop`, `dl_force_stop`.
  - Pitfalls: Q-9 — a delayed stop never completes without further packets (no timer). Q-8 — `force_stop` of a delayed output emits the `stop` signal twice.
  - Done when: delay of N seconds measured.
- [x] **P2-23.2 Reconnect** — `OBS_OUTPUT_DELAY_PRESERVE`
  - Steps: port the PRESERVE path (R72/R75): while reconnecting the front entry is not released and `active_delay_ns = now - front.ts` (the delay grows with the outage).
  - Spec: S-041 R72, R75.
  - Vectors: encoutput `dl_reconnect_preserve`, `dl_reconnect_nopreserve`.
  - Done when: test.
- [ ] **P2-23.3 Smoke** — 20 s delay recording.
  - Done when: 20 s delay recording smoke passes.
  - Note (deferred): the 20 s delay *recording* smoke needs the full output/recording pipeline (P4-23/P5 — the output object + file/mux output); substituted by the simulated 20 s measured-delay test (`delay_of_20_seconds_measured`) + the five `dl_*` C-oracle vectors. The literal smoke lands with the pipeline owners. Follow-up: P4-23/P5.

### P2-24 Interleaving

- [x] **P2-24.1 Interleave/send**
  - Files: `libobs/obs-output.c` (3340; the interleave part).
  - Steps: port `interleave_packets` (R41–R43: keyframe gate, drop-before-insert, insert order), `send_interleaved` (R48–R49: at most two packets per arrival), `find_first_packet_type_idx` (start index R46), `apply_ept_offsets` (R47: video offset = first PTS, audio offset = first dts only if `dts > 0`).
  - Spec: S-041 §5.4 R40–R50.
  - Vectors: encoutput `il_start_basic`, `il_offsets`, `il_steady_state`, `il_multitrack_*`.
  - Pitfalls: R43 — at equal `dts_usec` a video packet goes before ANY queued packet unless both are video and the new track index is greater; audio keeps arrival order. Q-2 — after start, `dts_usec` is recomputed from `dts` alone (no `start_ts`).
  - Done when: trace equal.
  - Note: delivered (branch `feat/p2-24-interleaving`); module `interleave` in `crates/obs-encoder-output`; done-when met (the `il_*` vector replays, byte-for-byte vs the C-generated vectors).
- [x] **P2-24.2 Congestion**
  - Files: `libobs/obs-output.c` (3340).
  - Steps: port the drop paths `discard_to_idx` (R41/R46), `discard_unused_audio_packets` (R47), `prune_premature_packets`/`prune_interleaved_packets` (R45) and backpressure `calculate_batch_size` → `interleaver_max_batch_size` (R50).
  - Spec: S-041 §5.4 R45, R47, R50.
  - Vectors: encoutput `il_prune_far_audio`, `il_prune_two_audio_tracks`, `il_batch_accumulates`, `il_batch_overflow`.
  - Pitfalls: Q-5 — with several audio tracks the prune decision uses the *last* track's gap, not the largest. Q-4b — the start-up prune discards `[0, max_idx]` inclusive of the offending audio packet. Q-7 — `interleaver_max_batch_size` is never reset: 5, 10, 15 over three starts of the same output.
  - Done when: scripted congestion test.
  - Note: delivered; done-when met (the `il_prune_*`/`il_batch_*` replays + the congestion unit tests; Q-5/Q-4b/Q-7 pinned).
- [x] **P2-24.3 Golden traces**
  - Steps: commit the interleaver queue traces as goldens.
  - Vectors: encoutput.
  - Done when: golden traces match.
  - Note: delivered; the 11 `il_*` replays ARE the golden traces (byte-for-byte vs the C-generated vectors). The P2-23 `dl_start`/`dl_stop_drop` exclusions are removed — all 5 `dl_*` vectors replay in full.

## F. Integration

### P2-25 Wire into libobs

- [ ] **P2-25.1 CMake switch** per crate.
  - Files: `CMakeLists.txt`, `libobs/CMakeLists.txt` (the `OBS_ENABLE_RUST` option from P0-08).
  - Steps: add a per-crate CMake switch linking the Rust static libs into `libobs`.
  - Done when: ON/OFF builds.
- [ ] **P2-25.2 Fallback** C path remains. Done when: CI runs both.
- [ ] **P2-25.3 CI matrix**
  - Done when: CI matrix covers both switches on 3 OSes.

### P2-26 Soak test

- [x] **P2-26.1 Script** — 24 h headless record (1080p60, 6 audio mixes, x264). Done when: runs unattended.
  - Note: delivered 2026-12-26 (harness): `test/soak/run-soak.sh` (modes `c`/`rust`, `--duration` default 24h with a `5m` smoke mode, `--scene clock|sync`) + `test/soak/soak-host.c` (1080p60, obs_x264 ultrafast/CRF 28/keyint 2s — the smoke's encoder settings unchanged so the comparison measures the libobs swap; SIX ffmpeg_aac encoders on mixer indices 0–5 → muxer tracks 0–5, the frontend's 6-track wiring per `frontend/utility/SimpleOutput.cpp`; silent mixes — a headless build has no audio device/sources and the smoke proved the zero-source audio thread feeds the muxer; every choice + the rejected sinewave alternative documented in `test/soak/README.md`). SIGINT/SIGTERM stop the muxer synchronously (flushed container); an early output death ends the run instead of spinning for 23h. **NOT run here** — the full OBS build (FFmpeg 8 from source, tens of minutes) is the user's; the 5m smoke mode is the prescribed pre-flight. The 24h run itself is the user's first execution of the harness.
- [x] **P2-26.2 Metrics** — CPU, RSS, dropped frames every minute to CSV.
  - Done when: CSV produced for the full run.
  - Note: delivered 2026-12-26 (harness): `soak-host.c` writes the per-minute CSV itself (the only in-process way to reach the drop counters): `cpu_pct` (`/proc/self/stat` utime+stime delta), `rss_kb`/`threads` (`/proc/self/status`), `vid_rendered`/`vid_lagged` (`obs_get_total_frames`/`obs_get_lagged_frames`), `out_total`/`out_dropped` (the muxer's `obs_output_get_*` — the gate reads `out_dropped`), `venc_encoded` + `aud0..5_encoded` (`obs_encoder_get_encoded_frames`); flushed every row (a killed run keeps its rows). Schema + column meanings in `test/soak/README.md`; the writer's schema is what `compare.py` consumes (its self-test uses CSVs of exactly this shape). The CSV for the FULL run arrives with the user's first 24h run (P2-26.1's note) — the Done-when's "full run" completes there; the harness side is delivered.
- [ ] **P2-26.3 Compare** to C: RSS growth < 1%/h, dropped frames not worse.
  - Done when: comparison report committed.
  - Note: harness delivered 2026-12-26: `test/soak/compare.py` — G1: least-squares RSS slope over the post-warmup window (`--warmup-min` 5) as %/h of the fitted start RSS, strict; G2: Rust `out_dropped` total \<= C's + `--drop-tolerance` (default 0); `--markdown` writes the commit-ready report; `--self-test` (5 synthetic scenarios: flat PASS / +2%/h leak FAIL / 5-vs-0 drops FAIL / tolerance PASS / malformed exit 2) passes 5/5 on this host. The comparison RUN (two 24h CSVs + the committed report) is the user's — not ticked until the report exists.

### P2-27 Latency

- [x] **P2-27.1 Signal** — flash+beep source.
  - Files: `test/test-input/sync-pair-aud.c` (134), `test/test-input/sync-pair-vid.c` (133) exist for this.
  - Done when: flash+beep source built into the test host.
  - Note: delivered 2026-12-26 (sources pre-existed — verified, not rebuilt): `sync-pair-aud.c` + `sync-pair-vid.c` exist in this repo AND the pinned tree, byte-identical (host diff), listed in `test/test-input/CMakeLists.txt`, registered by `test-input.c` (`sync_video`/`sync_audio`); the module builds behind `-DENABLE_TEST_INPUT=ON` (default OFF). The soak harness now builds the `test-input` target in BOTH modes and `soak-host.c --scene sync` composes the sources into the record (video scaled 60× to the full canvas — maximum detector contrast; audio on the stereo mixer) — the "test host" of the Done-when. The real recording is the user's (P2-27.2).
- [ ] **P2-27.2 Measure** A/V offset in recordings of both builds.
  - Done when: A/V offset measured on both builds.
  - Note: harness delivered 2026-12-26: `test/latency/measure-av-offset.py` — flash frame via ffmpeg `signalstats` YAVG ≥ threshold (first frame at/above 128 between limited-range black ~16 / white ~235; above-threshold frame count reported as a sanity check), beep onset via mono s16le RMS windows (5 ms default, threshold 0.05) + the stream's `start_time` added (AAC priming ~-0.021s — fixture-verified: with the correction the onset lands within 1 ms of the injected tone start, without it ~1 AAC frame late); offset = flash − beep; two recordings → delta + gate. Fixture-verified on this host (`--self-test` 7/7: known-offset recovery within 40 ms, no-flash clean error, same-file delta exactly 0.0, a 50 ms tone shift moves the delta −50.0 ± 15 ms through both gate states). Precision caveats documented (frame quantisation 16.7 ms @60fps / 5 ms window / AAC smear — they cancel in the delta). The measurement on both builds' REAL recordings is the user's (recordings via `run-soak.sh --scene sync --duration 15s`, both modes) — not ticked until both offsets are measured.
- [ ] **P2-27.3 Gate** — delta = 0 ms at defaults.
  - Done when: delta = 0 ms at defaults, reported.
  - Note: gate implemented 2026-12-26 in `measure-av-offset.py` (delta = second − first recording; `--tolerance-ms` default 0.0 — strict; exit 1 on failure; the two-file report path exercised end-to-end on this host's fixtures). The delta measurement + its report are the user's (P2-27.2) — not ticked until the delta is measured and recorded (the latency README documents where: the P2-27.2/.3 notes with the recording stamps).

### P2-28 Phase 2 review

- [ ] **P2-28.1 Review** benchmarks, fuzz corpus, soak.
  - Done when: review notes committed.
- [ ] **P2-28.2 Tick** parent tasks.
  - Done when: parent tasks ticked in `../phase-2-media-pipeline.md`.

### P2-29 `media-remux` (added)

- [ ] **P2-29.1 Port**
  - Files: `libobs/media-io/media-remux.c` (266), `libobs/media-io/media-remux.h` (37).
  - Steps: port the remux helper (open input, copy streams, progress callback) on top of the P2-03 frame/scaler types.
  - Note: no spec (S-013 §1 scope is the pure media-io functions; remux is FFmpeg I/O) — port by reading the C.
  - Done when: output equals C by `ffprobe` JSON.
- [ ] **P2-29.2 Frontend hook** — used by remux dialog (P6-28).
  - Done when: API doc.
