//! `obs-caption` — the CEA-608/708 closed-caption library, ported from the
//! vendored `deps/libcaption` (OBS 33.0.1, Twitch libcaption) per D-18
//! (confirmed 2026-11-06: port to Rust; `deps/libcaption` dies in P7-04).
//!
//! The C library is self-contained stateful protocol logic (~4,700 lines
//! across `caption/` + `src/`); this crate ports the `caption_*`/`sei_*`
//! surface plus everything it needs to work:
//!
//! - [`eia608`] — `eia608.c/.h`: the CEA-608 word layer — odd parity
//!   (`eia608_parity*`), the word classification predicates
//!   (`eia608_is_*`), preamble / midrow-change / control-command parsing and
//!   construction, and the word ↔ UTF-8 character conversion
//!   (`eia608_to_utf8` / [`from_utf8`] / `eia608_from_basicna`).
//! - [`from_utf8`] — `eia608_from_utf8.c` (re2c-generated in C): the
//!   UTF-8 → CEA-608 word matcher for a single character.
//! - [`charmap`] — `eia608_charmap.c/.h`: the 176-entry CEA-608 character
//!   table (generated from the pinned C headers — see the module).
//! - [`utf8`] — `utf8.c/.h`: the libcaption UTF-8 helpers the caption-frame
//!   text paths use (character length/whitespace/copy, line and wrap
//!   lengths). Not the libobs `util/utf8.c` family.
//! - [`xds`] — `xds.c/.h`: the CEA-608 XDS (data services) state machine,
//!   reached from [`frame::Frame::decode`] while an XDS packet is in
//!   progress.
//! - [`frame`] — `caption.c/.h`: `caption_frame_t` — the 15×32 pop-on /
//!   paint-on / roll-up caption screen and its CEA-608 decode state machine
//!   (`caption_frame_decode` and friends), plus the text paths
//!   (`caption_frame_from_text` / `caption_frame_to_text`).
//! - [`cea708`] — `cea708.c/.h`: the CEA-708 / ITU-T T.35 user-data layer —
//!   the `cea708_t` packet, the H.264/H.262 user-data parsers
//!   (`cea708_parse_h264/h262`), the CEA-608-in-708 packer
//!   (`cea708_add_cc_data` / `cea708_render`) and the packet → frame bridge
//!   (`cea708_to_caption_frame`, GA94-gated).
//! - [`mpeg`] — `mpeg.c/.h`: the SEI layer — the `sei_t` message list, the
//!   SEI NAL-payload parser `sei_parse` (with RBSP emulation-prevention
//!   stripping), the SEI builder `sei_render` (+ `sei_render_size`), the
//!   frame → SEI encoders `sei_from_caption_frame` / `sei_from_caption_clear`
//!   (the `obs-output.c` caption-injection path, P2-21.2/.3) and
//!   `sei_to_caption_frame` (the decode path).
//!
//! Not ported (documented deviations, see `docs/tests/obs-caption-*.md`):
//! the `scc_*` / `srt_*` / `vtt_*` subtitle-file converters and `dvtcc_*`
//! (dead code — `srt.c` references `vtt.c`, which the C build does not even
//! compile, and `dvtcc.c` does not compile at all; no OBS code references
//! any of them), `sei_from_scc` (needs the unported `scc_t`),
//! `mpeg_bitstream_*` (the raw-elementary-stream wrapper — not part of the
//! `caption_*`/`sei_*` surface and unused by OBS; the `sei_parse` it wraps
//! is ported and conformance-vectorised), and the `*_dump` debug printers
//! (pointer-bearing `fprintf(stderr, ...)` traces, not observable through
//! the public API).
//!
//! Conformance (P2-21.1 done-when: *Rust decode equals C on the vector
//! set*): the C build is the oracle. `test/conformance/gen/caption_runner.c`
//! drives the pinned C sources through the scripts in
//! `test/conformance/scripts/caption/`; the generated vectors
//! (`test/conformance/vectors/caption/*.expected`) are replayed by
//! `tests/caption_vectors.rs` against this crate.

pub mod cea708;
pub mod charmap;
pub mod eia608;
pub mod frame;
pub mod from_utf8;
pub mod mpeg;
pub mod utf8;
pub mod xds;

pub use cea708::{CcData, CcType, Cea708, UserData};
pub use charmap::{CHAR_COUNT, CHAR_MAP, CHAR_NULL, CHAR_SPACE};
pub use eia608::{Control, Style};
pub use frame::{Cell, Frame, FrameBuffer, Status, WriteTarget, status_update};
pub use mpeg::{Sei, SeiMessage};
pub use xds::Xds;

/// The screen geometry (`caption.h`: `SCREEN_ROWS`/`SCREEN_COLS`).
pub const SCREEN_ROWS: usize = 15;
/// The screen geometry (`caption.h`).
pub const SCREEN_COLS: usize = 32;
