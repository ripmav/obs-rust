//! S-012 §5.5 — AV1 (OBU) helpers, ported from
//! `libobs/obs-av1.c` (208 lines) + `libobs/obs-av1.h` (47 lines).
//!
//! Landed in P2-20: the OBU header parse [`parse_obu_header`] + the
//! LEB128 size [`leb128`] (P2-20.1, R70), the keyframe probe
//! [`keyframe`] (P2-20.1, R71), the access-unit splitter
//! [`extract_headers`] (P2-20.2, R72) and the metadata OBU builders
//! [`metadata_obu`] / [`metadata_obu_itu_t35`] (P2-20.2, R73).
//!
//! AV1 framing is **not** Annex-B NAL: an OBU is a 1-byte header
//! (forbidden bit / type(4) / extension flag / has-size flag / reserved),
//! an optional extension byte, then a LEB128 payload size (or — without
//! the has-size flag — "the rest of the data"), then the payload. There
//! are no start codes, so the §5.2 NAL iteration ([`crate::avc::nal_scan`])
//! does not apply — the OBU walk is its own loop (R70–R72).
//!
//! Reference defects and quirks this port handles (S-012 §8, vectors
//! `17-defects-av1`):
//!
//! - **Q-7** — an OBU with the extension flag but *no* size field:
//!   `size = avail - 1` (the extension byte is also counted in the
//!   header; R70).
//! - **D-1** — an OBU extent (`start + size`) past the end of the data is
//!   **clamped** to the data present by the callers ([`keyframe`] stops,
//!   [`extract_headers`] copies what is there); the C reads out of bounds
//!   (`parse_obu_header` with the unsigned `size - start` underflow even
//!   reads the whole address space when the extension byte is missing).
//!   [`parse_obu_header`] itself *reports* the unclamped extent (R70) —
//!   the LEB128 read window is clamped so this port never reads past the
//!   buffer.
//! - **D-2** — FRAME/FRAME_HEADER with non-zero size but no payload byte
//!   present: [`keyframe`] returns `false` (the C reads 1 byte past the
//!   end; R71).
//! - **D-3** — LEB128 groups 5..=8: [`leb128`] produces the exact 64-bit
//!   value with `u64` arithmetic (the C shifts an `int` and overflows;
//!   R70).
//!
//! Allocation divergence (S-012 §3.2/R35, spec §9): the C hands its
//! results back as `bmalloc` blocks (`bzalloc` for [`metadata_obu`],
//! `DARRAY`s for [`extract_headers`] — empty outputs left NULL with size
//! 0). The pure-Rust API hands back owned [`Vec<u8>`] instead; an FFI
//! layer reproducing the C contract lives outside this crate (S-001
//! `bmalloc` surface).
//!
//! Conformance: the C-generated vectors `test/conformance/vectors/nal/`
//! `12-av1-leb128-obu-header`, `13-av1-keyframe`, `14-av1-extract`,
//! `15-av1-metadata`, `17-defects-av1` (+ the libaom stream script
//! `22-av1-libaom`) are replayed byte-for-byte by `tests/av1_vectors.rs`;
//! the differential fuzz target `fuzz/fuzz_targets/av1.rs` (P2-20.3)
//! keeps the port honest against the pinned C beyond the vectors.

/// The `OBS_OBU_*` OBU type constants (`libobs/obs-av1.h`).
///
/// The C enum's values are compared against the 4-bit `obu_type` field
/// (bits 6..3 of the header byte) everywhere (R71/R72) — types 0 and
/// 9..=14 are not named in the C header (the comparisons simply fall
/// through to "not this type"); [`ObuType::from_u8`] reports them as
/// `None`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(u8)]
pub enum ObuType {
    /// `OBS_OBU_SEQUENCE_HEADER` — 1 (R72 `header`).
    SequenceHeader = 1,
    /// `OBS_OBU_TEMPORAL_DELIMITER` — 2 (Q-3: stays in `new`).
    TemporalDelimiter = 2,
    /// `OBS_OBU_FRAME_HEADER` — 3 (R71 frame-type read).
    FrameHeader = 3,
    /// `OBS_OBU_TILE_GROUP` — 4.
    TileGroup = 4,
    /// `OBS_OBU_METADATA` — 5 (R72 `header`; R73 builds these).
    Metadata = 5,
    /// `OBS_OBU_FRAME` — 6 (R71 frame-type read).
    Frame = 6,
    /// `OBS_OBU_REDUNDANT_FRAME_HEADER` — 7.
    RedundantFrameHeader = 7,
    /// `OBS_OBU_TILE_LIST` — 8.
    TileList = 8,
    /// `OBS_OBU_PADDING` — 15.
    Padding = 15,
}

impl ObuType {
    /// The named type for a raw 4-bit `obu_type` value, or `None` for
    /// the unnamed 0 and 9..=14.
    #[must_use]
    pub const fn from_u8(t: u8) -> Option<Self> {
        match t {
            1 => Some(Self::SequenceHeader),
            2 => Some(Self::TemporalDelimiter),
            3 => Some(Self::FrameHeader),
            4 => Some(Self::TileGroup),
            5 => Some(Self::Metadata),
            6 => Some(Self::Frame),
            7 => Some(Self::RedundantFrameHeader),
            8 => Some(Self::TileList),
            15 => Some(Self::Padding),
            _ => None,
        }
    }
}

