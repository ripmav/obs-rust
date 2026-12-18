//! The CEA-708 / ITU-T T.35 user-data layer — `cea708.c/.h` (P2-21.1).
//!
//! Ported faithfully: the [`Cea708`] packet (country code, provider code,
//! user identifier, user-data type code, the DirecTV length byte, the
//! [`UserData`] structure with its 32 CC-data slots and the timestamp), the
//! H.264/H.262 user-data parsers ([`Cea708::parse_h264`],
//! [`Cea708::parse_h262`] — both mutate in place and leave the fields set
//! before a truncation error in place, exactly like the C's `goto error`),
//! the CEA-608-in-708 packer ([`Cea708::add_cc_data`], [`Cea708::render`] —
//! note the rendered message carries a trailing `0xFF` "marker" byte, the
//! C writes it past the last CC entry and counts it in the returned size),
//! and the packet → frame bridge ([`Cea708::to_caption_frame`] — GA94-gated,
//! field-1 valid CC words only).
//!
//! The C stores `country`/`provider` as enums (ints); the port stores `u32`
//! and truncates to `u8` at render (the C's implicit truncation on
//! assignment to `uint8_t`). The bitfield widths of the C structs (5/1/2
//! bits, the 5-bit `cc_count`) are explicit in the port.
//!
//! Not ported: `cea708_dump` (the `fprintf(stderr, ...)` debug printer).

use crate::frame::{Frame, Status, status_update};

/// `CEA608_MAX_SIZE` (`cea708.h`) — the rendered-packet buffer size OBS
/// allocates (the maximum render output is 104 bytes).
pub const CEA608_MAX_SIZE: usize = 255;

/// `GA94` (`cea708.h`) — the `'GA94'` user identifier that gates caption
/// decoding in [`Cea708::to_caption_frame`].
pub const GA94: u32 =
    (('G' as u32) << 24) | (('A' as u32) << 16) | (('9' as u32) << 8) | ('4' as u32);

/// `DTG1` (`cea708.h`) — defined by the C, unused by it (kept for surface
/// parity).
#[allow(dead_code)]
pub const DTG1: u32 =
    (('D' as u32) << 24) | (('T' as u32) << 16) | (('G' as u32) << 8) | ('1' as u32);

/// `country_united_states` (`cea708.h`).
pub const COUNTRY_UNITED_STATES: u32 = 181;

/// `t35_provider_direct_tv` (`cea708.h`).
pub const T35_PROVIDER_DIRECT_TV: u32 = 47;

/// `t35_provider_atsc` (`cea708.h`).
pub const T35_PROVIDER_ATSC: u32 = 49;

/// The CC-data type (`cea708.h: cea708_cc_type_t` — a 2-bit bitfield).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[repr(u8)]
pub enum CcType {
    /// `cc_type_ntsc_cc_field_1` — 0 (the CEA-608 field-1 channel).
    #[default]
    Field1 = 0,
    /// `cc_type_ntsc_cc_field_2` — 1.
    Field2 = 1,
    /// `cc_type_dtvcc_packet_data` — 2.
    DtvccPacketData = 2,
    /// `cc_type_dtvcc_packet_start` — 3.
    DtvccPacketStart = 3,
}

impl CcType {
    /// From the 2-bit stored value.
    #[must_use]
    pub const fn from_bits(v: u8) -> Self {
        match v {
            0 => CcType::Field1,
            1 => CcType::Field2,
            2 => CcType::DtvccPacketData,
            _ => CcType::DtvccPacketStart,
        }
    }

    /// The stored 2-bit value.
    #[must_use]
    pub const fn bits(self) -> u8 {
        self as u8
    }
}

/// `cc_data_t` (`cea708.h`) — one CC-data entry (the C's 5/1/2-bit
/// bitfields + the 16-bit data word).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CcData {
    /// The 5-bit marker bits (always `0x1F` from [`Cea708::add_cc_data`]).
    pub marker_bits: u8,
    /// The valid bit.
    pub cc_valid: bool,
    /// The CC type.
    pub cc_type: CcType,
    /// The CEA-608 word.
    pub cc_data: u16,
}

