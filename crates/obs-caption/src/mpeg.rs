//! The SEI layer — `mpeg.c/.h` (P2-21.1).
//!
//! Ported faithfully: the [`Sei`] message list (`sei_t` — the C's linked
//! list of `sei_message_t`, each a type + a size + trailing payload bytes),
//! the SEI NAL-payload parser [`sei_parse`] (multi-payload, the 255-byte
//! accumulation for type/size, RBSP emulation-prevention stripping), the
//! SEI builder [`Sei::render`] + [`Sei::render_size`] (the NAL header `0x06`,
//! the per-message type/size bytes, the RBSP re-escaping with emulation-
//! prevention insertion, the `0x80` stop bit), the frame → SEI encoders
//! [`Sei::from_caption_frame`] / [`Sei::from_caption_clear`] (the
//! `obs-output.c` caption-injection path — P2-21.2/.3 feed these) and
//! [`Sei::to_caption_frame`] (the decode path — the CEA-708 ITU-T T.35
//! messages feed the frame, GA94-gated inside
//! [`crate::cea708::Cea708::to_caption_frame`]).
//!
//! Faithful quirks pinned by the vectors:
//!
//! - `sei_to_caption_frame` initializes the [`crate::cea708::Cea708`] ONCE
//!   before the message loop (not per message) and IGNORES the
//!   `parse_h264` error status — a truncated T.35 message decodes whatever
//!   was parsed (and a non-type-3 message leaves the PREVIOUS message's
//!   user data in place).
//! - `sei_parse` leaves the messages accumulated so far in the `Sei` when
//!   it returns an error (the C appends as it goes).
//! - The rendered message includes the trailing `0xFF` "marker" byte that
//!   [`crate::cea708::Cea708::render`] writes past the last CC entry.
//! - `sei_encode_eia608` with `cc_data == 0` is the flush sentinel: two
//!   end-of-caption words + the packet append (0x0000 is never a real CEA-608
//!   word — it fails parity).
//! - The C's `sei_render` writes into a caller buffer sized by
//!   `sei_render_size`; the port returns an owned `Vec<u8>` with exactly
//!   those bytes (the C's returned size == the Vec length; the C's two
//!   return-0 failures — an empty message list and a zero-size message
//!   payload — both yield the empty Vec).
//!
//! Not ported: `sei_from_scc` (needs the unported `scc_t`), `mpeg_bitstream_*`
//! (the raw-elementary-stream wrapper — not part of the `caption_*`/`sei_*`
//! surface and unused by OBS; the `sei_parse` it wraps is ported and
//! conformance-vectorised), `sei_dump`/`sei_dump_messages` (pointer-bearing
//! debug printers), `sei_message_free`/`sei_free` (Rust ownership; the
//! message-list lifecycle is `Vec`-managed — [`Sei::free`] is kept for the
//! explicit-clear parity).

use crate::{
    SCREEN_COLS, SCREEN_ROWS,
    cea708::{CEA608_MAX_SIZE, CcType, Cea708},
    charmap,
    eia608::{self, Control},
    frame::{Frame, Status},
};

/// The SEI message types (`mpeg.h: sei_msgtype_t`). The C casts arbitrary
/// accumulated payload-type values to the enum; the port keeps the parsed
/// type as a `u64` (the C's `size_t` accumulation) with these constants for
/// the named types — values ≥ 2^31 are UB in the C's `int` enum and cannot
/// occur for real streams (documented deviation: the port is total).
pub mod sei_type {
    /// `sei_type_buffering_period` — 0.
    pub const BUFFERING_PERIOD: u64 = 0;
    /// `sei_type_pic_timing` — 1.
    pub const PIC_TIMING: u64 = 1;
    /// `sei_type_pan_scan_rect` — 2.
    pub const PAN_SCAN_RECT: u64 = 2;
    /// `sei_type_filler_payload` — 3.
    pub const FILLER_PAYLOAD: u64 = 3;
    /// `sei_type_user_data_registered_itu_t_t35` — 4 (the caption type).
    pub const USER_DATA_REGISTERED_ITU_T_T35: u64 = 4;
    /// `sei_type_user_data_unregistered` — 5.
    pub const USER_DATA_UNREGISTERED: u64 = 5;
    /// `sei_type_recovery_point` — 6.
    pub const RECOVERY_POINT: u64 = 6;
    /// `sei_type_dec_ref_pic_marking_repetition` — 7.
    pub const DEC_REF_PIC_MARKING_REPETITION: u64 = 7;
    /// `sei_type_spare_pic` — 8.
    pub const SPARE_PIC: u64 = 8;
    /// `sei_type_scene_info` — 9.
    pub const SCENE_INFO: u64 = 9;
    /// `sei_type_sub_seq_info` — 10.
    pub const SUB_SEQ_INFO: u64 = 10;
    /// `sei_type_sub_seq_layer_characteristics` — 11.
    pub const SUB_SEQ_LAYER_CHARACTERISTICS: u64 = 11;
    /// `sei_type_sub_seq_characteristics` — 12.
    pub const SUB_SEQ_CHARACTERISTICS: u64 = 12;
    /// `sei_type_full_frame_freeze` — 13.
    pub const FULL_FRAME_FREEZE: u64 = 13;
    /// `sei_type_full_frame_freeze_release` — 14.
    pub const FULL_FRAME_FREEZE_RELEASE: u64 = 14;
    /// `sei_type_full_frame_snapshot` — 15.
    pub const FULL_FRAME_SNAPSHOT: u64 = 15;
    /// `sei_type_progressive_refinement_segment_start` — 16.
    pub const PROGRESSIVE_REFINEMENT_SEGMENT_START: u64 = 16;
    /// `sei_type_progressive_refinement_segment_end` — 17.
    pub const PROGRESSIVE_REFINEMENT_SEGMENT_END: u64 = 17;
    /// `sei_type_motion_constrained_slice_group_set` — 18.
    pub const MOTION_CONSTRAINED_SLICE_GROUP_SET: u64 = 18;
    /// `sei_type_film_grain_characteristics` — 19.
    pub const FILM_GRAIN_CHARACTERISTICS: u64 = 19;
    /// `sei_type_deblocking_filter_display_preference` — 20.
    pub const DEBLOCKING_FILTER_DISPLAY_PREFERENCE: u64 = 20;
    /// `sei_type_stereo_video_info` — 21.
    pub const STEREO_VIDEO_INFO: u64 = 21;
}