/// The `av1_obu_metadata_type` constants (`libobs/obs-av1.h`) — the
/// payload selector of the metadata OBU R73 builds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(u8)]
pub enum MetadataType {
    /// `METADATA_TYPE_HDR_CLL` — 1 (maxCLL).
    HdrCll = 1,
    /// `METADATA_TYPE_HDR_MDCV` — 2 (mastering display colour volume).
    HdrMdcv = 2,
    /// `METADATA_TYPE_SCALABILITY` — 3.
    Scalability = 3,
    /// `METADATA_TYPE_ITUT_T35` — 4 (the [`metadata_obu_itu_t35`]
    /// builder; captions/user-private data ride here).
    ItutT35 = 4,
    /// `METADATA_TYPE_TIMECODE` — 5.
    Timecode = 5,
    /// `METADATA_TYPE_USER_PRIVATE_6` — 6.
    UserPrivate6 = 6,
}

impl MetadataType {
    /// The named type for a raw metadata-type byte, or `None` for the
    /// unnamed values (the C writes any `uint8_t` through — R73).
    #[must_use]
    pub const fn from_u8(t: u8) -> Option<Self> {
        match t {
            1 => Some(Self::HdrCll),
            2 => Some(Self::HdrMdcv),
            3 => Some(Self::Scalability),
            4 => Some(Self::ItutT35),
            5 => Some(Self::Timecode),
            6 => Some(Self::UserPrivate6),
            _ => None,
        }
    }
}

/// The decoded LEB128 of R70: the exact 64-bit value and the number of
/// bytes consumed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Leb128 {
    /// The value: the sum of `(b_i & 0x7f) << 7i` over the consumed
    /// groups — the **full 64-bit** arithmetic (D-3: the C shifts an
    /// `int` and overflows from group 5 on). At most 56 bits are
    /// representable (8 groups × 7 bits).
    pub value: u64,
    /// The bytes consumed — 0 when the input is empty, and it may end on
    /// a byte with bit 7 set when the data ran out (a truncated group).
    pub len: usize,
}

/// The R70 LEB128 reader (`leb128`, `obs-av1.c:8`).
///
/// Little-endian 7-bit groups, at most 8 bytes, stopping after the first
/// byte with bit 7 clear or after 8 bytes or at the end of the data.
/// Groups 5..=8 produce the exact 64-bit value (D-3 — the C's `int`
/// shift overflows there; vector `17` "D-3-leb128-more-than-five-bytes"
/// pins 35/42/49/56-bit values).
#[must_use]
pub fn leb128(buf: &[u8]) -> Leb128 {
    let mut value = 0u64;
    let mut len = 0;
    for (i, &b) in buf.iter().take(8).enumerate() {
        len += 1;
        // D-3: u64 arithmetic — `(u64::from(b) & 0x7f) << (i * 7)` is
        // exact for every group (the shift reaches at most bit 55).
        value |= (u64::from(b) & 0x7f) << (i * 7);
        if b & 0x80 == 0 {
            break;
        }
    }
    Leb128 { value, len }
}

/// The parsed OBU header of R70 (`parse_obu_header`, `obs-av1.c:28`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ObuHeader {
    /// The 4-bit `obu_type` field (bits 6..3; the forbidden bit 7 and
    /// the reserved bit 0 are ignored — vector `12`
    /// "forbidden-and-reserved-bits-are-ignored").
    pub obu_type: u8,
    /// The payload offset from the OBU start: 1 (header byte) + 1
    /// (extension flag set) + the LEB128 size-field length. Reported
    /// even when it exceeds the available data (R70/D-1 — the callers
    /// clamp).
    pub start: usize,
    /// The payload size: the LEB128 size field, or `avail - 1` without
    /// it (Q-7 — the extension byte is *not* subtracted). May exceed the
    /// available data (R70/D-1 — the callers clamp).
    pub size: u64,
}

/// The R70 OBU header parse (`parse_obu_header`, `obs-av1.c:28`).
///
/// Header byte layout: forbidden(1) type(4) extension_flag(1)
/// has_size_field(1) reserved(1). `start = 1 + extension_flag`, then
/// `+ leb128 len` when the has-size flag is set (the size field starts
/// right after the header/extension bytes); without it `size = avail - 1`
/// (Q-7). An empty input parses to all-zero outputs (R70).
///
/// The C hands back `start`/`size` unclamped and — when the extension
/// flag is set but the extension byte is missing (`start > avail`) —
/// computes the LEB128 window as `size - start` with unsigned
/// wrap-around, reading the whole address space (D-1). This port clamps
/// the LEB128 *read window* to the data present (the reported values are
/// the safe model's — vector `17` "D-1-extension-flag-alone": `0e` alone
/// parses to `start=2 size=0`); the *reported extent* stays unclamped so
/// the callers can clamp it (D-1/R72).
#[must_use]
pub fn parse_obu_header(buf: &[u8]) -> ObuHeader {
    if buf.is_empty() {
        return ObuHeader::default();
    }
    let b0 = buf[0];
    let obu_type = (b0 >> 3) & 15;
    let extension_flag = (b0 >> 2) & 1;
    let has_size_field = (b0 >> 1) & 1 != 0;
    let mut start = 1 + usize::from(extension_flag);
    let size;
    if has_size_field {
        // D-1: the read window is the data present after the header
        // bytes (empty when the extension byte is missing); the C would
        // pass an underflowed `size - start` here.
        let decoded = leb128(buf.get(start..).unwrap_or(&[]));
        size = decoded.value;
        start += decoded.len;
    } else {
        // Q-7: no size field — the OBU is the rest of the data minus the
        // header byte (the extension byte stays counted in the size).
        size = (buf.len() - 1) as u64;
    }
    ObuHeader {
        obu_type,
        start,
        size,
    }
}

