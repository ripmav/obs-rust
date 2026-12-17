//! S-012 §5.4 — HEVC (H.265) NAL helpers, ported from
//! `libobs/obs-hevc.c` (202 lines) + `libobs/obs-hevc.h` (81 lines).
//!
//! Landed in P2-19: [`keyframe`] + the [`HevcNalType`] constants
//! (P2-19.2, R50/R51), the priority probe [`parse_packet_priority`] and
//! the Annex-B → length-prefixed conversion [`parse_packet`] (P2-19.2,
//! R52/R53), and the access-unit splitter [`extract_headers`] (P2-19.1,
//! R54).
//!
//! The NAL type of HEVC is extracted from the **first of the two** NAL
//! header bytes: `t = (hdr_byte & 0x7f) >> 1` — bits 6..1 (the forbidden
//! bit 7 is masked off and the second header byte — layer/temporal id —
//! is never read; §5.4). The NAL iteration itself is the shared §5.2 one
//! ([`crate::avc::nal_scan`] — the C `obs-hevc.c` opens every function
//! with the same `obs_nal_find_startcode` + zero-skip loop as
//! `obs-avc.c`, so the iteration is codec-agnostic).
//!
//! Allocation divergence (S-012 §3.2/R35, spec §9): as in [`crate::avc`],
//! the C hands its results back as `bmalloc` blocks — [`parse_packet`]
//! hides an 8-byte refcount prefix in front of the returned pointer (the
//! `obs_encoder_packet_ref/release` contract) and [`extract_headers`]
//! leaves empty outputs NULL with size 0. The pure-Rust API hands back
//! owned [`Vec<u8>`] instead; an FFI layer reproducing the C contract
//! lives outside this crate (S-001 `bmalloc` surface).
//!
//! Conformance: the C-generated vectors `test/conformance/vectors/nal/`
//! `08-hevc-types`, `09-hevc-keyframe`, `10-hevc-packet`, `11-hevc-extract`
//! (+ the x265 stream script `21-hevc-x265`) are replayed byte-for-byte
//! by `tests/hevc_vectors.rs`; the differential fuzz target
//! `fuzz/fuzz_targets/hevc.rs` (P2-19.3) keeps the port honest against
//! the pinned C beyond the vectors.

use crate::avc::nal_scan;
use crate::nal::NalPriority;