/// `sei_message_t` — one SEI payload: the type + the payload bytes (the C's
/// flexible-array data after the struct; `size` == `data.len()`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SeiMessage {
    /// The payload type (the C's `sei_msgtype_t` enum cast from the
    /// accumulated `size_t` — see the [`sei_type`] module docs).
    pub msg_type: u64,
    /// The payload bytes (emulation-prevention bytes stripped at parse).
    pub data: Vec<u8>,
}

impl SeiMessage {
    /// `sei_message_new` — a message carrying a copy of `data` (the C's
    /// `data == NULL` path zero-fills an explicit size; the port's builders
    /// construct the payload `Vec` directly, so the copy form is all that
    /// is needed).
    #[must_use]
    pub fn new(msg_type: u64, data: &[u8]) -> Self {
        Self {
            msg_type,
            data: data.to_vec(),
        }
    }

    /// `sei_message_type`.
    #[must_use]
    pub fn msg_type(&self) -> u64 {
        self.msg_type
    }

    /// `sei_message_size`.
    #[must_use]
    pub fn size(&self) -> usize {
        self.data.len()
    }

    /// `sei_message_data`.
    #[must_use]
    pub fn data(&self) -> &[u8] {
        &self.data
    }

    /// `sei_message_copy`.
    #[must_use]
    pub fn copy(&self) -> Self {
        self.clone()
    }
}

/// `sei_t` — the SEI message list + the timestamp.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Sei {
    /// The frame timestamp in seconds.
    pub timestamp: f64,
    /// The messages in append order (the C's linked list).
    pub messages: Vec<SeiMessage>,
}

impl Sei {
    /// `sei_init`.
    #[must_use]
    pub fn new(timestamp: f64) -> Self {
        Self {
            timestamp,
            messages: Vec::new(),
        }
    }

    /// `sei_message_head` / `sei_message_tail` — the first / last message.
    #[must_use]
    pub fn head(&self) -> Option<&SeiMessage> {
        self.messages.first()
    }

    #[must_use]
    pub fn tail(&self) -> Option<&SeiMessage> {
        self.messages.last()
    }

    /// `sei_message_append`.
    pub fn append(&mut self, msg: SeiMessage) {
        self.messages.push(msg);
    }

    /// `sei_cat` — append copies of `from`'s messages: all of them when
    /// `itu_t_t35`, else every non-T.35 message. (The C's NULL guards are
    /// Rust's borrow checker's job.)
    pub fn cat(&mut self, from: &Sei, itu_t_t35: bool) {
        for msg in &from.messages {
            if itu_t_t35 || msg.msg_type != sei_type::USER_DATA_REGISTERED_ITU_T_T35 {
                self.messages.push(msg.copy());
            }
        }
    }

    /// `sei_free` — free all messages and re-init with timestamp 0 (the C's
    /// `sei_init(sei, 0)` tail). Rust ownership makes the frees implicit.
    pub fn free(&mut self) {
        self.messages.clear();
        self.timestamp = 0.0;
    }

    /// `sei_render_size` — the buffer size `sei_render` needs (2 + per
    /// message: type bytes + size bytes + `1 + size * 4 / 3` escaped payload
    /// bytes). 0 for an empty list.
    // The `as usize` casts are no-ops on 64-bit targets and narrow on 32-bit
    // ones — matching the C's size_t arithmetic per platform (clippy's
    // unnecessary_cast is platform-dependent; the cast is the C's semantics).
    #[allow(clippy::unnecessary_cast)]
    #[must_use]
    pub fn render_size(&self) -> usize {
        if self.messages.is_empty() {
            return 0;
        }
        let mut size = 2; // nalu_type + stop bit
        for msg in &self.messages {
            size += 1 + (msg.msg_type / 255) as usize;
            size += 1 + (msg.size() / 255) as usize;
            size += 1 + (msg.size() * 4 / 3);
        }
        size
    }

