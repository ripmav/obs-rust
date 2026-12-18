//! S-012 §5.3 — AVC (H.264) NAL helpers, ported from
//! `libobs/obs-avc.c` (321 lines) + `libobs/obs-avc.h` (55 lines).
//!
//! Landed piece by piece (P2-18): [`keyframe`] + the [`nal_scan`] NAL
//! iteration + the [`AvcNalType`] constants (P2-18.1, R10); the SPS/PPS
//! parameter-set record [`parse_header`] and the access-unit splitter
//! [`extract_headers`] (P2-18.2, R30–R35, R40); the Annex-B → AVCC
//! conversion [`parse_packet`] and its priority probe [`parse_packet_priority`]
//! (P2-18.3, R20–R24).
//!
//! Everything here is built on [`crate::nal::find_startcode`] (the R01/R02
//! Annex-B scanner, P2-17): the scanner is **naive** by design (it does not
//! skip emulation-prevention bytes — P2-17.2); the only EPB-aware path is
//! the high-profile SPS field reader in [`parse_header`] (R34).
//!
//! Allocation divergence (S-012 §3.2/R35, spec §9): the C returns its
//! results as `bmalloc` blocks — [`parse_header`] even hands back a pointer
//! the caller `bfree`s, and [`parse_packet`] hides an 8-byte refcount prefix
//! in front of the returned pointer (the `obs_encoder_packet_ref/release`
//! contract). The pure-Rust API hands back owned [`Vec<u8>`] instead; an FFI
//! layer reproducing the C contract lives outside this crate (the refcount
//! prefix of §3.2 is an FFI concern — S-001 `bmalloc` surface).
//!
//! Conformance: the C-generated vectors `test/conformance/vectors/nal/`
//! `03-avc-keyframe`, `04-avc-priority-packet`, `05-avc-extract`,
//! `06-avc-header`, `07-avc-header-edges`, `16-ub-unspecified`,
//! `19-avc-quirks` (+ the x264 stream script `20-avc-x264`) are replayed
//! byte-for-byte by `tests/avc_vectors.rs`; the differential fuzz target
//! `fuzz/fuzz_targets/avc.rs` (P2-18.4) keeps the port honest against the
//! pinned C beyond the vectors.

/// The named alias of S-012 R04: `obs_avc_find_startcode` is a thin C
/// wrapper over `obs_nal_find_startcode` (`obs-avc.c:50` — it just calls
/// through), so [`find_startcode`] *is* the port of both names. The
/// conformance runner's `avc_find` command routes here (and the replay of
/// vector `01` pins the equivalence).
pub use crate::nal::find_startcode;

/// The `OBS_NAL_*` NAL unit type constants (`libobs/obs-avc.h`).
///
/// The C enum's values are compared against `nal_byte & 0x1f` everywhere
/// (R10/R20/R32/R40); values 10, 11 and 13..=31 are unassigned in H.264 —
/// [`AvcNalType::from_nal_byte`] reports them as `None` (the C comparisons
/// simply fall through to "not this type").
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(u8)]
pub enum AvcNalType {
    /// `OBS_NAL_UNKNOWN` — 0.
    Unknown = 0,
    /// `OBS_NAL_SLICE` — 1 (a non-IDR slice).
    Slice = 1,
    /// `OBS_NAL_SLICE_DPA` — 2.
    SliceDpa = 2,
    /// `OBS_NAL_SLICE_DPB` — 3.
    SliceDpb = 3,
    /// `OBS_NAL_SLICE_DPC` — 4.
    SliceDpc = 4,
    /// `OBS_NAL_SLICE_IDR` — 5 (an IDR slice — the keyframe marker, R10/R22).
    SliceIdr = 5,
    /// `OBS_NAL_SEI` — 6.
    Sei = 6,
    /// `OBS_NAL_SPS` — 7.
    Sps = 7,
    /// `OBS_NAL_PPS` — 8.
    Pps = 8,
    /// `OBS_NAL_AUD` — 9.
    Aud = 9,
    /// `OBS_NAL_FILLER` — 12.
    Filler = 12,
}

impl AvcNalType {
    /// The type of a NAL header byte: `byte & 0x1f` (R10/R32/R40 —
    /// `nal_ref_idc` and the forbidden bit are ignored). Unassigned values
    /// (10, 11, 13..=31) are `None`.
    #[must_use]
    pub const fn from_nal_byte(byte: u8) -> Option<Self> {
        match byte & 0x1f {
            0 => Some(Self::Unknown),
            1 => Some(Self::Slice),
            2 => Some(Self::SliceDpa),
            3 => Some(Self::SliceDpb),
            4 => Some(Self::SliceDpc),
            5 => Some(Self::SliceIdr),
            6 => Some(Self::Sei),
            7 => Some(Self::Sps),
            8 => Some(Self::Pps),
            9 => Some(Self::Aud),
            12 => Some(Self::Filler),
            _ => None,
        }
    }
}

/// One NAL unit of an Annex-B stream, as offsets into the stream
/// (S-012 §5.2 R06/R07 — the iteration every AVC helper is built on).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct NalRange {
    /// Offset of the start code: the first `00` of the `00 00 01` (a 4-byte
    /// start code folds in exactly one leading zero — R02), or the offset of
    /// the `00 00 00 01`'s leading zero when the scan found the 4-byte form.
    /// Bytes before this are dropped (R06).
    pub code_start: usize,
    /// Offset of the NAL header byte — the first byte after the start code's
    /// `01`. Always `< data.len()` (the iteration guarantees it), so
    /// `data[hdr]` is the byte every type/priority decision reads. For an
    /// *empty* NAL (two start codes back to back, Q-4) it is the first byte
    /// of the *next* start code (R07).
    pub hdr: usize,
    /// Offset one past the last byte of the NAL: the next start code (its
    /// possibly-folded leading zero included — R02) or the end of the data.
    /// Trailing zero bytes before the end belong to this NAL (R07); a start
    /// code in the last three bytes is not found (Q-1), so its bytes belong
    /// to this NAL too.
    pub nal_end: usize,
}

impl NalRange {
    /// The NAL unit bytes `data[hdr..nal_end]` (the start code excluded) —
    /// what [`parse_packet`] length-prefixes. Empty when `nal_end == hdr`
    /// (Q-4: adjacent start codes emit a zero-length NAL).
    #[must_use]
    pub fn nal<'a>(&self, data: &'a [u8]) -> &'a [u8] {
        &data[self.hdr..self.nal_end]
    }

    /// The bytes `data[code_start..nal_end]` — start code zeros and the
    /// `01` included, unchanged. This is the chunk [`extract_headers`]
    /// copies into its outputs (R40).
    #[must_use]
    pub fn code_and_nal<'a>(&self, data: &'a [u8]) -> &'a [u8] {
        &data[self.code_start..self.nal_end]
    }
}

/// The NAL iteration of S-012 §5.2 (R06/R07), lazily walking an Annex-B
/// stream — the C helpers all open with the same
/// `nal_start = obs_nal_find_startcode(data, end)` + zero-skip loop.
///
/// Each step: find the next start code from the previous NAL's end (R01/
/// R02, via [`find_startcode`]); skip zero bytes and the first non-zero byte
/// (the start code's `01`); if that reaches the end, stop (a stream without
/// a found start code yields no NAL — R06; trailing zeros alone yield
/// none). Otherwise the header byte is the byte after the `01` and the NAL
/// runs to the next start code (or the end).
///
/// The iteration terminates: the header offset strictly increases on every
/// step (the skip always consumes the start code's bytes), and Q-4 empty
/// NALs (adjacent start codes) are yielded like any other NAL — their
/// "header byte" is the first byte of the next start code (R07).
#[derive(Debug, Clone)]
pub struct NalScan<'a> {
    data: &'a [u8],
    /// The offset the next `find_startcode` starts from (0 initially; the
    /// previous NAL's `nal_end` afterwards).
    pos: usize,
}

impl<'a> Iterator for NalScan<'a> {
    type Item = NalRange;

