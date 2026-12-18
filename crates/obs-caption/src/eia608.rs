//! The CEA-608 word layer — `eia608.c/.h` (P2-21.1).
//!
//! Ported faithfully from the pinned C: the odd-parity helpers
//! ([`parity_byte`] / [`parity_word`] / [`parity`] / [`parity_varify`] /
//! [`parity_strip`]), the word-classification predicates ([`is_basicna`],
//! [`is_preamble`], [`is_midrowchange`], [`is_specialna`], [`is_xds`],
//! [`is_westeu`], [`is_control`], [`is_norpak`], [`is_padding`]), the
//! preamble / midrow-change / control-command parsing ([`parse_preamble`],
//! [`parse_midrowchange`], [`parse_control`]) and construction
//! ([`row_column_preamble`], [`row_style_preamble`], [`midrow_change`],
//! [`control_command`], [`tab`]), and the word ↔ UTF-8 conversion
//! ([`to_utf8`], [`from_basicna`]; the char → word direction lives in
//! [`crate::from_utf8`]).
//!
//! The C parity is a macro-generated 128-entry table (`eia608_parity_table`
//! in `eia608.h`, `EIA608_BP`): the parity bit is SET when the popcount of
//! the low 7 bits is even (odd parity overall). The port computes it
//! directly ([`parity_byte`]); the unit tests pin table values derived from
//! the macro expansion, and the conformance vectors (`eia608` command)
//! compare against the compiled C table.
//!
//! Not ported: `eia608_dump` (the `fprintf(stderr, ...)` debug printer —
//! not observable through the public API; the conformance runner has an
//! `eia608` command that prints the same classification from the C side).

use crate::charmap;

/// The CEA-608 text style (`eia608.h: eia608_style_t`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(u8)]
pub enum Style {
    /// `eia608_style_white` — 0.
    White = 0,
    /// `eia608_style_green` — 1.
    Green = 1,
    /// `eia608_style_blue` — 2.
    Blue = 2,
    /// `eia608_style_cyan` — 3.
    Cyan = 3,
    /// `eia608_style_red` — 4.
    Red = 4,
    /// `eia608_style_yellow` — 5.
    Yellow = 5,
    /// `eia608_style_magenta` — 6.
    Magenta = 6,
    /// `eia608_style_italics` — 7.
    Italics = 7,
}

/// The CEA-608 control / tab command (`eia608.h: eia608_control_t`).
///
/// The C enum values are the parity-STRIPPED command words (the tab
/// commands are `0x1720..0x1723`). [`parse_control`] yields these;
/// [`control_command`] re-adds the channel/field-2 bits and the parity.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(u16)]
pub enum Control {
    /// `eia608_tab_offset_0` — 0x1720.
    TabOffset0 = 0x1720,
    /// `eia608_tab_offset_1` — 0x1721.
    TabOffset1 = 0x1721,
    /// `eia608_tab_offset_2` — 0x1722.
    TabOffset2 = 0x1722,
    /// `eia608_tab_offset_3` — 0x1723.
    TabOffset3 = 0x1723,
    /// `eia608_control_resume_caption_loading` (POP ON) — 0x1420.
    ResumeCaptionLoading = 0x1420,
    /// `eia608_control_backspace` — 0x1421.
    Backspace = 0x1421,
    /// `eia608_control_alarm_off` — 0x1422.
    AlarmOff = 0x1422,
    /// `eia608_control_alarm_on` — 0x1423.
    AlarmOn = 0x1423,
    /// `eia608_control_delete_to_end_of_row` — 0x1424.
    DeleteToEndOfRow = 0x1424,
    /// `eia608_control_roll_up_2` — 0x1425.
    RollUp2 = 0x1425,
    /// `eia608_control_roll_up_3` — 0x1426.
    RollUp3 = 0x1426,
    /// `eia608_control_roll_up_4` — 0x1427.
    RollUp4 = 0x1427,
    /// `eia608_control_resume_direct_captioning` (PAINT ON) — 0x1429.
    ResumeDirectCaptioning = 0x1429,
    /// `eia608_control_text_restart` — 0x142A.
    TextRestart = 0x142A,
    /// `eia608_control_text_resume_text_display` — 0x142B.
    TextResumeTextDisplay = 0x142B,
    /// `eia608_control_erase_display_memory` — 0x142C.
    EraseDisplayMemory = 0x142C,
    /// `eia608_control_carriage_return` — 0x142D.
    CarriageReturn = 0x142D,
    /// `eia608_control_erase_non_displayed_memory` — 0x142E.
    EraseNonDisplayedMemory = 0x142E,
    /// `eia608_control_end_of_caption` — 0x142F.
    EndOfCaption = 0x142F,
    /// A control word outside the enum (the C casts an arbitrary stripped
    /// word to `eia608_control_t`; the frame decoder treats unknown
    /// commands as no-ops).
    Other(u16),
}

