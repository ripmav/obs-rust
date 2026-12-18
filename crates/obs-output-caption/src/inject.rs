//! `add_caption` — the SEI injection of `libobs/obs-output.c:1499`
//! (P2-21.3), ported for the fake output.
//!
//! The C takes the output + an `encoder_packet` and, when the track has
//! queued captions, appends the caption SEI to the packet:
//!
//! - the codec dispatch (`strcmp` against `out->encoder->info.codec`:
//!   `h264` / `av1` / `hevc` — the C gates HEVC on `ENABLE_HEVC`; an
//!   unsupported codec keeps processing "to allow the freeing of caption
//!   data" but injects nothing),
//! - the queue drain: the CEA-608 CC-packet queue is drained ENTIRELY
//!   (filtering: only CC field 1 — "only send cea 608" — the `0x8080`
//!   padding, the zero word and the parity-invalid words are skipped) and
//!   packed into a fresh CEA-708 packet rendered as one
//!   `user_data_registered_itu_t_t35` SEI message; else ONE head text node
//!   goes through `caption_frame_from_text` + `sei_from_caption_frame`,
//! - the per-codec assembly: H.264 appends `00 00 00 01` + the rendered
//!   SEI after the original packet bytes; HEVC appends the 3-byte start
//!   code + the 2-byte NAL unit header with the SEI type (40 — suffix SEI)
//!   swapped in + the SEI payload minus the AVC SEI NAL byte; AV1 appends
//!   the ITU-T T.35 metadata OBU (the `obs-av1.c` `metadata_obu` port)
//!   built from the first SEI message's payload,
//! - the return: whether the injection happened (the codec dispatch).
//!
//! The C's `backup` / `obs_encoder_packet_release` / bmalloc-refcount
//! prefix (`long ref = 1` — the final `out->data` pointer skips it) is
//! memory management around the packet buffer's lifetime: the port owns
//! the buffer ([`VideoPacket::data`]), so the observable result is the
//! same — on success `pkt.data` = the original bytes + the injection and
//! every other field is untouched; on failure the packet is unchanged.
//! The C resolves `output->caption_tracks[out->track_idx]` itself and bails
//! when the slot is uninitialised; the port's caller resolves the track
//! (the `Option` in [`crate::output::CaptionOutput`]) before calling — the
//! same bail, one level up.
//!
//! Conformance: the byte paths are pinned by the caption conformance
//! vectors (`test/conformance/vectors/caption/12-inject-avc.expected`,
//! `13-inject-hevc.expected`, `14-inject-text.expected` — generated from
//! the pinned C toolchain driving the real libcaption primitives through
//! the composition transcribed from this file) and replayed by
//! `tests/inject_vectors.rs`; the codec-assembly goldens (including the
//! AV1 metadata OBU) are pinned by the unit tests below.

use obs_caption::{
    CcType, Cea708, Frame, Sei, SeiMessage, cea708::CEA608_MAX_SIZE, eia608::parity_varify,
    mpeg::sei_type,
};
use obs_video_bitstream::av1::metadata_obu_itu_t35;

use crate::track::CaptionTrackData;

/// The encoder codec the C's `add_caption` dispatches on — the `strcmp`
/// chain against `out->encoder->info.codec` (obs-output.c:1516-1524).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Codec {
    /// `"h264"` — the AVC SEI injection.
    H264,
    /// `"hevc"` — the HEVC SEI injection. The C gates this on
    /// `ENABLE_HEVC`; the port always carries it (the P2-21.3 done-when
    /// requires the HEVC goldens).
    Hevc,
    /// `"av1"` — the ITU-T T.35 metadata OBU injection.
    Av1,
    /// Any other codec string — the captions are drained (freed) but not
    /// injected (the C's "continue processing to allow the freeing of
    /// caption data" path, obs-output.c:1511-1513).
    #[default]
    Other,
}

