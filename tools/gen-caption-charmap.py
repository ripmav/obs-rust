#!/usr/bin/env python3
"""One-shot generator for crates/obs-caption/src/charmap.rs (P2-21.1).

Extracts the EIA608_CHAR_* string macros from the pinned C header
(deps/libcaption/caption/eia608_charmap.h) and the array order from
deps/libcaption/src/eia608_charmap.c, and emits the Rust CHAR_MAP table as
byte-string literals. Run from the repository root; the output is committed
(regenerate only when the pinned C changes).
"""
import re
import sys

HEADER = "deps/libcaption/caption/eia608_charmap.h"
SOURCE = "deps/libcaption/src/eia608_charmap.c"
OUT = "crates/obs-caption/src/charmap.rs"


def parse_c_string(lit: str) -> bytes:
    """Decode a C string literal body (contents between the quotes)."""
    out = bytearray()
    i = 0
    while i < len(lit):
        c = lit[i]
        if c == "\\":
            i += 1
            e = lit[i]
            if e == "x":
                out.append(int(lit[i + 1 : i + 3], 16))
                i += 3
                continue
            out.append({"n": 10, "t": 9, "r": 13, "\\": 92, '"': 34, "'": 39}.get(e, ord(e)))
            i += 1
            continue
        out.append(ord(c))
        i += 1
    return bytes(out)


def main() -> int:
    header = open(HEADER, encoding="utf-8").read()
    macros = {}
    for m in re.finditer(r'#define\s+(EIA608_CHAR_\w+)\s+"((?:[^"\\]|\\.)*)"', header):
        macros[m.group(1)] = parse_c_string(m.group(2))

    source = open(SOURCE, encoding="utf-8").read()
    body = source.split("eia608_char_map[] = {", 1)[1].split("};", 1)[0]
    order = [t.strip().rstrip(",") for t in body.split("\n") if t.strip() and not t.strip().startswith("//")]
    order = [t for t in order if t]

    if len(order) != 176:
        print(f"expected 176 entries, got {len(order)}", file=sys.stderr)
        return 1
    missing = [t for t in order if t not in macros]
    if missing:
        print(f"macros not found in header: {missing}", file=sys.stderr)
        return 1
    for name, val in macros.items():
        val.decode("utf-8")  # every entry must be valid UTF-8 (asserted, not assumed)

    lines = [
        "//! The CEA-608 character table — `eia608_charmap.c/.h` (P2-21.1).",
        "//!",
        "//! **Generated from the pinned C** — do not hand-edit. Regenerate with:",
        "//! `python3 tools/gen-caption-charmap.py` (the script parses the",
        "//! `EIA608_CHAR_*` macros of `deps/libcaption/caption/eia608_charmap.h`",
        "//! and the array order of `deps/libcaption/src/eia608_charmap.c` and",
        "//! emits this file as byte-string literals; every entry is asserted to",
        "//! be valid UTF-8 at generation time).",
        "//!",
        "//! Index layout (`eia608_charmap.c` header comment): 0–95 basic North",
        "//! American, 96–111 special North American, 112–127 extended Western",
        "//! European (Spanish/Miscellaneous), 128–143 (French), 144–159",
        "//! (Portuguese), 160–175 (German/Danish). The C table has",
        "//! `EIA608_CHAR_COUNT` = 176 entries; `eia608_to_index` maps a",
        "//! CEA-608 word to an index (out-of-range indexes read as the empty",
        "//! string — [`char_at`]).",
        "",
        "",
        "/// `EIA608_CHAR_COUNT` (`eia608_charmap.h`).",
        "pub const CHAR_COUNT: usize = 176;",
        "",
        "/// `EIA608_CHAR_NULL` (`eia608_charmap.h`) — the empty character.",
        "pub const CHAR_NULL: &[u8] = b\"\";",
        "",
        "/// `EIA608_CHAR_SPACE` (`eia608_charmap.h`) — table index 0 (the C's",
        "/// `sei_from_caption_frame` dummy character for westeu replace-",
        "/// previous).",
        "pub const CHAR_SPACE: &[u8] = CHAR_MAP[0];",
        "",
        "/// `eia608_char_map[EIA608_CHAR_COUNT]` — the character for each",
        "/// CEA-608 character index, as UTF-8 bytes (no NUL terminator; the",
        "/// C entries are NUL-terminated `char*` literals).",
        "pub const CHAR_MAP: [&[u8]; CHAR_COUNT] = [",
    ]
    for i, name in enumerate(order):
        val = macros[name]
        # byte-string literal: escape every byte as \xHH for exactness
        lit = "".join(f"\\x{b:02x}" for b in val)
        lines.append(f"    b\"{lit}\", // {i}: {name}")
    lines.append("];")
    lines.append("")
    lines.append("/// The character for one index (`utf8_from_index` in `eia608.c`:")
    lines.append("/// out-of-range indexes read as the empty string).")
    lines.append("pub const fn char_at(idx: i32) -> &'static [u8] {")
    lines.append("    if idx >= 0 && (idx as usize) < CHAR_COUNT {")
    lines.append("        CHAR_MAP[idx as usize]")
    lines.append("    } else {")
    lines.append("        CHAR_NULL")
    lines.append("    }")
    lines.append("}")
    lines.append("")

    with open(OUT, "w", encoding="utf-8") as f:
        f.write("\n".join(lines))
    print(f"wrote {OUT} ({len(order)} entries)")
    return 0


if __name__ == "__main__":
    sys.exit(main())