impl Control {
    /// The stripped command word.
    #[must_use]
    pub fn word(self) -> u16 {
        match self {
            Control::TabOffset0 => 0x1720,
            Control::TabOffset1 => 0x1721,
            Control::TabOffset2 => 0x1722,
            Control::TabOffset3 => 0x1723,
            Control::ResumeCaptionLoading => 0x1420,
            Control::Backspace => 0x1421,
            Control::AlarmOff => 0x1422,
            Control::AlarmOn => 0x1423,
            Control::DeleteToEndOfRow => 0x1424,
            Control::RollUp2 => 0x1425,
            Control::RollUp3 => 0x1426,
            Control::RollUp4 => 0x1427,
            Control::ResumeDirectCaptioning => 0x1429,
            Control::TextRestart => 0x142A,
            Control::TextResumeTextDisplay => 0x142B,
            Control::EraseDisplayMemory => 0x142C,
            Control::CarriageReturn => 0x142D,
            Control::EraseNonDisplayedMemory => 0x142E,
            Control::EndOfCaption => 0x142F,
            Control::Other(w) => w,
        }
    }
}

/// `eia608_row_map` (`eia608.c`) — preamble row code → caption row.
const ROW_MAP: [i8; 16] = [10, -1, 0, 1, 2, 3, 11, 12, 13, 14, 4, 5, 6, 7, 8, 9];

/// `eia608_reverse_row_map` (`eia608.c`) — caption row → preamble row code.
const REVERSE_ROW_MAP: [u8; 16] = [2, 3, 4, 5, 10, 11, 12, 13, 14, 15, 0, 6, 7, 8, 9, 1];

/// `eia608_parity_byte` — the odd-parity byte for one 7-bit value (the C
/// indexes the macro-generated `eia608_parity_table` with `0x7F & cc_data`;
/// the port computes `EIA608_BP` directly: the parity bit is set when the
/// popcount of the low 7 bits is even).
#[must_use]
pub fn parity_byte(cc_data: u8) -> u8 {
    let b = cc_data & 0x7F;
    if b.count_ones().is_multiple_of(2) {
        b | 0x80
    } else {
        b
    }
}

/// `eia608_parity_word` / `eia608_parity` — parity both bytes of a CEA-608
/// word.
#[must_use]
pub fn parity_word(cc_data: u16) -> u16 {
    let hi = u16::from(parity_byte((cc_data >> 8) as u8)) << 8;
    hi | u16::from(parity_byte(cc_data as u8))
}

/// `eia608_parity` (alias of [`parity_word`] in the C).
#[must_use]
pub fn parity(cc_data: u16) -> u16 {
    parity_word(cc_data)
}

/// `eia608_parity_varify` — 1 when the word's parity bits are correct.
#[must_use]
pub fn parity_varify(cc_data: u16) -> bool {
    parity_word(cc_data) == cc_data
}

/// `eia608_parity_strip` — the word with both parity bits cleared.
#[must_use]
pub fn parity_strip(cc_data: u16) -> u16 {
    cc_data & 0x7F7F
}

/// `eia608_test_second_channel_bit` — the CC field-2 (TDS) toggle bit
/// (0x0800).
#[must_use]
pub fn test_second_channel_bit(cc_data: u16) -> bool {
    cc_data & 0x0800 != 0
}

