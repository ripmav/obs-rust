//! The UTF-8 → CEA-608 word matcher — `eia608_from_utf8.c` (P2-21.1).
//!
//! The C file is re2c-generated from `eia608_from_utf8.re2c`: a DFA over
//! the NUL-terminated input that matches the FIRST character and returns
//! its CEA-608 word (0 = not encodable); any trailing characters are
//! ignored (the C rules return on the first match). This port is the same
//! matcher as an explicit byte-pattern match — the DFA's reachable
//! accept/reject states, transcribed rule-for-rule from the generated
//! switch tree (the C comments name each character).
//!
//! The word forms the matcher produces:
//!
//! - ASCII (0x20..0x7E, minus the remapped punctuation below): the basicna
//!   single-character word `(b << 8)` — the C's `(s[0] << 8) & 0xFF00`;
//! - punctuation remaps to typographic characters (`'` → U+2019, `` ` `` →
//!   U+2018, `*`, `\`, `^`, `_`, `{`, `|`, `}`, `~` → westeu words);
//! - the 2-byte U+00A0..U+00FF and 3-byte U+2000-range characters →
//!   specialna / westeu words, or basicna words carrying the character's
//!   table index (e.g. á U+00E1 → `0x2A00` = index 10);
//! - DEL (0x7F) → 0 (the C comment says "Need to set bits 9 and 12!
//!   return 0x1421" but the rule returns `0x0000` — faithful);
//! - control bytes, lone/truncated lead bytes and everything unmapped → 0.
//!
//! Bound equivalence: the C DFA reads past the first byte only for the
//! multi-byte lead bytes, and its input is always NUL-terminated (a
//! truncated sequence reads the NUL and falls to the default rule → 0);
//! the port's bounded `get()` past the slice end yields 0 — equivalent for
//! every NUL-terminated input (the only kind the C ever sees).