    /// `sei_render` — render the SEI NAL payload: the `0x06` NAL header
    /// byte, then per message the type/size bytes (255-accumulated) and the
    /// RBSP-escaped payload (emulation-prevention `03` inserted after `00
    /// 00 0X`), then the `0x80` stop bit. Returns the bytes (the C's
    /// returned size == the Vec length); empty for an empty list (the C
    /// returns 0 and writes nothing) or when a message has a zero-size
    /// payload (the C's `_copy_from_rbsp` returns 0 there and `sei_render`
    /// fails with 0 — the Vec analogue is the empty Vec).
    #[must_use]
    pub fn render(&self) -> Vec<u8> {
        if self.messages.is_empty() {
            return Vec::new();
        }
        let mut out: Vec<u8> = Vec::with_capacity(self.render_size());
        out.push(6); // nalu_type + stop bit (the C's leading byte)
        for msg in &self.messages {
            // The C's `_copy_from_rbsp(data, payloadData, 0)` returns 0 (its
            // `while (payloadSize)` loop never runs) and `sei_render` then
            // fails with 0 (`if (0 >= escaped_size) return 0;`) — the Vec
            // analogue is the empty Vec. Unreachable from the port's builders
            // (`sei_parse` skips zero-size payloads, `append_708` messages
            // carry the T.35 header); only a hand-built `Sei` reaches it.
            if msg.data.is_empty() {
                return Vec::new();
            }
            let mut payload_type = msg.msg_type;
            let mut payload_size = msg.size() as u64;
            while 255 <= payload_type {
                out.push(255);
                payload_type -= 255;
            }
            out.push(payload_type as u8);
            while 255 <= payload_size {
                out.push(255);
                payload_size -= 255;
            }
            out.push(payload_size as u8);
            // _copy_from_rbsp — total for the non-empty payload that
            // remains here (the C's `bytes > payloadSize` early return
            // cannot trigger; its other return-0 path — the zero-size
            // payload — is handled above).
            escape_rbsp(&mut out, &msg.data);
        }
        out.push(0x80); // stop bit
        out
    }

    /// `sei_to_caption_frame` — decode the T.35 messages into the frame.
    /// The CEA-708 packet is initialized ONCE before the loop (the C's
    /// structure — state carries across messages) and the `parse_h264`
    /// status is IGNORED (a truncated message decodes whatever was parsed).
    /// On READY the frame timestamp takes the SEI timestamp.
    pub fn to_caption_frame(&self, frame: &mut Frame) -> Status {
        let mut cea708 = Cea708::init(frame.timestamp);
        let mut status = Status::Ok;
        for msg in &self.messages {
            if msg.msg_type == sei_type::USER_DATA_REGISTERED_ITU_T_T35 {
                // The C ignores the parse_h264 return value.
                cea708.parse_h264(&msg.data);
                status = crate::frame::status_update(status, cea708.to_caption_frame(frame));
            }
        }
        if status == Status::Ready {
            frame.timestamp = self.timestamp;
        }
        status
    }

    /// `sei_append_708` (file-local in the C) — render the packet into a
    /// T.35 message, append it, re-init the packet (HLS-compatible
    /// defaults) with this SEI's timestamp.
    fn append_708(&mut self, cea708: &mut Cea708) {
        let mut buf = vec![0u8; CEA608_MAX_SIZE];
        let n = cea708
            .render(&mut buf)
            .expect("CEA608_MAX_SIZE bounds the maximum render (104)");
        buf.truncate(n);
        self.messages.push(SeiMessage {
            msg_type: sei_type::USER_DATA_REGISTERED_ITU_T_T35,
            data: buf,
        });
        *cea708 = Cea708::init(self.timestamp);
    }

    /// `sei_encode_eia608` (file-local in the C) — add one CEA-608 word to
    /// the packet: flush a full packet (31 entries) first; a fresh packet
    /// gets the doubled POP-ON pair ("a new 708 header, but a continuation
    /// of a 608 stream"); `cc_data == 0` is the flush sentinel (two
    /// end-of-caption words + the append).
    fn sei_encode_eia608(&mut self, cea708: &mut Cea708, cc_data: u16) {
        // This one is full, flush and init a new one
        if cea708.user_data.cc_count == 31 {
            self.append_708(cea708);
        }
        if cea708.user_data.cc_count == 0 {
            // This is a new 708 header, but a continuation of a 608 stream
            let pop = eia608::control_command(Control::ResumeCaptionLoading, 0);
            cea708.add_cc_data(true, CcType::Field1, pop);
            cea708.add_cc_data(true, CcType::Field1, pop);
        }
        if cc_data == 0 {
            // Finished
            let eoc = eia608::control_command(Control::EndOfCaption, 0);
            self.sei_encode_eia608(cea708, eoc);
            self.sei_encode_eia608(cea708, eoc);
            self.append_708(cea708);
            return;
        }
        cea708.add_cc_data(true, CcType::Field1, cc_data);
    }

