//! obs-media-io: the pure parts of `libobs/media-io` (OBS 33.0.1).
//!
//! Ported piece by piece in Phase 2 (spec
//! `docs/rust-rewrite/specs/S-013-media-conversion.md`). Landed so far:
//!
//! - [`enums`]: the format enums, the header constants and the `#[repr(C)]`
//!   struct mirrors plugins build against (P2-01.1, S-013 R01).
//! - [`audio`]: the `audio-io.h` static-inline audio helpers (P2-01.2,
//!   S-013 R07–R09).
//! - [`fourcc`]: `video_format_from_fourcc` from `video-fourcc.c`
//!   (P2-01.3, S-013 R06).
//! - [`matrices`]: the 54 YUV→RGB conversion tables and the
//!   `video_format_get_parameters` / `_for_format` API from
//!   `video-matrices.c` (P2-02.1/.2, S-013 R50–R55; D-4: the reference's
//!   unsynchronised lazy tables become a `OnceLock`).
//!
//! Not ported yet (later Phase-2 subtasks): format conversion, the video
//! frame API, the name functions (`format_is_yuv`, `get_video_format_name`,
//! `resolve_video_range`, …), scaler and resampler.
//!
//! The reference sources are the pinned checkout
//! `/home/ripmav/projects/obs-studio/libobs/media-io/` (tag 33.0.1). The
//! `enums_header` integration test cross-checks the enumerator values against
//! those headers; `examples/mediaconv_dump.rs` reproduces the conformance
//! vectors `mediaconv/01-enums-layouts` and `mediaconv/03-fourcc`.

pub mod audio;
pub mod enums;
pub mod fourcc;
pub mod matrices;