impl Codec {
    /// The C's `strcmp` chain (obs-output.c:1516-1524) — the check order
    /// is h264, av1, hevc.
    #[must_use]
    pub fn from_encoder_codec(codec: &str) -> Self {
        if codec == "h264" {
            Self::H264
        } else if codec == "av1" {
            Self::Av1
        } else if codec == "hevc" {
            Self::Hevc
        } else {
            Self::Other
        }
    }
}

/// The fake output's stand-in for `struct encoder_packet`
/// (`obs-encoder.h:100`) — the fields the caption surface reads: the
/// codec (the C's `out->encoder->info.codec`), the priority, the track
/// index, the packet bytes (owned — the C's bmalloc-managed `data`/`size`
/// behind the refcount prefix; see the module docs) and the packet timing
/// (the gating's frame timestamp).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VideoPacket {
    /// `out->encoder->info.codec` — dispatches the injection.
    pub codec: Codec,
    /// `priority` — packets with priority `> 1` skip the injection
    /// (obs-output.c:1527-1528).
    pub priority: i32,
    /// `track_idx` — the video track slot (the C indexes
    /// `output->caption_tracks[track_idx]` with it; the caller resolves
    /// the track — see [`add_caption`]).
    pub track_idx: usize,
    /// `data`/`size` — the packet bytes. On a successful injection the C
    /// appends the caption SEI AFTER the original bytes (the TODO at
    /// obs-output.c:1641 — "SEI should come after AUD/SPS/PPS, but before
    /// any VCL" — is the C's known placement quirk; the port matches).
    pub data: Vec<u8>,
    /// `pts` — the presentation timestamp (the gating's frame timestamp:
    /// `(pts * timebase_num) / timebase_den`).
    pub pts: i64,
    /// `timebase_num` — the timebase numerator.
    pub timebase_num: i32,
    /// `timebase_den` — the timebase denominator.
    pub timebase_den: i32,
}

impl VideoPacket {
    /// A packet with the codec + data set and the C's zero-initialised
    /// fields elsewhere (priority 0, track 0, timing 1/1 — a frame
    /// timestamp of 0 for `pts = 0`).
    #[must_use]
    pub fn new(codec: Codec, data: Vec<u8>) -> Self {
        Self {
            codec,
            priority: 0,
            track_idx: 0,
            data,
            pts: 0,
            timebase_num: 1,
            timebase_den: 1,
        }
    }
}

/// The HEVC SEI NAL unit type the C swaps in (obs-output.c:1649 —
/// `const uint8_t suffix_sei_nal_type = 40`).
const SUFFIX_SEI_NAL_TYPE: u8 = 40;

/// The 4-byte Annex-B start code (`nal_start`, obs-output.c:1498).
const NAL_START: [u8; 4] = [0, 0, 0, 1];