    /// `sei_from_caption_frame` — encode a caption frame into SEI messages
    /// (the `obs-output.c` `add_caption` path, P2-21.2/.3): per non-blank
    /// row, a row/column preamble (+ tab padding to the first character, or
    /// a row/style preamble when the row starts with a non-white/
    /// underlined character at column 0), then the row's characters packed
    /// into basicna pairs / westeu replace-previous words / specialna
    /// (followed by a no-op resume to break the duplicate-control skip),
    /// with midrow changes on style/underline transitions; a pending basicna
    /// first-half flushes at the row end; the whole thing ends with the
    /// flush sentinel. Returns [`Status::Ok`] (the C's only return).
    pub fn from_caption_frame(&mut self, frame: &Frame) -> Status {
        self.timestamp = frame.timestamp; // sei_init(sei, frame->timestamp)
        self.messages.clear();
        let mut cea708 = Cea708::init(frame.timestamp);
        let clear = eia608::control_command(Control::EraseNonDisplayedMemory, 0);
        let pop = eia608::control_command(Control::ResumeCaptionLoading, 0);
        cea708.add_cc_data(true, CcType::Field1, clear);
        cea708.add_cc_data(true, CcType::Field1, pop);

        for r in 0..SCREEN_ROWS {
            let mut prev_unl = false;
            let mut prev_styl = eia608::Style::White;
            // Calculate preamble: the first non-empty cell of the row
            let mut c = 0;
            let mut styl = eia608::Style::White;
            let mut unl = false;
            while c < SCREEN_COLS {
                // read_char is always Some for in-range (r, c) — the C's
                // out-of-range read returns "" + white/0; unwrap_or matches.
                let (s, u, ch) = frame.read_char(r as i32, c as i32).unwrap_or((
                    eia608::Style::White,
                    false,
                    b"",
                ));
                styl = s;
                unl = u;
                if !ch.is_empty() {
                    break;
                }
                c += 1;
            }
            // This row is blank
            if c == SCREEN_COLS {
                continue;
            }
            // Write preamble
            if c > 0 || (!unl && styl == eia608::Style::White) {
                let tab = c % 4;
                self.sei_encode_eia608(
                    &mut cea708,
                    eia608::row_column_preamble(r as i32, c as i32, false, false),
                );
                if tab != 0 {
                    self.sei_encode_eia608(&mut cea708, eia608::tab(tab as i32, 0));
                }
            } else {
                self.sei_encode_eia608(
                    &mut cea708,
                    eia608::row_style_preamble(r as i32, false, styl, unl),
                );
                prev_unl = unl;
                prev_styl = styl;
            }

            // Write the row. The C reads the cell once per iteration (the
            // loop init with NULL attrs, the update with &styl/&unl); the
            // attrs always end up being the CURRENT cell's, so one read per
            // iteration is equivalent. Out-of-range reads as the C's
            // out-of-range read_char: "" + white/0 → the loop ends.
            let mut prev_cc_data = 0u16;
            loop {
                let (s, u, ch) = frame.read_char(r as i32, c as i32).unwrap_or((
                    eia608::Style::White,
                    false,
                    b"",
                ));
                if ch.is_empty() || c >= SCREEN_COLS {
                    break;
                }
                styl = s;
                unl = u;
                let cc_data = eia608::from_utf8_1(ch, false);
                if unl != prev_unl || styl != prev_styl {
                    self.sei_encode_eia608(&mut cea708, eia608::midrow_change(false, styl, unl));
                    prev_unl = unl;
                    prev_styl = styl;
                }
                if cc_data == 0 {
                    // We don't want to write bad data, so just ignore it.
                } else if eia608::is_basicna(prev_cc_data) {
                    if eia608::is_basicna(cc_data) {
                        // previous and current chars are both basicna,
                        // combine them into current
                        self.sei_encode_eia608(
                            &mut cea708,
                            eia608::from_basicna(prev_cc_data, cc_data),
                        );
                    } else if eia608::is_westeu(cc_data) {
                        // extended characters overwrite the previous
                        // character, so insert a dummy char then write the
                        // extended char
                        self.sei_encode_eia608(
                            &mut cea708,
                            eia608::from_basicna(
                                prev_cc_data,
                                eia608::from_utf8_1(charmap::CHAR_SPACE, false),
                            ),
                        );
                        self.sei_encode_eia608(&mut cea708, cc_data);
                    } else {
                        // previous was basic na, but current isn't; write
                        // previous and current
                        self.sei_encode_eia608(&mut cea708, prev_cc_data);
                        self.sei_encode_eia608(&mut cea708, cc_data);
                    }
                    prev_cc_data = 0; // previous is handled, we can forget it now
                } else if eia608::is_westeu(cc_data) {
                    // extended chars overwrite the previous chars, so insert
                    // a dummy char
                    self.sei_encode_eia608(
                        &mut cea708,
                        eia608::from_utf8_1(charmap::CHAR_SPACE, false),
                    );
                    self.sei_encode_eia608(&mut cea708, cc_data);
                } else if eia608::is_basicna(cc_data) {
                    prev_cc_data = cc_data;
                } else {
                    self.sei_encode_eia608(&mut cea708, cc_data);
                }
                if eia608::is_specialna(cc_data) {
                    // specialna are treated as control characters. Duplicated
                    // control characters are discarded, so write a resume
                    // after a specialna as a noop to break repetition
                    // detection
                    self.sei_encode_eia608(&mut cea708, pop);
                }
                c += 1;
            }
            if prev_cc_data != 0 {
                self.sei_encode_eia608(&mut cea708, prev_cc_data);
            }
        }

        self.sei_encode_eia608(&mut cea708, 0); // flush
        self.timestamp = frame.timestamp; // assumes in order frames
        Status::Ok
    }