    fn next(&mut self) -> Option<NalRange> {
        let n = self.data.len();
        let code_start = find_startcode(self.data, self.pos, n);

        // R06: skip the zeros and the first non-zero byte (the `01`).
        let mut pos = code_start;
        while pos < n {
            let b = self.data[pos];
            pos += 1;
            if b != 0 {
                break;
            }
        }
        if pos == n {
            // R06: no header byte follows (also when the `01` was the last
            // byte) — the stream ends here.
            return None;
        }

        let hdr = pos;
        let nal_end = find_startcode(self.data, hdr, n);
        self.pos = nal_end;
        Some(NalRange {
            code_start,
            hdr,
            nal_end,
        })
    }
}

/// Walk the NAL units of an Annex-B `data` buffer (S-012 §5.2).
#[must_use]
pub fn nal_scan(data: &[u8]) -> NalScan<'_> {
    NalScan { data, pos: 0 }
}

/// `obs_avc_keyframe` (S-012 R10; `obs-avc.c:24`).
///
/// Iterates the NALs ([`nal_scan`]); the **first** with
/// `type = hdr & 0x1f` equal to 1 (slice) or 5 (IDR) decides: IDR → `true`,
/// non-IDR → `false`. All other types (2, 3, 4, 6..=31) are skipped;
/// `nal_ref_idc` and the forbidden bit are ignored (vector `03`:
/// `00000125aabb`/`00000105aabb`/`00000165aabb`/`000001e5aabb` are all
/// `true`). No such NAL → `false`.
///
/// R80: empty input → `false` (no NAL found).
#[must_use]
pub fn keyframe(data: &[u8]) -> bool {
    for nal in nal_scan(data) {
        let nal_type = data[nal.hdr] & 0x1f;
        if nal_type == AvcNalType::Slice as u8 {
            return false;
        }
        if nal_type == AvcNalType::SliceIdr as u8 {
            return true;
        }
    }
    false
}

/// The MSB-first bit reader of S-012 R34 — the port of
/// `struct bitstream_reader` (`libobs/util/bitstream.c`) as the C
/// `get_sps_high_params` drives it: bits past the end of the buffer read as
/// **0** (`bitstream_reader_read_bit`: `if (r->pos >= r->len) return 0`).
struct BitReader<'a> {
    data: &'a [u8],
    pos: usize,
    /// The next bit to read within `data[pos]` (0x80 first, shifting down).
    sub: u8,
}

impl<'a> BitReader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self {
            data,
            pos: 0,
            sub: 0x80,
        }
    }

    /// The next bit; 0 past the end of the buffer.
    fn read_bit(&mut self) -> bool {
        if self.pos >= self.data.len() {
            return false;
        }
        let bit = self.data[self.pos] & self.sub != 0;
        self.sub >>= 1;
        if self.sub == 0 {
            self.sub = 0x80;
            self.pos += 1;
        }
        bit
    }

    /// The next `bits` bits, MSB first, accumulated in a `u8` — the C
    /// `bitstream_reader_read_bits` returns `uint8_t` and shifts into it
    /// (`res <<= 1; res |= bit`), so only the low 8 bits of the value
    /// survive (for `bits > 8` the earlier bits are shifted out — exactly
    /// what the C computes; the port's `u8` arithmetic matches by
    /// construction).
    fn read_bits_u8(&mut self, bits: usize) -> u8 {
        let mut res = 0u8;
        for _ in 0..bits {
            res = (res << 1) | u8::from(self.read_bit());
        }
        res
    }
}

/// The C `get_ue_golomb` (`obs-avc.c:196`) — an unsigned Exp-Golomb code:
/// count leading zero bits `i` (capped at 32 — data exhausted counts as
/// zeros, R34), then `value = read_bits(i) + (2^i - 1)`, truncated to 8
/// bits.
///
/// D-4 (S-012 §8): for `i >= 31` the C evaluates `1 << 31` / `1 << 32` on
/// an `int` — undefined behaviour. The port pins the **x86-64 hardware
/// result** (the one vector `16` records): on x86-64 the shift count is
/// masked by the CPU, so `i == 32` behaves as `1 << 0` (term `0`), and
/// `i == 31` wraps to the term `0xff` — no crash, same output length
/// (R34's "values are truncated to 8 bits" keeps the low byte, which is
/// all the C stores in its `uint8_t` fields). (AArch64 disagrees for
/// `i == 32`: `LSLV` with a count >= 32 yields 0, so the C's `1 << 32`
/// is `0` there and the term is `0 - 1` = `0xff`, not `0`; the two arches
/// agree for `i == 31`.) `*ub` reports that the D-4 path was taken
/// (the differential fuzz target uses it to compare lengths only).
fn get_ue_golomb(gb: &mut BitReader, ub: &mut bool) -> u8 {
    let mut i = 0;
    while i < 32 && !gb.read_bit() {
        i += 1;
    }
    if i >= 31 {
        // D-4: `1 << 31` / `1 << 32` is UB in C; the x86-64 result is
        // pinned above (see the doc).
        *ub = true;
    }
    let bits = gb.read_bits_u8(i);
    // The low 8 bits of `(1 << i) - 1`: for i <= 30 the exact value; for
    // i == 31 the x86-64 wrap (INT_MIN - 1 -> 0x7fffffff, low byte 0xff);
    // for i == 32 the x86-64 masked-shift result (1 << 0 - 1 == 0).
    let term = if i < 31 {
        (1u32 << i) - 1
    } else if i == 31 {
        0x7fff_ffff // (1i32 << 31).wrapping_sub(1) on x86-64
    } else {
        0 // x86-64: (1 << 32) == 1 << 0 == 1; 1 - 1 == 0
    };
    bits.wrapping_add(term as u8)
}

/// The C `get_sps_high_params` (`obs-avc.c:203`) — the high-profile SPS
/// fields (R33/R34): strip the emulation-prevention bytes from `sps` (the
/// SPS **without** its NAL header byte — the C passes `sps + 1`), then read
/// `chroma_format_idc`, `bit_depth_luma_minus8`, `bit_depth_chroma_minus8`
/// (each truncated to 8 bits). Returns the three values plus the D-4 flag.
///
/// EPB stripping (R34, the C loop verbatim): every `00 00 03` triple loses
/// its `03` — the two zeros are kept and the scan continues *after* the
/// `03` (a triple needs all three bytes inside the buffer; remaining bytes
/// are copied verbatim). This is the only EPB-aware path in the crate —
/// the NAL scanner stays naive (P2-17.2).
fn get_sps_high_params(sps: &[u8]) -> (u8, u8, u8, bool) {
    // Extract RBSP (the C's `bzalloc`ed buffer; the port's Vec is the
    // equivalent owned block — S-012 §9).
    let mut rbsp = Vec::with_capacity(sps.len());
    let mut i = 0;
    while i + 2 < sps.len() {
        if sps[i] == 0 && sps[i + 1] == 0 && sps[i + 2] == 3 {
            rbsp.push(sps[i]);
            i += 1;
            rbsp.push(sps[i]);
            i += 1;
            // skip emulation_prevention_three_byte
            i += 1;
        } else {
            rbsp.push(sps[i]);
            i += 1;
        }
    }
    rbsp.extend_from_slice(&sps[i..]);

    let mut gb = BitReader::new(&rbsp);
    let mut ub = false;

    // skip a whole bunch of stuff we don't care about
    let _ = gb.read_bits_u8(24); // profile, constraint flags, level
    let _ = get_ue_golomb(&mut gb, &mut ub); // id

    let chroma_format_idc = get_ue_golomb(&mut gb, &mut ub);
    // skip separate_colour_plane_flag
    if chroma_format_idc == 3 {
        let _ = gb.read_bit();
    }

    let bit_depth_luma = get_ue_golomb(&mut gb, &mut ub);
    let bit_depth_chroma = get_ue_golomb(&mut gb, &mut ub);

    (chroma_format_idc, bit_depth_luma, bit_depth_chroma, ub)
}

/// The result of [`parse_header`] with the defect bookkeeping the
/// differential consumers need (S-012 §8 D-4/D-6).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AvcHeaderDetail {
    /// The record (S-012 §4.3) on success; `None` where the C returns 0.
    pub record: Option<Vec<u8>>,
    /// D-4: a high-profile `ue()` saw 31+ leading zero bits (or exhausted
    /// data) — the C evaluates `1 << 31`/`1 << 32` (UB). The port pins the
    /// x86-64 hardware result (no crash, same output length); the
    /// *field values* of such a record are unspecified by the spec.
    pub d4_ub: bool,
    /// D-6: an SPS or PPS is longer than 65535 bytes. The C truncates the
    /// 16-bit length while writing the full NAL — a corrupt record; the
    /// port returns `None` instead, as S-012 R35 requires of conforming
    /// implementations.
    pub d6_oversize: bool,
}