/// `obs_av1_keyframe` (S-012 R71; `obs-av1.c:143`).
///
/// Walks the OBUs from the start; the **first** with a non-zero size and
/// type FRAME (6) or FRAME_HEADER (3) decides: let `v` be the byte at
/// `pos + start` — `v` bit 7 (`show_existing_frame`) set → `false`;
/// otherwise `frame_type = (v >> 5) & 3`, keyframe iff `frame_type == 0`
/// (KEY_FRAME). Every other OBU is skipped by its extent. No such OBU →
/// `false` (R80: empty input → `false`).
///
/// D-2: when the deciding OBU's first payload byte is not present
/// (`pos + start >= n`), the port returns `false` — the C reads 1 byte
/// past the end (vector `17` "D-2-frame-obu-without-its-first-payload-
/// byte"). The walk stops when an OBU's extent exceeds the remaining
/// data (the C steps past the end and its loop ends — the same
/// observable outcome; the port's checked arithmetic keeps it portable).
#[must_use]
pub fn keyframe(data: &[u8]) -> bool {
    let n = data.len();
    let mut pos = 0usize;
    while pos < n {
        let obu = parse_obu_header(&data[pos..]);
        if obu.size != 0
            && (obu.obu_type == ObuType::Frame as u8 || obu.obu_type == ObuType::FrameHeader as u8)
        {
            // D-2: the reference reads `*(start + obu_start)` even when
            // that byte is past the end of the data.
            let Some(&v) = pos.checked_add(obu.start).and_then(|p| data.get(p)) else {
                return false;
            };
            if v & 0x80 != 0 {
                // show_existing_frame — not a deciding keyframe.
                return false;
            }
            // frame_type = get_bits(v, 1, 2) == 0 (KEY_FRAME).
            return ((v >> 5) & 3) == 0;
        }
        // Stop when the extent exceeds the remaining data (the C's
        // unclamped step ends its loop the same way).
        let extent = (obu.start as u128) + u128::from(obu.size);
        if extent > (n - pos) as u128 {
            break;
        }
        pos += extent as usize;
    }
    false
}

/// The two byte strings of [`extract_headers`] (R72): `new` (**every**
/// OBU chunk — Q-3: the header OBUs and the temporal delimiters are in
/// there too, so `new` equals the whole input up to the end of the last
/// complete OBU) and `header` (the SEQUENCE_HEADER (1) and METADATA (5)
/// chunks — a subsequence of `new`). Empty outputs are empty vectors (the
/// C leaves them NULL with size 0 — `bfree(NULL)` is legal; the
/// conformance runner prints `-`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Av1Headers {
    /// Every OBU chunk, input order (Q-3).
    pub new: Vec<u8>,
    /// The SEQUENCE_HEADER (type 1) and METADATA (type 5) chunks, input
    /// order (R72).
    pub header: Vec<u8>,
}

/// `obs_extract_av1_headers` (S-012 R72; `obs-av1.c:167`).
///
/// Walks the OBUs (no early exit — unlike [`keyframe`]); for each OBU the
/// chunk `data[pos .. pos + start + size]` is appended to `new`
/// (**every** chunk — Q-3) and, for type SEQUENCE_HEADER (1) or METADATA
/// (5), also to `header`. So `new` equals the whole input (trailing bytes
/// are walked as OBUs too — a lone zero byte is a type-0 OBU with no size
/// field that consumes the rest) and `header` is a subsequence of it.
///
/// D-1: a chunk whose declared extent (`start + size`) reaches past the
/// end of the data is **clamped** to the data present, and the walk ends
/// there (the C's `da_push_back_array` copies beyond the buffer).
/// R80: empty input → both empty.
#[must_use]
pub fn extract_headers(data: &[u8]) -> Av1Headers {
    let mut out = Av1Headers::default();
    let n = data.len();
    let mut pos = 0usize;
    while pos < n {
        let obu = parse_obu_header(&data[pos..]);
        // D-1: clamp the extent to the data present (u128 — the size can
        // be up to 2^56 - 1 and the sum must not overflow on any host).
        let avail = n - pos;
        let extent = (obu.start as u128) + u128::from(obu.size);
        let chunk = if extent > avail as u128 {
            avail
        } else {
            extent as usize
        };
        if obu.obu_type == ObuType::SequenceHeader as u8 || obu.obu_type == ObuType::Metadata as u8
        {
            out.header.extend_from_slice(&data[pos..pos + chunk]);
        }
        // Q-3: every chunk also goes into `new`.
        out.new.extend_from_slice(&data[pos..pos + chunk]);
        pos += chunk;
    }
    out
}

/// The minimal LEB128 encoder (`encode_uleb128`, `obs-av1.c:66`) — the
/// C's "static 10 byte buffer ... the max size for a leb128" (a `u64`
/// needs at most `ceil(64 / 7) = 10` groups). No redundant groups
/// (R73). Returns the number of bytes written.
fn encode_uleb128(mut val: u64, out: &mut [u8; 10]) -> usize {
    let mut num_bytes = 0;
    let mut b = (val & 0x7f) as u8;
    val >>= 7;
    while val > 0 {
        out[num_bytes] = b | 0x80;
        num_bytes += 1;
        b = (val & 0x7f) as u8;
        val >>= 7;
    }
    // At most 10 groups for a u64 — `out` has exactly 10 slots and
    // `num_bytes` is at most 9 here (the trace: val = u64::MAX writes
    // out[0..8] in the loop, then out[9]).
    out[num_bytes] = b;
    num_bytes + 1
}