/// The `OBS_HEVC_NAL_*` NAL unit type constants (`libobs/obs-hevc.h`).
///
/// The C enum's values are compared against `t = (hdr_byte & 0x7f) >> 1`
/// everywhere (R50/R51/R54) — the 2-byte HEVC NAL header's first byte,
/// bits 6..1. Values 41..=63 are unspecified in the C header (the
/// comparisons simply fall through to "not this type");
/// [`HevcNalType::from_nal_byte`] reports them as `None`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(u8)]
pub enum HevcNalType {
    /// `OBS_HEVC_NAL_TRAIL_N` — 0 (temporal sub-layer non-reference).
    TrailN = 0,
    /// `OBS_HEVC_NAL_TRAIL_R` — 1.
    TrailR = 1,
    /// `OBS_HEVC_NAL_TSA_N` — 2.
    TsaN = 2,
    /// `OBS_HEVC_NAL_TSA_R` — 3.
    TsaR = 3,
    /// `OBS_HEVC_NAL_STSA_N` — 4.
    StsaN = 4,
    /// `OBS_HEVC_NAL_STSA_R` — 5.
    StsaR = 5,
    /// `OBS_HEVC_NAL_RADL_N` — 6.
    RadlN = 6,
    /// `OBS_HEVC_NAL_RADL_R` — 7.
    RadlR = 7,
    /// `OBS_HEVC_NAL_RASL_N` — 8.
    RaslN = 8,
    /// `OBS_HEVC_NAL_RASL_R` — 9.
    RaslR = 9,
    /// `OBS_HEVC_NAL_VCL_N10` — 10.
    VclN10 = 10,
    /// `OBS_HEVC_NAL_VCL_R11` — 11.
    VclR11 = 11,
    /// `OBS_HEVC_NAL_VCL_N12` — 12.
    VclN12 = 12,
    /// `OBS_HEVC_NAL_VCL_R13` — 13.
    VclR13 = 13,
    /// `OBS_HEVC_NAL_VCL_N14` — 14.
    VclN14 = 14,
    /// `OBS_HEVC_NAL_VCL_R15` — 15.
    VclR15 = 15,
    /// `OBS_HEVC_NAL_BLA_W_LP` — 16 (the first IRAP type; R50/R51's
    /// keyframe boundary).
    BlaWLp = 16,
    /// `OBS_HEVC_NAL_BLA_W_RADL` — 17.
    BlaWRadl = 17,
    /// `OBS_HEVC_NAL_BLA_N_LP` — 18.
    BlaNLp = 18,
    /// `OBS_HEVC_NAL_IDR_W_RADL` — 19.
    IdrWRadl = 19,
    /// `OBS_HEVC_NAL_IDR_N_LP` — 20.
    IdrNLp = 20,
    /// `OBS_HEVC_NAL_CRA_NUT` — 21.
    CraNut = 21,
    /// `OBS_HEVC_NAL_RSV_IRAP_VCL22` — 22 (reserved IRAP — still
    /// keyframe, R51).
    RsvIrapVcl22 = 22,
    /// `OBS_HEVC_NAL_RSV_IRAP_VCL23` — 23 (the last type R50/R51 treat
    /// as VCL; `t >= 24` is skipped).
    RsvIrapVcl23 = 23,
    /// `OBS_HEVC_NAL_RSV_VCL24` — 24.
    RsvVcl24 = 24,
    /// `OBS_HEVC_NAL_RSV_VCL25` — 25.
    RsvVcl25 = 25,
    /// `OBS_HEVC_NAL_RSV_VCL26` — 26.
    RsvVcl26 = 26,
    /// `OBS_HEVC_NAL_RSV_VCL27` — 27.
    RsvVcl27 = 27,
    /// `OBS_HEVC_NAL_RSV_VCL28` — 28.
    RsvVcl28 = 28,
    /// `OBS_HEVC_NAL_RSV_VCL29` — 29.
    RsvVcl29 = 29,
    /// `OBS_HEVC_NAL_RSV_VCL30` — 30.
    RsvVcl30 = 30,
    /// `OBS_HEVC_NAL_RSV_VCL31` — 31.
    RsvVcl31 = 31,
    /// `OBS_HEVC_NAL_VPS` — 32 (video parameter set — R54 `header`).
    Vps = 32,
    /// `OBS_HEVC_NAL_SPS` — 33 (sequence parameter set — R54 `header`).
    Sps = 33,
    /// `OBS_HEVC_NAL_PPS` — 34 (picture parameter set — R54 `header`).
    Pps = 34,
    /// `OBS_HEVC_NAL_AUD` — 35 (access unit delimiter).
    Aud = 35,
    /// `OBS_HEVC_NAL_EOS_NUT` — 36 (end of sequence).
    EosNut = 36,
    /// `OBS_HEVC_NAL_EOB_NUT` — 37 (end of bitstream).
    EobNut = 37,
    /// `OBS_HEVC_NAL_FD_NUT` — 38 (filler data).
    FdNut = 38,
    /// `OBS_HEVC_NAL_SEI_PREFIX` — 39 (R54 `sei`).
    SeiPrefix = 39,
    /// `OBS_HEVC_NAL_SEI_SUFFIX` — 40 (R54 `sei`).
    SeiSuffix = 40,
}

impl HevcNalType {
    /// The type of a NAL header byte: `(byte & 0x7f) >> 1` (§5.4 —
    /// bits 6..1; the forbidden bit 7 is masked off, the second header
    /// byte is never read). Unspecified values (41..=63) are `None`.
    #[must_use]
    pub const fn from_nal_byte(byte: u8) -> Option<Self> {
        match (byte & 0x7f) >> 1 {
            0 => Some(Self::TrailN),
            1 => Some(Self::TrailR),
            2 => Some(Self::TsaN),
            3 => Some(Self::TsaR),
            4 => Some(Self::StsaN),
            5 => Some(Self::StsaR),
            6 => Some(Self::RadlN),
            7 => Some(Self::RadlR),
            8 => Some(Self::RaslN),
            9 => Some(Self::RaslR),
            10 => Some(Self::VclN10),
            11 => Some(Self::VclR11),
            12 => Some(Self::VclN12),
            13 => Some(Self::VclR13),
            14 => Some(Self::VclN14),
            15 => Some(Self::VclR15),
            16 => Some(Self::BlaWLp),
            17 => Some(Self::BlaWRadl),
            18 => Some(Self::BlaNLp),
            19 => Some(Self::IdrWRadl),
            20 => Some(Self::IdrNLp),
            21 => Some(Self::CraNut),
            22 => Some(Self::RsvIrapVcl22),
            23 => Some(Self::RsvIrapVcl23),
            24 => Some(Self::RsvVcl24),
            25 => Some(Self::RsvVcl25),
            26 => Some(Self::RsvVcl26),
            27 => Some(Self::RsvVcl27),
            28 => Some(Self::RsvVcl28),
            29 => Some(Self::RsvVcl29),
            30 => Some(Self::RsvVcl30),
            31 => Some(Self::RsvVcl31),
            32 => Some(Self::Vps),
            33 => Some(Self::Sps),
            34 => Some(Self::Pps),
            35 => Some(Self::Aud),
            36 => Some(Self::EosNut),
            37 => Some(Self::EobNut),
            38 => Some(Self::FdNut),
            39 => Some(Self::SeiPrefix),
            40 => Some(Self::SeiSuffix),
            _ => None,
        }
    }