/// `eia608_is_basicna` — a basic North American character word (either
/// byte in 0x20..0x7F with the 0x6000 mask bits set).
#[must_use]
pub fn is_basicna(cc_data: u16) -> bool {
    0x6000 & cc_data != 0
}

/// `eia608_is_preamble` — a row/column or row/style preamble word.
#[must_use]
pub fn is_preamble(cc_data: u16) -> bool {
    0x1040 == (0x7040 & cc_data)
}

/// `eia608_is_midrowchange` — a mid-row style change word.
#[must_use]
pub fn is_midrowchange(cc_data: u16) -> bool {
    0x1120 == (0x7770 & cc_data)
}

/// `eia608_is_specialna` — a special North American character word.
#[must_use]
pub fn is_specialna(cc_data: u16) -> bool {
    0x1130 == (0x7770 & cc_data)
}

/// `eia608_is_xds` — an XDS (data services) word.
#[must_use]
pub fn is_xds(cc_data: u16) -> bool {
    0x7070 & cc_data == 0 && 0x0F0F & cc_data != 0
}

/// `eia608_is_westeu` — an extended Western European character word (any
/// of the Spanish/Misc, French, Portuguese, German/Danish sub-tables —
/// the C mask 0x7660 matches all three ranges).
#[must_use]
pub fn is_westeu(cc_data: u16) -> bool {
    0x1220 == (0x7660 & cc_data)
}

/// `eia608_is_control` — a control command word (0x1420 family or the
/// 0x1720 tab family).
#[must_use]
pub fn is_control(cc_data: u16) -> bool {
    0x1420 == (0x7670 & cc_data) || 0x1720 == (0x7770 & cc_data)
}

/// `eia608_is_norpak` — a "non-RAV" tab-aligned control word (the C's
/// norpak test; no ported caller — kept for surface parity).
#[must_use]
pub fn is_norpak(cc_data: u16) -> bool {
    0x1724 == (0x777C & cc_data) || 0x1728 == (0x777C & cc_data)
}

/// `eia608_is_padding` — the padding word (0x8080).
#[must_use]
pub fn is_padding(cc_data: u16) -> bool {
    0x8080 == cc_data
}

/// `eia608_parse_preamble` — decode a preamble word: the caption row
/// ([`ROW_MAP`] — index 1 maps to **-1**, the "unknown row" sentinel the
/// frame decoder's row bounds then reject), the channel (TDS bit), the
/// underline bit, and either a column (the 0x0010 bit set: style white,
/// `col = 4 * ((0x000E & cc) >> 1)`) or a style (bit clear:
/// `style = (0x000E & cc) >> 1`, col 0). The C always returns 1.
#[must_use]
pub fn parse_preamble(cc_data: u16) -> (i8, i16, Style, bool, bool) {
    let idx = (((0x0700 & cc_data) >> 7) | ((0x0020 & cc_data) >> 5)) as usize;
    let row = ROW_MAP[idx];
    let chan = 0x0800 & cc_data != 0;
    let underline = 0x0001 & cc_data != 0;
    if 0x0010 & cc_data != 0 {
        let col = 4 * i32::from((0x000E & cc_data) >> 1) as i16;
        (row, col, Style::White, chan, underline)
    } else {
        let style = match (0x000E & cc_data) >> 1 {
            0 => Style::White,
            1 => Style::Green,
            2 => Style::Blue,
            3 => Style::Cyan,
            4 => Style::Red,
            5 => Style::Yellow,
            6 => Style::Magenta,
            _ => Style::Italics,
        };
        (row, 0, style, chan, underline)
    }
}

/// `eia608_parse_midrowchange` — decode a mid-row change word: the channel
/// bit always; the style and underline only when the word really is a
/// midrow change (the C leaves them untouched otherwise — the frame
/// decoder only calls this for [`is_midrowchange`] words, where the branch
/// always holds).
#[must_use]
pub fn parse_midrowchange(cc_data: u16) -> (bool, Option<Style>, Option<bool>) {
    let chan = 0x0800 & cc_data != 0;
    if 0x1120 == (0x7770 & cc_data) {
        let style = style_of((0x000E & cc_data) >> 1);
        let underline = 0x0001 & cc_data != 0;
        (chan, Some(style), Some(underline))
    } else {
        (chan, None, None)
    }
}

