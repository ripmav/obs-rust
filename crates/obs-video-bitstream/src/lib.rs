//! `obs-video-bitstream` — the pure parts of the OBS video bitstream
//! helpers (OBS 33.0.1, spec
//! `docs/rust-rewrite/specs/S-012-nal-avc-hevc-av1.md`).
//!
//! Ported piece by piece in Phase 2. Landed so far:
//!
//! - [`nal`]: `obs-nal.c/.h` — the Annex-B start-code search
//!   (`obs_nal_find_startcode`, S-012 R01–R05) and the `OBS_NAL_PRIORITY`
//!   constants (P2-17.1/.2).
//! - [`avc`]: `obs-avc.c/.h` — the AVC (H.264) helpers (P2-18): the NAL
//!   iteration (S-012 §5.2), `obs_avc_keyframe` (R10), the SPS/PPS record
//!   `obs_parse_avc_header` (R30–R35), the access-unit splitter
//!   `obs_extract_avc_headers` (R40) and the Annex-B → AVCC conversion
//!   `obs_parse_avc_packet[_priority]` (R20–R24). The `avc_find` name of
//!   S-012 R04 aliases [`nal::find_startcode`].
//!
//! The HEVC/AV1 layers (`obs-hevc.c`, `obs-av1.c`) land with P2-19…P2-20.

pub mod avc;
pub mod nal;

pub use nal::*;