    /// The raw `t` value of the NAL header byte (the C's
    /// `(nal_start[0] & 0x7f) >> 1`), for the R50/R51 comparisons that
    /// span ranges the enum does not name one by one.
    #[must_use]
    pub const fn from_nal_byte_raw(byte: u8) -> u8 {
        (byte & 0x7f) >> 1
    }

    /// `true` when `t` is an IRAP type — 16..=23 (BLA/IDR/CRA plus the
    /// reserved IRAP 22, 23; `compute_hevc_keyframe_priority`, R51:
    /// keyframe + `OBS_NAL_PRIORITY_HIGHEST`).
    #[must_use]
    pub const fn is_irap(t: u8) -> bool {
        t >= Self::BlaWLp as u8 && t <= Self::RsvIrapVcl23 as u8
    }
}

/// The per-NAL priority of S-012 R51 (`compute_hevc_keyframe_priority`,
/// `obs-hevc.c:50`): IRAP `t` 16..=23 (including the reserved IRAP 22,
/// 23) → [`NalPriority::Highest`] (3); the reference-picture types
/// TRAIL_R/TSA_R/STSA_R/RADL_R/RASL_R (1, 3, 5, 7, 9) →
/// [`NalPriority::High`] (2); every other `t` (0, 2, 4, 6, 8, 10..=15,
/// 24..=63 — including the parameter sets, SEI and AUD) →
/// [`NalPriority::Disposable`] (0).
///
/// Unlike the AVC variant there is no `nal_ref_idc`-style boost: the
/// `& 0x7f` mask drops the forbidden bit before the shift, so a NAL
/// header with bit 7 set yields the same priority as without (vector
/// `08` "forbidden-zero-bit-is-ignored").
const fn nal_priority(t: u8) -> i32 {
    if HevcNalType::is_irap(t) {
        NalPriority::Highest.value()
    } else if matches!(t, 1 | 3 | 5 | 7 | 9) {
        NalPriority::High.value()
    } else {
        NalPriority::Disposable.value()
    }
}

/// `obs_hevc_keyframe` (S-012 R50; `obs-hevc.c:24`).
///
/// Iterates the NALs ([`crate::avc::nal_scan`] — the same stepping the C
/// uses); the **first** with `t = (hdr_byte & 0x7f) >> 1` in `0..=23`
/// decides: `t >= 16` (IRAP — BLA/IDR/CRA/reserved IRAP 22, 23) →
/// `true`, otherwise `false`. NALs with `t >= 24` (the parameter sets,
/// SEI, AUD, EOS/EOB/FD and the unspecified 24..=63) are skipped without
/// deciding (vector `09`: an AU of AUD/VPS/SPS/PPS/SEI/IDR is a keyframe;
/// one ending in TRAIL_R is not). The forbidden bit and the second
/// header byte are ignored (vector `08`). No such NAL → `false`
/// (R80: empty input → `false`).
#[must_use]
pub fn keyframe(data: &[u8]) -> bool {
    for nal in nal_scan(data) {
        let t = HevcNalType::from_nal_byte_raw(data[nal.hdr]);
        if t <= HevcNalType::RsvIrapVcl23 as u8 {
            return HevcNalType::is_irap(t);
        }
    }
    false
}

/// `obs_parse_hevc_packet_priority` (S-012 R52; `obs-hevc.c:137`) —
/// `max(packet.priority, R51 over all NALs)`; with no NAL, the packet's
/// priority. The packet is not modified (the port never had one — the
/// source fields are arguments).
///
/// The initial priority is kept even when it exceeds every NAL's value
/// (vector `10`: `hevc_priority @au 3` on an IDR AU stays 3 — the C's
/// `priority > new_priority ? priority : new_priority`). R80: empty
/// input → the packet's priority.
#[must_use]
pub fn parse_packet_priority(data: &[u8], priority: i32) -> i32 {
    let mut priority = priority;
    for nal in nal_scan(data) {
        let t = HevcNalType::from_nal_byte_raw(data[nal.hdr]);
        let p = nal_priority(t);
        if priority < p {
            priority = p;
        }
    }
    priority
}

/// The converted-packet fields of [`parse_packet`] (S-012 R53) — the
/// `struct encoder_packet` subset the C touches (§3.1: `data`, `size`,
/// `keyframe`, `priority`, `drop_priority`; the other fields are copied
/// wholesale by the C's `*hevc_packet = *src` and simply do not exist
/// here).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct HevcPacket {
    /// The length-prefixed conversion (`serialize_hevc_data`,
    /// `obs-hevc.c:95`): per NAL, a big-endian `u32` length followed by
    /// the NAL bytes (start codes removed; an empty NAL — Q-4 — produces
    /// a zero length and no bytes). Always a fresh allocation,
    /// empty-but-non-NULL in spirit when `size == 0` (the C's refcount
    /// prefix of §3.2 is an FFI concern — this is the payload only,
    /// S-012 §9).
    pub data: Vec<u8>,
    /// `true` when any NAL is IRAP (`t` 16..=23) **or** the source
    /// packet was already a keyframe — Q-6: the flag is only ever
    /// raised, never cleared (vector `10`
    /// "keyframe-flag-of-the-source-is-kept").
    pub keyframe: bool,
    /// `max(source priority, R51 over all NALs)` (R53; `0..=3` — the
    /// HEVC extraction never produces the AVC Q-2 4..7 values).
    pub priority: i32,
    /// The source's `drop_priority` is discarded; `drop_priority =
    /// priority` (R53; the C runner seeds the sentinel `99`).
    pub drop_priority: i32,
}

