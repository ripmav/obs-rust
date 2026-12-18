//! The CEA-608 character table — `eia608_charmap.c/.h` (P2-21.1).
//!
//! **Generated from the pinned C** — do not hand-edit. Regenerate with:
//! `python3 tools/gen-caption-charmap.py` (the script parses the
//! `EIA608_CHAR_*` macros of `deps/libcaption/caption/eia608_charmap.h`
//! and the array order of `deps/libcaption/src/eia608_charmap.c` and
//! emits this file as byte-string literals; every entry is asserted to
//! be valid UTF-8 at generation time).
//!
//! Index layout (`eia608_charmap.c` header comment): 0–95 basic North
//! American, 96–111 special North American, 112–127 extended Western
//! European (Spanish/Miscellaneous), 128–143 (French), 144–159
//! (Portuguese), 160–175 (German/Danish). The C table has
//! `EIA608_CHAR_COUNT` = 176 entries; `eia608_to_index` maps a
//! CEA-608 word to an index (out-of-range indexes read as the empty
//! string — [`char_at`]).

/// `EIA608_CHAR_COUNT` (`eia608_charmap.h`).
pub const CHAR_COUNT: usize = 176;

/// `EIA608_CHAR_NULL` (`eia608_charmap.h`) — the empty character.
pub const CHAR_NULL: &[u8] = b"";

/// `EIA608_CHAR_SPACE` (`eia608_charmap.h`) — table index 0 (the C's
/// `sei_from_caption_frame` dummy character for westeu replace-
/// previous).
pub const CHAR_SPACE: &[u8] = CHAR_MAP[0];

