//! `obs-video-bitstream` — the pure parts of the OBS video bitstream
//! helpers (OBS 33.0.1, spec
//! `docs/rust-rewrite/specs/S-012-nal-avc-hevc-av1.md`).
//!
//! Ported piece by piece in Phase 2. Landed so far:
//!
//! - [`nal`]: `obs-nal.c/.h` — the Annex-B start-code search
//!   (`obs_nal_find_startcode`, S-012 R01–R05) and the `OBS_NAL_PRIORITY`
//!   constants (P2-17.1/.2). The AVC/HEVC/AV1 layers (`obs-avc.c`,
//!   `obs-hevc.c`, `obs-av1.c`) land with P2-18…P2-20.

pub mod nal;

pub use nal::*;