/// `obs_parse_hevc_packet` (S-012 R53; `obs-hevc.c:110`) — convert an
/// Annex-B access unit to the length-prefixed form: `*out = *src`, then
/// `data`/`size` are replaced by the conversion (for each NAL:
/// `be32(nal_end - hdr)` then the NAL bytes), `keyframe` is raised on any
/// IRAP NAL (never cleared — Q-6), `priority = max(src.priority, R51
/// over all NALs)`, `drop_priority = priority` (the source's value is
/// discarded).
///
/// The C's `(uint32_t)nal_size` length cast truncates NALs above 4 GiB
/// (unreachable for real streams); the port's `as u32` wraps identically.
/// R80: empty input → empty `data`, `keyframe`/`priority` as given.
#[must_use]
pub fn parse_packet(data: &[u8], keyframe: bool, priority: i32) -> HevcPacket {
    let mut out = HevcPacket {
        data: Vec::new(),
        keyframe,
        priority,
        drop_priority: priority,
    };
    for nal in nal_scan(data) {
        let t = HevcNalType::from_nal_byte_raw(data[nal.hdr]);
        // compute_hevc_keyframe_priority (obs-hevc.c:50): IRAP raises the
        // keyframe flag.
        if HevcNalType::is_irap(t) {
            out.keyframe = true; // Q-6: raised, never cleared.
        }
        let p = nal_priority(t);
        if out.priority < p {
            out.priority = p;
        }
        // serialize_hevc_data (obs-hevc.c:95): be32 length + NAL bytes.
        let nal_bytes = nal.nal(data);
        out.data
            .extend_from_slice(&(nal_bytes.len() as u32).to_be_bytes());
        out.data.extend_from_slice(nal_bytes);
    }
    // obs_parse_hevc_packet: hevc_packet->drop_priority = hevc_packet->priority.
    out.drop_priority = out.priority;
    out
}

/// The three byte strings of [`extract_headers`] (R54): `new` (every NAL
/// that is neither VPS/SPS/PPS nor SEI), `header` (VPS, SPS, PPS) and
/// `sei` (SEI prefix and suffix). Empty outputs are empty vectors (the C
/// leaves them NULL with size 0 — `bfree(NULL)` is legal; the
/// conformance runner prints `-`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct HevcHeaders {
    /// Every other NAL type (VCL slices, AUD, EOS/EOB/FD, …), start
    /// codes included.
    pub new: Vec<u8>,
    /// VPS (type 32), SPS (33) and PPS (34) NALs, start codes included.
    pub header: Vec<u8>,
    /// SEI prefix (39) and suffix (40) NALs, start codes included.
    pub sei: Vec<u8>,
}

