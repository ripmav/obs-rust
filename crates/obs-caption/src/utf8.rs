//! The libcaption UTF-8 helpers — `utf8.c/.h` (P2-21.1).
//!
//! Ported faithfully from the pinned C. The C functions take NUL-terminated
//! `utf8_char_t` (= `char`) strings; the Rust port takes `&[u8]` slices of
//! the string **contents** (the NUL excluded — a C string's contents). The
//! C code occasionally reads the byte *after* the last content byte (the NUL
//! itself: [`char_whitespace`] reads `c[1]` for the no-break space,
//! [`newline`] reads `data[1]`); the port uses bounded `get()` there, which
//! is equivalent (the C reads a NUL, which never matches the compared
//! values — see the per-function notes).
//!
//! Not the libobs `util/utf8.c` family — different code, different names.
//!
//! Not ported: `utf8_load_text_file` (a `fopen`/`fread` file helper) and
//! `strnstr` (a BSD string shim) — neither is part of the caption logic and
//! no ported code references them.
//!
//! Known C quirk (documented, pinned by the conformance vectors):
//! [`line_length`] calls `_utf8_newline(data)` **without advancing the
//! pointer** in its scan loop (`utf8.c:152`), so it only ever detects a
//! newline at position 0 — for any other string it returns the full
//! contents length. The quirk is unobservable on the caption paths (the
//! caption frame text path uses [`wrap_length`], which advances correctly);
//! only the unported `scc.c`/`vtt.c` consumers would see it. Ported as-is
//! (the C is the truth).

use crate::charmap;

/// The `_utf8_char_length` table (`utf8.c`), indexed by `(c[0] >> 3) & 0x1F`:
/// `{1×16, 0×8, 2×4, 3×2, 4×1, 0×1}` — index 0..15 → 1 (ASCII lead),
/// 16..23 → 0 (continuation bytes as lead), 24..27 → 2, 28..29 → 3,
/// 30 → 4, 31 → 0.
const UTF8_CHAR_LENGTH: [u8; 32] = [
    1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, // 0x00..0x7F
    0, 0, 0, 0, 0, 0, 0, 0, // 0x80..0xBF (continuation as lead → 0)
    2, 2, 2, 2, // 0xC0..0xDF
    3, 3, // 0xE0..0xEF
    4, // 0xF0..0xF7
    0, // 0xF8..0xFF → 0 (the C table's last entry)
];

/// `utf8_char_length` — the length of the first character in bytes; 0 for an
/// empty slice or a leading NUL (the C reads `c[0] == 0`, or a NULL
/// pointer). Note the C table maps lead bytes 0x80..0xBF and 0xF8..0xFF to
/// length 0 (invalid UTF-8 lead bytes read as zero-length).
pub fn char_length(s: &[u8]) -> usize {
    match s.first() {
        None | Some(0) => 0,
        Some(&b) => UTF8_CHAR_LENGTH[((b >> 3) & 0x1F) as usize] as usize,
    }
}

/// `utf8_char_next` — the C returns a pointer to the next character (or NULL
/// when the length is 0); the port returns the byte offset of the next
/// character within `s`, or `None` when the current character is
/// zero-length. (No ported caller; kept for the public-surface parity.)
pub fn char_next(s: &[u8]) -> Option<usize> {
    let n = char_length(s);
    if n == 0 { None } else { Some(n.min(s.len())) }
}

/// `utf8_char_whitespace` — 1 when the first character is whitespace: the C
/// tests `(unsigned char)c[0] <= ' '` (so 0x00..0x20, including the NUL),
/// `c[0] == 0x7F` (DEL) and the two-byte no-break space U+00A0
/// (`0xC2 0xA0`). The C reads `c[1]` unconditionally in the no-break-space
/// check — for a one-byte `0xC2` string that reads the NUL terminator,
/// which never equals `0xA0`; the port's `get(1)` is equivalent.
pub fn char_whitespace(s: &[u8]) -> bool {
    match s.first() {
        None | Some(0) => true, // the C: c[0] == 0 <= ' '
        Some(&b) if b <= b' ' => true,
        Some(&0x7F) => true,
        Some(&0xC2) => s.get(1) == Some(&0xA0),
        _ => false,
    }
}

