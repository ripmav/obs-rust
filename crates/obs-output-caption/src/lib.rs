//! `obs-output-caption` — the OBS output layer's closed-caption support:
//! the caption queue, the `obs_output_caption*` entry points and the SEI
//! injection (`add_caption`) of `libobs/obs-output.c`, ported for
//! P2-21.2 (encode path) + P2-21.3 (SEI injection) against a FAKE output —
//! the real output object (`obs-output.c` itself) is P4-23.
//!
//! S-041 §1.2 excludes captions from the spec — this port is written by
//! reading the C (`libobs/obs-output.c`, `libobs/obs-internal.h`,
//! `libobs/obs.h`, `libobs/obs-av1.c`); the C is the truth. Every protocol
//! byte comes from the P2-21.1 libcaption port ([`obs_caption`], D-18):
//! the CEA-708 packer ([`obs_caption::Cea708`]), the SEI builder
//! ([`obs_caption::Sei`]) and the caption frame ([`obs_caption::Frame`]).
//! The AV1 branch's metadata OBU is the P2-20 [`obs_video_bitstream`]
//! `metadata_obu` port (`obs-av1.c`).
//!
//! Modules:
//!
//! - [`track`] — the queue state: `struct obs_source_cea_708`
//!   ([`Cea708Data`]), `struct caption_text` ([`CaptionText`]) and
//!   `struct caption_track_data` ([`CaptionTrackData`] — the CC-packet
//!   deque, the text-node queue and the two gating timestamps).
//! - [`inject`] — `add_caption` (the SEI injection, obs-output.c:1499):
//!   the codec dispatch, the queue drain + CEA-708 pack / text → frame →
//!   SEI build, and the per-codec assembly (the H.264/HEVC SEI NAL append,
//!   the AV1 ITU-T T.35 metadata OBU append).
//! - [`output`] — the fake output ([`CaptionOutput`]): the per-track
//!   caption tracks (the C's `caption_tracks[]` + `caption_mutex`), the
//!   `active` flag and the `obs_output_caption` /
//!   `obs_output_output_caption_text1/2` entry points plus the
//!   `send_interleaved` caption gating block.
//!
//! Conformance (the P2-21.2/.3 done-whens: *CEA-608 bytes equal* +
//! *golden SEI bytes*): the caption conformance area
//! (`test/conformance/{gen/caption_runner.c,scripts/caption/,vectors/
//! caption/}` — scripts `12-inject-avc`, `13-inject-hevc`,
//! `14-inject-text`) generates the expected bytes from the pinned C
//! toolchain driving the real libcaption primitives through the
//! `add_caption` composition transcribed from obs-output.c;
//! `tests/inject_vectors.rs` replays the scripts through this crate's
//! production code byte-for-byte. The codec-assembly goldens (H.264/HEVC
//! SEI packets, the AV1 metadata OBU) are pinned by the crate's unit
//! tests; see `docs/tests/obs-output-caption-*.md`.

pub mod inject;
pub mod output;
pub mod track;

pub use inject::{Codec, VideoPacket, add_caption};
pub use output::CaptionOutput;
pub use track::{CaptionText, CaptionTrackData, Cea708Data};

/// `MAX_OUTPUT_VIDEO_ENCODERS` (`obs-output.h:37`) — the number of video
/// encoder slots an output has; one caption track per slot
/// (`output->caption_tracks[]`).
pub const MAX_OUTPUT_VIDEO_ENCODERS: usize = 10;

/// `CAPTION_LINE_CHARS` (`obs-internal.h:1177`) — the caption line width
/// in characters (the C's comment "split text into 32 character strings";
/// the wrapping itself happens in the caption frame, not here).
pub const CAPTION_LINE_CHARS: usize = 32;

/// `CAPTION_LINE_BYTES` (`obs-internal.h:1178`) — 4 bytes per character
/// (UTF-8); the `caption_text` node buffer holds `CAPTION_LINE_BYTES + 1`
/// bytes (the C's `snprintf` truncation bound — see [`CaptionText`]).
pub const CAPTION_LINE_BYTES: usize = 4 * CAPTION_LINE_CHARS;