/// `user_data_t` (`cea708.h`) — the T.35 user-data structure.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct UserData {
    /// The process-EM-data flag (bit 7 of the first byte).
    pub process_em_data: bool,
    /// The process-CC-data flag (bit 6).
    pub process_cc_data: bool,
    /// The additional-data flag (bit 5).
    pub additional_data: bool,
    /// The CC count (bits 0..5 — 0..31).
    pub cc_count: u8,
    /// The EM-data byte.
    pub em_data: u8,
    /// The CC-data slots (the C array is 32; `cc_count` bounds the used
    /// prefix).
    pub cc_data: [CcData; 32],
}

/// `cea708_t` (`cea708.h`) — the CEA-708 packet.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Cea708 {
    /// The ITU-T T.35 country code (the C's enum/int; `u32`, truncated to
    /// `u8` at render).
    pub country: u32,
    /// The provider code (same treatment).
    pub provider: u32,
    /// The user identifier (big-endian fourcc, e.g. [`GA94`]).
    pub user_identifier: u32,
    /// The user-data type code.
    pub user_data_type_code: u8,
    /// The DirecTV user-data length byte.
    pub directv_user_data_length: u8,
    /// The user-data structure.
    pub user_data: UserData,
    /// The frame timestamp in seconds.
    pub timestamp: f64,
}

impl Default for Cea708 {
    fn default() -> Self {
        Self::init(0.0)
    }
}

impl Cea708 {
    /// `cea708_init` — the HLS-compatible defaults: country 181, provider
    /// ATSC (49), user identifier `GA94`, user-data type code 3, process-CC
    /// flag set, EM data `0xFF`, no CC data.
    #[must_use]
    pub fn init(timestamp: f64) -> Self {
        Self {
            country: COUNTRY_UNITED_STATES,
            provider: T35_PROVIDER_ATSC,
            user_identifier: GA94,
            user_data_type_code: 3,
            directv_user_data_length: 0,
            user_data: UserData {
                process_em_data: false,
                process_cc_data: true,
                additional_data: false,
                cc_count: 0,
                em_data: 0xFF,
                cc_data: [CcData::default(); 32],
            },
            timestamp,
        }
    }

    /// `cea708_cc_count`.
    #[must_use]
    pub fn cc_count(&self) -> u8 {
        self.user_data.cc_count
    }

    /// `cea708_cc_data` — the (valid, type, data) of one CC slot. The C does
    /// not bounds-check (the caller iterates `0..cc_count`); the port
    /// returns `None` past the 32-slot array (documented deviation —
    /// unreachable for `cc_count ≤ 31`).
    #[must_use]
    pub fn cc_data_at(&self, index: usize) -> Option<(bool, CcType, u16)> {
        let cc = self.user_data.cc_data.get(index)?;
        Some((cc.cc_valid, cc.cc_type, cc.cc_data))
    }

    /// `cea708_parse_user_data_type_strcture` (the C's typo included) —
    /// parse the type-3 user-data structure: the flag byte + the EM-data
    /// byte, then up to `cc_count` 3-byte CC entries while at least 4
    /// source bytes remain. The C trusts the caller's size (the parsers
    /// guarantee ≥ 2 bytes before calling); the port bounds-checks the
    /// slice (a short slice parses fewer entries — the C would read past
    /// the end; unreachable for the parsers' contracts, pinned by the
    /// vectors' truncated-input cases which stop earlier).
    fn parse_user_data_structure(&mut self, data: &[u8]) {
        self.user_data = UserData::default();
        let Some(&b0) = data.first() else {
            return;
        };
        let Some(&em) = data.get(1) else {
            // The C reads data[1] unconditionally (the parsers guarantee
            // size ≥ 2); a 1-byte slice leaves the EM data at 0.
            self.user_data.process_em_data = b0 & 0x80 != 0;
            self.user_data.process_cc_data = b0 & 0x40 != 0;
            self.user_data.additional_data = b0 & 0x20 != 0;
            self.user_data.cc_count = b0 & 0x1F;
            return;
        };
        self.user_data.process_em_data = b0 & 0x80 != 0;
        self.user_data.process_cc_data = b0 & 0x40 != 0;
        self.user_data.additional_data = b0 & 0x20 != 0;
        self.user_data.cc_count = b0 & 0x1F;
        self.user_data.em_data = em;
        let mut i = 2;
        let mut size = data.len() - 2;
        let mut slot = 0;
        while 3 < size && slot < self.user_data.cc_count as usize {
            let entry = &data[i..i + 3];
            let cc = &mut self.user_data.cc_data[slot];
            cc.marker_bits = entry[0] >> 3;
            cc.cc_valid = entry[0] >> 2 & 1 != 0; // the C's 1-bit bitfield
            cc.cc_type = CcType::from_bits(entry[0] & 0x03); // the C's 2-bit bitfield
            cc.cc_data = u16::from(entry[1]) << 8 | u16::from(entry[2]);
            i += 3;
            size -= 3;
            slot += 1;
        }
    }