/// `utf8_string_length` — the length of the string in bytes, counting
/// `size` characters (0 = until the NUL / end of the slice); stops early at
/// a zero-length character.
pub fn string_length(data: &[u8], size: usize) -> usize {
    let mut remaining = if size == 0 { char_count(data, 0) } else { size };
    let mut i = 0;
    let mut bytes = 0;
    while remaining > 0 {
        let char_length = char_length(&data[i.min(data.len())..]);
        if char_length == 0 {
            break;
        }
        i += char_length;
        bytes += char_length;
        remaining -= 1;
    }
    bytes
}

/// `utf8_char_copy` — copies the first character of `src` into `dst`
/// (bytes + NUL terminator) and returns the number of content bytes copied
/// (0 when `src` is empty — the C leaves `dst` untouched then, including
/// its NUL). The C trusts `dst` to have room for `len + 1` bytes (the only
/// callers are the 5-byte frame cells — CEA-608 characters are at most 4
/// bytes — and the `CAPTION_FRAME_TEXT_BYTES` output buffer); the port
/// returns 0 when `dst` is too small instead of overflowing (a documented,
/// unreachable-at-the-call-sites deviation).
pub fn char_copy(dst: &mut [u8], src: &[u8]) -> usize {
    let bytes = char_length(src);
    if bytes != 0 && dst.len() > bytes {
        dst[..bytes].copy_from_slice(&src[..bytes]);
        dst[bytes] = 0;
        bytes
    } else {
        0
    }
}

/// `utf8_char_count` — the number of UTF-8 characters in `data`; `size == 0`
/// counts until the NUL / end of the slice, otherwise at most `size`
/// characters (stopping early at a zero-length character).
pub fn char_count(data: &[u8], size: usize) -> usize {
    let limit = if size == 0 { data.len() } else { size };
    let mut i = 0;
    let mut count = 0;
    while i < limit {
        let bytes = char_length(&data[i..]);
        if bytes == 0 {
            break;
        }
        i += bytes;
        count += 1;
    }
    count
}

/// `utf8_trimmed_length` — the length in bytes of the line up to the last
/// non-whitespace character within the first `characters` characters. The C
/// checks the whitespace of the character *after* the one just counted
/// (`utf8.c:139` — `data` has already advanced), so `split_at` is the byte
/// position after the last counted character that is **followed by a
/// non-whitespace** character. Consequences (faithful, pinned): a trailing
/// whitespace run is excluded, and — because the NUL terminator counts as
/// whitespace — the last character of a string whose scan reaches the end
/// is dropped (`trimmed_length("AB  ") == 1`, `trimmed_length("AB CD") ==
/// 4`). The C reads the NUL past the end; the port's `get()` past the end
/// is equivalent. Only the unported `scc.c`/`vtt.c` consumers use this
/// function — no caption path does.
pub fn trimmed_length(data: &[u8], characters: usize) -> usize {
    let mut i = 0;
    let mut t = 0;
    let mut split_at = 0;
    for _ in 0..characters {
        if i >= data.len() || data[i] == 0 {
            break; // the C: `(*data)` — stop at the NUL
        }
        let l = char_length(&data[i..]);
        t += l;
        i += l;
        if !char_whitespace(&data[i.min(data.len())..]) {
            split_at = t;
        }
    }
    split_at
}

/// `_utf8_newline` — the length of the newline at the start of `data`:
/// CR / LF / CRLF / LFCR → 1 or 2 bytes, else 0. The C reads `data[1]`
/// after a CR/LF (the NUL for a lone CR/LF — never the other newline
/// byte); the port's `get(1)` is equivalent.
fn newline(data: &[u8]) -> usize {
    match data.first() {
        Some(b'\r') => {
            if data.get(1) == Some(&b'\n') {
                2
            } else {
                1
            }
        }
        Some(b'\n') => {
            if data.get(1) == Some(&b'\r') {
                2
            } else {
                1
            }
        }
        _ => 0,
    }
}