    /// `sei_from_caption_clear` — append the caption-clear SEI (two
    /// end-of-caption + two erase-non-displayed + two erase-display words
    /// in one packet). The C does NOT re-init the SEI (messages
    /// accumulate); the port matches.
    pub fn from_caption_clear(&mut self) -> Status {
        let mut cea708 = Cea708::init(self.timestamp);
        let eoc = eia608::control_command(Control::EndOfCaption, 0);
        let endm = eia608::control_command(Control::EraseNonDisplayedMemory, 0);
        let edm = eia608::control_command(Control::EraseDisplayMemory, 0);
        cea708.add_cc_data(true, CcType::Field1, eoc);
        cea708.add_cc_data(true, CcType::Field1, eoc);
        cea708.add_cc_data(true, CcType::Field1, endm);
        cea708.add_cc_data(true, CcType::Field1, endm);
        cea708.add_cc_data(true, CcType::Field1, edm);
        cea708.add_cc_data(true, CcType::Field1, edm);
        self.append_708(&mut cea708);
        Status::Ok
    }
}

/// `_find_emulation_prevention_byte` (`mpeg.c`, file-local) — the offset of
/// the `03` in a `00 00 03` sequence within `data` (scanning from offset 2
/// — the C's assumption that the first two bytes are the run-in zeros), or
/// `data.len()` when there is none.
fn find_epb(data: &[u8]) -> usize {
    let mut offset = 2;
    while offset < data.len() {
        if data[offset] == 0 {
            // 0 0 X 3 — we know X is zero
            offset += 1;
        } else if data[offset] != 3 {
            // 0 0 X 0 0 3 — we know X is not 0 and not 3
            offset += 3;
        } else if data[offset - 1] != 0 {
            // 0 X 0 0 3
            offset += 2;
        } else if data[offset - 2] != 0 {
            // X 0 0 3
            offset += 1;
        } else {
            // 0 0 3
            return offset;
        }
    }
    data.len()
}

/// `_copy_to_rbsp` (`mpeg.c`, file-local) — copy `dest.len()` bytes of RBSP
/// from `sorc`, stripping the emulation-prevention bytes; returns the number
/// of SOURCE bytes consumed (payload + skipped EPBs), or 0 when the source
/// does not have more than `dest.len()` bytes (the C's first check — the
/// caller treats that as a parse error for a full payload).
fn copy_to_rbsp(dest: &mut [u8], sorc: &[u8]) -> usize {
    let mut dest_size = dest.len();
    let mut dest_off = 0;
    let mut sorc_off = 0;
    let mut sorc_size = sorc.len();
    let mut totl = 0;
    loop {
        // The following line IS correct (the C's comment!): we look in
        // sorc up to dest_size bytes; dest_size < sorc_size is guaranteed.
        if dest_size >= sorc_size {
            return 0;
        }
        let to_copy = find_epb(&sorc[sorc_off..sorc_off + dest_size]);
        dest[dest_off..dest_off + to_copy].copy_from_slice(&sorc[sorc_off..sorc_off + to_copy]);
        totl += to_copy;
        dest_off += to_copy;
        dest_size -= to_copy;
        if dest_size == 0 {
            return totl;
        }
        // skip the emulation prevention byte
        totl += 1;
        sorc_off += to_copy + 1;
        sorc_size -= to_copy + 1;
    }
}

/// `_find_emulated` (`mpeg.c`, file-local) — the offset of the third byte of
/// a `00 00 0X` (X ≤ 3) sequence within `data` (from offset 2), or
/// `data.len()` when there is none.
fn find_emulated(data: &[u8]) -> usize {
    let mut offset = 2;
    while offset < data.len() {
        if data[offset] > 3 {
            // 0 0 X — we know X is not 0, 1, 2 or 3
            offset += 3;
        } else if data[offset - 1] != 0 {
            // 0 X 0 0 1
            offset += 2;
        } else if data[offset - 2] != 0 {
            // X 0 0 1
            offset += 1;
        } else {
            // 0 0 0, 0 0 1
            return offset;
        }
    }
    data.len()
}

/// `_copy_from_rbsp` (`mpeg.c`) — copy `payload` into `out` (appending),
/// inserting an emulation-prevention `03` after each `00 00 0X`; returns the
/// number of bytes appended. The C's early `return 0` (`bytes >
/// payloadSize`) cannot trigger — `find_emulated` is bounded by the payload
/// length. An empty payload appends nothing and returns 0 (the C's
/// `while (payloadSize)` loop never runs) — [`Sei::render`] mirrors the C's
/// render failure for that case before calling this.
fn escape_rbsp(out: &mut Vec<u8>, payload: &[u8]) -> usize {
    let mut payload_data = payload;
    let mut total = 0;
    while !payload_data.is_empty() {
        let bytes = find_emulated(payload_data);
        out.extend_from_slice(&payload_data[..bytes]);
        total += bytes;
        if bytes == payload_data.len() {
            return total;
        }
        out.push(3); // insert emulation prevention byte
        total += 1;
        payload_data = &payload_data[bytes..];
    }
    total
}