/// `add_caption` (obs-output.c:1499) — append the track's queued captions
/// to the packet as a codec-specific SEI/metadata payload. Returns whether
/// the injection happened (the codec dispatch — `avc || hevc || av1`).
///
/// `track` is the track the packet's `track_idx` resolves to (the caller
/// holds the C's `caption_mutex` equivalent — see [`crate::output`]); on
/// success `pkt.data` is replaced by the original bytes + the injection.
///
/// # Panics
///
/// Never on input — the only `expect` is the C's trusted-buffer invariant
/// (`CEA608_MAX_SIZE` bytes bound the maximum 104-byte CEA-708 render).
pub fn add_caption(track: &mut CaptionTrackData, pkt: &mut VideoPacket) -> bool {
    // Instead of exiting early for unsupported codecs, we will continue
    // processing to allow the freeing of caption data even if the captions
    // will not be included in the bitstream due to being unimplemented in
    // the given codec.
    let mut avc = false;
    let mut hevc = false;
    let mut av1 = false;
    match pkt.codec {
        Codec::H264 => avc = true,
        Codec::Av1 => av1 = true,
        Codec::Hevc => hevc = true,
        Codec::Other => {}
    }

    if pkt.priority > 1 {
        return false;
    }

    let mut hevc_nal_header = [0u8; 2];
    if hevc {
        // Skip past the annex-b start code — the 3-byte check comes first
        // (a 4-byte start code's first three bytes are 00 00 00, not
        // 00 00 01).
        let header_index = if pkt.data.starts_with(&NAL_START[1..]) {
            3
        } else if pkt.data.starts_with(&NAL_START) {
            4
        } else {
            // blog(LOG_DEBUG, "Annex-B start code not found. We may not
            // generate a valid HEVC NAL unit header for our caption")
            return false;
        };
        // The C reads out->data[start..start + 2] unconditionally — a
        // packet too short for its start code + NAL header is an
        // out-of-bounds read (UB) there; the port bails like the
        // no-start-code path (safe deviation, documented).
        if pkt.data.len() < header_index + 2 {
            return false;
        }
        // We will use the same 2 byte NAL unit header for the CC SEI, but
        // swap the NAL types out.
        hevc_nal_header[0] = pkt.data[header_index];
        hevc_nal_header[1] = pkt.data[header_index + 1];
    }

    let mut sei = Sei::new(0.0); // sei_init(&sei, 0.0)
    // The C builds out_data = [refcount prefix] + the original packet
    // bytes + the injection; the prefix is skipped by the final out->data
    // pointer (the port owns the buffer — see the module docs), so only
    // the observable bytes carry over.
    let mut out_data = pkt.data.clone();

    if !track.cc_queue.is_empty() {
        let mut cea708 = Cea708::init(0.0); // cea708_init(&cea708, 0) — "set up a new popon frame"
        // The C drains the deque ENTIRELY (while caption_data.size > 0),
        // filtering as it goes — even the skipped packets are consumed
        // (freed).
        while let Some(item) = track.cc_queue.pop_front() {
            if (item[0] & 0x3) != 0 {
                // only send cea 608
                continue;
            }
            let caption_data = u16::from_be_bytes([item[1], item[2]]);
            // padding
            if caption_data == 0x8080 {
                continue;
            }
            if caption_data == 0 {
                continue;
            }
            if !parity_varify(caption_data) {
                continue;
            }
            cea708.add_cc_data(true, CcType::from_bits(item[0] & 0x3), caption_data);
        }
        // The rendered T.35 packet becomes the payload of one
        // user_data_registered_itu_t_t35 SEI message (the C renders into a
        // CEA608_MAX_SIZE message buffer and keeps the rendered size —
        // even when every packet was filtered, the empty packet renders).
        let mut buf = [0u8; CEA608_MAX_SIZE];
        let n = cea708
            .render(&mut buf)
            .expect("CEA608_MAX_SIZE bounds the render (the maximum is 104 bytes)");
        sei.append(SeiMessage::new(
            sei_type::USER_DATA_REGISTERED_ITU_T_T35,
            &buf[..n],
        ));
    } else if let Some(node) = track.text_queue.pop_front() {
        // caption_frame_init(&cf) + caption_frame_from_text(&cf, text) —
        // from_text re-inits the frame (as the C does), and the C frees
        // the head node after building (pop_front above).
        let mut frame = Frame::new();
        frame.from_text(&node.text);
        sei.from_caption_frame(&frame);
    }

    let injected = avc || hevc || av1;
    if injected {
        // In each of these specs there is an identical structure that
        // carries caption information. It is named slightly differently in
        // each one. The metadata_itut_t35 in AV1 or the
        // user_data_registered_itu_t_t35 in HEVC/AVC. We have an AVC SEI
        // wrapped version of that here. We will strip it out and repackage
        // it slightly to fit the different codec carrying mechanisms. A
        // slightly modified SEI for HEVC and a metadata OBU for AV1.
        let mut data: Vec<u8> = Vec::new();
        if avc || hevc {
            // data = bmalloc(sei_render_size(&sei)); size = sei_render(&sei, data);
            data = sei.render();
        }
        if avc {
            // TODO (the C's): SEI should come after AUD/SPS/PPS, but
            // before any VCL.
            out_data.extend_from_slice(&NAL_START);
            out_data.extend_from_slice(&data);
        } else if hevc {
            // Only first NAL (VPS/PPS/SPS) should use the 4 byte start
            // code. SEIs use 3 byte version.
            out_data.extend_from_slice(&NAL_START[1..]);
            // The first bit is always 0, so we just need to save the last
            // bit off the original header and add the SEI NAL type. The
            // HEVC NAL unit header is 2 bytes instead of one, otherwise
            // everything else is the same.
            let first_byte = (SUFFIX_SEI_NAL_TYPE << 1) | (hevc_nal_header[0] & 0x01);
            out_data.push(first_byte);
            out_data.push(hevc_nal_header[1]);
            // The C appends &data[1] with size - 1 (skipping the AVC SEI
            // NAL byte, 6); size == 0 would underflow in C (unreachable:
            // both queue paths always carry a message) — the port appends
            // the safe slice.
            if data.len() > 1 {
                out_data.extend_from_slice(&data[1..]);
            }
        } else if av1 {
            // extract_buffer_from_sei: the first (and only) SEI message's
            // payload — "we should only need to get one payload, because
            // the SEI that was generated should only have one message". An
            // empty SEI passes NULL/0 to metadata_obu in the C (an
            // empty-payload OBU); the port passes the empty slice (the
            // same bytes).
            let payload: &[u8] = sei.messages.first().map_or(&[], |m| &m.data);
            let obu = metadata_obu_itu_t35(payload);
            out_data.extend_from_slice(&obu);
        }
        // C: obs_encoder_packet_release(out); *out = backup;
        // out->data = out_data.array + sizeof(ref); out->size =
        // out_data.num - sizeof(ref) — the refcount prefix is skipped;
        // the port replaces the owned buffer (the same observable bytes).
        pkt.data = out_data;
    }
    // sei_free(&sei) — dropped by Rust.
    injected
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::track::CaptionTrackData;

    /// The H.264 golden packet bytes — the C-generated conformance vector
    /// `test/conformance/vectors/caption/12-inject-avc.expected` (the
    /// baseline case: the vector-11 control-word set; the rendered message
    /// matches 11-encode's `c7add` render).
    fn avc_golden_baseline() -> Vec<u8> {
        hex(b"65b8049a00000001060417b50031474139340344fffc9420fc942ffc94aefc942cff80")
    }
    /// The filter case (8 packets → 2 packed).
    fn avc_golden_filter() -> Vec<u8> {
        hex(b"65b8049a00000001060411b50031474139340342fffc9420fc942fff80")
    }
    /// The all-filtered case (the empty T.35 packet still renders).
    fn avc_golden_all_filtered() -> Vec<u8> {
        hex(b"65b8049a0000000106040bb50031474139340340ffff80")
    }
    /// The empty-original-packet case.
    fn avc_golden_empty_orig() -> Vec<u8> {
        hex(b"0000000106040eb50031474139340341fffc9420ff80")
    }

    /// The HEVC golden packet bytes — vector `13-inject-hevc.expected`.
    fn hevc_golden_4byte() -> Vec<u8> {
        hex(b"000000012601002000000150010417b50031474139340344fffc9420fc942ffc94aefc942cff80")
    }
    fn hevc_golden_3byte() -> Vec<u8> {
        hex(b"0000012601002000000150010411b50031474139340342fffc9420fc942fff80")
    }
    /// The low-bit header case (the C keeps the original's last bit).
    fn hevc_golden_lowbit() -> Vec<u8> {
        hex(b"000000012701000000015101040eb50031474139340341fffc9420ff80")
    }

    /// The text-path golden packet bytes — vector `14-inject-text.expected`
    /// ("Hello").
    fn txt_golden_hello() -> Vec<u8> {
        hex(b"65b8049a00000001060423b50031474139340348fffc94aefc9420fc9140fcc8e5fcececfcef80fc942ffc942fff80")
    }

    fn hex(b: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(b.len() / 2);
        let mut i = 0;
        while i < b.len() {
            let hi = char::from(b[i]).to_digit(16).expect("hex") as u8;
            let lo = char::from(b[i + 1]).to_digit(16).expect("hex") as u8;
            out.push(hi * 16 + lo);
            i += 2;
        }
        out
    }

    /// A track with the given 3-byte CC packets queued (the
    /// `obs_output_caption` push).
    fn track_with_cc(packets: &[[u8; 3]]) -> CaptionTrackData {
        let mut t = CaptionTrackData::new();
        for p in packets {
            t.cc_queue.push_back(*p);
        }
        t
    }

    fn pkt(codec: Codec, data: &[u8]) -> VideoPacket {
        VideoPacket::new(codec, data.to_vec())
    }

    #[test]
    fn codec_dispatch_matches_the_strcmp_chain() {
        assert_eq!(Codec::from_encoder_codec("h264"), Codec::H264);
        assert_eq!(Codec::from_encoder_codec("av1"), Codec::Av1);
        assert_eq!(Codec::from_encoder_codec("hevc"), Codec::Hevc);
        // The check order is h264, av1, hevc; anything else is "Other".
        assert_eq!(Codec::from_encoder_codec("H264"), Codec::Other);
        assert_eq!(Codec::from_encoder_codec(""), Codec::Other);
        assert_eq!(Codec::from_encoder_codec("vp9"), Codec::Other);
    }

    #[test]
    fn avc_injection_golden() {
        // The baseline: the four control words (the vector-11 set) — the
        // packet = orig + 00 00 00 01 + the rendered SEI.
        let mut t = track_with_cc(&[
            [0x00, 0x94, 0x20],
            [0x00, 0x94, 0x2f],
            [0x00, 0x94, 0xae],
            [0x00, 0x94, 0x2c],
        ]);
        let mut p = pkt(Codec::H264, &hex(b"65b8049a"));
        assert!(add_caption(&mut t, &mut p));
        assert_eq!(p.data, avc_golden_baseline());
        // The queue is drained ENTIRELY (the C's while loop).
        assert!(t.cc_queue.is_empty());
        // Every other field is untouched (the C's *out = backup).
        assert_eq!(p.codec, Codec::H264);
        assert_eq!(p.priority, 0);
    }

    #[test]
    fn avc_filter_golden() {
        // Field-2/type-2/type-3 packets, the 0x8080 padding, the zero word
        // and the parity-invalid word are skipped; only the two valid
        // field-1 words are packed.
        let mut t = track_with_cc(&[
            [0x01, 0x94, 0x20],
            [0x02, 0x94, 0x20],
            [0x03, 0x94, 0x20],
            [0x00, 0x80, 0x80],
            [0x00, 0x00, 0x00],
            [0x00, 0x94, 0x21],
            [0x00, 0x94, 0x20],
            [0x00, 0x94, 0x2f],
        ]);
        let mut p = pkt(Codec::H264, &hex(b"65b8049a"));
        assert!(add_caption(&mut t, &mut p));
        assert_eq!(p.data, avc_golden_filter());
        assert!(t.cc_queue.is_empty());
    }

    #[test]
    fn avc_all_filtered_renders_the_empty_packet() {
        // Every packet filtered: the cea708 still renders (the empty T.35
        // packet — b50031474139340340ffff) into the SEI message.
        let mut t = track_with_cc(&[
            [0x01, 0x94, 0x20],
            [0x00, 0x80, 0x80],
            [0x00, 0x00, 0x00],
            [0x00, 0x94, 0x21],
        ]);
        let mut p = pkt(Codec::H264, &hex(b"65b8049a"));
        assert!(add_caption(&mut t, &mut p));
        assert_eq!(p.data, avc_golden_all_filtered());
    }

    #[test]
    fn avc_empty_original_packet() {
        // An empty out->data: the injection still appends.
        let mut t = track_with_cc(&[[0x00, 0x94, 0x20]]);
        let mut p = pkt(Codec::H264, &[]);
        assert!(add_caption(&mut t, &mut p));
        assert_eq!(p.data, avc_golden_empty_orig());
    }

    #[test]
    fn avc_cap_31_entries() {
        // The 31-entry cap end to end: 33 valid words — the last two are
        // dropped by add_cc_data (the render carries 31 entries; the
        // packet-level cap is pinned by 11-encode's cea708_cap).
        let words: Vec<[u8; 3]> = (0..33u16)
            .map(|i| {
                let w = obs_caption::eia608::parity_word(0x4100 + i);
                [0x00, (w >> 8) as u8, w as u8]
            })
            .collect();
        let mut t = track_with_cc(&words);
        let mut p = pkt(Codec::H264, &hex(b"65b8049a"));
        assert!(add_caption(&mut t, &mut p));
        // 31 entries: the message is 3 + 4 + 1 + 2 + 31*3 + 1 = 104 bytes
        // (0x68 — the vector's sei size byte); the packet = orig(4) +
        // start(4) + sei(2 + 1 + 1 + 104 + 1 = 108) = 116 (the vector's
        // `avc pkt n=116`).
        assert_eq!(p.data.len(), 116);
        assert_eq!(&p.data[8..10], &[0x06, 0x04]); // the SEI NAL + T.35 type
        assert_eq!(p.data[10], 104); // the payload size (0x68)
        assert_eq!(*p.data.last().unwrap(), 0x80); // the stop bit
        // The first CC entry is c180 (parity_word(0x4100)): the payload
        // layout is country(1) provider(2) ident(4) type(1) flags(1) em(1)
        // then the entries — the first entry at payload[10..13] =
        // sei[13..16] = pkt[21..24].
        assert_eq!(&p.data[21..24], &[0xfc, 0xc1, 0x80]);
    }

    #[test]
    fn hevc_injection_goldens() {
        // 4-byte start code: the header is read at offset 4; the swapped
        // SEI header is 50 01 (type 40, the original's last bit kept).
        let mut t = track_with_cc(&[
            [0x00, 0x94, 0x20],
            [0x00, 0x94, 0x2f],
            [0x00, 0x94, 0xae],
            [0x00, 0x94, 0x2c],
        ]);
        let mut p = pkt(Codec::Hevc, &hex(b"0000000126010020"));
        assert!(add_caption(&mut t, &mut p));
        assert_eq!(p.data, hevc_golden_4byte());

        // 3-byte start code: the header is read at offset 3.
        let mut t = track_with_cc(&[[0x00, 0x94, 0x20], [0x00, 0x94, 0x2f]]);
        let mut p = pkt(Codec::Hevc, &hex(b"00000126010020"));
        assert!(add_caption(&mut t, &mut p));
        assert_eq!(p.data, hevc_golden_3byte());

        // The low bit of the original header's first byte is kept:
        // first_byte = (40 << 1) | (0x27 & 1) = 0x51.
        let mut t = track_with_cc(&[[0x00, 0x94, 0x20]]);
        let mut p = pkt(Codec::Hevc, &hex(b"00000001270100"));
        assert!(add_caption(&mut t, &mut p));
        assert_eq!(p.data, hevc_golden_lowbit());
        // orig(7) + start(3) + the swapped header at [10..12].
        assert_eq!(&p.data[10..12], &[0x51, 0x01]);
    }

    #[test]
    fn hevc_no_start_code_bails_without_draining() {
        // The C's early return (obs-output.c:1550-1556): no injection, the
        // queue untouched, the packet unchanged.
        let mut t = track_with_cc(&[[0x00, 0x94, 0x20]]);
        let original = hex(b"26010020"); // no annex-b start code
        let mut p = pkt(Codec::Hevc, &original);
        assert!(!add_caption(&mut t, &mut p));
        assert_eq!(p.data, original);
        assert_eq!(t.cc_queue.len(), 1); // NOT drained
    }

    #[test]
    fn hevc_short_packet_bails() {
        // The C would read the NAL header out of bounds (UB); the port
        // bails like the no-start-code path.
        let mut t = track_with_cc(&[[0x00, 0x94, 0x20]]);
        let mut p = pkt(Codec::Hevc, &hex(b"0000000126")); // start code + 1 byte
        assert!(!add_caption(&mut t, &mut p));
        assert_eq!(p.data, hex(b"0000000126"));
        assert_eq!(t.cc_queue.len(), 1);
        // The 3-byte form too.
        let mut p = pkt(Codec::Hevc, &hex(b"00000126"));
        assert!(!add_caption(&mut t, &mut p));
    }

    #[test]
    fn av1_injection_golden() {
        // The AV1 branch: extract_buffer_from_sei (the first message's
        // payload) + metadata_obu_itu_t35 (the obs-av1.c port — the OBU
        // wrapper format is pinned by the nal conformance vector
        // 15-av1-metadata: `2a <leb128(len+2)> 04 <payload> 80`). The
        // payload here is the baseline render's message — the same bytes
        // as 12-inject-avc's `avc msg` line (the C oracle).
        let payload = hex(b"b50031474139340344fffc9420fc942ffc94aefc942cff");
        let mut t = track_with_cc(&[
            [0x00, 0x94, 0x20],
            [0x00, 0x94, 0x2f],
            [0x00, 0x94, 0xae],
            [0x00, 0x94, 0x2c],
        ]);
        let mut p = pkt(Codec::Av1, &hex(b"65b8049a"));
        assert!(add_caption(&mut t, &mut p));
        // The golden: orig + the metadata OBU — header 2a (METADATA type,
        // has-size), leb128(23 + 2) = 0x19, type 04 (ITU-T T35), the
        // payload, the 0x80 trailing bits (the nal/15 vector format).
        let expected_obu = hex(b"2a1904b50031474139340344fffc9420fc942ffc94aefc942cff80");
        assert_eq!(p.data, [hex(b"65b8049a"), expected_obu].concat());
        // Cross-check the OBU structure against the nal/15 vector format.
        assert_eq!(p.data[4], 0x2a);
        assert_eq!(p.data[5], 0x19); // leb128(25) — one byte (< 128)
        assert_eq!(p.data[6], 0x04);
        assert_eq!(&p.data[7..7 + payload.len()], &payload[..]);
        assert_eq!(p.data.len(), 4 + 1 + 1 + 1 + payload.len() + 1);
        assert_eq!(*p.data.last().unwrap(), 0x80);
        // The payload matches the C-vector message (12-inject-avc's
        // `avc msg` line — 23 bytes) — the derivation chain is documented
        // in docs/tests/obs-output-caption-inject_vectors.md.
        assert_eq!(payload.len(), 23);
    }

    #[test]
    fn av1_empty_sei_obeys_the_c_null_path() {
        // Both queues empty is unreachable from `send_interleaved` (each
        // queue branch always builds ≥1 message). If it ever occurred, C
        // would NULL-deref in `extract_buffer_from_sei`
        // (`sei_message_size(NULL)`), not pass NULL/0 to `metadata_obu`;
        // the port instead passes the empty slice — a sound deviation
        // producing the empty-payload OBU (`2a020480`, nal/15).
        let mut t = CaptionTrackData::new();
        let mut p = pkt(Codec::Av1, &hex(b"65b8049a"));
        assert!(add_caption(&mut t, &mut p));
        assert_eq!(p.data, [hex(b"65b8049a"), hex(b"2a020480")].concat());
    }

    #[test]
    fn text_path_golden() {
        // "Hello" — the vector-14 baseline (the truncation + wrap + flush
        // sentinel all inside the C-generated message).
        let mut t = CaptionTrackData::new();
        t.push_text("Hello", 2.0);
        let mut p = pkt(Codec::H264, &hex(b"65b8049a"));
        assert!(add_caption(&mut t, &mut p));
        assert_eq!(p.data, txt_golden_hello());
        // ONE head node per call (the C pops the head; the rest queue up).
        assert!(t.text_queue.is_empty());
    }

    #[test]
    fn text_path_pops_one_node_per_call() {
        let mut t = CaptionTrackData::new();
        t.push_text("first", 2.0);
        t.push_text("second", 2.0);
        let mut p1 = pkt(Codec::H264, &[]);
        let mut p2 = pkt(Codec::H264, &[]);
        assert!(add_caption(&mut t, &mut p1));
        assert!(add_caption(&mut t, &mut p2));
        // The two packets carry different SEIs (different texts).
        assert_ne!(p1.data, p2.data);
        assert!(t.text_queue.is_empty());
        // A third call: the queue is empty — the SEI renders empty (the
        // C: sei_render returns 0; the packet gets the bare start code).
        let mut p3 = pkt(Codec::H264, &[]);
        assert!(add_caption(&mut t, &mut p3));
        assert_eq!(p3.data, hex(b"00000001"));
    }

    #[test]
    fn cc_queue_takes_precedence_over_text() {
        // The C's if/else: the cc-data queue wins when both are pending
        // (obs-output.c:1565/1604).
        let mut t = CaptionTrackData::new();
        t.push_text("Hello", 2.0);
        t.cc_queue.push_back([0x00, 0x94, 0x20]);
        let mut p = pkt(Codec::H264, &[]);
        assert!(add_caption(&mut t, &mut p));
        // The cc path ran (the text node is still queued).
        assert_eq!(t.text_queue.len(), 1);
        assert!(t.cc_queue.is_empty());
        assert_eq!(
            p.data,
            [
                hex(b"00000001"),
                hex(b"06040eb50031474139340341fffc9420ff80")
            ]
            .concat()
        );
    }

    #[test]
    fn priority_above_one_skips_without_draining() {
        // obs-output.c:1527-1528 — before the track lookup AND the drain.
        let mut t = track_with_cc(&[[0x00, 0x94, 0x20]]);
        let mut p = pkt(Codec::H264, &hex(b"65b8049a"));
        p.priority = 2;
        assert!(!add_caption(&mut t, &mut p));
        assert_eq!(t.cc_queue.len(), 1); // NOT drained
        // Priority 1 still injects (the C's `> 1`).
        p.priority = 1;
        assert!(add_caption(&mut t, &mut p));
        assert!(t.cc_queue.is_empty());
    }

    #[test]
    fn unsupported_codec_drains_but_does_not_inject() {
        // The C's "continue processing to allow the freeing of caption
        // data" path (obs-output.c:1511-1513, 1676): the queues are
        // drained, the SEI built and freed, the packet UNCHANGED, false
        // returned.
        let mut t = track_with_cc(&[[0x00, 0x94, 0x20]]);
        let mut p = pkt(Codec::Other, &hex(b"65b8049a"));
        assert!(!add_caption(&mut t, &mut p));
        assert_eq!(p.data, hex(b"65b8049a")); // unchanged
        assert!(t.cc_queue.is_empty()); // drained (freed)
        // The text path too.
        let mut t = CaptionTrackData::new();
        t.push_text("Hello", 2.0);
        let mut p = pkt(Codec::Other, &hex(b"65b8049a"));
        assert!(!add_caption(&mut t, &mut p));
        assert_eq!(p.data, hex(b"65b8049a"));
        assert!(t.text_queue.is_empty()); // drained (freed)
    }
}