/// `utf8_line_length` — the length in bytes of the line including its
/// newline character(s). **Faithful to the C quirk**: the scan loop calls
/// [`newline`] on the *unadvanced* pointer (`utf8.c:152`), so only a
/// newline at position 0 is ever detected; any other string returns the
/// offset of its NUL terminator — the slice end for a NUL-free slice (the
/// C's `for (len = 0; 0 != data[len]; ++len)` loop exits at the NUL and
/// returns that offset). See the module docs.
pub fn line_length(data: &[u8]) -> usize {
    let mut len = 0;
    while len < data.len() {
        if data[len] == 0 {
            break; // the C loop condition `0 != data[len]`
        }
        let n = newline(data);
        if n > 0 {
            return len + n;
        }
        len += 1;
    }
    len // the C returns the NUL offset (a NUL-free slice ends at its length)
}

/// `utf8_wrap_length` — the number of characters to include before the
/// split point. Scans `size + 1` characters: returns the character count at
/// the first newline; else the last whitespace split point seen in the
/// window (word wrap for lines longer than `size`); else `size`. The C does
/// not stop at the NUL — once the string ends inside the window, every
/// remaining iteration reads the NUL (whitespace, zero length) and keeps
/// advancing `split_at`, so a string of at most `size` characters without a
/// newline returns `size` (the caller's inner write loop then no-ops past
/// the string end — `caption_frame_from_text` relies on this being
/// harmless). The port bounds the scan at the slice end with equivalent
/// results (past the end every character reads as the empty slice: the C's
/// NUL).
///
/// Unlike [`line_length`], the C advances `data` here (`utf8.c:174`), so
/// newlines are detected at any position.
pub fn wrap_length(data: &[u8], size: usize) -> usize {
    let mut split_at = size;
    let mut i = 0;
    for char_count in 0..=size {
        let cur = &data[i.min(data.len())..];
        if newline(cur) != 0 {
            return char_count;
        }
        if char_whitespace(cur) {
            split_at = char_count;
        }
        i += char_length(cur);
    }
    split_at
}

/// `utf8_line_count` — the number of newlines in the string. The C loops
/// `do { len = line_length(data); data += len; ++count; } while (0 < len)`
/// and returns `count - 1`; with the [`line_length`] quirk this counts 1
/// for an empty string (returns 0) and, for any string not starting with a
/// newline, `line_length` returns the full length so the loop runs once
/// (returns 0) — a string starting with CRLF counts 2 lines. Ported as-is.
pub fn line_count(data: &[u8]) -> i32 {
    let mut i = 0;
    let mut count = 0;
    loop {
        let len = line_length(&data[i.min(data.len())..]);
        i += len;
        count += 1;
        if len == 0 {
            break;
        }
    }
    count - 1
}

