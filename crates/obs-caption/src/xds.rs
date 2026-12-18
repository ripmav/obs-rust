//! The CEA-608 XDS (data services) state machine — `xds.c/.h` (P2-21.1).
//!
//! Ported faithfully: XDS packets ride the CEA-608 data channel as word
//! pairs; [`Xds::decode`] walks the two-state machine (class/type word →
//! content words → checksum word `0x8Fxx`), collecting up to 32 content
//! bytes. Reached from [`crate::frame::Frame::decode`] while a packet is in
//! progress (`frame->xds.state`) or when an [`eia608::is_xds`] word arrives.
//!
//! Reference: <http://www.theneitherworld.com/mcpoodle/SCC_TOOLS/DOCS/CC_XDS.HTML#PR>
//! (the C's doc link).

use crate::frame::Status;

/// `xds_t` (`xds.h`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Xds {
    /// The machine state: 0 = idle, 1 = collecting content.
    pub state: i32,
    /// The XDS class code (bits 8..12 of the first word).
    pub class_code: u8,
    /// The XDS type (bits 0..4 of the first word).
    pub type_code: u8,
    /// The collected content byte count (0..32).
    pub size: u32,
    /// The collected content bytes.
    pub content: [u8; 32],
    /// The checksum word's payload (bits 0..7 of the `0x8F`-marked word).
    pub checksum: u8,
}

impl Xds {
    /// `xds_init` — zero the whole structure.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// `xds_decode` — feed one CEA-608 word. State 0 (and any unexpected
    /// state — the C's `default:`): start a new packet (class/type from the
    /// word, state 1, [`Status::Ok`]). State 1: the checksum word
    /// (`0x8F00 == cc & 0xFF00`) finishes the packet (state 0,
    /// [`Status::Ready`]); a content word appends two bytes while `size < 32`
    /// ([`Status::Ok`]); a content word past the full buffer falls out of
    /// the switch to state 0 + [`Status::Error`] (the C's fall-through).
    pub fn decode(&mut self, cc: u16) -> Status {
        if self.state == 1 {
            if 0x8F00 == (cc & 0xFF00) {
                self.checksum = (cc & 0x007F) as u8;
                self.state = 0;
                return Status::Ready;
            }
            if self.size < 32 {
                self.content[self.size as usize] = ((cc & 0x7F00) >> 8) as u8;
                self.size += 1;
                self.content[self.size as usize] = (cc & 0x007F) as u8;
                self.size += 1;
                return Status::Ok;
            }
            // fall through to the error tail (the C's case-1 fall-out)
        } else {
            *self = Self::default();
            self.class_code = ((cc & 0x0F00) >> 8) as u8;
            self.type_code = (cc & 0x000F) as u8;
            self.state = 1;
            return Status::Ok;
        }
        self.state = 0;
        Status::Error
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packet_lifecycle() {
        let mut x = Xds::new();
        // class/type word: class 2, type 0
        assert_eq!(x.decode(0x3200), Status::Ok); // decode uses the raw bits
        assert_eq!(x.state, 1);
        assert_eq!(x.class_code, 2); // (0x3200 & 0x0F00) >> 8 = 2
        // content words: two bytes each
        assert_eq!(x.decode(0x4142), Status::Ok); // 'A' 'B'
        assert_eq!(x.decode(0x4344), Status::Ok);
        assert_eq!(x.size, 4);
        assert_eq!(&x.content[..4], b"ABCD");
        // checksum word
        assert_eq!(x.decode(0x8F5A), Status::Ready);
        assert_eq!(x.checksum, 0x5A);
        assert_eq!(x.state, 0);
    }

    #[test]
    fn overflow_is_an_error() {
        let mut x = Xds::new();
        x.decode(0x0000); // start (class 0, type 0)
        for i in 0..16 {
            // 16 content words = 32 bytes = full
            assert_eq!(x.decode(0x1000 + i as u16), Status::Ok, "word {i}");
        }
        assert_eq!(x.size, 32);
        // one more content word → error, state reset
        assert_eq!(x.decode(0x2020), Status::Error);
        assert_eq!(x.state, 0);
        // a fresh word starts a new packet again
        assert_eq!(x.decode(0x0F0F), Status::Ok);
        assert_eq!(x.state, 1);
    }

    #[test]
    fn class_type_extraction() {
        let mut x = Xds::new();
        // the C masks: class = (cc & 0x0F00) >> 8, type = cc & 0x000F
        x.decode(0x0C05);
        assert_eq!(x.class_code, 0x0C);
        assert_eq!(x.type_code, 0x05);
    }
}