/// `obs_extract_hevc_headers` (S-012 R54; `obs-hevc.c:160`) — split an
/// Annex-B access unit into the three byte strings of [`HevcHeaders`].
///
/// For each NAL ([`crate::avc::nal_scan`]) append `data[code_start..nal_end]`
/// (the start code zeros and the `01` included, unchanged) to `header`
/// if `t = (hdr_byte & 0x7f) >> 1` is 32, 33 or 34, to `sei` if 39 or
/// 40, else to `new`. Order within each output is input order (vector
/// `11` "order-is-kept"). Bytes before the first start code are dropped
/// (R06). Only the first header byte matters (vector `11`
/// "only-first-header-byte-matters": `00000001c001` — bit 7 set — is
/// still a VPS). R80: empty input → all three empty.
#[must_use]
pub fn extract_headers(data: &[u8]) -> HevcHeaders {
    let mut out = HevcHeaders::default();
    for nal in nal_scan(data) {
        let chunk = nal.code_and_nal(data);
        match HevcNalType::from_nal_byte_raw(data[nal.hdr]) {
            t if t == HevcNalType::Vps as u8
                || t == HevcNalType::Sps as u8
                || t == HevcNalType::Pps as u8 =>
            {
                out.header.extend_from_slice(chunk);
            }
            t if t == HevcNalType::SeiPrefix as u8 || t == HevcNalType::SeiSuffix as u8 => {
                out.sei.extend_from_slice(chunk)
            }
            _ => out.new.extend_from_slice(chunk),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `00 00 01` + the 2-byte NAL header `(t << 1)` + a second header
    /// byte + payload — one 7-byte NAL of type `t`.
    fn nal(t: u8) -> Vec<u8> {
        vec![0x00, 0x00, 0x01, t << 1, 0x01, 0xaa, 0xbb]
    }

    #[test]
    fn nal_type_enum_values() {
        // libobs/obs-hevc.h: TRAIL_N=0 .. SEI_SUFFIX=40.
        assert_eq!(HevcNalType::TrailN as u8, 0);
        assert_eq!(HevcNalType::TrailR as u8, 1);
        assert_eq!(HevcNalType::RaslR as u8, 9);
        assert_eq!(HevcNalType::BlaWLp as u8, 16);
        assert_eq!(HevcNalType::IdrWRadl as u8, 19);
        assert_eq!(HevcNalType::CraNut as u8, 21);
        assert_eq!(HevcNalType::RsvIrapVcl23 as u8, 23);
        assert_eq!(HevcNalType::Vps as u8, 32);
        assert_eq!(HevcNalType::Sps as u8, 33);
        assert_eq!(HevcNalType::Pps as u8, 34);
        assert_eq!(HevcNalType::Aud as u8, 35);
        assert_eq!(HevcNalType::SeiPrefix as u8, 39);
        assert_eq!(HevcNalType::SeiSuffix as u8, 40);
    }

    #[test]
    fn type_extraction_two_byte_header() {
        // §5.4: t = (byte0 & 0x7f) >> 1 — bits 6..1 of the FIRST header
        // byte; the second header byte (layer/temporal id) is never read;
        // the forbidden bit is masked off.
        assert_eq!(HevcNalType::from_nal_byte_raw(0x00), 0); // TRAIL_N
        assert_eq!(HevcNalType::from_nal_byte_raw(0x02), 1); // TRAIL_R
        assert_eq!(HevcNalType::from_nal_byte_raw(0x26), 19); // IDR_W_RADL
        assert_eq!(HevcNalType::from_nal_byte_raw(0x40), 32); // VPS
        assert_eq!(HevcNalType::from_nal_byte_raw(0x7e), 63); // max
        // The forbidden bit (bit 7) is ignored — vectors/nal/08:
        // 000001a601aa is an IDR (t = 19), 0000018201aa a TRAIL_R (t = 1).
        assert_eq!(HevcNalType::from_nal_byte_raw(0xa6), 19);
        assert_eq!(HevcNalType::from_nal_byte_raw(0x82), 1);
        assert!(keyframe(&[0x00, 0x00, 0x01, 0xa6, 0x01, 0xaa]));
        assert!(!keyframe(&[0x00, 0x00, 0x01, 0x82, 0x01, 0xaa]));
        // The second header byte is ignored (vector 08: 26ff / 26ffaa /
        // 2600 / 260000 are all IDR).
        for second in [0xffu8, 0x00, 0x01, 0x80] {
            let d = [0x00, 0x00, 0x01, 0x26, second];
            assert!(keyframe(&d), "second={second:02x}");
        }
        // from_nal_byte: named 0..=40, unspecified 41..=63 → None.
        assert_eq!(HevcNalType::from_nal_byte(0x40), Some(HevcNalType::Vps));
        assert_eq!(
            HevcNalType::from_nal_byte(0x50),
            Some(HevcNalType::SeiSuffix)
        );
        assert_eq!(HevcNalType::from_nal_byte(0x52), None); // t = 41
        assert_eq!(HevcNalType::from_nal_byte(0x7e), None); // t = 63
        for t in 0..=40u8 {
            let named = HevcNalType::from_nal_byte(t << 1);
            assert!(named.is_some(), "t={t}");
            // The forbidden bit does not change the type.
            assert_eq!(HevcNalType::from_nal_byte((t << 1) | 0x01), named, "t={t}");
            assert_eq!(HevcNalType::from_nal_byte_raw(t << 1), t);
        }
    }

    #[test]
    fn r50_keyframe_first_vcl_nal_decides() {
        // Vectors/nal/09: the first NAL with t <= 23 decides.
        // IRAP 16..=23 (BLA/IDR/CRA + reserved IRAP) → true.
        for t in [16u8, 17, 18, 19, 20, 21, 22, 23] {
            assert!(keyframe(&nal(t)), "t={t}");
        }
        // TRAIL_N..RASL_R (0..=15) → false.
        for t in 0..=15u8 {
            assert!(!keyframe(&nal(t)), "t={t}");
        }
        // Types 24..=63 are skipped — they never decide.
        for t in [24u8, 31, 32, 33, 34, 35, 39, 40, 47, 63] {
            assert!(!keyframe(&nal(t)), "t={t} alone");
            // ... but a skipped type before an IRAP does not mask it:
            assert!(
                keyframe(&[&nal(t)[..], &nal(19)[..]].concat()),
                "before t={t}"
            );
            assert!(
                !keyframe(&[&nal(t)[..], &nal(1)[..]].concat()),
                "trail before t={t}"
            );
        }
        // The FIRST deciding NAL wins (vector 09: trail_n then idr →
        // false; idr then trail_n → true).
        let d = [&nal(0)[..], &nal(19)[..]].concat();
        assert!(!keyframe(&d));
        let d = [&nal(19)[..], &nal(0)[..]].concat();
        assert!(keyframe(&d));
        // A real access unit: AUD/VPS/SPS/PPS/SEI/IDR (vector 09).
        let au = [
            &nal(35)[..], // AUD
            &nal(32)[..], // VPS
            &nal(33)[..], // SPS
            &nal(34)[..], // PPS
            &nal(39)[..], // SEI prefix
            &nal(19)[..], // IDR_W_RADL
        ]
        .concat();
        assert!(keyframe(&au));
        // ... and the non-IDR variant (SEI + TRAIL_R only).
        let au = [&nal(39)[..], &nal(1)[..]].concat();
        assert!(!keyframe(&au));
    }

    #[test]
    fn r50_keyframe_empty_and_garbage() {
        // R80 + vector 09 "empty-and-garbage" / "one-byte-nal".
        assert!(!keyframe(&[]));
        assert!(!keyframe(&[0x26, 0x01, 0xaa])); // no start code at all
        assert!(!keyframe(&[0x00, 0x00, 0x01])); // Q-1: the code is not found
        // A 4-byte buffer: the code IS found (k + 4 <= end) and the NAL
        // header byte is the last one — t = 19 → true.
        assert!(keyframe(&[0x00, 0x00, 0x01, 0x26]));
        // Garbage before the start code: the scan finds the code at 2
        // (data[1] = 0xff, no R02 fold) — t = 19 → true.
        assert!(keyframe(&[0xff, 0xff, 0x00, 0x00, 0x01, 0x26, 0x01, 0xaa]));
        // Garbage before the first start code is dropped (R06).
        assert!(keyframe(&[0xaa, 0xbb, 0xcc, 0x00, 0x00, 0x01, 0x26, 0x01]));
        // Trailing zeros after the header (vector 09 "one-byte-nal":
        // 000000012600000001 — the trailing code is Q-1-invisible).
        assert!(keyframe(&[
            0x00, 0x00, 0x00, 0x01, 0x26, 0x00, 0x00, 0x00, 0x01
        ]));
        // A 3-byte-start-code AU (vector 09 "other-irap-types":
        // 000001 + idr_n).
        assert!(keyframe(&[0x00, 0x00, 0x01, 0x28, 0x01, 0xaf]));
    }

    #[test]
    fn r51_priority_per_type() {
        // Vectors/nal/08: IRAP 16..=23 → 3; TRAIL_R/TSA_R/STSA_R/RADL_R/
        // RASL_R (1,3,5,7,9) → 2; everything else → 0.
        for t in 16..=23u8 {
            assert_eq!(nal_priority(t), 3, "t={t}");
        }
        for t in [1u8, 3, 5, 7, 9] {
            assert_eq!(nal_priority(t), 2, "t={t}");
        }
        for t in [
            0u8, 2, 4, 6, 8, 10, 11, 12, 13, 14, 15, 24, 31, 32, 33, 34, 35, 39, 40, 63,
        ] {
            assert_eq!(nal_priority(t), 0, "t={t}");
        }
        // is_irap boundary: 15 no, 16..=23 yes, 24 no.
        assert!(!HevcNalType::is_irap(15));
        assert!(HevcNalType::is_irap(16));
        assert!(HevcNalType::is_irap(23));
        assert!(!HevcNalType::is_irap(24));
    }

    #[test]
    fn r52_priority_max_over_nals_and_initial() {
        // Vector 10 "trail-r-is-priority-2": AUD + TRAIL_R → 2 from any
        // initial <= 2; the initial value is kept when higher.
        let d = [&nal(35)[..], &nal(1)[..]].concat();
        assert_eq!(parse_packet_priority(&d, 0), 2);
        assert_eq!(parse_packet_priority(&d, 1), 2);
        assert_eq!(parse_packet_priority(&d, 3), 3); // kept — the C's max
        // "max-over-nals": TRAIL_N + TSA_R + TRAIL_N → 2.
        let d = [&nal(0)[..], &nal(3)[..], &nal(0)[..]].concat();
        assert_eq!(parse_packet_priority(&d, 0), 2);
        // IDR → 3.
        assert_eq!(parse_packet_priority(&nal(19), 0), 3);
        // "parameter-sets-and-sei-alone-have-priority-0".
        let d = [&nal(32)[..], &nal(33)[..], &nal(34)[..], &nal(39)[..]].concat();
        assert_eq!(parse_packet_priority(&d, 0), 0);
        // R80: empty input → the packet's priority.
        assert_eq!(parse_packet_priority(&[], 0), 0);
        assert_eq!(parse_packet_priority(&[], 2), 2);
        // No start code → no NAL → the packet's priority.
        assert_eq!(parse_packet_priority(&[0xaa, 0xbb], 1), 1);
    }

    #[test]
    fn r53_packet_conversion() {
        // Vector 10: be32 length + NAL bytes (start codes removed).
        let d = nal(19); // 00 00 01 26 01 aa bb
        let p = parse_packet(&d, false, 0);
        assert_eq!(p.data, [0x00, 0x00, 0x00, 0x04, 0x26, 0x01, 0xaa, 0xbb]);
        assert!(p.keyframe); // IRAP raises it
        assert_eq!(p.priority, 3);
        assert_eq!(p.drop_priority, 3);
        // Q-6: the source keyframe flag is only ever raised (vector 10
        // "keyframe-flag-of-the-source-is-kept": trail_n AU with src
        // keyframe 1 stays keyframe).
        let p = parse_packet(&nal(0), true, 0);
        assert!(p.keyframe);
        assert_eq!(p.priority, 0);
        let p = parse_packet(&nal(0), false, 0);
        assert!(!p.keyframe);
        // The initial priority is the floor (vector 10: @au 3).
        let p = parse_packet(&nal(1), false, 3);
        assert_eq!(p.priority, 3);
        assert_eq!(p.drop_priority, 3);
        // Multiple NALs: order + the max.
        let d = [&nal(35)[..], &nal(1)[..], &nal(19)[..]].concat();
        let p = parse_packet(&d, false, 0);
        assert_eq!(p.data.len(), 3 * (4 + 4));
        assert!(p.keyframe);
        assert_eq!(p.priority, 3);
        // Empty NAL (Q-4): be32(0), no bytes.
        let d = [0x00, 0x00, 0x01, 0x00, 0x00, 0x01, 0x26, 0x01, 0xaa];
        let p = parse_packet(&d, false, 0);
        // The first "NAL" is the empty one between the codes: hdr = 3
        // (byte 0x00 → t = 0), nal_end = 3 → length 0; then the real NAL
        // (hdr = 6, 3 bytes: 26 01 aa).
        assert_eq!(p.data, [0, 0, 0, 0, 0, 0, 0, 3, 0x26, 0x01, 0xaa]);
        // Trailing zeros belong to the last NAL (R07).
        let d = [0x00, 0x00, 0x01, 0x02, 0x01, 0xd0, 0xaa, 0x00, 0x00];
        let p = parse_packet(&d, false, 0);
        assert_eq!(p.data, [0, 0, 0, 6, 0x02, 0x01, 0xd0, 0xaa, 0x00, 0x00]);
        // R80: empty input.
        let p = parse_packet(&[], true, 2);
        assert!(p.data.is_empty());
        assert!(p.keyframe);
        assert_eq!(p.priority, 2);
        assert_eq!(p.drop_priority, 2);
    }

    #[test]
    fn r54_extract_buckets() {
        // Vector 11: VPS/SPS/PPS → header; SEI prefix/suffix → sei; the
        // rest (AUD, EOS, FD, VCL, …) → new; start codes included, input
        // order kept.
        let d = [
            &nal(35)[..], // AUD → new
            &nal(32)[..], // VPS → header
            &nal(33)[..], // SPS → header
            &nal(34)[..], // PPS → header
            &nal(39)[..], // SEI prefix → sei
            &nal(19)[..], // IDR → new
            &nal(40)[..], // SEI suffix → sei
        ]
        .concat();
        let out = extract_headers(&d);
        assert_eq!(out.header.len(), 3 * 7);
        assert_eq!(out.sei.len(), 2 * 7);
        assert_eq!(out.new.len(), 2 * 7);
        // The chunks are the start-code-included bytes (code_and_nal).
        assert_eq!(&out.header[..3], &[0x00, 0x00, 0x01]);
        assert_eq!(&out.header[3..5], &[0x40, 0x01]); // VPS header
        assert_eq!(&out.sei[..3], &[0x00, 0x00, 0x01]);
        assert_eq!(&out.sei[3..5], &[0x4e, 0x01]); // SEI prefix header
        // Order within each output is input order (vector 11
        // "order-is-kept"): PPS before SPS before VPS in header.
        let d = [
            &nal(34)[..],
            &nal(33)[..],
            &nal(1)[..],
            &nal(32)[..],
            &nal(40)[..],
            &nal(39)[..],
        ]
        .concat();
        let out = extract_headers(&d);
        assert_eq!(out.header[3], 34 << 1);
        assert_eq!(out.header[3 + 7], 33 << 1);
        assert_eq!(out.header[3 + 14], 32 << 1);
        assert_eq!(out.sei[3], 40 << 1);
        assert_eq!(out.sei[3 + 7], 39 << 1);
        assert_eq!(out.new[3], 1 << 1);
        // EOS/EOB/FD/AUD stay in new (vector 11 "eos-eob-filler-aud-
        // stay-in-new").
        let d = [&nal(36)[..], &nal(38)[..], &nal(35)[..]].concat();
        let out = extract_headers(&d);
        assert!(out.header.is_empty() && out.sei.is_empty());
        assert_eq!(out.new.len(), 3 * 7);
        // AVC parameter-set types (0x67/0x68 → t 51/52) are NOT HEVC
        // ones → new (vector 11 "avc-parameter-set-types-are-not-hevc-
        // ones").
        let d = [
            0x00, 0x00, 0x01, 0x67, 0x42, 0xc0, 0x1e, 0x00, 0x00, 0x01, 0x68, 0xce, 0x3c, 0x80,
        ];
        let out = extract_headers(&d);
        assert!(out.header.is_empty());
        assert_eq!(out.new, d);
        // Only the first header byte matters (vector 11
        // "only-first-header-byte-matters"): 0x40 (VPS), 0xc0 (forbidden
        // bit set — still VPS).
        let out = extract_headers(&[0x00, 0x00, 0x01, 0x40]);
        assert_eq!(out.header, [0x00, 0x00, 0x01, 0x40]);
        let out = extract_headers(&[0x00, 0x00, 0x01, 0xc0, 0x01]);
        assert_eq!(out.header, [0x00, 0x00, 0x01, 0xc0, 0x01]);
        let out = extract_headers(&[0x00, 0x00, 0x01, 0x40, 0x00]);
        assert_eq!(out.header, [0x00, 0x00, 0x01, 0x40, 0x00]);
    }

    #[test]
    fn r54_extract_edges() {
        // Vector 11 "no-start-code-garbage-and-empty": garbage before the
        // first start code is dropped (R06); empty input → all empty.
        let out = extract_headers(&[]);
        assert!(out.new.is_empty() && out.header.is_empty() && out.sei.is_empty());
        let out = extract_headers(&[0xaa, 0xbb, 0xcc]);
        assert!(out.new.is_empty() && out.header.is_empty() && out.sei.is_empty());
        let out = extract_headers(&[0xff, 0xee, 0x00, 0x00, 0x01, 0x26, 0x01]);
        assert!(out.header.is_empty() && out.sei.is_empty());
        // The code at 2 is not folded (data[1] = 0xee ≠ 0) — the
        // garbage bytes are dropped (R06).
        assert_eq!(out.new, [0x00, 0x00, 0x01, 0x26, 0x01]);
        let out = extract_headers(&[0xff, 0xee, 0x00, 0x00, 0x01, 0x26, 0x01, 0x00]);
        assert_eq!(out.new, [0x00, 0x00, 0x01, 0x26, 0x01, 0x00]);
        // Vector 11 "trailing-zeros-belong-to-the-last-nal" (R07): the
        // zeros after the VPS NAL stay in it.
        let out = extract_headers(&[0x00, 0x00, 0x00, 0x01, 0x40, 0x01, 0xaa, 0x00, 0x00]);
        assert_eq!(
            out.header,
            [0x00, 0x00, 0x00, 0x01, 0x40, 0x01, 0xaa, 0x00, 0x00]
        );
        // Vector 11 "trailing-start-code-at-end-is-not-seen" (Q-1): the
        // `00 00 01` in the last three bytes is not found — its bytes
        // belong to the previous NAL.
        let out = extract_headers(&[
            0x00, 0x00, 0x00, 0x01, 0x40, 0x01, 0xaa, 0x00, 0x00, 0x00, 0x01,
        ]);
        assert_eq!(
            out.header,
            [
                0x00, 0x00, 0x00, 0x01, 0x40, 0x01, 0xaa, 0x00, 0x00, 0x00, 0x01
            ]
        );
        // Q-4: adjacent start codes emit an empty NAL — it contributes
        // nothing to any bucket; the following VPS chunk includes the
        // merged start code (code_start of the second NAL).
        let out = extract_headers(&[0x00, 0x00, 0x01, 0x00, 0x00, 0x01, 0x40, 0x01, 0xaa]);
        assert_eq!(out.header, [0x00, 0x00, 0x01, 0x40, 0x01, 0xaa]);
        // Three-byte start codes (vector 11 "three-byte-start-codes").
        let d = [0x00, 0x00, 0x01, 0x40, 0x01, 0x00, 0x00, 0x01, 0x42, 0x01];
        let out = extract_headers(&d);
        assert_eq!(out.header, d);
        // Bounds: every prefix/suffix of a stream must not panic.
        let d = [&nal(32)[..], &nal(33)[..], &nal(19)[..], &nal(39)[..]].concat();
        for i in 0..=d.len() {
            let _ = extract_headers(&d[..i]);
            let _ = extract_headers(&d[i..]);
        }
        // All-zero / all-0xff inputs (the C never reads out of bounds;
        // the port is bound-checked by construction).
        for byte in [0x00u8, 0x01, 0xff] {
            for n in 0..12usize {
                let d = vec![byte; n];
                let _ = keyframe(&d);
                let _ = parse_packet_priority(&d, 0);
                let _ = parse_packet(&d, false, 0);
                let _ = extract_headers(&d);
            }
        }
    }
}
