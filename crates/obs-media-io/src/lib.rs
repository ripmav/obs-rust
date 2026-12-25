//! obs-media-io: the pure parts of `libobs/media-io` (OBS 33.0.1).
//!
//! Ported piece by piece in Phase 2 (spec
//! `docs/rust-rewrite/specs/S-013-media-conversion.md`). Landed so far:
//!
//! - [`enums`]: the format enums, the header constants and the `#[repr(C)]`
//!   struct mirrors plugins build against (P2-01.1, S-013 R01).
//! - [`audio`]: the `audio-io.h` static-inline audio helpers (P2-01.2,
//!   S-013 R07–R09).
//! - [`audio_output`]: the `audio-io.c` core — the `audio_thread` loop, the
//!   mixes, the per-input buffering and the live input modification
//!   (P2-08.1/.2/.3/.4, S-044 R70–R90; Q-2/Q-3/Q-5/Q-6 reproduced, D-4/D-5
//!   required). The `Clock` seam is minimal by design (P2-10.1 promotes it);
//!   the resampler is the P2-06.1 trait (the swresample-backed factory is
//!   [`resampler_swresample`](crate::resampler_swresample), behind the
//!   `swresample` feature); the RT audit is deferred (P2-08.5, blocked on
//!   the P2-12 harness).
//! - [`fourcc`]: `video_format_from_fourcc` from `video-fourcc.c`
//!   (P2-01.3, S-013 R06).
//! - [`matrices`]: the 54 YUV→RGB conversion tables and the
//!   `video_format_get_parameters` / `_for_format` API from
//!   `video-matrices.c` (P2-02.1/.2, S-013 R50–R55; D-4: the reference's
//!   unsynchronised lazy tables become a `OnceLock`).
//! - [`frame`]: the `video_frame` layout mirror and the frame allocation /
//!   copy API from `video-frame.c` + `video-frame.h` (P2-03.3, S-013
//!   R20–R26; D-1: a zero-size frame returns `Err` instead of aborting the
//!   allocator; Q-2/R21: the V210 linesize expression is reproduced
//!   exactly).
//! - [`convert`]: the six pure pixel-format converters from
//!   `format-conversion.c` — the packed→planar compressors
//!   (`compress_uyvx_to_i420` / `_nv12`, `convert_uyvx_to_i444`) and the
//!   planar→packed decoders (`decompress_420` / `_nv12` / `_422`) (P2-04.1/.2/.3,
//!   S-013 R30–R40; Q-1/Q-3/Q-4/Q-5 reproduced; D-2: the 4-pixel-group SIMD
//!   port on the admitted `wide` crate (ADR 0005, D-40) accepts any alignment
//!   and never writes outside the given planes).
//! - [`scaler`]: the `Scaler` trait, the `VIDEO_SCALER_*` status codes and
//!   the creation-argument shape from `video-scaler.h` (P2-03.1, S-044
//!   R34/R35). The swscale-backed implementation is [`scaler_ffmpeg`
//!   (P2-03.2)](crate::scaler_ffmpeg) — **feature-gated** (Cargo feature
//!   `swscale`: raw FFI to the system libswscale/libavutil, ADR 0005 rule
//!   5; off by default so this core crate stays portable — build.rs links
//!   the libraries only with the feature on).
//! - [`hdr`]: the SMPTE ST 2084 PQ and BT.2100 HLG transfer-function
//!   reference maths (pure Rust — libobs has no CPU-side PQ/HLG; the
//!   curves live in `libobs/data/color.effect`, S-053 R40/R41) plus the
//!   tonemap-constant documentation for the Phase-5 HDR filters
//!   (P2-05.1/.2/.3; golden `test/golden/hdr-curve.golden`).
//! - [`resampler`]: the `Resampler` trait, `ResamplerError` and the
//!   creation-argument shape from `audio-resampler.h` (P2-06.1, S-032
//!   R02/R03 + §9), plus the fixed mono-upmix matrix and the
//!   speaker-layout mapping from `audio-resampler-ffmpeg.c` (P2-06.3).
//! - [`resampler_swresample`]: the swresample-backed `Resampler` — the
//!   `audio-resampler-ffmpeg.c` port (P2-06.2, S-032 R02 / S-044 R76):
//!   the new-API (`swr_alloc_set_opts2`) layout path, the verbatim format
//!   mapping + ts-offset arithmetic, the mono-upmix `swr_set_matrix`.
//!   Behind the `swresample` Cargo feature (build.rs pkg-configs
//!   libswresample + libavutil); OFF by default — the core crate's default
//!   build stays portable.
//! - [`audio_math`]: the `audio-math.h` static-inline dB helpers
//!   `mul_to_db` / `db_to_mul` (P2-07.1, S-013 R10).
//! - [`video_output`]: the `video-io.c` core — `video_output_open`, the
//!   cache ring, the worker loop, the inputs (the `ScalerFactory` /
//!   `LogSink` seams), the counters and the frame-rate-divisor children
//!   (P2-09.1/.2/.3/.4/.5, S-044 R01–R62; Q-1/Q-4/Q-7/Q-10 reproduced,
//!   D-1/D-2/D-3 moot by construction). The swscale-backed scaler is P2-03.2
//!   ([`scaler_ffmpeg`](crate::scaler_ffmpeg), feature-gated; the seam is the
//!   P2-03.1 `Scaler` trait).
//! - [`clock`]: the `Clock { now_ns(), sleep_until(ns) }` seam (S-044 §9)
//!   with the `SystemClock` and the conformance `FakeClock` (P2-10.1); all
//!   timing code takes `&dyn Clock`.
//! - [`spsc`]: the fixed-capacity single-producer/single-consumer lock-free
//!   ring (P2-11.1, ADR 0007) — the `deque + mutex` hand-off replacement
//!   for the RT threads (the audio pending-buffer / video cache swap is the
//!   deferred P2-11.2).
//! - [`graphics_loop`]: the `obs-video.c` frame-loop arithmetic —
//!   `obs_graphics_thread_loop` / `video_sleep` / `stop_requested` /
//!   `obs_graphics_thread` and the `obs_get_video_frame_time` getters
//!   (P2-10.2/.3, S-058 §5.1/§5.5/§5.6; R22/R23/R24 + Q-1 reproduced;
//!   the R11–R19 render pipeline is the Phase-3 graphics seam).
//!
//! Not ported yet (later Phase-2 subtasks): the SIMD converter loops (P2-04.3),
//! the name functions (`format_is_yuv`, `get_video_format_name`,
//! `resolve_video_range`, …).
//!
//! The scaler's numerical implementation ([`scaler_ffmpeg`], P2-03.2) and the
//! resampler's numerical implementation ([`resampler_swresample`], P2-06.2) are
//! ported but **feature-gated** (`swscale`/`swresample` — the system
//! libswscale/libswresample/libavutil are not a default dependency of this
//! core crate); the hash goldens vs the C (P2-03.4) and the resampler's
//! 1-LSB comparison carry the FFmpeg-version/CI-alignment decision.
//!
//! The reference sources are the pinned checkout
//! `/home/ripmav/projects/obs-studio/libobs/media-io/` (tag 33.0.1). The
//! `enums_header` integration test cross-checks the enumerator values against
//! those headers; `examples/mediaconv_dump.rs` reproduces the conformance
//! vectors `mediaconv/01-enums-layouts` and `mediaconv/03-fourcc`.

pub mod audio;
pub mod audio_math;
pub mod audio_output;
pub mod clock;
pub mod convert;
pub mod enums;
pub mod fourcc;
pub mod frame;
pub mod graphics_loop;
pub mod hdr;
pub mod matrices;
pub mod resampler;
#[cfg(feature = "swresample")]
pub mod resampler_swresample;
pub mod scaler;
#[cfg(feature = "swscale")]
pub mod scaler_ffmpeg;
pub mod spsc;
pub mod video_output;

/// The shared test-side counting allocator (P2-08 audio + P2-09 video);
/// compiled for the lib-test target only.
#[cfg(test)]
pub(crate) mod test_alloc;