    /// `cea708_parse_h264` — parse an ITU-T T.35 registered user-data SEI
    /// payload (the bytes after the NAL header). On a truncated input the
    /// C returns `LIBCAPTION_ERROR` leaving the fields set before the error
    /// in place — the port does the same (mutates in place, returns the
    /// status; the caller — `sei_to_caption_frame` — ignores the error and
    /// decodes whatever was parsed).
    pub fn parse_h264(&mut self, data: &[u8]) -> Status {
        let mut data = data;
        if data.len() < 3 {
            return Status::Error;
        }
        self.country = u32::from(data[0]);
        self.provider = (u32::from(data[1]) << 8) | u32::from(data[2]);
        self.user_identifier = 0;
        self.user_data_type_code = 0;
        data = &data[3..];

        if self.provider == T35_PROVIDER_ATSC {
            if data.len() < 4 {
                return Status::Error;
            }
            self.user_identifier = (u32::from(data[0]) << 24)
                | (u32::from(data[1]) << 16)
                | (u32::from(data[2]) << 8)
                | u32::from(data[3]);
            data = &data[4..];
        }

        // where country and provider are zero — the extra byte only comes up
        // in onCaptionInfo (the C's comment)
        if self.provider == 0 && self.country == 0 {
            if data.is_empty() {
                return Status::Error;
            }
            data = &data[1..];
        } else if self.provider == T35_PROVIDER_ATSC || self.provider == T35_PROVIDER_DIRECT_TV {
            if data.is_empty() {
                return Status::Error;
            }
            self.user_data_type_code = data[0];
            data = &data[1..];
        }

        if self.provider == T35_PROVIDER_DIRECT_TV {
            if data.is_empty() {
                return Status::Error;
            }
            self.directv_user_data_length = data[0];
            data = &data[1..];
        }

        if self.user_data_type_code == 3 && data.len() >= 2 {
            self.parse_user_data_structure(data);
        }
        // type 4 (additional CEA-608 data), 5 (luma PAM data) and the rest
        // (ATSC reserved) are no-ops in the C — the user_data keeps whatever
        // it had (the C's empty branches).
        Status::Ok
    }

    /// `cea708_parse_h262` — parse the H.262 user-data pair (the bytes
    /// after the 4-byte header): the user identifier + type code, then the
    /// type-3 structure when the type is 3. Leaves country/provider/
    /// timestamp/dtvcc-length untouched (the C does — in `sei_to_caption_
    /// frame` they come from the [`Cea708::init`] before the loop or the
    /// previous message).
    pub fn parse_h262(&mut self, data: &[u8]) -> Status {
        if data.len() < 7 {
            return Status::Error;
        }
        self.user_identifier = (u32::from(data[0]) << 24)
            | (u32::from(data[1]) << 16)
            | (u32::from(data[2]) << 8)
            | u32::from(data[3]);
        self.user_data_type_code = data[4];
        if self.user_data_type_code == 3 {
            self.parse_user_data_structure(&data[5..]);
        }
        Status::Ok
    }

    /// `cea708_add_cc_data` — append one CC entry (marker `0x1F`, valid,
    /// type, data). Returns false when the packet is full (31 entries —
    /// the C's `31 <= cc_count` guard; the 32nd slot is never used).
    pub fn add_cc_data(&mut self, valid: bool, cc_type: CcType, cc_data: u16) -> bool {
        if self.user_data.cc_count >= 31 {
            return false;
        }
        let slot = self.user_data.cc_count as usize;
        self.user_data.cc_data[slot] = CcData {
            marker_bits: 0x1F,
            cc_valid: valid,
            cc_type,
            cc_data,
        };
        self.user_data.cc_count += 1;
        true
    }