/// `obs_parse_avc_header` (S-012 R30–R35; `obs-avc.c:237`) — build the
/// `AVCDecoderConfigurationRecord` (§4.3) from an Annex-B buffer holding
/// SPS/PPS NALs. `None` ↔ the C's return value 0; `Some(record)` ↔ the
/// `bmalloc`ed record of length `n` (the port hands back a [`Vec<u8>`] —
/// the §9 allocation divergence).
///
/// The C's decision tree, exactly:
///
/// - **R30** `n <= 6` → 0, output untouched.
/// - **R31/Q-5** the start code is tested **only at offset 0**
///   (`has_start_code`: `00 00 01` or `00 00 00 01` — the C reads
///   `data[0..4]`, safe because `n >= 7`): no start code at offset 0 → the
///   input is assumed to be a finished record and returned as an **exact
///   copy** (also `00 00 00 00 01`, `aa 00 00 00 01` — vector `07`).
/// - **R32** [`nal_scan`] the NALs; the **last** SPS (type 7) and the
///   **last** PPS (type 8) win; NAL bytes include the header byte and
///   trailing zeros (R07). SPS or PPS missing, or `len(SPS) < 4` → 0.
/// - **R33** record layout (§4.3): `01 | sps[1..4] | ff | e1 | be16(len
///   sps) | sps | 01 | be16(len pps) | pps`, big-endian 16-bit lengths;
///   `profile_idc = sps[1]`; for 100/110/122/244 the four extra bytes
///   (`fc|chroma_format_idc`, `f8|bit_depth_luma`, `f8|bit_depth_chroma`,
///   `00`) from [`get_sps_high_params`] (R34).
/// - **R35/D-6** an SPS/PPS longer than 65535 bytes → the C writes a
///   truncated length (a corrupt record); the port returns `None` (the
///   spec's required behaviour; [`parse_header_detail`] reports the reason).
fn parse_header_inner(data: &[u8]) -> AvcHeaderDetail {
    // R30
    if data.len() <= 6 {
        return AvcHeaderDetail {
            record: None,
            d4_ub: false,
            d6_oversize: false,
        };
    }

    // R31/Q-5: `has_start_code` (obs-avc.c:141) — read data[0..4] (safe:
    // len >= 7). Only the 3-/4-byte forms at offset 0 count; anything else
    // is an already-finished record, copied verbatim.
    if data[0] != 0 || data[1] != 0 || !(data[2] == 1 || (data[2] == 0 && data[3] == 1)) {
        return AvcHeaderDetail {
            record: Some(data.to_vec()),
            d4_ub: false,
            d6_oversize: false,
        };
    }

    // R32: the last SPS/PPS win (get_sps_pps, obs-avc.c:149).
    let mut sps: Option<&[u8]> = None;
    let mut pps: Option<&[u8]> = None;
    for nal in nal_scan(data) {
        match data[nal.hdr] & 0x1f {
            t if t == AvcNalType::Sps as u8 => sps = Some(nal.nal(data)),
            t if t == AvcNalType::Pps as u8 => pps = Some(nal.nal(data)),
            _ => {}
        }
    }
    let (Some(sps), Some(pps)) = (sps, pps) else {
        return AvcHeaderDetail {
            record: None,
            d4_ub: false,
            d6_oversize: false,
        };
    };
    if sps.len() < 4 {
        return AvcHeaderDetail {
            record: None,
            d4_ub: false,
            d6_oversize: false,
        };
    }

    // R35/D-6: the C's `(uint16_t)` length truncation would corrupt the
    // record — return 0 instead (the spec's required behaviour).
    if sps.len() > u16::MAX as usize || pps.len() > u16::MAX as usize {
        return AvcHeaderDetail {
            record: None,
            d4_ub: false,
            d6_oversize: true,
        };
    }

    // R33: the record (the C's serializer writes; s_wb16/s_wb32 are
    // big-endian, util/serializer.h).
    let mut out = Vec::with_capacity(15 + sps.len() + pps.len());
    out.push(0x01);
    out.extend_from_slice(&sps[1..4]); // sps.len() >= 4 guaranteed above
    out.push(0xff);
    out.push(0xe1);
    out.extend_from_slice(&(sps.len() as u16).to_be_bytes());
    out.extend_from_slice(sps);
    out.push(0x01);
    out.extend_from_slice(&(pps.len() as u16).to_be_bytes());
    out.extend_from_slice(pps);

    // Additional data required for high, high10, high422, high444 profiles
    // (ISO/IEC 14496-15 §5.3.3.1.2; the C's profile_idc = sps[1]).
    let mut d4_ub = false;
    let profile_idc = sps[1];
    if profile_idc == 100 || profile_idc == 110 || profile_idc == 122 || profile_idc == 244 {
        // get_sps_high_params(sps + 1, sps_size - 1, ...)
        let (chroma, luma, chroma2, ub) = get_sps_high_params(&sps[1..]);
        d4_ub = ub;
        out.push(0xfc | chroma); // reserved + chroma_format
        out.push(0xf8 | luma); // reserved + bit_depth_luma_minus8
        out.push(0xf8 | chroma2); // reserved + bit_depth_chroma_minus8
        out.push(0); // numOfSequenceParameterSetExt
    }

    AvcHeaderDetail {
        record: Some(out),
        d4_ub,
        d6_oversize: false,
    }
}

/// [`parse_header_inner`]'s public surface (S-012 R30–R35): `Some(record)`
/// on success, `None` where the C returns 0. See [`parse_header_detail`]
/// for the defect bookkeeping (D-4/D-6).
#[must_use]
pub fn parse_header(data: &[u8]) -> Option<Vec<u8>> {
    parse_header_inner(data).record
}

/// [`parse_header`] with the D-4/D-6 bookkeeping (the differential fuzz
/// target needs to tell "the C is UB here / corrupt here" from "the port
/// diverges"). `record`/`d4_ub`/`d6_oversize` are documented on
/// [`AvcHeaderDetail`].
#[must_use]
pub fn parse_header_detail(data: &[u8]) -> AvcHeaderDetail {
    parse_header_inner(data)
}

/// The three byte strings of [`extract_headers`] (R40): `new` (every NAL
/// that is neither SPS/PPS nor SEI), `header` (SPS and PPS) and `sei`
/// (SEI). Empty outputs are empty vectors (the C leaves them NULL with
/// size 0 — `bfree(NULL)` is legal; the conformance runner prints `-`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AvcHeaders {
    /// Slice NALs and all other non-header types, start codes included.
    pub new: Vec<u8>,
    /// SPS (type 7) and PPS (type 8) NALs, start codes included.
    pub header: Vec<u8>,
    /// SEI (type 6) NALs, start codes included.
    pub sei: Vec<u8>,
}

/// `obs_extract_avc_headers` (S-012 R40; `obs-avc.c:288`) — split an
/// Annex-B access unit into the three byte strings of [`AvcHeaders`].
///
/// For each NAL ([`nal_scan`]) append `data[code_start..nal_end]` (the
/// start code zeros and the `01` included, unchanged) to `header` if
/// `type = hdr & 0x1f` is 7 or 8, to `sei` if 6, else to `new`. Order
/// within each output is input order. Bytes before the first start code
/// are dropped (R06). `nal_ref_idc` and the forbidden bit do not matter
/// for the type (vector `05`: `000000012700…` is a header NAL).
#[must_use]
pub fn extract_headers(data: &[u8]) -> AvcHeaders {
    let mut out = AvcHeaders::default();
    for nal in nal_scan(data) {
        let chunk = nal.code_and_nal(data);
        match data[nal.hdr] & 0x1f {
            t if t == AvcNalType::Sps as u8 || t == AvcNalType::Pps as u8 => {
                out.header.extend_from_slice(chunk);
            }
            t if t == AvcNalType::Sei as u8 => out.sei.extend_from_slice(chunk),
            _ => out.new.extend_from_slice(chunk),
        }
    }
    out
}