fn style_of(v: u16) -> Style {
    match v {
        0 => Style::White,
        1 => Style::Green,
        2 => Style::Blue,
        3 => Style::Cyan,
        4 => Style::Red,
        5 => Style::Yellow,
        6 => Style::Magenta,
        _ => Style::Italics,
    }
}

/// `eia608_row_pramble` (file-local in the C) — build a preamble word for
/// row/chan/x/underline: the reverse row map feeds two bit placements
/// (`(row << 7) & 0x0700` and `(row << 5) & 0x0020`), then the parity is
/// applied and `x` lands in bits 1..4 (shifted by 1) with the underline bit
/// at bit 0 — note the parity covers only the base word, so bits 0..4 of
/// the result are UNPARITIED (the C's construction; `x << 1 & 0x001E` plus
/// the underline bit are OR-ed in after `eia608_parity`).
fn row_preamble(row: i32, chan: bool, x: i32, underline: bool) -> u16 {
    let row = REVERSE_ROW_MAP[(row & 0x0F) as usize] as i32;
    let base =
        0x1040 | if chan { 0x0800 } else { 0x0000 } | ((row << 7) & 0x0700) | ((row << 5) & 0x0020);
    parity(base as u16) | ((x << 1) & 0x001E) as u16 | u16::from(underline)
}

/// `eia608_row_column_pramble` — a row/column preamble word
/// (`x = 0x10 | col / 4`; the C's integer division).
#[must_use]
pub fn row_column_preamble(row: i32, col: i32, chan: bool, underline: bool) -> u16 {
    row_preamble(row, chan, 0x10 | (col / 4), underline)
}

/// `eia608_row_style_pramble` — a row/style preamble word (`x = style`).
#[must_use]
pub fn row_style_preamble(row: i32, chan: bool, style: Style, underline: bool) -> u16 {
    row_preamble(row, chan, style as i32, underline)
}

/// `eia608_midrow_change` — a mid-row style change word.
#[must_use]
pub fn midrow_change(chan: bool, style: Style, underline: bool) -> u16 {
    let base = 0x1120
        | ((i32::from(chan) << 11) & 0x0800)
        | (((style as i32) << 1) & 0x000E)
        | i32::from(underline) & 0x0001;
    parity(base as u16)
}

/// `eia608_parse_control` — decode a control word: with bit 9 (0x0200)
/// set, the channel is the TDS bit and the command is `0x177F & cc`;
/// otherwise the channel is the TDS bit plus 2 for bit 8 (0x0100) and the
/// command is `0x167F & cc`.
#[must_use]
pub fn parse_control(cc_data: u16) -> (Control, u16) {
    if 0x0200 & cc_data != 0 {
        let cc = u16::from(0x0800 & cc_data != 0);
        (control_of(0x177F & cc_data), cc)
    } else {
        let cc = u16::from(0x0800 & cc_data != 0) | (u16::from(0x0100 & cc_data != 0) * 2);
        (control_of(0x167F & cc_data), cc)
    }
}

fn control_of(word: u16) -> Control {
    match word {
        0x1720 => Control::TabOffset0,
        0x1721 => Control::TabOffset1,
        0x1722 => Control::TabOffset2,
        0x1723 => Control::TabOffset3,
        0x1420 => Control::ResumeCaptionLoading,
        0x1421 => Control::Backspace,
        0x1422 => Control::AlarmOff,
        0x1423 => Control::AlarmOn,
        0x1424 => Control::DeleteToEndOfRow,
        0x1425 => Control::RollUp2,
        0x1426 => Control::RollUp3,
        0x1427 => Control::RollUp4,
        0x1429 => Control::ResumeDirectCaptioning,
        0x142A => Control::TextRestart,
        0x142B => Control::TextResumeTextDisplay,
        0x142C => Control::EraseDisplayMemory,
        0x142D => Control::CarriageReturn,
        0x142E => Control::EraseNonDisplayedMemory,
        0x142F => Control::EndOfCaption,
        w => Control::Other(w),
    }
}