/// [`sei_parse`] — parse an SEI NAL payload (the bytes after the NAL header
/// byte) into `sei` (re-initialized with `timestamp` first). Multi-payload:
/// the 255-accumulated type/size bytes, the RBSP-stripped payload appended
/// as a message. Returns [`Status::Error`] on a truncated type/size or a
/// payload that does not fit the remaining bytes — the messages accumulated
/// so far stay in `sei` (the C's structure).
pub fn sei_parse(sei: &mut Sei, data: &[u8], timestamp: f64) -> Status {
    sei.timestamp = timestamp;
    sei.messages.clear();
    let mut i = 0;
    let mut size = data.len();
    // SEI may contain more than one payload
    while 1 < size {
        let mut payload_type: u64 = 0;
        let mut payload_size: u64 = 0;
        while 0 < size && data[i] == 255 {
            payload_type += 255;
            i += 1;
            size -= 1;
        }
        if size == 0 {
            return Status::Error;
        }
        payload_type += u64::from(data[i]);
        i += 1;
        size -= 1;
        while 0 < size && data[i] == 255 {
            payload_size += 255;
            i += 1;
            size -= 1;
        }
        if size == 0 {
            return Status::Error;
        }
        payload_size += u64::from(data[i]);
        i += 1;
        size -= 1;
        if payload_size != 0 {
            let mut msg = SeiMessage {
                msg_type: payload_type,
                data: vec![0; payload_size as usize],
            };
            let bytes = copy_to_rbsp(&mut msg.data, &data[i..]);
            sei.messages.push(msg);
            if (bytes as u64) < payload_size {
                return Status::Error;
            }
            i += bytes;
            size -= bytes;
        }
    }
    // There should be one trailing byte, 0x80. But really, we can just
    // ignore that fact.
    Status::Ok
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::eia608;

    #[test]
    fn sei_parse_single_payload() {
        // type 4 (T.35), size 3, payload "abc", stop bit
        let data = [0x04, 0x03, b'a', b'b', b'c', 0x80];
        let mut sei = Sei::new(1.0);
        assert_eq!(sei_parse(&mut sei, &data, 1.0), Status::Ok);
        assert_eq!(sei.messages.len(), 1);
        assert_eq!(
            sei.messages[0].msg_type,
            sei_type::USER_DATA_REGISTERED_ITU_T_T35
        );
        assert_eq!(sei.messages[0].data(), b"abc");
        assert_eq!(sei.timestamp, 1.0);
    }

    #[test]
    fn sei_parse_epb_stripping() {
        // payload with an emulation-prevention byte: 00 00 03 00 11 →
        // 00 00 00 11. The C's copy_to_rbsp requires the source to have
        // MORE than destSize bytes at every step (destSize >= sorcSize →
        // error), so the EPB payload needs a byte after the stripped EPB
        // beyond the stop bit.
        let data = [0x05, 0x04, 0x00, 0x00, 0x03, 0x00, 0x11, 0x80];
        let mut sei = Sei::new(0.0);
        assert_eq!(sei_parse(&mut sei, &data, 0.0), Status::Ok);
        assert_eq!(sei.messages[0].data(), &[0x00, 0x00, 0x00, 0x11]);
        // the same payload with only the stop bit after the EPB → ERROR (the
        // C's check — pinned)
        let data = [0x05, 0x04, 0x00, 0x00, 0x03, 0x00, 0x80];
        let mut sei = Sei::new(0.0);
        assert_eq!(sei_parse(&mut sei, &data, 0.0), Status::Error);
    }

    #[test]
    fn sei_parse_multi_payload() {
        // two payloads: type 3 size 1 "x", type 5 size 2 "yz", stop bit
        let data = [0x03, 0x01, b'x', 0x05, 0x02, b'y', b'z', 0x80];
        let mut sei = Sei::new(0.0);
        assert_eq!(sei_parse(&mut sei, &data, 0.0), Status::Ok);
        assert_eq!(sei.messages.len(), 2);
        assert_eq!(sei.messages[0].msg_type, 3);
        assert_eq!(sei.messages[0].data(), b"x");
        assert_eq!(sei.messages[1].msg_type, 5);
        assert_eq!(sei.messages[1].data(), b"yz");
    }

    #[test]
    fn sei_parse_255_accumulation() {
        // type 255+4 = 259, size 255+1 = 256 — the accumulation path
        let mut data = vec![0xFF, 0x04];
        data.push(0xFF);
        data.push(0x01);
        data.extend(std::iter::repeat_n(b'q', 256));
        data.push(0x80);
        let mut sei = Sei::new(0.0);
        assert_eq!(sei_parse(&mut sei, &data, 0.0), Status::Ok);
        assert_eq!(sei.messages[0].msg_type, 259);
        assert_eq!(sei.messages[0].size(), 256);
    }

    #[test]
    fn sei_parse_truncated() {
        // a single byte never enters the payload loop (1 < 1 is false) → Ok
        // with no messages (the C's `while (1 < size)`)
        let mut sei = Sei::new(0.0);
        assert_eq!(sei_parse(&mut sei, &[0x04], 0.0), Status::Ok);
        assert!(sei.messages.is_empty());
        // type + size, no payload bytes → error (size 3 but 0 remaining)
        let mut sei = Sei::new(0.0);
        assert_eq!(sei_parse(&mut sei, &[0x04, 0x03], 0.0), Status::Error);
        // payload claims 3 bytes, only 2 remain (no room for the stop bit
        // margin the C requires: destSize >= sorcSize → 0 → error)
        let mut sei = Sei::new(0.0);
        assert_eq!(
            sei_parse(&mut sei, &[0x04, 0x03, b'a', b'b'], 0.0),
            Status::Error
        );
        // ...and the message accumulated before the error stays (the C's
        // append-before-check)
        assert_eq!(sei.messages.len(), 1);
    }

    #[test]
    fn sei_render_roundtrip() {
        // build → render → parse → same messages
        let mut sei = Sei::new(1.0);
        sei.append(SeiMessage {
            msg_type: 4,
            data: vec![0xB5, 0x00, 0x31, 0x47, 0x41, 0x39, 0x34, 0x03],
        });
        sei.append(SeiMessage {
            msg_type: 5,
            data: vec![0x00, 0x00, 0x00, 0x01], // needs EPB escaping
        });
        let rendered = sei.render();
        assert_eq!(rendered[0], 6); // NAL header
        assert_eq!(*rendered.last().unwrap(), 0x80); // stop bit
        assert!(rendered.len() <= sei.render_size());
        // sei_parse takes the payload AFTER the NAL header byte (the C's
        // mpeg_bitstream_parse passes &data[header_size])
        let mut parsed = Sei::new(0.0);
        assert_eq!(sei_parse(&mut parsed, &rendered[1..], 1.0), Status::Ok);
        assert_eq!(parsed.messages, sei.messages);
    }

    #[test]
    fn sei_render_empty() {
        let sei = Sei::new(0.0);
        assert!(sei.render().is_empty());
        assert_eq!(sei.render_size(), 0);
    }

    #[test]
    fn sei_render_zero_size_message_fails() {
        // The C's `_copy_from_rbsp(data, payload, 0)` returns 0 and
        // `sei_render` fails with 0 (`if (0 >= escaped_size) return 0;`) —
        // the Vec analogue is the empty Vec. No vector covers this (the C
        // runner has no sei_render command); only a hand-built Sei reaches
        // it (sei_parse skips zero-size payloads, append_708 messages carry
        // the T.35 header).
        let mut sei = Sei::new(1.0);
        sei.append(SeiMessage {
            msg_type: 4,
            data: vec![0xB5],
        });
        sei.append(SeiMessage {
            msg_type: 4,
            data: vec![],
        });
        assert!(sei.render().is_empty());
        // Zero-size FIRST fails too (the C fails at the first zero-size
        // message it reaches).
        let mut sei2 = Sei::new(1.0);
        sei2.append(SeiMessage {
            msg_type: 4,
            data: vec![],
        });
        sei2.append(SeiMessage {
            msg_type: 4,
            data: vec![0xB5],
        });
        assert!(sei2.render().is_empty());
    }

    #[test]
    fn sei_cat_filters_t35() {
        let mut a = Sei::new(0.0);
        a.append(SeiMessage {
            msg_type: 4,
            data: vec![1],
        });
        a.append(SeiMessage {
            msg_type: 5,
            data: vec![2],
        });
        let mut b = Sei::new(0.0);
        b.cat(&a, false); // skip T.35
        assert_eq!(b.messages.len(), 1);
        assert_eq!(b.messages[0].msg_type, 5);
        let mut c = Sei::new(0.0);
        c.cat(&a, true); // keep everything
        assert_eq!(c.messages.len(), 2);
    }

    #[test]
    fn from_caption_frame_end_to_end() {
        // The OBS path: frame from text → SEI → parse back → decode → text.
        let mut frame = Frame::new();
        frame.from_text("HI");
        // the SEI timestamp follows the frame's (the C's
        // sei_init(sei, frame->timestamp)); from_text leaves it at -1
        frame.timestamp = 1.0;
        let mut sei = Sei::new(0.0);
        assert_eq!(sei.from_caption_frame(&frame), Status::Ok);
        assert_eq!(sei.timestamp, 1.0);
        assert!(!sei.messages.is_empty());
        // every message is a T.35 registered user data message
        assert!(
            sei.messages
                .iter()
                .all(|m| m.msg_type == sei_type::USER_DATA_REGISTERED_ITU_T_T35)
        );
        // decode it back
        let mut out = Frame::new();
        let status = sei.to_caption_frame(&mut out);
        assert_eq!(status, Status::Ready);
        assert_eq!(out.to_text(), b"HI");
        assert_eq!(out.timestamp, 1.0); // READY → the SEI timestamp
    }

    #[test]
    fn from_caption_clear() {
        let mut sei = Sei::new(2.0);
        assert_eq!(sei.from_caption_clear(), Status::Ok);
        assert_eq!(sei.messages.len(), 1);
        // the rendered packet carries the six control words
        let mut cea = Cea708::init(0.0);
        assert_eq!(cea.parse_h264(sei.messages[0].data()), Status::Ok);
        assert_eq!(cea.cc_count(), 6);
        // decode into a frame: the EOC words pop the (empty) staging buffer
        // → READY (sticky through the duplicate-skipped repeats and the
        // erase words); the front stays empty.
        let mut f = Frame::new();
        assert_eq!(sei.to_caption_frame(&mut f), Status::Ready);
        assert_eq!(f.to_text(), b"");
    }

    #[test]
    fn from_caption_frame_styled_rows() {
        // A styled row: the row/style preamble word carries the style bits
        // AFTER the parity (the preamble-parity quirk), so a parity-checking
        // decoder REJECTS it — the cursor stays at the initial row (14) and
        // the text lands there. The text still round trips. (The C's
        // behavior — pinned; the conformance vectors pin the exact SEI
        // bytes.)
        let mut frame = Frame::new();
        frame.from_text("AB");
        // paint a green character at row 0 col 0 via direct cell write
        frame.write = crate::WriteTarget::Front;
        frame.write_char(0, 0, eia608::Style::Green, false, b"G");
        let mut sei = Sei::new(1.0);
        sei.from_caption_frame(&frame);
        let mut out = Frame::new();
        sei.to_caption_frame(&mut out);
        assert_eq!(out.to_text(), b"GB");
        // the preamble was rejected → the text is on the initial row 14,
        // not row 0
        assert!(out.read_char(0, 0).unwrap().2.is_empty());
        assert_eq!(out.read_char(14, 0).unwrap().2, b"G");
        assert_eq!(out.read_char(14, 1).unwrap().2, b"B");
    }

    #[test]
    fn to_caption_frame_ignores_parse_errors() {
        // a truncated T.35 message: parse_h264 errors, the C ignores it and
        // decodes whatever was parsed (nothing here) — status stays OK
        let mut sei = Sei::new(1.0);
        sei.append(SeiMessage {
            msg_type: 4,
            data: vec![0xB5], // < 3 bytes → parse error
        });
        let mut f = Frame::new();
        assert_eq!(sei.to_caption_frame(&mut f), Status::Ok);
        assert_eq!(f.write, crate::WriteTarget::None);
    }

    #[test]
    fn rbsp_helpers() {
        // find_epb: the 00 00 03 offset
        assert_eq!(find_epb(&[0xAA, 0xBB, 0x00, 0x00, 0x03]), 4);
        assert_eq!(find_epb(&[0xAA, 0xBB, 0x00, 0x00, 0x04]), 5);
        // find_emulated: the 00 00 0X offset
        assert_eq!(find_emulated(&[0xAA, 0xBB, 0x00, 0x00, 0x01]), 4);
        assert_eq!(find_emulated(&[0xAA, 0xBB, 0x00, 0x00, 0x05]), 5);
        // escape_rbsp inserts after 00 00 0X
        let mut out = Vec::new();
        escape_rbsp(&mut out, &[0x00, 0x00, 0x01, 0x02]);
        assert_eq!(out, &[0x00, 0x00, 0x03, 0x01, 0x02]);
        // copy_to_rbsp strips — the window is dest_size bytes (the C's
        // comment): the EPB at source offset 2 is skipped, then the 1-byte
        // window [01] fills the dest → 4 source bytes consumed.
        let mut dest = [0u8; 3];
        let n = copy_to_rbsp(&mut dest, &[0x00, 0x00, 0x03, 0x01, 0x02, 0x03]);
        assert_eq!(n, 4);
        assert_eq!(dest, [0x00, 0x00, 0x01]);
    }

    #[test]
    fn free_resets() {
        let mut sei = Sei::new(5.0);
        sei.append(SeiMessage {
            msg_type: 1,
            data: vec![],
        });
        sei.free();
        assert!(sei.messages.is_empty());
        assert_eq!(sei.timestamp, 0.0);
    }

    #[test]
    fn preamble_words_are_not_parity_valid_for_nonzero_col() {
        // The C's row_pramble applies the parity to the BASE word only —
        // the x bits (col/4 or the style) and the underline bit are OR-ed
        // in AFTER the parity, so a preamble with col/4 != 0 (or a
        // non-zero style / underline) is parity-INVALID and a
        // parity-checking decoder (including libcaption's own) rejects it.
        // Verified against the compiled C; pinned, not fixed.
        let w = eia608::row_column_preamble(0, 4, false, false);
        assert_eq!(w, 0x9142);
        assert!(!eia608::parity_varify(w));
        // col 0: x = 0x10, whose only bit (0x20 after the shift) is masked
        // off by & 0x001E → no extra bits → parity-valid
        let w0 = eia608::row_column_preamble(0, 0, false, false);
        assert_eq!(w0, 0x9140);
        assert!(eia608::parity_varify(w0));
        // a style preamble with a non-white style is likewise invalid
        let ws = eia608::row_style_preamble(0, false, eia608::Style::Red, false);
        assert!(!eia608::parity_varify(ws));
    }

    #[test]
    fn text_words_from_the_encoder_are_parity_valid() {
        // the TEXT/control words the encoder emits ARE parity-valid (the
        // preamble quirk aside) — a multi-row frame's round trip decodes
        // cleanly
        let mut frame = Frame::new();
        frame.from_text("The quick brown fox");
        let mut sei = Sei::new(3.0);
        sei.from_caption_frame(&frame);
        let mut out = Frame::new();
        assert_eq!(sei.to_caption_frame(&mut out), Status::Ready);
        assert_eq!(out.to_text(), b"The quick brown fox");
    }
}