/// `EIA608_CHAR_NULL` re-export convenience (the C caption code compares
/// against the empty character constant).
pub use charmap::CHAR_NULL;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn char_length_table() {
        // The C table: ASCII → 1, continuation lead → 0, C/D/E/F leads →
        // 2/2/3/4, F8+ → 0.
        assert_eq!(char_length(b"A"), 1);
        assert_eq!(char_length(b"\xc3\xa1"), 2);
        assert_eq!(char_length(b"\xe2\x80\x99"), 3);
        assert_eq!(char_length(b"\xf0\x9f\x98\x80"), 4);
        assert_eq!(char_length(b"\x80"), 0);
        assert_eq!(char_length(b"\xf8"), 0);
        assert_eq!(char_length(b""), 0);
        assert_eq!(char_length(b"\0abc"), 0);
    }

    #[test]
    fn whitespace() {
        assert!(char_whitespace(b""));
        assert!(char_whitespace(b" "));
        assert!(char_whitespace(b"\t"));
        assert!(char_whitespace(b"\n"));
        assert!(char_whitespace(b"\x7f"));
        assert!(char_whitespace(b"\xc2\xa0")); // no-break space
        assert!(!char_whitespace(b"\xc2")); // lone lead: the C reads the NUL
        assert!(!char_whitespace(b"A"));
        assert!(!char_whitespace(b"\xc2\xa1")); // not the NBSP pair
    }

    #[test]
    fn copy_roundtrip() {
        let mut dst = [0u8; 5];
        assert_eq!(char_copy(&mut dst, b"\xc3\xa1"), 2);
        assert_eq!(&dst[..3], &[0xc3, 0xa1, 0]);
        // empty source leaves dst untouched (the C behaviour)
        let untouched = [0xAAu8; 5];
        let mut dst2 = untouched;
        assert_eq!(char_copy(&mut dst2, b""), 0);
        assert_eq!(dst2, untouched);
    }

    #[test]
    fn wrap_excludes_trailing_whitespace_and_stops_at_newline() {
        // A newline inside the window returns the count at the newline.
        assert_eq!(wrap_length(b"AB\nCD", 32), 2);
        // A line longer than the window word-wraps at the last whitespace
        // inside it (the scan never reaches the NUL).
        assert_eq!(wrap_length(b"ABCDEFGH", 4), 4);
        assert_eq!(wrap_length(b"AB CD EF", 5), 5); // window ends mid-line
        // When the string ends inside the window, the NUL/empty iterations
        // keep advancing split_at to `size` (the C scans the NUL as
        // whitespace without stopping) — the whole line is returned and the
        // caller's inner loop no-ops past the string end.
        assert_eq!(wrap_length(b"AB CD ", 32), 32);
        assert_eq!(wrap_length(b"   ", 32), 32);
        assert_eq!(wrap_length(b"", 32), 32);
        // A newline before the window end wins over everything.
        assert_eq!(wrap_length(b"AB CD\nEF", 32), 5);
    }

    #[test]
    fn line_length_quirk_is_faithful() {
        // newline at position 0 → detected
        assert_eq!(line_length(b"\r\nAB"), 2);
        assert_eq!(line_length(b"\nAB"), 1);
        assert_eq!(line_length(b"AB\nCD"), 5); // NOT detected (the C quirk)
        assert_eq!(line_length(b""), 0);
        // an interior NUL: the C loop exits at the NUL and returns its
        // offset (the C string's contents length). No production caller
        // sees one (Frame::from_text truncates at the first NUL), but the
        // port is C-exact anyway.
        assert_eq!(line_length(b"AB\0CD"), 2);
        assert_eq!(line_length(b"\0AB"), 0);
        assert_eq!(line_length(b"\r\n\0AB"), 2);
        // line_count follows the C-exact line_length: the NUL-terminated
        // line "AB" counts 1 line (the C: line_length 2, then 0 at the
        // NUL → count 2 − 1).
        assert_eq!(line_count(b"AB\0CD"), 1);
    }

    #[test]
    fn trimmed_length_drops_trailing_whitespace() {
        // C-faithful values: the character AFTER each counted char decides
        // (the NUL counts as whitespace), so the final char is dropped when
        // the scan reaches the end of the string.
        assert_eq!(trimmed_length(b"AB  ", 32), 1);
        assert_eq!(trimmed_length(b"AB CD", 32), 4);
        assert_eq!(trimmed_length(b"  AB", 32), 3);
        assert_eq!(trimmed_length(b"AB CD  ", 32), 4);
        assert_eq!(trimmed_length(b"", 32), 0);
    }

    #[test]
    fn char_count_and_string_length() {
        assert_eq!(char_count(b"ab\xc3\xa1", 0), 3);
        assert_eq!(char_count(b"ab\xc3\xa1", 2), 2);
        assert_eq!(string_length(b"ab\xc3\xa1", 0), 4);
        // size counts CHARACTERS: 1 char = 'a' = 1 byte
        assert_eq!(string_length(b"ab\xc3\xa1", 1), 1);
    }
}