/// `eia608_control_command` — build a control word from a stripped command
/// and the channel code (bit 0 → TDS 0x0800, bit 1 → field-2 0x0100). Tab
/// commands (the 0x1720 family) get only the channel bit; all others get
/// both — then the parity is applied.
#[must_use]
pub fn control_command(cmd: Control, cc: u16) -> u16 {
    let cmd = cmd.word();
    let c = u16::from(cc & 0x01 != 0) * 0x0800;
    let f = u16::from(cc & 0x02 != 0) * 0x0100;
    // The C's tab-family check — `if (eia608_tab_offset_0 == (cmd &
    // 0xFFC0)) return parity(cmd | c);` — is DEAD CODE: 0x1720 carries bit
    // 5, which the 0xFFC0 mask clears, so the comparison is always false
    // (clippy::bad_bit_mask flags the identical fact on the port). Every
    // command — tabs included — therefore takes the `parity(cmd | c | f)`
    // branch; a tab word built with cc bit 1 set carries the 0x0100 field-2
    // bit. Pinned by the conformance vectors (the `tab` command with cc
    // bit 1) — faithful, not fixed.
    parity(cmd | c | f)
}

/// `eia608_tab` — a tab command word of `size` (0..15) cells.
#[must_use]
pub fn tab(size: i32, cc: u16) -> u16 {
    control_command(Control::Other(0x1720 | ((size & 0x0F) as u16)), cc)
}

/// The result of [`to_utf8`]: up to two characters (empty slices for the
/// "no character" slots — the C leaves the output `char[5]`s untouched when
/// the index is out of range, and its callers guard on the size), the
/// channel bit, and the size (0/1/2 — the C's return).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ToUtf8 {
    /// The first character (empty when none).
    pub char1: &'static [u8],
    /// The second character (empty when none).
    pub char2: &'static [u8],
    /// The second-channel (TDS) bit as the C computes it (0 or 0x0800).
    pub chan: u16,
    /// The character count (0 = not a text word, 1 = single, 2 = basicna
    /// pair).
    pub size: usize,
}

/// `eia608_to_index` (file-local in the C) + `eia608_to_utf8` — decode a
/// text word to its character-table index(es):
///
/// - parity stripped; **basicna before the channel strip**: `char1 =
///   (cc >> 8) - 0x20`, and when the low byte is 0x20..0x7F also `char2 =
///   low - 0x20` (size 2, else 1);
/// - then the TDS bit is read into `chan` and stripped (0xF7FF);
/// - specialna: `cc - 0x1130 + 0x60` (table indices 96..111);
/// - 0x1220..0x1240: `cc - 0x1220 + 0x70` (indices 112..143 — the
///   Spanish/Misc 112..127 AND French 128..143 sub-tables, one 0x20-wide
///   window);
/// - 0x1320..0x1340: `cc - 0x1320 + 0x90` (indices 144..175 — the
///   Portuguese 144..159 AND German/Danish 160..175 sub-tables, one
///   window);
/// - else size 0 (not a text word).
///
/// (The C table layout comment lists four sub-tables; the decode side maps
/// two 0x20-wide windows over them — faithful.)
#[must_use]
pub fn to_utf8(c: u16) -> ToUtf8 {
    let mut c1: i32 = -1;
    let mut c2: i32 = -1;
    let mut chan: u16 = 0;
    let mut cc = parity_strip(c);

    if is_basicna(cc) {
        c1 = (cc >> 8) as i32 - 0x20;
        cc &= 0x00FF;
        if (0x0020..0x0080).contains(&cc) {
            c2 = cc as i32 - 0x20;
            return ToUtf8 {
                char1: charmap::char_at(c1),
                char2: charmap::char_at(c2),
                chan,
                size: 2,
            };
        }
        return ToUtf8 {
            char1: charmap::char_at(c1),
            char2: charmap::char_at(c2),
            chan,
            size: 1,
        };
    }

    chan = cc & 0x0800;
    cc &= 0xF7FF;

    if is_specialna(cc) {
        c1 = cc as i32 - 0x1130 + 0x60;
    } else if (0x1220..0x1240).contains(&cc) {
        c1 = cc as i32 - 0x1220 + 0x70;
    } else if (0x1320..0x1340).contains(&cc) {
        c1 = cc as i32 - 0x1320 + 0x90;
    } else {
        return ToUtf8 {
            char1: charmap::char_at(c1),
            char2: charmap::char_at(c2),
            chan,
            size: 0,
        };
    }

    ToUtf8 {
        char1: charmap::char_at(c1),
        char2: charmap::char_at(c2),
        chan,
        size: 1,
    }
}