/// The converted-packet fields of [`parse_packet`] (S-012 R22) — the
/// `struct encoder_packet` subset the C touches (§3.1: `data`, `size`,
/// `keyframe`, `priority`, `drop_priority`; the other fields are copied
/// wholesale by the C's `*avc_packet = *src` and simply do not exist here).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AvcPacket {
    /// The Annex-B → AVCC conversion (§4.2): per NAL, a big-endian
    /// `u32` length followed by the NAL bytes (start codes removed; an
    /// empty NAL — Q-4 — produces a zero length and no bytes). Always a
    /// fresh allocation, empty-but-non-NULL in spirit when `size == 0`
    /// (the C's refcount prefix of §3.2 is an FFI concern — this is the
    /// payload only, S-012 §9).
    pub data: Vec<u8>,
    /// `true` when any NAL is an IDR (type 5) **or** the source packet was
    /// already a keyframe — Q-6: the flag is only ever raised, never
    /// cleared.
    pub keyframe: bool,
    /// `max(source priority, R20 over all NALs)` (R22; `0..=7` — Q-2).
    pub priority: i32,
    /// The source's `drop_priority` is discarded; `drop_priority =
    /// priority` (R22; vector `04` "drop-priority-is-overwritten" — the C
    /// runner seeds the sentinel `99`).
    pub drop_priority: i32,
}

/// The per-NAL priority of S-012 R20: `nal_ref_idc` (bits 6..5) of the NAL
/// header byte, shifted right by 5 — `0..=7`, the forbidden bit (bit 7)
/// included as value 4 (quirk Q-2, `obs-avc.c:56`
/// `compute_avc_keyframe_priority`: `nal_start[0] >> 5`). Taken from every
/// NAL regardless of type (SPS/PPS have `nal_ref_idc` 3, SEI usually 0).
const fn nal_priority(hdr_byte: u8) -> i32 {
    (hdr_byte >> 5) as i32
}

/// `obs_parse_avc_packet_priority` (S-012 R20–R21; `obs-avc.c:98`) —
/// `max(packet.priority, avc_nal_priority(hdr_byte) for all NALs)`; with no
/// NAL, the packet's priority. The packet is not modified (the port never
/// had one — the source fields are arguments).
///
/// Q-2: a NAL header with bit 7 set yields priority 4..7 (vector `19`:
/// `000001c1aa` → 6, `000001e1aa` → 7, `00000180aa` → 4). R80: empty input
/// → the packet's priority.
#[must_use]
pub fn parse_packet_priority(data: &[u8], priority: i32) -> i32 {
    let mut priority = priority;
    for nal in nal_scan(data) {
        let p = nal_priority(data[nal.hdr]);
        if priority < p {
            priority = p;
        }
    }
    priority
}