/// `_eia608_from_utf8` — the CEA-608 word for the first character of `s`
/// (0 when the character is not CEA-608-encodable or `s` is empty).
#[must_use]
pub fn from_utf8(s: &[u8]) -> u16 {
    let Some(&b0) = s.first() else {
        return 0; // the C: `if (0==s) return 0x0000;`
    };
    // ASCII range: 0x20..0x7E minus the remapped punctuation and DEL.
    match b0 {
        0x00..=0x1F => 0,                // NUL + control bytes (yy2/yy4)
        0x27 => 0x1229,                  // APOSTROPHE -> RIGHT_SINGLE_QUOTATION_MARK
        0x2A => 0x1228,                  // ASTERISK
        0x5C => 0x132B,                  // REVERSE_SOLIDUS
        0x5E => 0x132C,                  // CIRCUMFLEX_ACCENT
        0x5F => 0x132D,                  // LOW_LINE
        0x60 => 0x1226,                  // GRAVE_ACCENT -> LEFT_SINGLE_QUOTATION_MARK
        0x7B => 0x1329,                  // LEFT_CURLY_BRACKET
        0x7C => 0x132E,                  // VERTICAL_LINE
        0x7D => 0x132A,                  // RIGHT_CURLY_BRACKET
        0x7E => 0x132F,                  // TILDE
        0x7F => 0,                       // DEL/BACKSPACE (the C returns 0x0000)
        0x20..=0x7A => (b0 as u16) << 8, // ASCII range (yy6)
        0xC2 => {
            // 2-byte U+00A0..U+00BF (yy30)
            match s.get(1) {
                Some(&0xA0) => 0x1139, // NO_BREAK_SPACE
                Some(&0xA1) => 0x1227, // INVERTED_EXCLAMATION_MARK
                Some(&0xA2) => 0x1135, // CENT_SIGN
                Some(&0xA3) => 0x1136, // POUND_SIGN
                Some(&0xA4) => 0x1336, // CURRENCY_SIGN
                Some(&0xA5) => 0x1335, // YEN_SIGN
                Some(&0xA6) => 0x1337, // BROKEN_BAR
                Some(&0xA9) => 0x122B, // COPYRIGHT_SIGN
                Some(&0xAB) => 0x123E, // LEFT_POINTING_DOUBLE_ANGLE_QUOTATION_MARK
                Some(&0xAE) => 0x1130, // REGISTERED_SIGN
                Some(&0xB0) => 0x1131, // DEGREE_SIGN
                Some(&0xBB) => 0x123F, // RIGHT_POINTING_DOUBLE_ANGLE_QUOTATION_MARK
                Some(&0xBD) => 0x1132, // VULGAR_FRACTION_ONE_HALF
                Some(&0xBF) => 0x1133, // INVERTED_QUESTION_MARK
                _ => 0,
            }
        }
        0xC3 => {
            // 2-byte U+00C0..U+00FF (yy31)
            match s.get(1) {
                Some(&0x80) => 0x1230, // A_WITH_GRAVE
                Some(&0x81) => 0x1220, // A_WITH_ACUTE
                Some(&0x82) => 0x1231, // A_WITH_CIRCUMFLEX
                Some(&0x83) => 0x1320, // A_WITH_TILDE
                Some(&0x84) => 0x1330, // A_WITH_DIAERESIS
                Some(&0x85) => 0x1338, // A_WITH_RING_ABOVE
                Some(&0x87) => 0x1232, // C_WITH_CEDILLA
                Some(&0x88) => 0x1233, // E_WITH_GRAVE
                Some(&0x89) => 0x1221, // E_WITH_ACUTE
                Some(&0x8A) => 0x1234, // E_WITH_CIRCUMFLEX
                Some(&0x8B) => 0x1235, // E_WITH_DIAERESIS
                Some(&0x8C) => 0x1323, // I_WITH_GRAVE
                Some(&0x8D) => 0x1322, // I_WITH_ACUTE
                Some(&0x8E) => 0x1237, // I_WITH_CIRCUMFLEX
                Some(&0x8F) => 0x1238, // I_WITH_DIAERESIS
                Some(&0x91) => 0x7D00, // N_WITH_TILDE (basicna index 0x5D)
                Some(&0x92) => 0x1325, // O_WITH_GRAVE
                Some(&0x93) => 0x1222, // O_WITH_ACUTE
                Some(&0x94) => 0x123A, // O_WITH_CIRCUMFLEX
                Some(&0x95) => 0x1327, // O_WITH_TILDE
                Some(&0x96) => 0x1332, // O_WITH_DIAERESIS
                Some(&0x98) => 0x133A, // O_WITH_STROKE
                Some(&0x99) => 0x123B, // U_WITH_GRAVE
                Some(&0x9A) => 0x1223, // U_WITH_ACUTE
                Some(&0x9B) => 0x123D, // U_WITH_CIRCUMFLEX
                Some(&0x9C) => 0x1224, // U_WITH_DIAERESIS
                Some(&0x9F) => 0x1334, // SHARP_S
                Some(&0xA0) => 0x1138, // a_WITH_GRAVE
                Some(&0xA1) => 0x2A00, // a_WITH_ACUTE (basicna index 10)
                Some(&0xA2) => 0x113B, // a_WITH_CIRCUMFLEX
                Some(&0xA3) => 0x1321, // a_WITH_TILDE
                Some(&0xA4) => 0x1331, // a_WITH_DIAERESIS
                Some(&0xA5) => 0x1339, // a_WITH_RING_ABOVE
                Some(&0xA7) => 0x7B00, // c_WITH_CEDILLA (basicna index 0x5B)
                Some(&0xA8) => 0x113A, // e_WITH_GRAVE
                Some(&0xA9) => 0x5C00, // e_WITH_ACUTE (basicna index 0x3C)
                Some(&0xAA) => 0x113C, // e_WITH_CIRCUMFLEX
                Some(&0xAB) => 0x1236, // e_WITH_DIAERESIS
                Some(&0xAC) => 0x1324, // i_WITH_GRAVE
                Some(&0xAD) => 0x5E00, // i_WITH_ACUTE (basicna index 0x3E)
                Some(&0xAE) => 0x113D, // i_WITH_CIRCUMFLEX
                Some(&0xAF) => 0x1239, // i_WITH_DIAERESIS
                Some(&0xB1) => 0x7E00, // n_WITH_TILDE (basicna index 0x5E)
                Some(&0xB2) => 0x1326, // o_WITH_GRAVE
                Some(&0xB3) => 0x5F00, // o_WITH_ACUTE (basicna index 0x3F)
                Some(&0xB4) => 0x113E, // o_WITH_CIRCUMFLEX
                Some(&0xB5) => 0x1328, // o_WITH_TILDE
                Some(&0xB6) => 0x1333, // o_WITH_DIAERESIS
                Some(&0xB7) => 0x7C00, // DIVISION_SIGN (basicna index 0x5C)
                Some(&0xB8) => 0x133B, // o_WITH_STROKE
                Some(&0xB9) => 0x123C, // u_WITH_GRAVE
                Some(&0xBA) => 0x6000, // u_WITH_ACUTE (basicna index 0x40)
                Some(&0xBB) => 0x113F, // u_WITH_CIRCUMFLEX
                Some(&0xBC) => 0x1225, // u_WITH_DIAERESIS
                _ => 0,
            }
        }
        0xE2 => {
            // 3-byte U+2000-range (yy32 + the marker-backtracking rules)
            match (s.get(1), s.get(2)) {
                (Some(&0x80), Some(&0x94)) => 0x122A, // EM_DASH
                (Some(&0x80), Some(&0x98)) => 0x1226, // LEFT_SINGLE_QUOTATION_MARK
                (Some(&0x80), Some(&0x99)) => 0x2700, // RIGHT_SINGLE_QUOTATION_MARK -> APOSTROPHE
                (Some(&0x80), Some(&0x9C)) => 0x122E, // LEFT_DOUBLE_QUOTATION_MARK
                (Some(&0x80), Some(&0x9D)) => 0x122F, // RIGHT_DOUBLE_QUOTATION_MARK
                (Some(&0x80), Some(&0xA2)) => 0x122D, // BULLET
                (Some(&0x84), Some(&0xA0)) => 0x122C, // SERVICE_MARK
                (Some(&0x84), Some(&0xA2)) => 0x1134, // TRADE_MARK_SIGN
                (Some(&0x94), Some(&0x8C)) => 0x133C, // BOX_DRAWINGS_LIGHT_DOWN_AND_RIGHT
                (Some(&0x94), Some(&0x90)) => 0x133D, // BOX_DRAWINGS_LIGHT_DOWN_AND_LEFT
                (Some(&0x94), Some(&0x94)) => 0x133E, // BOX_DRAWINGS_LIGHT_UP_AND_RIGHT
                (Some(&0x94), Some(&0x98)) => 0x133F, // BOX_DRAWINGS_LIGHT_UP_AND_LEFT
                (Some(&0x96), Some(&0x88)) => 0x7F00, // FULL_BLOCK (basicna index 0x5F)
                (Some(&0x99), Some(&0xAA)) => 0x1137, // EIGHTH_NOTE
                _ => 0,
            }
        }
        // 0x80..0xC1, 0xC4..0xE1, 0xE3..0xFF: not lead bytes of any mapped
        // sequence (yy4 — the DEFAULT_RULE).
        _ => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{charmap, eia608};

    #[test]
    fn ascii_and_remaps() {
        assert_eq!(from_utf8(b"A"), 0x4100);
        assert_eq!(from_utf8(b" "), 0x2000);
        assert_eq!(from_utf8(b"~"), 0x132F);
        assert_eq!(from_utf8(b"'"), 0x1229);
        assert_eq!(from_utf8(b"`"), 0x1226);
        assert_eq!(from_utf8(b"\x7f"), 0); // DEL → 0 (the C's actual rule)
        assert_eq!(from_utf8(b"\x01"), 0);
        assert_eq!(from_utf8(b""), 0);
        // trailing characters are ignored (the C matches the first char)
        assert_eq!(from_utf8(b"AB"), 0x4100);
    }

    #[test]
    fn two_byte_chars() {
        assert_eq!(from_utf8("\u{e1}".as_bytes()), 0x2A00); // á
        assert_eq!(from_utf8("\u{ae}".as_bytes()), 0x1130); // ®
        assert_eq!(from_utf8("\u{a0}".as_bytes()), 0x1139); // NBSP
        assert_eq!(from_utf8("\u{fc}".as_bytes()), 0x1225); // ü
        assert_eq!(from_utf8("\u{dc}".as_bytes()), 0x1224); // Ü
        assert_eq!(from_utf8("\u{df}".as_bytes()), 0x1334); // ß
        // unmapped continuation / truncated sequence
        assert_eq!(from_utf8(&[0xC2]), 0);
        assert_eq!(from_utf8(&[0xC2, 0x00]), 0);
        assert_eq!(from_utf8(&[0xC3, 0x86]), 0); // Æ — not in the table
    }

    #[test]
    fn three_byte_chars() {
        assert_eq!(from_utf8("\u{2014}".as_bytes()), 0x122A); // —
        assert_eq!(from_utf8("\u{2019}".as_bytes()), 0x2700); // ’
        assert_eq!(from_utf8("\u{2588}".as_bytes()), 0x7F00); // █
        assert_eq!(from_utf8("\u{266A}".as_bytes()), 0x1137); // ♪
        assert_eq!(from_utf8("\u{250c}".as_bytes()), 0x133C); // ┌
        assert_eq!(from_utf8(&[0xE2, 0x80]), 0); // truncated
        assert_eq!(from_utf8(&[0xE2, 0x80, 0x00]), 0);
    }

    #[test]
    fn every_charmap_entry_is_encodable_and_consistent() {
        // Every character of the CEA-608 table must be encodable (the
        // re2c table was built from it), and the encode → decode → encode
        // round trip must be stable (the punctuation remaps shift the
        // character but the word is a fixed point of the second hop).
        for (i, e) in charmap::CHAR_MAP.iter().enumerate() {
            let w = from_utf8(e);
            assert_ne!(
                w,
                0,
                "charmap[{i}] not encodable: {:?}",
                std::str::from_utf8(e)
            );
            let decoded = eia608::to_utf8(w);
            assert!(
                decoded.size >= 1,
                "charmap[{i}] word {w:04x} decodes to nothing"
            );
            assert!(
                !decoded.char1.is_empty(),
                "charmap[{i}] word {w:04x} has no char1"
            );
            // the decoded character re-encodes to the same word
            assert_eq!(
                from_utf8(decoded.char1),
                w,
                "charmap[{i}]: {:?} → {w:04x} → {:?} re-encodes differently",
                std::str::from_utf8(e),
                std::str::from_utf8(decoded.char1),
            );
            // and the decoded character is itself a table character
            assert!(
                charmap::CHAR_MAP.contains(&decoded.char1),
                "charmap[{i}]: decoded {:?} is not a table character",
                std::str::from_utf8(decoded.char1),
            );
        }
    }

    #[test]
    fn charmap_index_layout() {
        // The basicna index words the matcher produces for accented letters
        // match the table positions (the C's `(s[0]<<8)` form for ASCII and
        // the index-carrying words for the 2-byte letters).
        assert_eq!(from_utf8("\u{d1}".as_bytes()), 0x7D00); // Ñ → index 0x5D = 93
        assert_eq!(charmap::CHAR_MAP[93], "\u{d1}".as_bytes());
        assert_eq!(from_utf8("\u{f7}".as_bytes()), 0x7C00); // ÷ → index 0x5C = 92
        assert_eq!(charmap::CHAR_MAP[92], "\u{f7}".as_bytes());
    }
}