/// `metadata_obu` (S-012 R73; `obs-av1.c:92`) — build the METADATA OBU
/// carrying `payload` under `metadata_type`:
///
/// `2a || leb128(len + 2) || metadata_type || payload || 80`
///
/// — the header byte `(OBS_OBU_METADATA << 3) | (1 << 1)` (type 5,
/// has-size field, no extension), the LEB128 size of
/// (metadata_type byte + payload + trailing-bits byte), the type byte,
/// the payload and the trailing bits `0x80` (byte-aligned padding,
/// counted in the OBU size). The output length is
/// `1 + len(leb) + 1 + len(payload) + 1`. A size-0 payload is allowed
/// (`2a020480` for type 4 — vector `15` "empty-payload").
///
/// The C `bzalloc`s the result and writes every byte (the zero-init is
/// unobservable); the port hands back the owned `Vec<u8>` (S-012 §9).
/// The C's `int64_t size_field = 1 + source_bufsize + 1` wraps for
/// absurd sizes (signed overflow — UB); the port's `wrapping_add`
/// reproduces the two's-complement hardware result (unreachable for any
/// payload that could be allocated).
#[must_use]
pub fn metadata_obu(payload: &[u8], metadata_type: u8) -> Vec<u8> {
    let size_field = (payload.len() as u64).wrapping_add(2);
    let mut size_buf = [0u8; 10];
    let size_buf_size = encode_uleb128(size_field, &mut size_buf);
    let mut out = Vec::with_capacity(1 + size_buf_size + 1 + payload.len() + 1);
    // (OBS_OBU_METADATA << 3) | (1 << 1) = 0x2a: type 5, has_size_field,
    // no extension flag, forbidden + reserved clear.
    out.push(((ObuType::Metadata as u8) << 3) | (1 << 1));
    out.extend_from_slice(&size_buf[..size_buf_size]);
    out.push(metadata_type);
    out.extend_from_slice(payload);
    // Trailing bits: one bit set to one, optionally followed by zeros —
    // everything here is byte aligned, so always 0x80 (AV1 spec 6.2.1).
    out.push(0x80);
    out
}