/// `eia608_char_map[EIA608_CHAR_COUNT]` — the character for each
/// CEA-608 character index, as UTF-8 bytes (no NUL terminator; the
/// C entries are NUL-terminated `char*` literals).
pub const CHAR_MAP: [&[u8]; CHAR_COUNT] = [
    b"\x20",         // 0: EIA608_CHAR_SPACE
    b"\x21",         // 1: EIA608_CHAR_EXCLAMATION_MARK
    b"\x22",         // 2: EIA608_CHAR_QUOTATION_MARK
    b"\x23",         // 3: EIA608_CHAR_NUMBER_SIGN
    b"\x24",         // 4: EIA608_CHAR_DOLLAR_SIGN
    b"\x25",         // 5: EIA608_CHAR_PERCENT_SIGN
    b"\x26",         // 6: EIA608_CHAR_AMPERSAND
    b"\xe2\x80\x99", // 7: EIA608_CHAR_RIGHT_SINGLE_QUOTATION_MARK
    b"\x28",         // 8: EIA608_CHAR_LEFT_PARENTHESIS
    b"\x29",         // 9: EIA608_CHAR_RIGHT_PARENTHESIS
    b"\xc3\xa1",     // 10: EIA608_CHAR_LATIN_SMALL_LETTER_A_WITH_ACUTE
    b"\x2b",         // 11: EIA608_CHAR_PLUS_SIGN
    b"\x2c",         // 12: EIA608_CHAR_COMMA
    b"\x2d",         // 13: EIA608_CHAR_HYPHEN_MINUS
    b"\x2e",         // 14: EIA608_CHAR_FULL_STOP
    b"\x2f",         // 15: EIA608_CHAR_SOLIDUS
    b"\x30",         // 16: EIA608_CHAR_DIGIT_ZERO
    b"\x31",         // 17: EIA608_CHAR_DIGIT_ONE
    b"\x32",         // 18: EIA608_CHAR_DIGIT_TWO
    b"\x33",         // 19: EIA608_CHAR_DIGIT_THREE
    b"\x34",         // 20: EIA608_CHAR_DIGIT_FOUR
    b"\x35",         // 21: EIA608_CHAR_DIGIT_FIVE
    b"\x36",         // 22: EIA608_CHAR_DIGIT_SIX
    b"\x37",         // 23: EIA608_CHAR_DIGIT_SEVEN
    b"\x38",         // 24: EIA608_CHAR_DIGIT_EIGHT
    b"\x39",         // 25: EIA608_CHAR_DIGIT_NINE
    b"\x3a",         // 26: EIA608_CHAR_COLON
    b"\x3b",         // 27: EIA608_CHAR_SEMICOLON
    b"\x3c",         // 28: EIA608_CHAR_LESS_THAN_SIGN
    b"\x3d",         // 29: EIA608_CHAR_EQUALS_SIGN
    b"\x3e",         // 30: EIA608_CHAR_GREATER_THAN_SIGN
    b"\x3f",         // 31: EIA608_CHAR_QUESTION_MARK
    b"\x40",         // 32: EIA608_CHAR_COMMERCIAL_AT
    b"\x41",         // 33: EIA608_CHAR_LATIN_CAPITAL_LETTER_A
    b"\x42",         // 34: EIA608_CHAR_LATIN_CAPITAL_LETTER_B
    b"\x43",         // 35: EIA608_CHAR_LATIN_CAPITAL_LETTER_C
    b"\x44",         // 36: EIA608_CHAR_LATIN_CAPITAL_LETTER_D
    b"\x45",         // 37: EIA608_CHAR_LATIN_CAPITAL_LETTER_E
    b"\x46",         // 38: EIA608_CHAR_LATIN_CAPITAL_LETTER_F
    b"\x47",         // 39: EIA608_CHAR_LATIN_CAPITAL_LETTER_G
    b"\x48",         // 40: EIA608_CHAR_LATIN_CAPITAL_LETTER_H
    b"\x49",         // 41: EIA608_CHAR_LATIN_CAPITAL_LETTER_I
    b"\x4a",         // 42: EIA608_CHAR_LATIN_CAPITAL_LETTER_J
    b"\x4b",         // 43: EIA608_CHAR_LATIN_CAPITAL_LETTER_K
    b"\x4c",         // 44: EIA608_CHAR_LATIN_CAPITAL_LETTER_L
    b"\x4d",         // 45: EIA608_CHAR_LATIN_CAPITAL_LETTER_M
    b"\x4e",         // 46: EIA608_CHAR_LATIN_CAPITAL_LETTER_N
    b"\x4f",         // 47: EIA608_CHAR_LATIN_CAPITAL_LETTER_O
    b"\x50",         // 48: EIA608_CHAR_LATIN_CAPITAL_LETTER_P
    b"\x51",         // 49: EIA608_CHAR_LATIN_CAPITAL_LETTER_Q
    b"\x52",         // 50: EIA608_CHAR_LATIN_CAPITAL_LETTER_R
    b"\x53",         // 51: EIA608_CHAR_LATIN_CAPITAL_LETTER_S
    b"\x54",         // 52: EIA608_CHAR_LATIN_CAPITAL_LETTER_T
    b"\x55",         // 53: EIA608_CHAR_LATIN_CAPITAL_LETTER_U
    b"\x56",         // 54: EIA608_CHAR_LATIN_CAPITAL_LETTER_V
    b"\x57",         // 55: EIA608_CHAR_LATIN_CAPITAL_LETTER_W
    b"\x58",         // 56: EIA608_CHAR_LATIN_CAPITAL_LETTER_X
    b"\x59",         // 57: EIA608_CHAR_LATIN_CAPITAL_LETTER_Y
    b"\x5a",         // 58: EIA608_CHAR_LATIN_CAPITAL_LETTER_Z
    b"\x5b",         // 59: EIA608_CHAR_LEFT_SQUARE_BRACKET
    b"\xc3\xa9",     // 60: EIA608_CHAR_LATIN_SMALL_LETTER_E_WITH_ACUTE
    b"\x5d",         // 61: EIA608_CHAR_RIGHT_SQUARE_BRACKET
    b"\xc3\xad",     // 62: EIA608_CHAR_LATIN_SMALL_LETTER_I_WITH_ACUTE
    b"\xc3\xb3",     // 63: EIA608_CHAR_LATIN_SMALL_LETTER_O_WITH_ACUTE
    b"\xc3\xba",     // 64: EIA608_CHAR_LATIN_SMALL_LETTER_U_WITH_ACUTE
    b"\x61",         // 65: EIA608_CHAR_LATIN_SMALL_LETTER_A
    b"\x62",         // 66: EIA608_CHAR_LATIN_SMALL_LETTER_B
    b"\x63",         // 67: EIA608_CHAR_LATIN_SMALL_LETTER_C
    b"\x64",         // 68: EIA608_CHAR_LATIN_SMALL_LETTER_D
    b"\x65",         // 69: EIA608_CHAR_LATIN_SMALL_LETTER_E
    b"\x66",         // 70: EIA608_CHAR_LATIN_SMALL_LETTER_F
    b"\x67",         // 71: EIA608_CHAR_LATIN_SMALL_LETTER_G
    b"\x68",         // 72: EIA608_CHAR_LATIN_SMALL_LETTER_H
    b"\x69",         // 73: EIA608_CHAR_LATIN_SMALL_LETTER_I
    b"\x6a",         // 74: EIA608_CHAR_LATIN_SMALL_LETTER_J
    b"\x6b",         // 75: EIA608_CHAR_LATIN_SMALL_LETTER_K
    b"\x6c",         // 76: EIA608_CHAR_LATIN_SMALL_LETTER_L
    b"\x6d",         // 77: EIA608_CHAR_LATIN_SMALL_LETTER_M
    b"\x6e",         // 78: EIA608_CHAR_LATIN_SMALL_LETTER_N
    b"\x6f",         // 79: EIA608_CHAR_LATIN_SMALL_LETTER_O
    b"\x70",         // 80: EIA608_CHAR_LATIN_SMALL_LETTER_P
    b"\x71",         // 81: EIA608_CHAR_LATIN_SMALL_LETTER_Q
    b"\x72",         // 82: EIA608_CHAR_LATIN_SMALL_LETTER_R
    b"\x73",         // 83: EIA608_CHAR_LATIN_SMALL_LETTER_S
    b"\x74",         // 84: EIA608_CHAR_LATIN_SMALL_LETTER_T
    b"\x75",         // 85: EIA608_CHAR_LATIN_SMALL_LETTER_U
    b"\x76",         // 86: EIA608_CHAR_LATIN_SMALL_LETTER_V
    b"\x77",         // 87: EIA608_CHAR_LATIN_SMALL_LETTER_W
    b"\x78",         // 88: EIA608_CHAR_LATIN_SMALL_LETTER_X
    b"\x79",         // 89: EIA608_CHAR_LATIN_SMALL_LETTER_Y
    b"\x7a",         // 90: EIA608_CHAR_LATIN_SMALL_LETTER_Z
    b"\xc3\xa7",     // 91: EIA608_CHAR_LATIN_SMALL_LETTER_C_WITH_CEDILLA
    b"\xc3\xb7",     // 92: EIA608_CHAR_DIVISION_SIGN
    b"\xc3\x91",     // 93: EIA608_CHAR_LATIN_CAPITAL_LETTER_N_WITH_TILDE
    b"\xc3\xb1",     // 94: EIA608_CHAR_LATIN_SMALL_LETTER_N_WITH_TILDE
    b"\xe2\x96\x88", // 95: EIA608_CHAR_FULL_BLOCK
    b"\xc2\xae",     // 96: EIA608_CHAR_REGISTERED_SIGN
    b"\xc2\xb0",     // 97: EIA608_CHAR_DEGREE_SIGN
    b"\xc2\xbd",     // 98: EIA608_CHAR_VULGAR_FRACTION_ONE_HALF
    b"\xc2\xbf",     // 99: EIA608_CHAR_INVERTED_QUESTION_MARK
    b"\xe2\x84\xa2", // 100: EIA608_CHAR_TRADE_MARK_SIGN
    b"\xc2\xa2",     // 101: EIA608_CHAR_CENT_SIGN
    b"\xc2\xa3",     // 102: EIA608_CHAR_POUND_SIGN
    b"\xe2\x99\xaa", // 103: EIA608_CHAR_EIGHTH_NOTE
    b"\xc3\xa0",     // 104: EIA608_CHAR_LATIN_SMALL_LETTER_A_WITH_GRAVE
    b"\xc2\xa0",     // 105: EIA608_CHAR_NO_BREAK_SPACE
    b"\xc3\xa8",     // 106: EIA608_CHAR_LATIN_SMALL_LETTER_E_WITH_GRAVE
    b"\xc3\xa2",     // 107: EIA608_CHAR_LATIN_SMALL_LETTER_A_WITH_CIRCUMFLEX
    b"\xc3\xaa",     // 108: EIA608_CHAR_LATIN_SMALL_LETTER_E_WITH_CIRCUMFLEX
    b"\xc3\xae",     // 109: EIA608_CHAR_LATIN_SMALL_LETTER_I_WITH_CIRCUMFLEX
    b"\xc3\xb4",     // 110: EIA608_CHAR_LATIN_SMALL_LETTER_O_WITH_CIRCUMFLEX
    b"\xc3\xbb",     // 111: EIA608_CHAR_LATIN_SMALL_LETTER_U_WITH_CIRCUMFLEX
    b"\xc3\x81",     // 112: EIA608_CHAR_LATIN_CAPITAL_LETTER_A_WITH_ACUTE
    b"\xc3\x89",     // 113: EIA608_CHAR_LATIN_CAPITAL_LETTER_E_WITH_ACUTE
    b"\xc3\x93",     // 114: EIA608_CHAR_LATIN_CAPITAL_LETTER_O_WITH_ACUTE
    b"\xc3\x9a",     // 115: EIA608_CHAR_LATIN_CAPITAL_LETTER_U_WITH_ACUTE
    b"\xc3\x9c",     // 116: EIA608_CHAR_LATIN_CAPITAL_LETTER_U_WITH_DIAERESIS
    b"\xc3\xbc",     // 117: EIA608_CHAR_LATIN_SMALL_LETTER_U_WITH_DIAERESIS
    b"\xe2\x80\x98", // 118: EIA608_CHAR_LEFT_SINGLE_QUOTATION_MARK
    b"\xc2\xa1",     // 119: EIA608_CHAR_INVERTED_EXCLAMATION_MARK
    b"\x2a",         // 120: EIA608_CHAR_ASTERISK
    b"\x27",         // 121: EIA608_CHAR_APOSTROPHE
    b"\xe2\x80\x94", // 122: EIA608_CHAR_EM_DASH
    b"\xc2\xa9",     // 123: EIA608_CHAR_COPYRIGHT_SIGN
    b"\xe2\x84\xa0", // 124: EIA608_CHAR_SERVICE_MARK
    b"\xe2\x80\xa2", // 125: EIA608_CHAR_BULLET
    b"\xe2\x80\x9c", // 126: EIA608_CHAR_LEFT_DOUBLE_QUOTATION_MARK
    b"\xe2\x80\x9d", // 127: EIA608_CHAR_RIGHT_DOUBLE_QUOTATION_MARK
    b"\xc3\x80",     // 128: EIA608_CHAR_LATIN_CAPITAL_LETTER_A_WITH_GRAVE
    b"\xc3\x82",     // 129: EIA608_CHAR_LATIN_CAPITAL_LETTER_A_WITH_CIRCUMFLEX
    b"\xc3\x87",     // 130: EIA608_CHAR_LATIN_CAPITAL_LETTER_C_WITH_CEDILLA
    b"\xc3\x88",     // 131: EIA608_CHAR_LATIN_CAPITAL_LETTER_E_WITH_GRAVE
    b"\xc3\x8a",     // 132: EIA608_CHAR_LATIN_CAPITAL_LETTER_E_WITH_CIRCUMFLEX
    b"\xc3\x8b",     // 133: EIA608_CHAR_LATIN_CAPITAL_LETTER_E_WITH_DIAERESIS
    b"\xc3\xab",     // 134: EIA608_CHAR_LATIN_SMALL_LETTER_E_WITH_DIAERESIS
    b"\xc3\x8e",     // 135: EIA608_CHAR_LATIN_CAPITAL_LETTER_I_WITH_CIRCUMFLEX
    b"\xc3\x8f",     // 136: EIA608_CHAR_LATIN_CAPITAL_LETTER_I_WITH_DIAERESIS
    b"\xc3\xaf",     // 137: EIA608_CHAR_LATIN_SMALL_LETTER_I_WITH_DIAERESIS
    b"\xc3\x94",     // 138: EIA608_CHAR_LATIN_CAPITAL_LETTER_O_WITH_CIRCUMFLEX
    b"\xc3\x99",     // 139: EIA608_CHAR_LATIN_CAPITAL_LETTER_U_WITH_GRAVE
    b"\xc3\xb9",     // 140: EIA608_CHAR_LATIN_SMALL_LETTER_U_WITH_GRAVE
    b"\xc3\x9b",     // 141: EIA608_CHAR_LATIN_CAPITAL_LETTER_U_WITH_CIRCUMFLEX
    b"\xc2\xab",     // 142: EIA608_CHAR_LEFT_POINTING_DOUBLE_ANGLE_QUOTATION_MARK
    b"\xc2\xbb",     // 143: EIA608_CHAR_RIGHT_POINTING_DOUBLE_ANGLE_QUOTATION_MARK
    b"\xc3\x83",     // 144: EIA608_CHAR_LATIN_CAPITAL_LETTER_A_WITH_TILDE
    b"\xc3\xa3",     // 145: EIA608_CHAR_LATIN_SMALL_LETTER_A_WITH_TILDE
    b"\xc3\x8d",     // 146: EIA608_CHAR_LATIN_CAPITAL_LETTER_I_WITH_ACUTE
    b"\xc3\x8c",     // 147: EIA608_CHAR_LATIN_CAPITAL_LETTER_I_WITH_GRAVE
    b"\xc3\xac",     // 148: EIA608_CHAR_LATIN_SMALL_LETTER_I_WITH_GRAVE
    b"\xc3\x92",     // 149: EIA608_CHAR_LATIN_CAPITAL_LETTER_O_WITH_GRAVE
    b"\xc3\xb2",     // 150: EIA608_CHAR_LATIN_SMALL_LETTER_O_WITH_GRAVE
    b"\xc3\x95",     // 151: EIA608_CHAR_LATIN_CAPITAL_LETTER_O_WITH_TILDE
    b"\xc3\xb5",     // 152: EIA608_CHAR_LATIN_SMALL_LETTER_O_WITH_TILDE
    b"\x7b",         // 153: EIA608_CHAR_LEFT_CURLY_BRACKET
    b"\x7d",         // 154: EIA608_CHAR_RIGHT_CURLY_BRACKET
    b"\x5c",         // 155: EIA608_CHAR_REVERSE_SOLIDUS
    b"\x5e",         // 156: EIA608_CHAR_CIRCUMFLEX_ACCENT
    b"\x5f",         // 157: EIA608_CHAR_LOW_LINE
    b"\x7c",         // 158: EIA608_CHAR_VERTICAL_LINE
    b"\x7e",         // 159: EIA608_CHAR_TILDE
    b"\xc3\x84",     // 160: EIA608_CHAR_LATIN_CAPITAL_LETTER_A_WITH_DIAERESIS
    b"\xc3\xa4",     // 161: EIA608_CHAR_LATIN_SMALL_LETTER_A_WITH_DIAERESIS
    b"\xc3\x96",     // 162: EIA608_CHAR_LATIN_CAPITAL_LETTER_O_WITH_DIAERESIS
    b"\xc3\xb6",     // 163: EIA608_CHAR_LATIN_SMALL_LETTER_O_WITH_DIAERESIS
    b"\xc3\x9f",     // 164: EIA608_CHAR_LATIN_SMALL_LETTER_SHARP_S
    b"\xc2\xa5",     // 165: EIA608_CHAR_YEN_SIGN
    b"\xc2\xa4",     // 166: EIA608_CHAR_CURRENCY_SIGN
    b"\xc2\xa6",     // 167: EIA608_CHAR_BROKEN_BAR
    b"\xc3\x85",     // 168: EIA608_CHAR_LATIN_CAPITAL_LETTER_A_WITH_RING_ABOVE
    b"\xc3\xa5",     // 169: EIA608_CHAR_LATIN_SMALL_LETTER_A_WITH_RING_ABOVE
    b"\xc3\x98",     // 170: EIA608_CHAR_LATIN_CAPITAL_LETTER_O_WITH_STROKE
    b"\xc3\xb8",     // 171: EIA608_CHAR_LATIN_SMALL_LETTER_O_WITH_STROKE
    b"\xe2\x94\x8c", // 172: EIA608_CHAR_BOX_DRAWINGS_LIGHT_DOWN_AND_RIGHT
    b"\xe2\x94\x90", // 173: EIA608_CHAR_BOX_DRAWINGS_LIGHT_DOWN_AND_LEFT
    b"\xe2\x94\x94", // 174: EIA608_CHAR_BOX_DRAWINGS_LIGHT_UP_AND_RIGHT
    b"\xe2\x94\x98", // 175: EIA608_CHAR_BOX_DRAWINGS_LIGHT_UP_AND_LEFT
];

/// The character for one index (`utf8_from_index` in `eia608.c`:
/// out-of-range indexes read as the empty string).
pub const fn char_at(idx: i32) -> &'static [u8] {
    if idx >= 0 && (idx as usize) < CHAR_COUNT {
        CHAR_MAP[idx as usize]
    } else {
        CHAR_NULL
    }
}
