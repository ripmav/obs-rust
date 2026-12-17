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
//! - [`hevc`]: `obs-hevc.c/.h` — the HEVC (H.265) helpers (P2-19):
//!   `obs_hevc_keyframe` (R50), the per-NAL priority (R51),
//!   `obs_parse_hevc_packet_priority` (R52), the Annex-B → length-
//!   prefixed conversion `obs_parse_hevc_packet` (R53) and the
//!   access-unit splitter `obs_extract_hevc_headers` (R54). The NAL
//!   iteration is the shared §5.2 one ([`avc::nal_scan`]).
//! - [`av1`]: `obs-av1.c/.h` — the AV1 helpers (P2-20): the OBU header
//!   parse `parse_obu_header` + the LEB128 size (R70), `obs_av1_keyframe`
//!   (R71), the access-unit splitter `obs_extract_av1_headers` (R72) and
//!   the metadata OBU builders `metadata_obu`/`metadata_obu_itu_t35`
//!   (R73). AV1 OBU framing is its own walk (no start codes — the §5.2
//!   NAL iteration does not apply).

pub mod av1;
pub mod avc;
pub mod hevc;
pub mod nal;

pub use nal::*;