/// `eia608_from_basicna` — combine two basicna words into one packed pair
/// word (0 when either input is not basicna; the parity of the inputs is
/// ignored — [`parity`] re-applies it).
#[must_use]
pub fn from_basicna(bna1: u16, bna2: u16) -> u16 {
    if !is_basicna(bna1) || !is_basicna(bna2) {
        return 0;
    }
    parity((0xFF00 & bna1) | ((0xFF00 & bna2) >> 8))
}

/// `eia608_from_utf8_1` — the CEA-608 word for one UTF-8 character on
/// channel `chan` (the TDS bit is OR-ed in for non-basicna words; 0 when
/// the character is not CEA-608-encodable).
#[must_use]
pub fn from_utf8_1(c: &[u8], chan: bool) -> u16 {
    let cc_data = crate::from_utf8::from_utf8(c);
    if cc_data == 0 {
        return 0;
    }
    let mut cc_data = cc_data;
    if chan && !is_basicna(cc_data) {
        cc_data |= 0x0800;
    }
    parity(cc_data)
}

/// `eia608_from_utf8_2` — the packed basicna-pair word for two UTF-8
/// characters (0 when either is not CEA-608-encodable or not basicna).
#[must_use]
pub fn from_utf8_2(c1: &[u8], c2: &[u8]) -> u16 {
    let cc1 = crate::from_utf8::from_utf8(c1);
    let cc2 = crate::from_utf8::from_utf8(c2);
    from_basicna(cc1, cc2)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parity_table_values() {
        // Values derived from the EIA608_BP macro expansion (eia608.h):
        // the parity bit is set when the popcount of the low 7 bits is even.
        assert_eq!(parity_byte(0x00), 0x80);
        assert_eq!(parity_byte(0x01), 0x01);
        assert_eq!(parity_byte(0x02), 0x02);
        assert_eq!(parity_byte(0x03), 0x83);
        assert_eq!(parity_byte(0x20), 0x20);
        assert_eq!(parity_byte(0x41), 0xC1); // 'A'
        assert_eq!(parity_byte(0x7E), 0xFE);
        assert_eq!(parity_byte(0x7F), 0x7F);
        // the 0x80 input bit is masked off (the C indexes with 0x7F & b)
        assert_eq!(parity_byte(0x80), 0x80);
        assert_eq!(parity_byte(0x81), 0x01);
        // every byte is a fixed point of the parity round trip
        for b in 0..=255u8 {
            assert_eq!(parity_byte(parity_byte(b)), parity_byte(b));
        }
    }

    #[test]
    fn parity_word_and_varify() {
        assert_eq!(parity_word(0x0000), 0x8080);
        assert_eq!(parity(0x1420), 0x9420); // hi 0x14 (even popcount) → 0x94, lo 0x20 (odd) → 0x20
        assert!(parity_varify(0x8080)); // padding is parity-valid
        assert!(parity_varify(parity(0x1420)));
        assert!(!parity_varify(0x1420)); // stripped word is not parity-valid
        assert_eq!(parity_strip(0xC1E0), 0x4160);
        assert!(test_second_channel_bit(0x0800));
        assert!(!test_second_channel_bit(0x0000));
    }

    #[test]
    fn predicates() {
        assert!(is_basicna(0x4141));
        assert!(is_basicna(0xC1E0)); // parity'd basicna word (0x4160)
        assert!(!is_basicna(0x8080));
        assert!(is_preamble(0x1040));
        assert!(is_preamble(0x90C1)); // parity'd variant
        assert!(is_midrowchange(0x1120));
        assert!(is_specialna(0x1130));
        assert!(is_xds(0x0F0F)); // e.g. 0x0F0F
        assert!(!is_xds(0x7070));
        assert!(is_westeu(0x1220));
        assert!(is_westeu(0x1320)); // the mask matches all three sub-tables
        assert!(is_control(0x1420));
        assert!(is_control(0x1720));
        assert!(is_norpak(0x1724));
        assert!(is_norpak(0x1728));
        assert!(!is_norpak(0x1720));
        assert!(is_padding(0x8080));
        assert!(!is_padding(0x0000));
    }

    #[test]
    fn preamble_roundtrip() {
        // The ROW round trip holds (verified against the compiled C: every
        // row 0..14 → word → row).
        for row in 0..15i32 {
            let w = row_column_preamble(row, 0, false, false);
            assert!(is_preamble(w), "row {row} word {w:04x}");
            let (p_row, _p_col, style, chan, uln) = parse_preamble(w);
            assert_eq!(i32::from(p_row), row, "row {row} word {w:04x}");
            assert_eq!(style, Style::White);
            assert!(!chan);
            assert!(!uln);
        }
        // C QUIRK (verified against the compiled C): the column part of
        // `row_column_pramble` does NOT round trip — `x = 0x10 | col / 4`
        // shifted into bits 1..4 loses the 0x10 marker to the `& 0x001E`
        // mask, so col/4 lands in the STYLE slot and parse_preamble reads
        // the word as a style preamble with col 0 (col 4 → word 0x9142 →
        // row 0, col 0, style 1). The encode side (sei_from_caption_frame)
        // and the decode side both behave this way in the C — pinned, not
        // fixed.
        for col in [0, 4, 8, 28] {
            let w = row_column_preamble(0, col, false, false);
            let (p_row, p_col, style, _chan, _uln) = parse_preamble(w);
            assert_eq!(i32::from(p_row), 0);
            assert_eq!(i32::from(p_col), 0);
            assert_eq!(style as u8, (col / 4) as u8, "col {col} word {w:04x}");
        }
        // the underline + TDS bits survive the row path
        let w = row_column_preamble(14, 16, true, true);
        let (row, _col, _style, chan, uln) = parse_preamble(w);
        assert_eq!(i32::from(row), 14);
        assert!(chan);
        assert!(uln);
        // style preamble round trips (style slot, col 0)
        let w = row_style_preamble(2, false, Style::Red, false);
        let (row, col, style, _chan, _uln) = parse_preamble(w);
        assert_eq!(i32::from(row), 2);
        assert_eq!(i32::from(col), 0);
        assert_eq!(style, Style::Red);
    }

    #[test]
    fn midrow_change_roundtrip() {
        for style in [Style::White, Style::Green, Style::Italics] {
            let w = midrow_change(true, style, true);
            assert!(is_midrowchange(w), "{style:?} word {w:04x}");
            let (chan, s, uln) = parse_midrowchange(w);
            assert!(chan);
            assert_eq!(s, Some(style));
            assert_eq!(uln, Some(true));
        }
    }

    #[test]
    fn control_roundtrip() {
        for cmd in [
            Control::ResumeCaptionLoading,
            Control::Backspace,
            Control::DeleteToEndOfRow,
            Control::RollUp2,
            Control::CarriageReturn,
            Control::EndOfCaption,
            Control::EraseNonDisplayedMemory,
        ] {
            for cc in [0, 1, 2, 3] {
                let w = control_command(cmd, cc);
                assert!(is_control(w), "{cmd:?} cc {cc} word {w:04x}");
                let (parsed, parsed_cc) = parse_control(w);
                assert_eq!(parsed, cmd, "{cmd:?} cc {cc}");
                // the C's cc reconstruction: bit 0 → 1, bit 1 → 2
                let expect = u16::from(cc & 1 != 0) + u16::from(cc & 2 != 0) * 2;
                assert_eq!(parsed_cc, expect, "{cmd:?} cc {cc}");
            }
        }
        // tabs
        for size in 0..=3 {
            let w = tab(size, 0);
            assert!(is_control(w));
            let (parsed, _cc) = parse_control(w);
            assert_eq!(parsed.word(), 0x1720 + size as u16);
        }
        // unknown control words parse to Other
        let (parsed, _cc) = parse_control(parity(0x1428));
        assert_eq!(parsed, Control::Other(0x1428));
    }

    #[test]
    fn to_utf8_basicna() {
        // "A" alone (high byte 0x41, low 0x00 — not in 0x20..0x7F)
        let r = to_utf8(parity(0x4100));
        assert_eq!(r.size, 1);
        assert_eq!(r.char1, b"A");
        assert_eq!(r.char2, b"");
        // "AB" packed
        let r = to_utf8(parity(0x4142));
        assert_eq!(r.size, 2);
        assert_eq!(r.char1, b"A");
        assert_eq!(r.char2, b"B");
        // parity is stripped before decoding ("A " = 0x4120 → parity'd
        // 0xC120: hi 0x41 even popcount → 0xC1, lo 0x20 odd → 0x20)
        let r = to_utf8(0xC120);
        assert_eq!(r.size, 2);
        assert_eq!(r.char1, b"A");
        assert_eq!(r.char2, b" ");
    }

    #[test]
    fn to_utf8_specialna_westeu() {
        // specialna 0x1130 → index 0x60 = 96 (registered sign)
        let r = to_utf8(parity(0x1130));
        assert_eq!(r.size, 1);
        assert_eq!(r.char1, crate::charmap::CHAR_MAP[96]);
        assert_eq!(r.char1, "\u{ae}".as_bytes()); // ®
        // westeu Spanish 0x1220 → index 0x70 = 112 (Á)
        let r = to_utf8(parity(0x1220));
        assert_eq!(r.size, 1);
        assert_eq!(r.char1, crate::charmap::CHAR_MAP[112]);
        assert_eq!(r.char1, "\u{c1}".as_bytes());
        // the 0x1320 window covers Portuguese AND German/Danish:
        // 0x1320 → 144 (Ã), 0x1330 → 160 (Ä)
        let r = to_utf8(parity(0x1320));
        assert_eq!(r.size, 1);
        assert_eq!(r.char1, crate::charmap::CHAR_MAP[144]);
        let r = to_utf8(parity(0x1330));
        assert_eq!(r.size, 1);
        assert_eq!(r.char1, crate::charmap::CHAR_MAP[160]);
        // non-text word
        let r = to_utf8(parity(0x1420));
        assert_eq!(r.size, 0);
        assert_eq!(r.char1, b"");
    }

    #[test]
    fn from_basicna_combines() {
        let w = from_basicna(parity(0x4100), parity(0x4200));
        assert_eq!(parity_strip(w), 0x4142);
        assert!(parity_varify(w));
        assert_eq!(from_basicna(0x8080, 0x4200), 0); // padding is not basicna
    }

    #[test]
    fn from_utf8_1_channels() {
        // ASCII → basicna word, parity applied; chan bit only for
        // non-basicna
        assert_eq!(parity_strip(from_utf8_1(b"A", false)), 0x4100);
        assert_eq!(parity_strip(from_utf8_1(b"A", true)), 0x4100);
        // an unmappable character → 0
        assert_eq!(from_utf8_1(b"\x01", false), 0);
        assert_eq!(from_utf8_1(b"", false), 0);
        // a non-basicna char (® → specialna 0x1130) on channel 2 gets the
        // TDS bit
        let w = from_utf8_1("\u{ae}".as_bytes(), true);
        assert!(test_second_channel_bit(w));
        // a basicna char never gets the TDS bit
        let w = from_utf8_1(b"A", true);
        assert!(!test_second_channel_bit(w));
    }
}