/// `metadata_obu_itu_t35` (S-012 R73; `obs-av1.c:77`) —
/// [`metadata_obu`] with [`MetadataType::ItutT35`] (4): the ITU-T T35
/// metadata OBU the caption/user-private-data path emits.
#[must_use]
pub fn metadata_obu_itu_t35(payload: &[u8]) -> Vec<u8> {
    metadata_obu(payload, MetadataType::ItutT35 as u8)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hx(s: &str) -> Vec<u8> {
        if s == "-" {
            return Vec::new();
        }
        s.bytes()
            .collect::<Vec<u8>>()
            .chunks(2)
            .map(|p| {
                let h = (p[0] as char).to_digit(16).unwrap();
                let l = (p[1] as char).to_digit(16).unwrap();
                (h * 16 + l) as u8
            })
            .collect()
    }

    #[test]
    fn obu_type_enum_values() {
        // The obs-av1.h constants.
        assert_eq!(ObuType::SequenceHeader as u8, 1);
        assert_eq!(ObuType::TemporalDelimiter as u8, 2);
        assert_eq!(ObuType::FrameHeader as u8, 3);
        assert_eq!(ObuType::TileGroup as u8, 4);
        assert_eq!(ObuType::Metadata as u8, 5);
        assert_eq!(ObuType::Frame as u8, 6);
        assert_eq!(ObuType::RedundantFrameHeader as u8, 7);
        assert_eq!(ObuType::TileList as u8, 8);
        assert_eq!(ObuType::Padding as u8, 15);
        for t in [1, 2, 3, 4, 5, 6, 7, 8, 15] {
            assert_eq!(ObuType::from_u8(t), ObuType::from_u8(t));
        }
        assert_eq!(ObuType::from_u8(0), None);
        assert_eq!(ObuType::from_u8(9), None);
        assert_eq!(ObuType::from_u8(14), None);
        assert_eq!(ObuType::from_u8(16), None);
    }

    #[test]
    fn metadata_type_enum_values() {
        assert_eq!(MetadataType::HdrCll as u8, 1);
        assert_eq!(MetadataType::HdrMdcv as u8, 2);
        assert_eq!(MetadataType::Scalability as u8, 3);
        assert_eq!(MetadataType::ItutT35 as u8, 4);
        assert_eq!(MetadataType::Timecode as u8, 5);
        assert_eq!(MetadataType::UserPrivate6 as u8, 6);
        assert_eq!(MetadataType::from_u8(4), Some(MetadataType::ItutT35));
        assert_eq!(MetadataType::from_u8(0), None);
        assert_eq!(MetadataType::from_u8(7), None);
        assert_eq!(MetadataType::from_u8(255), None);
    }

    #[test]
    fn r70_leb128() {
        // Vector 12 "leb128-one-byte" .. "leb128-redundant-zero-groups".
        let cases: &[(&str, u64, usize)] = &[
            ("00", 0, 1),
            ("01", 1, 1),
            ("7f", 127, 1),
            ("8001", 128, 2),
            ("ff7f", 16383, 2),
            ("e58e26", 624485, 3),
            ("808001", 16384, 3),
            ("ffff7f", 2097151, 3),
            ("80808001", 2097152, 4),
            ("ffffff7f", 268435455, 4),
            ("8080808001", 268435456, 5),
            ("ffffffff07", 2147483647, 5),
            // stops after the first byte without the continuation bit
            ("0180", 1, 1),
            ("7fffff", 127, 1),
            // truncated input (may end on a continuation byte)
            ("-", 0, 0),
            ("80", 0, 1),
            ("8080", 0, 2),
            ("ff", 127, 1),
            // redundant zero groups
            ("8000", 0, 2),
            ("808000", 0, 3),
            ("ffff00", 16383, 3),
        ];
        for (hex, value, len) in cases {
            assert_eq!(
                leb128(&hx(hex)),
                Leb128 {
                    value: *value,
                    len: *len
                },
                "leb128({hex})"
            );
        }
    }

    #[test]
    fn r70_leb128_d3_exact_64bit() {
        // Vector 17 "D-3-leb128-more-than-five-bytes": groups 5..8 must
        // produce the exact 64-bit value (the C overflows `int`).
        let cases: &[(&str, u64, usize)] = &[
            ("808080808001", 34359738368, 6),           // 1 << 35
            ("80808080808001", 4398046511104, 7),       // 1 << 42
            ("ffffffffffffff7f", 72057594037927935, 8), // 2^56 - 1
            ("ffffffff0f", 4294967295, 5),
            ("8080808008", 2147483648, 5),
            ("8080808010", 4294967296, 5),
            // 9 bytes — the reader stops after 8 (the 9th is ignored)
            ("ffffffffffffffff", 72057594037927935, 8),
        ];
        for (hex, value, len) in cases {
            assert_eq!(
                leb128(&hx(hex)),
                Leb128 {
                    value: *value,
                    len: *len
                },
                "leb128({hex})"
            );
        }
        // The maximum representable value (8 groups × 7 bits).
        assert_eq!(leb128(&[0xff; 8]).value, (1u64 << 56) - 1);
    }

    #[test]
    fn r70_parse_obu_header() {
        // Vector 12 "obu-no-size-field" .. "obu-types".
        let cases: &[(&str, usize, u64, u8)] = &[
            // no size field (Q-7: size = avail - 1)
            ("08", 1, 0, 1),
            ("08aabbcc", 1, 3, 1),
            ("0c", 2, 0, 1),       // ext flag, no size: avail - 1 = 0
            ("0caabbcc", 2, 3, 1), // ext flag, no size: 4 - 1 = 3 (Q-7)
            ("7840", 1, 1, 15),
            // with size field
            ("0a00", 2, 0, 1),
            ("0a03aabbcc", 2, 3, 1),
            ("12", 1, 0, 2),
            ("1200", 2, 0, 2),
            ("320110", 2, 1, 6),
            ("2a0102", 2, 1, 5),
            ("7a00", 2, 0, 15),
            // multi-byte LEB128 sizes
            ("328001", 3, 128, 6),
            ("32ff7f", 3, 16383, 6),
            ("32e58e26", 4, 624485, 6),
            ("3280808001", 5, 2097152, 6),
            // header only with a size field and no room for the size
            ("0a", 1, 0, 1),
            ("32", 1, 0, 6),
            // extension flag adds one byte
            ("0e0102aa", 3, 2, 1),
            ("0e0100", 3, 0, 1),
            ("0e0000", 3, 0, 1),
            ("0e01", 2, 0, 1),
            ("0e02aabbcc", 5, 1252778, 1),
            // extension without size field counts the whole rest
            ("0c01aabb", 2, 3, 1),
            ("0c01", 2, 1, 1),
            // forbidden + reserved bits ignored
            ("8a00", 2, 0, 1),
            ("0b00", 2, 0, 1),
            ("8b0100", 2, 1, 1),
            // every named type
            ("0a00", 2, 0, 1),
            ("1200", 2, 0, 2),
            ("1a00", 2, 0, 3),
            ("2200", 2, 0, 4),
            ("2a00", 2, 0, 5),
            ("3200", 2, 0, 6),
            ("3a00", 2, 0, 7),
            ("4200", 2, 0, 8),
            ("7a00", 2, 0, 15),
            ("0200", 2, 0, 0),
            ("6a00", 2, 0, 13),
        ];
        for (hex, start, size, ty) in cases {
            assert_eq!(
                parse_obu_header(&hx(hex)),
                ObuHeader {
                    obu_type: *ty,
                    start: *start,
                    size: *size
                },
                "parse_obu_header({hex})"
            );
        }
        // R70: the empty input parses to all-zero outputs.
        assert_eq!(parse_obu_header(&[]), ObuHeader::default());
    }

    #[test]
    fn r70_parse_obu_header_d1_clamped_window() {
        // Vector 17 "D-1-extension-flag-alone": the extension flag with
        // the extension byte missing — the C computes `size - start` with
        // unsigned wrap-around and reads the whole address space; the port
        // clamps the LEB128 read window (the reported extent stays).
        assert_eq!(
            parse_obu_header(&hx("0e")),
            ObuHeader {
                obu_type: 1,
                start: 2,
                size: 0
            }
        );
        assert_eq!(
            parse_obu_header(&hx("36")),
            ObuHeader {
                obu_type: 6,
                start: 2,
                size: 0
            }
        );
        // The declared size may exceed the data (R70 reports it; the
        // callers clamp — vector 17 "D-3-leb128-size-bigger-than-the-
        // data-is-clamped").
        let obu = parse_obu_header(&hx("32808080808001aabb"));
        assert_eq!(obu.start, 7);
        assert_eq!(obu.size, 34359738368);
        assert_eq!(obu.obu_type, 6);
    }

    #[test]
    fn r71_keyframe() {
        // Vector 13: the first FRAME/FRAME_HEADER OBU with a non-zero
        // size decides.
        let td = hx("1200");
        let key = hx("320510aabbccdd");
        let inter = hx("32052011223344");
        let intra = hx("320440aabbcc");
        let switch = hx("320360aabb");
        let show_existing = hx("3201a0");
        let hdr_key = hx("1a0110");
        let hdr_inter = hx("1a0120");
        let meta = hx("2a0301aabb");
        let tile = hx("220200ff");
        let pad = hx("7a03000000");
        let seq = hx("0a0b00000024cf7f0d000c22c0");

        let cat = |parts: Vec<Vec<u8>>| {
            let mut v = Vec::new();
            for p in parts {
                v.extend_from_slice(&p);
            }
            v
        };

        // temporal-unit-with-key-frame / -inter-frame
        assert!(keyframe(&cat(vec![td.clone(), seq.clone(), key.clone()])));
        assert!(!keyframe(&cat(vec![td.clone(), inter.clone()])));
        // frame-types: key (ft 0) / inter (1) / intra (2) / switch (3)
        assert!(keyframe(&key));
        assert!(!keyframe(&inter));
        assert!(!keyframe(&intra));
        assert!(!keyframe(&switch));
        assert!(!keyframe(&show_existing));
        // the other payload bits are ignored
        assert!(keyframe(&hx("32011f")));
        assert!(keyframe(&hx("320100")));
        assert!(!keyframe(&hx("3201e0")));
        assert!(!keyframe(&hx("32017f")));
        assert!(!keyframe(&hx("320180")));
        // frame-header OBU
        assert!(keyframe(&hdr_key));
        assert!(!keyframe(&hdr_inter));
        assert!(keyframe(&cat(vec![
            td.clone(),
            hdr_key.clone(),
            tile.clone()
        ])));
        // first-frame-wins
        assert!(!keyframe(&cat(vec![
            td.clone(),
            inter.clone(),
            key.clone()
        ])));
        assert!(keyframe(&cat(vec![td.clone(), key.clone(), inter.clone()])));
        assert!(!keyframe(&cat(vec![show_existing.clone(), key.clone()])));
        // other OBUs are skipped
        assert!(keyframe(&cat(vec![
            td.clone(),
            meta.clone(),
            pad.clone(),
            tile.clone(),
            seq.clone(),
            key.clone()
        ])));
        assert!(!keyframe(&cat(vec![
            td.clone(),
            meta.clone(),
            seq.clone(),
            tile.clone()
        ])));
        // no size field: the OBU extends to the end
        assert!(keyframe(&hx("1800")));
        assert!(!keyframe(&hx("1820")));
        assert!(!keyframe(&hx("18"))); // size 0 -> skipped -> no deciding OBU
        assert!(keyframe(&hx("1810aabbcc")));
        assert!(keyframe(&cat(vec![td.clone(), hx("1810aabbcc")])));
        // frame OBU with zero payload is skipped
        assert!(keyframe(&cat(vec![hx("3200"), key.clone()])));
        assert!(!keyframe(&cat(vec![hx("1a00"), inter.clone()])));
        assert!(!keyframe(&hx("3200")));
        // extension byte is skipped
        assert!(keyframe(&hx("36010110")));
        assert!(keyframe(&hx("36012001")));
        assert!(!keyframe(&hx("3a0110")));
        // large OBU before the frame
        let payload = vec![0x5a; 200];
        let mut big = hx("2ac801");
        big.extend_from_slice(&payload);
        assert!(keyframe(&cat(vec![td.clone(), big, key])));
        // empty / R80
        assert!(!keyframe(&[]));
        assert!(!keyframe(&hx("00")));
        assert!(!keyframe(&hx("1200")));
    }

    #[test]
    fn r71_keyframe_d2_no_payload_byte() {
        // Vector 17 "D-2-frame-obu-without-its-first-payload-byte": the
        // C reads 1 byte past the end; the port returns false.
        assert!(!keyframe(&hx("3205")));
        assert!(!keyframe(&hx("3201")));
        assert!(!keyframe(&hx("1a05")));
        let mut tu = hx("1200");
        tu.extend_from_slice(&hx("3205"));
        assert!(!keyframe(&tu));
        // ext flag with no room for the size field -> size 0 -> skipped
        assert!(!keyframe(&hx("3601")));
        assert!(!keyframe(&hx("36")));
        assert!(!keyframe(&hx("3a")));
        // ...but with the first payload byte present it decides normally.
        assert!(keyframe(&hx("320510")));
        assert!(keyframe(&hx("32ff7f10")));
        assert!(!keyframe(&hx("320520")));
        // ext flag + size byte + payload byte present -> decides
        assert!(keyframe(&hx("36010110")));
    }

    #[test]
    fn r72_extract_headers() {
        // Vector 14: new = every chunk (Q-3), header = seq+metadata.
        let td = hx("1200");
        let seq = hx("0a0b00000024cf7f0d000c22c0");
        let key = hx("320510aabbccdd");
        let inter = hx("32052011223344");
        let meta = hx("2a0301aabb");
        let meta_hdr = hx("2a0402aabbcc");
        let tile = hx("220200ff");
        let pad = hx("7a03000000");

        let cat = |parts: Vec<Vec<u8>>| {
            let mut v = Vec::new();
            for p in parts {
                v.extend_from_slice(&p);
            }
            v
        };

        // temporal-unit-with-sequence-header
        let tu = cat(vec![td.clone(), seq.clone(), key.clone()]);
        let out = extract_headers(&tu);
        assert_eq!(out.new, tu); // Q-3: new is the whole input
        assert_eq!(out.header, seq);
        // temporal-unit-without-headers
        let tu = cat(vec![td.clone(), inter.clone()]);
        let out = extract_headers(&tu);
        assert_eq!(out.new, tu);
        assert!(out.header.is_empty());
        // metadata OBUs count as headers
        let tu = cat(vec![
            td.clone(),
            meta.clone(),
            key.clone(),
            meta_hdr.clone(),
        ]);
        let out = extract_headers(&tu);
        assert_eq!(out.new, tu);
        assert_eq!(out.header, cat(vec![meta.clone(), meta_hdr.clone()]));
        // other OBUs are not headers
        let tu = cat(vec![td.clone(), tile.clone(), pad.clone(), inter.clone()]);
        let out = extract_headers(&tu);
        assert_eq!(out.new, tu);
        assert!(out.header.is_empty());
        // header order is input order
        let tu = cat(vec![
            meta.clone(),
            seq.clone(),
            meta_hdr.clone(),
            seq.clone(),
        ]);
        let out = extract_headers(&tu);
        assert_eq!(out.header, tu); // all four are header types here
        // OBUs without a size field
        assert_eq!(extract_headers(&hx("08")).new, hx("08"));
        assert_eq!(extract_headers(&hx("08")).header, hx("08"));
        assert_eq!(extract_headers(&hx("08aabbcc")).new, hx("08aabbcc"));
        assert_eq!(extract_headers(&hx("10aabbcc")).header, Vec::<u8>::new());
        assert_eq!(extract_headers(&hx("28aabb")).header, hx("28aabb"));
        // no size field swallows the rest
        let tu = cat(vec![td.clone(), hx("08aabb"), inter.clone()]);
        let out = extract_headers(&tu);
        assert_eq!(out.new, tu);
        assert_eq!(out.header, hx("08aabb32052011223344"));
        // empty and tiny inputs (R80)
        let out = extract_headers(&[]);
        assert!(out.new.is_empty() && out.header.is_empty());
        assert_eq!(extract_headers(&hx("12")).new, hx("12"));
        assert!(extract_headers(&hx("12")).header.is_empty());
        assert_eq!(extract_headers(&hx("1200")).new, hx("1200"));
        assert_eq!(extract_headers(&hx("0a")).header, hx("0a"));
        assert_eq!(extract_headers(&hx("0a00")).header, hx("0a00"));
        // extension flag
        assert_eq!(extract_headers(&hx("0e0102aa")).header, hx("0e0102aa"));
        assert_eq!(extract_headers(&hx("0e0100")).header, hx("0e0100"));
        let tu = cat(vec![hx("0e0100"), hx("1200")]);
        let out = extract_headers(&tu);
        assert_eq!(out.new, tu);
        assert_eq!(out.header, hx("0e0100"));
        let tu = cat(vec![hx("0e0102aa"), td.clone()]);
        let out = extract_headers(&tu);
        // the first OBU's size byte makes its extent 5 bytes (0e0102aa12);
        // the trailing 00 is a type-0 OBU that goes into `new` only.
        assert_eq!(out.new, tu);
        assert_eq!(out.header, hx("0e0102aa12"));
        // multi-byte OBU size (200-byte payload)
        let mut big = hx("0ac801");
        big.extend_from_slice(&[0x77; 200]);
        let tu = cat(vec![td.clone(), big.clone(), key.clone()]);
        let out = extract_headers(&tu);
        assert_eq!(out.new, tu);
        assert_eq!(out.header, big);
        // a trailing zero byte is a type-0 OBU without a size field
        let tu = cat(vec![td.clone(), inter.clone(), hx("00")]);
        let out = extract_headers(&tu);
        assert_eq!(out.new, tu); // the zero byte is in `new` (Q-3)
        assert!(out.header.is_empty());
        let tu = cat(vec![td.clone(), hx("0000")]);
        let out = extract_headers(&tu);
        assert_eq!(out.new, tu);
        assert!(out.header.is_empty());
    }

    #[test]
    fn r72_extract_headers_d1_clamped() {
        // Vector 17 "D-1-*": the C copies beyond the end; the port
        // clamps to the data present.
        // declared size exceeds the data
        let out = extract_headers(&hx("0a05010203"));
        assert_eq!(out.new, hx("0a05010203"));
        assert_eq!(out.header, hx("0a05010203"));
        let out = extract_headers(&hx("0a0b0102"));
        assert_eq!(out.new, hx("0a0b0102"));
        assert_eq!(out.header, hx("0a0b0102"));
        let mut tu = hx("1200");
        tu.extend_from_slice(&hx("0a05010203"));
        let out = extract_headers(&tu);
        assert_eq!(out.new, tu);
        assert_eq!(out.header, hx("0a05010203"));
        let mut tu = hx("1200");
        tu.extend_from_slice(&hx("3205aabb"));
        let out = extract_headers(&tu);
        assert_eq!(out.new, tu);
        assert!(out.header.is_empty());
        // extension flag without a size field reads one byte too many
        assert_eq!(extract_headers(&hx("0c01aabb")).new, hx("0c01aabb"));
        assert_eq!(extract_headers(&hx("0c01aabb")).header, hx("0c01aabb"));
        assert_eq!(extract_headers(&hx("0c01")).new, hx("0c01"));
        assert_eq!(extract_headers(&hx("0c01")).header, hx("0c01"));
        assert_eq!(extract_headers(&hx("0c")).new, hx("0c"));
        assert_eq!(extract_headers(&hx("0c")).header, hx("0c"));
        let mut tu = hx("1200");
        tu.extend_from_slice(&hx("0c01aabb"));
        let out = extract_headers(&tu);
        assert_eq!(out.new, tu);
        assert_eq!(out.header, hx("0c01aabb"));
        // extension flag alone (start = 2 > avail)
        assert_eq!(extract_headers(&hx("0e")).new, hx("0e"));
        assert_eq!(extract_headers(&hx("0e")).header, hx("0e"));
        assert_eq!(extract_headers(&hx("36")).new, hx("36"));
        assert!(extract_headers(&hx("36")).header.is_empty());
        let mut tu = hx("1200");
        tu.push(0x0e);
        let out = extract_headers(&tu);
        assert_eq!(out.new, tu);
        assert_eq!(out.header, hx("0e"));
        // size field claims more than present
        let out = extract_headers(&hx("328001aa"));
        assert_eq!(out.new, hx("328001aa"));
        assert!(out.header.is_empty());
        let out = extract_headers(&hx("32ff7faa"));
        assert_eq!(out.new, hx("32ff7faa"));
        assert!(out.header.is_empty());
        // D-3 size bigger than the data is clamped
        let tu = hx("32808080808001aabb");
        let out = extract_headers(&tu);
        assert_eq!(out.new, tu);
        assert!(out.header.is_empty());
        assert!(!keyframe(&tu)); // the first payload byte is 0xaa -> show_existing
        let tu = hx("1200328080808008aabbcc");
        let out = extract_headers(&tu);
        assert_eq!(out.new, tu);
        assert!(out.header.is_empty());
    }

    #[test]
    fn r73_metadata_obu() {
        // Vector 15: 2a || leb128(len+2) || type || payload || 80.
        assert_eq!(
            metadata_obu_itu_t35(&hx("b5003c00")),
            hx("2a0604b5003c0080")
        );
        assert_eq!(
            metadata_obu_itu_t35(&hx("b5003c0001aabb")),
            hx("2a0904b5003c0001aabb80")
        );
        assert_eq!(metadata_obu_itu_t35(&[]), hx("2a020480"));
        // explicit types (0..6, 255 pass through)
        for ty in [0u8, 1, 2, 3, 4, 5, 6, 255] {
            let out = metadata_obu(&hx("aabbcc"), ty);
            assert_eq!(out.len(), 7);
            assert_eq!(out[0], 0x2a);
            assert_eq!(out[1], 5); // leb128(3 + 2)
            assert_eq!(out[2], ty);
            assert_eq!(&out[3..6], &hx("aabbcc"));
            assert_eq!(out[6], 0x80);
        }
        assert_eq!(metadata_obu(&[], 4), hx("2a020480"));
        // hdr-cll payloads
        assert_eq!(metadata_obu(&hx("03e801"), 1), hx("2a050103e80180"));
        assert_eq!(metadata_obu(&hx("03e80190"), 1), hx("2a060103e8019080"));
        // size-field lengths (the LEB128 encoder is minimal)
        let p125 = vec![0x11; 125]; // 125 + 2 = 127 -> 1 group
        assert_eq!(metadata_obu(&p125, 6)[1], 127);
        let p126 = vec![0x11; 126]; // 128 -> 2 groups
        let out = metadata_obu(&p126, 6);
        assert_eq!(&out[1..3], &[0x80, 0x01]);
        let p127 = vec![0x11; 127]; // 129 -> 2 groups
        let out = metadata_obu(&p127, 6);
        assert_eq!(&out[1..3], &[0x81, 0x01]);
        let p16382 = vec![0x11; 16382]; // 16384 -> 3 groups
        let out = metadata_obu(&p16382, 6);
        assert_eq!(&out[1..4], &[0x80, 0x80, 0x01]);
        assert_eq!(out.len(), 1 + 3 + 1 + 16382 + 1);
    }

    #[test]
    fn r73_encode_uleb128_minimal() {
        // The encoder is the minimal one (no redundant groups) — R73.
        let mut buf = [0u8; 10];
        assert_eq!(encode_uleb128(0, &mut buf), 1);
        assert_eq!(buf[0], 0);
        assert_eq!(encode_uleb128(1, &mut buf), 1);
        assert_eq!(buf[0], 1);
        assert_eq!(encode_uleb128(127, &mut buf), 1);
        assert_eq!(buf[0], 127);
        assert_eq!(encode_uleb128(128, &mut buf), 2);
        assert_eq!(&buf[..2], &[0x80, 0x01]);
        // u64::MAX needs all 10 groups — the decoder reads at most 8
        // (R70), so it does not round-trip; the top group is the 10th.
        assert_eq!(encode_uleb128(u64::MAX, &mut buf), 10);
        assert_eq!(buf[9], 1);
        assert_eq!(leb128(&buf[..10]).value, (1 << 56) - 1);
        // round-trips through the decoder for the values it represents
        for v in [0, 1, 127, 128, 16383, 16384, (1 << 56) - 1] {
            let n = encode_uleb128(v, &mut buf);
            assert_eq!(leb128(&buf[..n]).value, v, "round trip {v}");
        }
    }

    #[test]
    fn r80_empty_input() {
        // S-012 R80: empty input == the empty-buffer behaviour.
        assert!(!keyframe(&[]));
        let out = extract_headers(&[]);
        assert!(out.new.is_empty());
        assert!(out.header.is_empty());
        assert_eq!(metadata_obu(&[], 4), hx("2a020480"));
    }
}