/// `obs_parse_avc_packet` (S-012 R22; `obs-avc.c:88`) — convert an
/// Annex-B access unit to the AVCC length-prefixed form (§4.2): `*out =
/// *src`, then `data`/`size` are replaced by the conversion (for each NAL:
/// `be32(nal_end - hdr)` then the NAL bytes), `keyframe` is raised on any
/// IDR (never cleared — Q-6), `priority = max(src.priority, R20 over all
/// NALs)`, `drop_priority = priority` (the source's value is discarded).
///
/// C has no reverse direction (AVCC → Annex-B) — the conversion is one-way
/// by design. The source packet is never modified and its data is not
/// referenced (§3.2). R80: empty input → empty `data`, `keyframe`/`priority`
/// as given.
///
/// The C's `(uint32_t)nal_size` length cast truncates NALs above 4 GiB
/// (unreachable for real streams); the port's `as u32` wraps identically.
#[must_use]
pub fn parse_packet(data: &[u8], keyframe: bool, priority: i32) -> AvcPacket {
    let mut out = AvcPacket {
        data: Vec::new(),
        keyframe,
        priority,
        drop_priority: priority,
    };
    for nal in nal_scan(data) {
        let hdr_byte = data[nal.hdr];
        // compute_avc_keyframe_priority (obs-avc.c:56).
        if hdr_byte & 0x1f == AvcNalType::SliceIdr as u8 {
            out.keyframe = true; // Q-6: raised, never cleared.
        }
        let p = nal_priority(hdr_byte);
        if out.priority < p {
            out.priority = p;
        }
        // serialize_avc_data (obs-avc.c:66): be32 length + NAL bytes.
        let nal_bytes = nal.nal(data);
        out.data
            .extend_from_slice(&(nal_bytes.len() as u32).to_be_bytes());
        out.data.extend_from_slice(nal_bytes);
    }
    // obs_parse_avc_packet: avc_packet->drop_priority = avc_packet->priority.
    out.drop_priority = out.priority;
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nal_type_enum_values() {
        // libobs/obs-avc.h: UNKNOWN=0 .. FILLER=12.
        assert_eq!(AvcNalType::Unknown as u8, 0);
        assert_eq!(AvcNalType::Slice as u8, 1);
        assert_eq!(AvcNalType::SliceIdr as u8, 5);
        assert_eq!(AvcNalType::Sei as u8, 6);
        assert_eq!(AvcNalType::Sps as u8, 7);
        assert_eq!(AvcNalType::Pps as u8, 8);
        assert_eq!(AvcNalType::Aud as u8, 9);
        assert_eq!(AvcNalType::Filler as u8, 12);
        // The type of a header byte is `byte & 0x1f` — nal_ref_idc and the
        // forbidden bit do not matter (vectors 03/05).
        assert_eq!(AvcNalType::from_nal_byte(0x65), Some(AvcNalType::SliceIdr));
        assert_eq!(AvcNalType::from_nal_byte(0x25), Some(AvcNalType::SliceIdr));
        assert_eq!(AvcNalType::from_nal_byte(0xe5), Some(AvcNalType::SliceIdr));
        assert_eq!(AvcNalType::from_nal_byte(0x05), Some(AvcNalType::SliceIdr));
        assert_eq!(AvcNalType::from_nal_byte(0xc1), Some(AvcNalType::Slice));
        assert_eq!(AvcNalType::from_nal_byte(0x27), Some(AvcNalType::Sps));
        assert_eq!(AvcNalType::from_nal_byte(0x48), Some(AvcNalType::Pps));
        // 10, 11, 13..=31 are unassigned in H.264.
        assert_eq!(AvcNalType::from_nal_byte(0x0a), None);
        assert_eq!(AvcNalType::from_nal_byte(0x1f), None);
    }

    #[test]
    fn r10_keyframe_vector03_cases() {
        // The vector-03 expectations (C-generated), re-derived here.
        assert!(!keyframe(&[]));
        assert!(keyframe(&[0x00, 0x00, 0x01, 0x65, 0xaa, 0xbb]));
        assert!(keyframe(&[0x00, 0x00, 0x00, 0x01, 0x65, 0xaa, 0xbb]));
        assert!(!keyframe(&[0x00, 0x00, 0x01, 0x41, 0xaa, 0xbb]));
        assert!(!keyframe(&[0x00, 0x00, 0x00, 0x01, 0x41, 0xaa, 0xbb]));
        // nal_ref_idc ignored (vector 03 "nal-ref-idc-is-ignored").
        for hdr in [0x25u8, 0x05, 0x65, 0xe5] {
            assert!(
                keyframe(&[0x00, 0x00, 0x01, hdr, 0xaa, 0xbb]),
                "hdr={hdr:#04x}"
            );
        }
        // forbidden bit ignored (vector 03: 000001c1aabb -> 0).
        assert!(!keyframe(&[0x00, 0x00, 0x01, 0xc1, 0xaa, 0xbb]));
        // first slice wins (vector 03 "first-slice-wins").
        assert!(!keyframe(&[
            0x00, 0x00, 0x01, 0x41, 0x9a, 0x24, 0xc1, 0x00, 0x00, 0x01, 0x65, 0x88
        ]));
        assert!(keyframe(&[
            0x00, 0x00, 0x01, 0x65, 0x88, 0x00, 0x00, 0x01, 0x41, 0x9a, 0x24, 0xc1
        ]));
        // other types are skipped (vector 03 "other-types-are-skipped"):
        // AUD(9) then an unassigned type (0x0a) -> no slice -> false.
        assert!(!keyframe(&[
            0x00, 0x00, 0x01, 0x09, 0x10, 0x00, 0x00, 0x01, 0x0a
        ]));
        assert!(!keyframe(&[0x00, 0x00, 0x01, 0x00, 0x00, 0x01, 0x09, 0x10]));
        // slice types 2/3/4 are skipped too; the IDR after them wins.
        assert!(keyframe(&[
            0x00, 0x00, 0x00, 0x01, 0x42, 0x22, 0x00, 0x00, 0x00, 0x01, 0x43, 0x22, 0x00, 0x00,
            0x00, 0x01, 0x44, 0x22, 0x00, 0x00, 0x00, 0x01, 0x65, 0x88
        ]));
    }

    #[test]
    fn r10_keyframe_no_slice() {
        // vector 03 "no-slice-at-all": parameter sets only.
        assert!(!keyframe(&[
            0x67, 0x42, 0xc0, 0x1e, 0xd9, 0x00, 0xa0, 0x47, 0xfe, 0x88
        ]));
        assert!(!keyframe(&[
            0x00, 0x00, 0x00, 0x01, 0x67, 0x4d, 0x00, 0x28, 0x00, 0x00, 0x00, 0x01, 0x68, 0xee,
            0x3c, 0x80
        ]));
        // vector 03 "garbage-before-start-code".
        assert!(keyframe(&[0xff, 0xee, 0x00, 0x00, 0x01, 0x65, 0xaa]));
        assert!(!keyframe(&[0xff, 0xee, 0x65, 0x00]));
        // vector 03 "no-start-code".
        assert!(!keyframe(&[0x65, 0xaa, 0xbb]));
        assert!(!keyframe(&[0x65, 0x88, 0x84, 0x00, 0x21, 0xff, 0xe0]));
    }

    #[test]
    fn r10_keyframe_truncated() {
        // vector 03 "truncated".
        assert!(!keyframe(&[0x00, 0x00, 0x01]));
        assert!(keyframe(&[0x00, 0x00, 0x01, 0x65]));
        assert!(keyframe(&[0x00, 0x00, 0x01, 0x65, 0x00]));
        assert!(!keyframe(&[0x00, 0x00]));
        assert!(!keyframe(&[0x00]));
        assert!(!keyframe(&[0x00, 0x00, 0x00, 0x00, 0x00]));
        // `00 00 01` then zeros then `00 00 01 65`: the empty NAL at the
        // first code is skipped (type 0), the IDR wins.
        assert!(keyframe(&[
            0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x00, 0x01, 0x65
        ]));
        assert!(keyframe(&[
            0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x65, 0xaa
        ]));
    }

    #[test]
    fn nal_scan_ranges() {
        // R02 fold: a 4-byte start code folds in exactly one leading zero —
        // code_start points at it, and the bytes before are dropped (R06).
        let d = [0xaa, 0x00, 0x00, 0x00, 0x01, 0x65, 0x88];
        let nals: Vec<NalRange> = nal_scan(&d).collect();
        assert_eq!(nals.len(), 1);
        assert_eq!(nals[0].code_start, 1);
        assert_eq!(nals[0].hdr, 5);
        assert_eq!(nals[0].nal_end, 7);
        assert_eq!(
            nals[0].code_and_nal(&d),
            &[0x00, 0x00, 0x00, 0x01, 0x65, 0x88]
        );
        assert_eq!(nals[0].nal(&d), &[0x65, 0x88]);

        // R07: trailing zeros belong to the last NAL; a start code in the
        // last three bytes is not found (Q-1) — its bytes stay in the NAL.
        let d = [0x00, 0x00, 0x01, 0x65, 0xaa, 0x00, 0x00];
        let nals: Vec<NalRange> = nal_scan(&d).collect();
        assert_eq!(nals.len(), 1);
        assert_eq!(nals[0].nal(&d), &[0x65, 0xaa, 0x00, 0x00]);

        // Q-4: adjacent start codes emit a zero-length NAL whose "header
        // byte" is the first byte of the next start code (R07).
        let d = [0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x41, 0x88];
        let nals: Vec<NalRange> = nal_scan(&d).collect();
        assert_eq!(nals.len(), 2);
        assert_eq!(nals[0].code_start, 0);
        assert_eq!(nals[0].hdr, 4);
        assert_eq!(nals[0].nal_end, 4); // empty
        assert_eq!(nals[0].nal(&d), &[]);
        assert_eq!(d[nals[0].hdr], 0x00); // the next start code's first byte
        assert_eq!(nals[1].code_start, 4);
        assert_eq!(nals[1].hdr, 8);
        assert_eq!(nals[1].nal(&d), &[0x41, 0x88]);

        // R06: no start code -> no NAL; trailing zeros alone -> no NAL.
        assert_eq!(nal_scan(&[0xaa, 0xbb]).count(), 0);
        assert_eq!(nal_scan(&[0x00, 0x00, 0x01]).count(), 0);
        assert_eq!(nal_scan(&[0x00, 0x00, 0x00]).count(), 0);
        assert_eq!(nal_scan(&[]).count(), 0);
    }

    // ---- P2-18.2: parse_header (R30-R35) + extract_headers (R40) ----

    fn hex(s: &str) -> Vec<u8> {
        assert!(s.len().is_multiple_of(2), "hex string of odd length: {s:?}");
        (0..s.len() / 2)
            .map(|i| u8::from_str_radix(&s[2 * i..2 * i + 2], 16).expect("valid hex"))
            .collect()
    }

    /// The vector-06 SPS/PPS buffers (C-generated conformance vectors).
    struct V06 {
        sps_base: Vec<u8>,
        pps: Vec<u8>,
        sps_main: Vec<u8>,
        sps_high: Vec<u8>,
        sps_high10: Vec<u8>,
        sps_high422: Vec<u8>,
        sps_high444: Vec<u8>,
    }

    fn v06() -> V06 {
        V06 {
            sps_base: hex("6742c01ed900a047fe88"),
            pps: hex("68ce3c80"),
            sps_main: hex("674d4028a6808044"),
            sps_high: hex("6764001facd9405005bb016a020202800000030080000019078c18cb"),
            sps_high10: hex("676e001ea6c0"),
            sps_high422: hex("677a001ebc00"),
            sps_high444: hex("67f4002890d8"),
        }
    }

    fn au(sps: &[u8], pps: &[u8]) -> Vec<u8> {
        let mut v = vec![0x00, 0x00, 0x00, 0x01];
        v.extend_from_slice(sps);
        v.extend_from_slice(&[0x00, 0x00, 0x00, 0x01]);
        v.extend_from_slice(pps);
        v
    }

    #[test]
    fn r30_short_input_returns_none() {
        // vector 07 "short-input": n <= 6 -> 0, output untouched.
        assert_eq!(parse_header(&[]), None);
        assert_eq!(parse_header(&[0x00]), None);
        assert_eq!(parse_header(&hex("000001674d")), None);
        assert_eq!(parse_header(&hex("00000001674d")), None);
    }

    #[test]
    fn r31_q5_already_a_record_is_copied() {
        // vector 07 "already-a-record-is-copied" + Q-5 forms.
        let record = hex("014d0028ffe10004674d002801000468ee3c80");
        assert_eq!(parse_header(&record), Some(record.clone()));
        let aabb = hex("aabbccddeeff00");
        assert_eq!(parse_header(&aabb), Some(aabb.clone()));
        let plain = hex("0001020304050607");
        assert_eq!(parse_header(&plain), Some(plain.clone()));
        // Q-5: `00 00 00 00 01` at offset 0 IS a start code (the 4-byte
        // form); `aa 00 00 00 01` is not (the test is only at offset 0).
        let v = v06();
        let (sps_base, pps) = (v.sps_base.clone(), v.pps.clone());
        let five_byte = [vec![0x00, 0x00, 0x00, 0x00, 0x01], sps_base.clone()].concat();
        // 5-byte form: data[2] = 0, data[3] = 0 -> not a start code -> copy.
        assert_eq!(parse_header(&five_byte), Some(five_byte.clone()));
        let aa_prefix = [vec![0xaa], au(&sps_base, &pps)].concat();
        assert_eq!(parse_header(&aa_prefix), Some(aa_prefix.clone()));
    }

    #[test]
    fn r32_r33_baseline_record() {
        // vector 06 "baseline" (the spec §4.3 worked example).
        let v = v06();
        let (sps_base, pps) = (v.sps_base, v.pps);
        assert_eq!(
            parse_header(&au(&sps_base, &pps)),
            Some(hex("0142c01effe1000a6742c01ed900a047fe8801000468ce3c80"))
        );
        // "main-and-three-byte-start-codes" (3-byte codes work too).
        let sps_main = v06().sps_main;
        let mut input = vec![0x00, 0x00, 0x01];
        input.extend_from_slice(&sps_main);
        input.extend_from_slice(&[0x00, 0x00, 0x01]);
        input.extend_from_slice(&pps);
        assert_eq!(
            parse_header(&input),
            Some(hex("014d4028ffe10008674d4028a680804401000468ce3c80"))
        );
        // "pps-first" + "other-nals-are-ignored": order/type independent.
        let mut pps_first = vec![0x00, 0x00, 0x00, 0x01];
        pps_first.extend_from_slice(&pps);
        pps_first.extend_from_slice(&[0x00, 0x00, 0x00, 0x01]);
        pps_first.extend_from_slice(&sps_base);
        assert_eq!(parse_header(&pps_first), parse_header(&au(&sps_base, &pps)));
        let mut with_others = vec![0x00, 0x00, 0x00, 0x01, 0x09, 0x10];
        with_others.extend_from_slice(&[0x00, 0x00, 0x00, 0x01, 0x06, 0x05]);
        with_others.extend_from_slice(&au(&sps_base, &pps));
        with_others.extend_from_slice(&[0x00, 0x00, 0x00, 0x01, 0x65, 0x88]);
        assert_eq!(
            parse_header(&with_others),
            parse_header(&au(&sps_base, &pps))
        );
    }

    #[test]
    fn r32_high_profile_records() {
        // vector 06: profile 100 with EPB bytes / high10 / high422 / high444.
        let v = v06();
        let (pps, sps_high, sps_high10, sps_high422, sps_high444) = (
            v.pps,
            v.sps_high,
            v.sps_high10,
            v.sps_high422,
            v.sps_high444,
        );
        let sps_high_rec = "0164001fffe1001c6764001facd9405005bb016a020202800000030080000019078c18cb01000468ce3c80fdf8f800";
        assert_eq!(parse_header(&au(&sps_high, &pps)), Some(hex(sps_high_rec)));
        assert_eq!(
            parse_header(&au(&sps_high10, &pps)),
            Some(hex("016e001effe10006676e001ea6c001000468ce3c80fdfafa00"))
        );
        assert_eq!(
            parse_header(&au(&sps_high422, &pps)),
            Some(hex("017a001effe10006677a001ebc0001000468ce3c80fef8f800"))
        );
        assert_eq!(
            parse_header(&au(&sps_high444, &pps)),
            Some(hex("01f40028ffe1000667f4002890d801000468ce3c80fffafa00"))
        );
    }

    #[test]
    fn r32_epb_handling_in_the_sps_fields() {
        // vector 06: an EPB inside the profile-level bytes is stripped
        // (00 00 03 -> 00 00); a bare 03 (not behind 00 00) is kept.
        let pps = hex("68ce3c80");
        let sps_ep = hex("6764000003acd9");
        assert_eq!(
            parse_header(&au(&sps_ep, &pps)),
            Some(hex("01640000ffe100076764000003acd901000468ce3c80fdf8f800"))
        );
        let sps_ep2 = hex("6764001f0300acd9");
        assert_eq!(
            parse_header(&au(&sps_ep2, &pps)),
            Some(hex(
                "0164001fffe100086764001f0300acd901000468ce3c80fdf8f800"
            ))
        );
    }

    #[test]
    fn r32_last_sps_pps_win_and_sizes() {
        // vector 06 "last-sps-and-last-pps-win".
        let pps = v06().pps;
        let mut input = vec![0x00, 0x00, 0x00, 0x01];
        input.extend_from_slice(&hex("6742c01ed900a047fe88"));
        input.extend_from_slice(&[0x00, 0x00, 0x00, 0x01]);
        input.extend_from_slice(&pps);
        input.extend_from_slice(&[0x00, 0x00, 0x00, 0x01]);
        input.extend_from_slice(&hex("674d0029a680"));
        input.extend_from_slice(&[0x00, 0x00, 0x00, 0x01]);
        input.extend_from_slice(&hex("68aabb"));
        assert_eq!(
            parse_header(&input),
            Some(hex("014d0029ffe10006674d0029a68001000368aabb"))
        );
        // "minimal-sps-of-4-bytes-and-1-byte-pps" (no minimum on the PPS).
        assert_eq!(
            parse_header(&au(&hex("67420020"), &hex("68"))),
            Some(hex("01420020ffe100046742002001000168"))
        );
        // vector 07 "trailing-zero-bytes-are-part-of-the-nal" (R07).
        let trailing = hex("000000016742c01e0000000168ce3c800000");
        assert_eq!(
            parse_header(&trailing),
            Some(hex("0142c01effe100046742c01e01000668ce3c800000"))
        );
    }

    #[test]
    fn r32_missing_parameter_sets_return_none() {
        // vector 07.
        assert_eq!(parse_header(&hex("00000167420020")), None); // no PPS
        let pps = hex("68ce3c80");
        assert_eq!(parse_header(&au(&hex("674d00"), &pps)), None); // SPS < 4
        assert_eq!(
            parse_header(
                &[
                    vec![0, 0, 0, 1],
                    pps.clone(),
                    vec![0, 0, 0, 1],
                    hex("6588840021")
                ]
                .concat()
            ),
            None
        ); // no SPS
        assert_eq!(
            parse_header(
                &[
                    vec![0, 0, 0, 1],
                    hex("6742c01ed900a047fe88"),
                    vec![0, 0, 0, 1],
                    hex("6588840021")
                ]
                .concat()
            ),
            None
        ); // no PPS after a valid SPS
        // vector 07 "sps-exactly-four" + "nal-type-decides-not-ref-idc".
        assert_eq!(
            parse_header(&au(&hex("674d0028"), &pps)),
            Some(hex("014d0028ffe10004674d002801000468ce3c80"))
        );
        assert_eq!(
            parse_header(&hex("00000001274d0028a60000000148ce3c80")),
            Some(hex("014d0028ffe10005274d0028a601000448ce3c80"))
        );
        // vector 07 "high-profile-sps-with-exactly-the-fields-it-needs".
        assert_eq!(
            parse_header(&hex("000000016764001fac0000000168ce")),
            Some(hex("0164001fffe100056764001fac01000268cefdf8f800"))
        );
    }

    #[test]
    fn d4_high_profile_zero_bits_do_not_crash() {
        // vector 16 (D-4): `ue()` on exhausted data / 32 zero bits — the C
        // evaluates `1 << 32` (UB); the port pins the x86-64 result (the
        // fields read 0) with the same output length, and flags the UB.
        let pps = hex("68ce3c80");
        let detail = parse_header_detail(&au(&hex("6764001f"), &pps));
        assert!(detail.d4_ub);
        assert!(!detail.d6_oversize);
        assert_eq!(
            detail.record,
            Some(hex("0164001fffe100046764001f01000468ce3c80fcf8f800"))
        );
        let detail = parse_header_detail(
            &[
                vec![0, 0, 0, 1],
                hex("6764001f"),
                vec![0, 0, 0, 0, 0x80],
                vec![0, 0, 0, 1],
                pps,
            ]
            .concat(),
        );
        assert!(detail.d4_ub);
        assert_eq!(
            detail.record,
            Some(hex(
                "0164001fffe100096764001f000000008001000468ce3c80fcf8f800"
            ))
        );
        // A non-high profile never touches the bit reader: no UB flag.
        let detail = parse_header_detail(&au(&hex("6742c01e"), &v06().pps));
        assert!(!detail.d4_ub);
    }

    #[test]
    fn d6_oversize_parameter_sets_return_none() {
        // D-6 (S-012 R35, no vector — the spec: "MAY be tested by the
        // implementer"): an SPS/PPS > 65535 bytes must NOT produce the
        // C's corrupt record (truncated 16-bit length + full NAL).
        let big = [vec![0x67, 0x42, 0x00, 0x20], vec![0xa5; 65536 - 4]].concat();
        assert_eq!(big.len(), 65536);
        let detail = parse_header_detail(&au(&big, &hex("68")));
        assert!(detail.d6_oversize);
        assert_eq!(detail.record, None);
        // Exactly 65535 bytes is fine (the C's truncation starts at 65536).
        let ok = [vec![0x67, 0x42, 0x00, 0x20], vec![0xa5; 65535 - 4]].concat();
        let detail = parse_header_detail(&au(&ok, &hex("68")));
        assert!(!detail.d6_oversize);
        let rec = detail.record.unwrap();
        // Record layout (§4.3): 01 | profile[3] | ff e1 | be16(len sps) | …
        assert_eq!(&rec[6..8], &[0xff, 0xff]); // be16(65535)
        assert_eq!(rec.len(), 11 + 65535 + 1);
        // An oversize PPS too.
        let detail = parse_header_detail(&au(
            &hex("67420020"),
            &[vec![0x68], vec![0xa5; 65535]].concat(),
        ));
        assert!(detail.d6_oversize);
        assert_eq!(detail.record, None);
    }

    #[test]
    fn r40_extract_vector05_cases() {
        let sps = hex("6742c01ed900a047fe88");
        let pps = hex("68ce3c80");
        let sei = hex("06050a0102030405");
        let idr = hex("6588840021ffe0");
        let nidr = hex("419a24c1");
        let aud = hex("0910");
        let sc4 = || vec![0x00, 0x00, 0x00, 0x01];
        let sc3 = || vec![0x00, 0x00, 0x01];
        let sc = |nals: Vec<Vec<u8>>| -> Vec<u8> {
            let mut v = Vec::new();
            for nal in nals {
                v.extend_from_slice(&nal);
            }
            v
        };

        // "idr-access-unit".
        let out = extract_headers(&sc(vec![
            sc4(),
            aud.clone(),
            sc4(),
            sps.clone(),
            sc4(),
            pps.clone(),
            sc4(),
            sei.clone(),
            sc4(),
            idr.clone(),
        ]));
        assert_eq!(out.new, sc(vec![sc4(), aud.clone(), sc4(), idr.clone()]));
        assert_eq!(out.header, sc(vec![sc4(), sps.clone(), sc4(), pps.clone()]));
        assert_eq!(out.sei, sc(vec![sc4(), sei.clone()]));

        // "p-access-unit": no header NALs -> empty header (the C prints `-`).
        let out = extract_headers(&sc(vec![
            sc4(),
            aud,
            sc4(),
            sei.clone(),
            sc4(),
            nidr.clone(),
        ]));
        assert!(out.header.is_empty());
        assert_eq!(out.sei, sc(vec![sc4(), sei.clone()]));

        // "three-byte-start-codes": the chunk copies the start code as
        // found (zeros included, R02).
        let out = extract_headers(&sc(vec![
            sc3(),
            sps.clone(),
            sc3(),
            pps.clone(),
            sc3(),
            sei.clone(),
            sc3(),
            idr.clone(),
        ]));
        assert_eq!(out.header, sc(vec![sc3(), sps.clone(), sc3(), pps.clone()]));
        assert_eq!(out.sei, sc(vec![sc3(), sei.clone()]));
        assert_eq!(out.new, sc(vec![sc3(), idr.clone()]));

        // "order-is-preserved-inside-each-output".
        let out = extract_headers(&sc(vec![
            sc4(),
            pps.clone(),
            sc4(),
            sps.clone(),
            sc4(),
            nidr.clone(),
            sc4(),
            sei.clone(),
            sc4(),
            idr.clone(),
            sc4(),
            sei.clone(),
            sc4(),
            pps.clone(),
        ]));
        assert_eq!(
            out.header,
            sc(vec![sc4(), pps.clone(), sc4(), sps.clone(), sc4(), pps])
        );
        assert_eq!(out.sei, sc(vec![sc4(), sei.clone(), sc4(), sei]));
        assert_eq!(out.new, sc(vec![sc4(), nidr, sc4(), idr]));

        // "nal-ref-idc-and-forbidden-bit-do-not-matter-for-the-type".
        let out = extract_headers(&hex("00000001270000000001680000000001060000000001e5"));
        assert_eq!(out.header, hex("000000012700000000016800"));
        assert_eq!(out.sei, hex("000000010600"));
        assert_eq!(out.new, hex("00000001e5"));
        let out = extract_headers(&hex("0000000167aa0000000147bb"));
        assert_eq!(out.header, hex("0000000167aa0000000147bb"));
        assert!(out.new.is_empty() && out.sei.is_empty());

        // "garbage-before-the-first-start-code-is-dropped" (R06).
        let out = extract_headers(&hex("ffee00000165aa"));
        assert_eq!(out.new, hex("00000165aa"));

        // "no-start-code" / "empty".
        let out = extract_headers(&hex("aabbcc"));
        assert!(out.new.is_empty() && out.header.is_empty() && out.sei.is_empty());
        let out = extract_headers(&[]);
        assert!(out.new.is_empty() && out.header.is_empty() && out.sei.is_empty());

        // "extra-zero-bytes-before-the-start-code": the R02 fold.
        let out = extract_headers(&hex("0000000000016588"));
        assert_eq!(out.new, hex("000000016588"));
        let out = extract_headers(&hex("000000000000000165aa0000000000000141bb"));
        assert_eq!(out.new, hex("0000000165aa0000000000000141bb"));

        // "trailing-zero-bytes-belong-to-the-last-nal" (R07) +
        // "trailing-start-code-at-the-end-is-not-seen" (Q-1).
        let out = extract_headers(&hex("0000000165aa0000"));
        assert_eq!(out.new, hex("0000000165aa0000"));
        let out = extract_headers(&hex("0000000165aa00"));
        assert_eq!(out.new, hex("0000000165aa00"));
        let out = extract_headers(&hex("0000000165aa00000001"));
        assert_eq!(out.new, hex("0000000165aa00000001"));
        let out = extract_headers(&hex("0000000165aa000001"));
        assert_eq!(out.new, hex("0000000165aa000001"));
        let out = extract_headers(&hex("0000000165aa0000000141"));
        assert_eq!(out.new, hex("0000000165aa0000000141"));

        // "empty-nal-between-start-codes" (Q-4).
        let out = extract_headers(&hex("00000001000000014188"));
        assert_eq!(out.new, hex("00000001000000014188"));
        let out = extract_headers(&hex("0000000100000001"));
        assert_eq!(out.new, hex("0000000100000001"));

        // "header-only-bytes".
        let out = extract_headers(&hex("000001"));
        assert!(out.new.is_empty() && out.header.is_empty() && out.sei.is_empty());
        let out = extract_headers(&hex("00000167"));
        assert_eq!(out.header, hex("00000167"));
        let out = extract_headers(&hex("0000016700"));
        assert_eq!(out.header, hex("0000016700"));
    }

    // ---- P2-18.3: parse_packet (R22) + parse_packet_priority (R20-R21) ----

    #[test]
    fn r21_priority_by_nal_ref_idc() {
        // vector 04 "priority-by-nal-ref-idc" + the Q-2 forms of vector 19.
        assert_eq!(parse_packet_priority(&hex("0000000165aa"), 0), 3);
        assert_eq!(parse_packet_priority(&hex("0000000141aa"), 0), 2);
        assert_eq!(parse_packet_priority(&hex("0000000121aa"), 0), 1);
        assert_eq!(parse_packet_priority(&hex("0000000101aa"), 0), 0);
        assert_eq!(parse_packet_priority(&hex("00000001e5aa"), 0), 7);
        // Q-2: the forbidden bit (bit 7) raises the value to 4..7.
        assert_eq!(parse_packet_priority(&hex("000001c1aa"), 0), 6);
        assert_eq!(parse_packet_priority(&hex("000001e1aa"), 0), 7);
        assert_eq!(parse_packet_priority(&hex("00000180aa"), 0), 4);
        assert_eq!(parse_packet_priority(&hex("000001ffaa"), 0), 7);
        // vector 19 "priority-from-parameter-sets": every NAL type counts.
        assert_eq!(parse_packet_priority(&hex("0000000167420020"), 0), 3); // SPS
        assert_eq!(parse_packet_priority(&hex("000000010910"), 0), 0); // AUD
        assert_eq!(parse_packet_priority(&hex("00000001060102"), 0), 0); // SEI
    }

    #[test]
    fn r21_priority_max_over_nals_and_initial() {
        // vector 04 "priority-uses-max-over-all-nals" +
        // "initial-priority-is-kept-when-higher".
        let au = hex(
            "000000010910000000016742c01ed900a047fe880000000168ce3c800000000106050a0102030405000000016588840021ffe0",
        );
        assert_eq!(parse_packet_priority(&au, 0), 3);
        let au_p = hex("0000000109100000000106050a0102030405000000010122");
        assert_eq!(parse_packet_priority(&au_p, 0), 0);
        let au_p2 = hex("00000001012200000001419a24c1");
        assert_eq!(parse_packet_priority(&au_p2, 0), 2);
        assert_eq!(parse_packet_priority(&au_p, 0), 0);
        assert_eq!(parse_packet_priority(&au_p, 1), 1);
        assert_eq!(parse_packet_priority(&au_p, 3), 3);
        assert_eq!(parse_packet_priority(&au, 1), 3);
        assert_eq!(parse_packet_priority(&au, 3), 3);
        assert_eq!(parse_packet_priority(&au_p, 9), 9);
        // vector 04 "empty-and-garbage" + R80.
        assert_eq!(parse_packet_priority(&[], 0), 0);
        assert_eq!(parse_packet_priority(&[], 2), 2);
        assert_eq!(parse_packet_priority(&hex("aabbcc"), 1), 1);
        assert_eq!(parse_packet_priority(&hex("000001"), 1), 1);
        // vector 19 "empty-nal": the zero-length NAL's priority byte is the
        // first byte of the next start code (Q-4) -> 0; the AUD keeps 0.
        assert_eq!(parse_packet_priority(&hex("00000001000000010910"), 0), 0);
    }

    #[test]
    fn r22_packet_vector04_cases() {
        // vector 04 "packet-idr": the full access unit.
        let au = hex(
            "000000010910000000016742c01ed900a047fe880000000168ce3c800000000106050a0102030405000000016588840021ffe0",
        );
        let expected = hex(
            "0000000209100000000a6742c01ed900a047fe880000000468ce3c800000000806050a0102030405000000076588840021ffe0",
        );
        for (kf, pri) in [(false, 0), (false, 1), (true, 3)] {
            let out = parse_packet(&au, kf, pri);
            assert_eq!(out.data, expected);
            assert!(out.keyframe); // the IDR raises it
            assert_eq!(out.priority, 3);
            assert_eq!(out.drop_priority, 3);
        }
        // vector 04 "packet-non-idr".
        let au_p = hex("0000000109100000000106050a0102030405000000010122");
        let expected_p = hex("0000000209100000000806050a0102030405000000020122");
        let out = parse_packet(&au_p, false, 0);
        assert_eq!(out.data, expected_p);
        assert!(!out.keyframe);
        assert_eq!(out.priority, 0);
        let out = parse_packet(&au_p, false, 2);
        assert_eq!(out.priority, 2);
        // Q-6: the source keyframe flag is only ever raised.
        let out = parse_packet(&au_p, true, 0);
        assert!(out.keyframe);
        assert_eq!(out.priority, 0);
        let au_p2 = hex("00000001012200000001419a24c1");
        let out = parse_packet(&au_p2, false, 0);
        assert_eq!(out.data, hex("00000002012200000004419a24c1"));
        assert_eq!(out.priority, 2);
        // vector 04 "keyframe-flag-is-sticky" + "drop-priority-is-overwritten".
        let out = parse_packet(&hex("0000000141aa"), false, 0);
        assert_eq!(out.data, hex("0000000241aa"));
        assert!(!out.keyframe);
        assert_eq!(out.priority, 2); // 0x41 >> 5
        let out = parse_packet(&hex("0000000141aa"), true, 0);
        assert!(out.keyframe);
        assert_eq!(out.drop_priority, 2);
        let out = parse_packet(&hex("0000000121aa"), false, 0);
        assert_eq!(out.priority, 1);
        assert_eq!(out.drop_priority, 1); // the sentinel 99 never survives
    }

    #[test]
    fn r22_packet_start_code_forms_and_empty() {
        // vector 04 "start-code-forms".
        for input in [
            "000001419a24",
            "00000001419a24",
            "000001419a24000001419a25",
            "00000001419a2400000001419a25",
        ] {
            let out = parse_packet(&hex(input), false, 0);
            assert_eq!(out.priority, 2);
            assert!(!out.keyframe);
        }
        assert_eq!(
            parse_packet(&hex("000001419a24"), false, 0).data,
            hex("00000003419a24")
        );
        assert_eq!(
            parse_packet(&hex("000001419a24000001419a25"), false, 0).data,
            hex("00000003419a2400000003419a25")
        );
        // vector 04 "empty-and-no-nal" + R80.
        for (input, kf, pri) in [
            ("", false, 0),
            ("", true, 3),
            ("aabbcc", false, 0),
            ("000001", false, 0),
            ("0000", false, 0),
        ] {
            let out = parse_packet(&hex(input), kf, pri);
            assert!(out.data.is_empty(), "input={input:?}");
            assert_eq!(out.keyframe, kf);
            assert_eq!(out.priority, pri);
            assert_eq!(out.drop_priority, pri);
        }
    }

    #[test]
    fn r22_packet_trailing_zeros_and_q4() {
        // vector 04 "trailing-zeros-and-start-code-at-end" (R07 + Q-1).
        let out = parse_packet(&hex("0000000165aa0000"), false, 0);
        assert_eq!(out.data, hex("0000000465aa0000"));
        assert!(out.keyframe);
        assert_eq!(out.priority, 3);
        let out = parse_packet(&hex("0000000165aa00000001"), false, 0);
        assert_eq!(out.data, hex("0000000665aa00000001"));
        let out = parse_packet(&hex("0000000165aa000001"), false, 0);
        assert_eq!(out.data, hex("0000000565aa000001"));
        // vector 04 "single-byte-nal".
        let out = parse_packet(&hex("0000000165aa00000001419a"), false, 0);
        assert_eq!(out.data, hex("0000000265aa00000002419a"));
        assert_eq!(out.priority, 3);
        let out = parse_packet(&hex("000000016500000001419a"), false, 0);
        assert_eq!(out.data, hex("000000016500000002419a"));
        // vector 19 "empty-nal" (Q-4): adjacent start codes emit a
        // zero-length record; the priority byte comes from the next start
        // code's first byte.
        let out = parse_packet(&hex("00000001000000014188"), false, 0);
        assert_eq!(out.data, hex("00000000000000024188"));
        assert_eq!(out.data.len(), 10);
        assert_eq!(out.priority, 2);
        assert!(!out.keyframe);
        let out = parse_packet(&hex("0000000100000001"), false, 0);
        assert_eq!(out.data, hex("0000000400000001"));
        assert_eq!(out.priority, 0);
        // vector 19 "forbidden-bit-raises-priority" (Q-2) on the packet.
        let out = parse_packet(&hex("000001e1aa"), false, 0);
        assert_eq!(out.data, hex("00000002e1aa"));
        assert_eq!(out.priority, 7);
        assert_eq!(out.drop_priority, 7);
    }

    #[test]
    fn r22_packet_large_nal() {
        // vector 04 "large-nal": `rep big 150 abcd` after an IDR header.
        let mut input = vec![0x00, 0x00, 0x00, 0x01, 0x65];
        for _ in 0..150 {
            input.extend_from_slice(&[0xab, 0xcd]);
        }
        let out = parse_packet(&input, false, 0);
        let mut expected = vec![0x00, 0x00, 0x01, 0x2d, 0x65]; // be32(301) + the NAL
        for _ in 0..150 {
            expected.extend_from_slice(&[0xab, 0xcd]);
        }
        assert_eq!(out.data, expected);
        assert_eq!(out.data.len(), 305);
        assert!(out.keyframe);
        assert_eq!(out.priority, 3);
    }
}