    /// The rendered size in bytes (including the trailing `0xFF` marker).
    #[must_use]
    pub fn rendered_size(&self) -> usize {
        let mut total = 3;
        if self.provider == T35_PROVIDER_ATSC {
            total += 4;
        }
        if self.provider == T35_PROVIDER_ATSC || self.provider == T35_PROVIDER_DIRECT_TV {
            total += 1;
        }
        if self.provider == T35_PROVIDER_DIRECT_TV {
            total += 1;
        }
        total += 2 + 3 * self.user_data.cc_count as usize + 1;
        total
    }

    /// `cea708_render` — render the packet into `data` (the C's ITU-T T.35
    /// layout: country, provider (2 bytes), the ATSC user identifier (4
    /// bytes), the type code, the DirecTV length, the flag/count byte + the
    /// EM-data byte, the 3-byte CC entries, and the trailing `0xFF` marker
    /// byte — which the C writes past the last entry and counts in the
    /// returned size). Returns the size; `None` when `data` is too small
    /// (the C trusts the caller's buffer — OBS passes [`CEA608_MAX_SIZE`]
    /// bytes and the maximum render is 104; documented deviation).
    pub fn render(&self, data: &mut [u8]) -> Option<usize> {
        if data.len() < self.rendered_size() {
            return None;
        }
        let mut total = 0;
        data[total] = self.country as u8; // the C's u8 truncation
        data[total + 1] = (self.provider >> 8) as u8;
        data[total + 2] = self.provider as u8;
        total += 3;
        if self.provider == T35_PROVIDER_ATSC {
            data[total] = (self.user_identifier >> 24) as u8;
            data[total + 1] = (self.user_identifier >> 16) as u8;
            data[total + 2] = (self.user_identifier >> 8) as u8;
            data[total + 3] = self.user_identifier as u8;
            total += 4;
        }
        if self.provider == T35_PROVIDER_ATSC || self.provider == T35_PROVIDER_DIRECT_TV {
            data[total] = self.user_data_type_code;
            total += 1;
        }
        if self.provider == T35_PROVIDER_DIRECT_TV {
            data[total] = self.directv_user_data_length;
            total += 1;
        }
        data[total + 1] = self.user_data.em_data;
        data[total] = (u8::from(self.user_data.process_em_data) * 0x80)
            | (u8::from(self.user_data.process_cc_data) * 0x40)
            | (u8::from(self.user_data.additional_data) * 0x20)
            | (self.user_data.cc_count & 0x1F);
        total += 2;
        for cc in self
            .user_data
            .cc_data
            .iter()
            .take(self.user_data.cc_count as usize)
        {
            data[total] = cc.marker_bits << 3 | u8::from(cc.cc_valid) << 2 | cc.cc_type.bits();
            data[total + 1] = (cc.cc_data >> 8) as u8; // the C's u8 truncation
            data[total + 2] = cc.cc_data as u8;
            total += 3;
        }
        data[total] = 0xFF; // marker bits (the C's trailing byte)
        Some(total + 1)
    }

    /// `cea708_to_caption_frame` — decode the packet's field-1 valid CC
    /// words into the frame, GA94-gated, with the sticky status merge.
    pub fn to_caption_frame(&self, frame: &mut Frame) -> Status {
        let mut status = Status::Ok;
        if self.user_identifier == GA94 {
            for i in 0..self.user_data.cc_count as usize {
                let (valid, cc_type, cc_data) = self
                    .cc_data_at(i)
                    .expect("cc_count ≤ 31 bounds the iteration");
                if valid && cc_type == CcType::Field1 {
                    status = status_update(status, frame.decode(cc_data, self.timestamp));
                }
            }
        }
        status
    }
}

/// `cea708_encode_cc_data` — build a CC entry (marker `0x1F`).
#[must_use]
pub fn encode_cc_data(cc_valid: bool, cc_type: CcType, cc_data: u16) -> CcData {
    CcData {
        marker_bits: 0x1F,
        cc_valid,
        cc_type,
        cc_data,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn init_defaults() {
        let c = Cea708::init(2.5);
        assert_eq!(c.country, 181);
        assert_eq!(c.provider, 49);
        assert_eq!(c.user_identifier, GA94);
        assert_eq!(c.user_data_type_code, 3);
        assert!(c.user_data.process_cc_data);
        assert!(!c.user_data.process_em_data);
        assert!(!c.user_data.additional_data);
        assert_eq!(c.user_data.em_data, 0xFF);
        assert_eq!(c.cc_count(), 0);
        assert_eq!(c.timestamp, 2.5);
    }

    #[test]
    fn render_roundtrip_parse() {
        // init → add a few words → render → parse back (the OBS path:
        // cea708_add_cc_data + cea708_render, then cea708_parse_h264).
        let mut c = Cea708::init(1.0);
        assert!(c.add_cc_data(true, CcType::Field1, 0x9420));
        assert!(c.add_cc_data(true, CcType::Field1, 0x8080));
        let mut buf = [0u8; CEA608_MAX_SIZE];
        let n = c.render(&mut buf).unwrap();
        assert_eq!(n, c.rendered_size());
        // layout: country 181, provider 49 (ATSC), GA94, type 3, flags+count,
        // em 0xFF, then the CC entries, then the 0xFF marker.
        assert_eq!(buf[0], 181);
        assert_eq!(&buf[1..3], &[0x00, 49]);
        assert_eq!(&buf[3..7], b"GA94");
        assert_eq!(buf[7], 3); // type code
        assert_eq!(buf[8], 0x42); // flags: process_cc | count 2
        assert_eq!(buf[9], 0xFF); // em data
        assert_eq!(buf[10], 0xFC); // marker 0x1F << 3 | valid << 2 | type 0
        assert_eq!(&buf[11..13], &[0x94, 0x20]);
        assert_eq!(buf[13], 0xFC);
        assert_eq!(&buf[14..16], &[0x80, 0x80]);
        assert_eq!(buf[16], 0xFF); // the trailing marker byte
        assert_eq!(n, 17);
        // parse it back
        let mut p = Cea708::init(0.0);
        assert_eq!(p.parse_h264(&buf[..n]), Status::Ok);
        assert_eq!(p.country, 181);
        assert_eq!(p.provider, 49);
        assert_eq!(p.user_identifier, GA94);
        assert_eq!(p.user_data_type_code, 3);
        assert_eq!(p.cc_count(), 2);
        assert_eq!(p.cc_data_at(0), Some((true, CcType::Field1, 0x9420)));
        assert_eq!(p.cc_data_at(1), Some((true, CcType::Field1, 0x8080)));
        assert_eq!(p.timestamp, 0.0); // parse does not touch the timestamp
    }

    #[test]
    fn render_too_small_is_none() {
        let c = Cea708::init(0.0);
        let mut buf = [0u8; 3]; // too small (needs 3+4+1+2+1 = 11)
        assert!(c.render(&mut buf).is_none());
    }

    #[test]
    fn add_cc_data_fills_at_31() {
        let mut c = Cea708::init(0.0);
        for i in 0..31 {
            assert!(c.add_cc_data(true, CcType::Field1, i as u16), "slot {i}");
        }
        assert!(!c.add_cc_data(true, CcType::Field1, 99)); // full
        assert_eq!(c.cc_count(), 31);
        assert_eq!(c.user_data.cc_data[30].cc_data, 30);
    }

    #[test]
    fn parse_h264_truncated_leaves_fields() {
        // 3 bytes, non-ATSC provider (0x30): country/provider set, no
        // type code, no structure → Ok
        let mut c = Cea708::init(1.0);
        assert_eq!(c.parse_h264(&[0xB5, 0x00, 0x30]), Status::Ok);
        assert_eq!(c.country, 0xB5);
        assert_eq!(c.provider, 0x30);
        assert_eq!(c.user_data_type_code, 0);
        // ATSC provider (0x31 = 49) with a truncated identifier → error;
        // country/provider already set, user_identifier zeroed (the C's
        // goto-error leaves the fields set before the error)
        let mut c2 = Cea708::init(0.0);
        assert_eq!(
            c2.parse_h264(&[0xB5, 0x00, 0x31, 0x47, 0x41]),
            Status::Error
        );
        assert_eq!(c2.country, 0xB5);
        assert_eq!(c2.provider, 0x31);
        assert_eq!(c2.user_identifier, 0); // set to 0 before the ATSC branch
        // shorter than 3 → error, nothing touched
        let mut c3 = Cea708::init(1.0);
        assert_eq!(c3.parse_h264(&[0xB5, 0x00]), Status::Error);
        assert_eq!(c3.country, COUNTRY_UNITED_STATES); // untouched (init value)
        assert_eq!(c3.provider, T35_PROVIDER_ATSC);
    }

    #[test]
    fn parse_h264_provider_zero_skips_one_byte() {
        // country 0 + provider 0 → skip one byte (the onCaptionInfo quirk);
        // the type code stays 0, so NO user-data structure is parsed (the
        // C's type-3 branch requires type code 3) — user_data keeps the
        // init values.
        let mut c = Cea708::init(0.0);
        let data = [0x00, 0x00, 0x00, 0x00, 0x42, 0xFF, 0x9F, 0x94, 0x20];
        assert_eq!(c.parse_h264(&data), Status::Ok);
        assert_eq!(c.user_data_type_code, 0); // the zero-provider branch does not set it
        assert_eq!(c.cc_count(), 0); // no structure parsed
        assert_eq!(c.user_data.em_data, 0xFF); // init value kept
        assert!(c.user_data.process_cc_data);
    }

    #[test]
    fn parse_h262() {
        // 4-byte identifier + type + structure + a trailing marker byte.
        // The C's entry loop requires `3 < size` STRICTLY per entry — a
        // single 3-byte entry with exactly 3 bytes left is NOT parsed; real
        // streams carry the trailing 0xFF marker byte (the C's own
        // onCaptionInfo example comment shows it), which provides the +1.
        let mut data = Vec::new();
        data.extend_from_slice(b"GA94");
        data.push(3);
        data.push(0x41); // flags: process_cc + count 1
        data.push(0xFF); // em
        data.extend_from_slice(&[0xFC, 0x94, 0x20]); // one CC entry (marker 0x1F, valid, field 1)
        data.push(0xFF); // trailing marker byte
        let mut c = Cea708::init(0.0);
        assert_eq!(c.parse_h262(&data), Status::Ok);
        assert_eq!(c.user_identifier, GA94);
        assert_eq!(c.user_data_type_code, 3);
        assert_eq!(c.cc_count(), 1);
        assert_eq!(c.cc_data_at(0), Some((true, CcType::Field1, 0x9420)));
        // without the trailing byte the entry is NOT parsed (the C's strict
        // `3 < size` — pinned)
        let mut c2 = Cea708::init(0.0);
        assert_eq!(c2.parse_h262(&data[..data.len() - 1]), Status::Ok);
        assert_eq!(c2.cc_count(), 1); // the count field still says 1...
        assert_eq!(c2.cc_data_at(0), Some((false, CcType::Field1, 0))); // ...but no entry was parsed
        // too short
        let mut c3 = Cea708::init(0.0);
        assert_eq!(c3.parse_h262(&[0u8; 6]), Status::Error);
    }

    #[test]
    fn to_caption_frame_ga94_gated() {
        use crate::eia608;
        // GA94 + a field-1 word → the frame decodes it
        let mut c = Cea708::init(1.0);
        c.add_cc_data(true, CcType::Field1, eia608::parity(0x1420)); // POP ON
        let mut f = Frame::new();
        assert_eq!(c.to_caption_frame(&mut f), Status::Ok);
        assert_eq!(f.write, crate::WriteTarget::Back);
        // a non-GA94 identifier → nothing decoded
        let mut c2 = Cea708::init(1.0);
        c2.user_identifier = DTG1;
        c2.add_cc_data(true, CcType::Field1, eia608::parity(0x1420));
        let mut f2 = Frame::new();
        assert_eq!(c2.to_caption_frame(&mut f2), Status::Ok);
        assert_eq!(f2.write, crate::WriteTarget::None);
        // an invalid or field-2 word → skipped
        let mut c3 = Cea708::init(1.0);
        c3.add_cc_data(false, CcType::Field1, eia608::parity(0x1420));
        c3.add_cc_data(true, CcType::Field2, eia608::parity(0x1420));
        let mut f3 = Frame::new();
        assert_eq!(c3.to_caption_frame(&mut f3), Status::Ok);
        assert_eq!(f3.write, crate::WriteTarget::None);
    }

    #[test]
    fn encode_cc_data_shape() {
        let cc = encode_cc_data(true, CcType::Field1, 0x1234);
        assert_eq!(cc.marker_bits, 0x1F);
        assert!(cc.cc_valid);
        assert_eq!(cc.cc_type, CcType::Field1);
        assert_eq!(cc.cc_data, 0x1234);
    }
}
