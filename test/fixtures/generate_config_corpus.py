#!/usr/bin/env python3
"""generate_config_corpus.py — P1-09.4 (WP-43 close): synthetic INI
config fixtures for test/fixtures/config/.

D4 (decided 2026-11-23) applies: licence-compliant PUBLIC material +
SYNTHETIC fixtures, deterministic, anonymised. The config corpus is
entirely synthetic (there is no public OBS global.ini/user.ini material
worth shipping — real ones carry user paths and stream keys), so every
file is generated here from fixed literals.

**Anonymiser decision (P1-09.4):** the files are NOT run through
anonymise.py — the values are synthetic literals (no absolute paths,
URLs, stream keys or window titles), and the CI anonymiser gate covers
`test/fixtures/scenes/*.json` only (rust.yml, P0-18.1). Recorded here
so the decision is not re-litigated per fixture.

The corpus is designed around what `config_save` preserves vs
normalises (crates/obs-util/src/config.rs, S-007 §4.2):

- PRESERVED byte-exactly: section + item insertion order (incl.
  duplicate sections/keys, Q-1), value text (incl. surrounding
  whitespace), names with inner/trailing whitespace, empty values, the
  canonical escape forms `\\\\` `\\r` `\\n`, first-`=`-wins.
- NORMALISED on save: comments (`#`) dropped, top-level junk and
  `=`-less lines dropped, CRLF/CR -> LF, BOM stripped on load (only
  re-added on Windows), blank lines collapsed to exactly one between
  sections, no trailing blank line, missing `]` closed, `[A][B]` on one
  line split, non-canonical escapes (`\\q`, trailing lone `\\`)
  re-escaped, leading whitespace on item lines dropped.

So the `syn-*` files split in two halves, like the P1-24.3 obs-data
corpus (26 byte-identical + 2 pinned Q3 residuals):

- 8 files in canonical form round-trip BYTE-IDENTICALLY
  (config_open -> config_save -> same bytes);
- 6 files exercise a normalisation and carry a PINNED RESIDUAL — the
  golden test (crates/obs-util/tests/config_corpus_roundtrip.rs) pins
  their exact expected saved bytes. An honest residual, not a forced
  "all identical".

Usage:
  generate_config_corpus.py [OUTDIR]   regenerate test/fixtures/config/

Stdlib only. Deterministic (fixed literals, no randomness, no clocks).
"""

import os
import sys

# BOM-prefixed variant of the basic file (reader strips it, §4.1).
BOM = "\ufeff"

# One backslash, so the escape texts below stay unambiguous in source.
B = chr(92)

# name -> file content. Files whose key ends in the residual set of the
# golden test are the non-canonical half (see module docstring).
FILES = {
    # --- byte-identical half (canonical form) -------------------------
    "syn-basic.ini": (
        "[General]\n"
        "Name=Synthetic Corpus\n"
        "Version=1\n"
        "\n"
        "[Video]\n"
        "BaseResolution=1920x1080\n"
        "FPSCommon=30\n"
    ),
    "syn-ordered.ini": (
        # section + item order is the contract (S-007 §3); a save that
        # reorders anything fails the golden
        "[First]\n"
        "A=1\n"
        "B=2\n"
        "C=3\n"
        "\n"
        "[Second]\n"
        "D=4\n"
        "\n"
        "[Third]\n"
        "E=5\n"
        "F=6\n"
        "\n"
        "[Fourth]\n"
        "G=7\n"
    ),
    "syn-empty.ini": (
        # empty section (header, no items) and empty values
        "[Empty]\n"
        "\n"
        "[Values]\n"
        "A=\n"
        "B=\n"
        "C=x\n"
    ),
    "syn-escapes.ini": (
        # the canonical escape forms only (B = one backslash in the
        # file): B*B -> backslash, B+r -> CR, B+n -> LF (S-007 §4.2);
        # mix combines a backslash with an escaped CR
        "[Escapes]\n"
        "back=a" + B * 2 + "b\n"
        "cr=x" + B + "ry\n"
        "lf=p" + B + "nq\n"
        "bsr=" + B * 2 + "r\n"
        "mix=a" + B * 2 + B + "rb\n"
    ),
    "syn-typed-values.ini": (
        # typed-value texts as the port stores them: decimal %lld/%llu,
        # true/false, and the D-2-FIXED os_dtostr texts (S-023 R40,
        # S-007-R08 ratified): 1e21 -> "1e21" (the C reference would
        # store the corrupt "1e211"), 0.00001 -> "...e-5" (not "...e-55").
        # The store keeps the text; the round trip is string-exact.
        "[Typed]\n"
        "Int=-5\n"
        "UInt=18446744073709551615\n"
        "BoolTrue=true\n"
        "BoolFalse=false\n"
        "Double2=2.0\n"
        "Double01=0.10000000000000001\n"
        "DoubleNegZero=-0.0\n"
        "Double1e21=1e21\n"
        "Double1e-5=1.0000000000000001e-5\n"
        "Double1e300=1.5000000000000001e300\n"
        "Double1e16=10000000000000000.0\n"
        "Hex=0x1F\n"
    ),
    "syn-duplicates.ini": (
        # Q-1: duplicate keys in one section AND duplicate section
        # records — both stay listed, lookups return the last (the save
        # writes everything, order kept)
        "[Gen]\n"
        "K=first\n"
        "K=second\n"
        "\n"
        "[Gen]\n"
        "K=third\n"
        "\n"
        "[Tail]\n"
        "X=0\n"
    ),
    "syn-spacing.ini": (
        # Q-4: names keep inner/trailing whitespace, values keep ALL
        # surrounding whitespace; first `=` wins. (Leading whitespace on
        # an item line is NOT canonical — the parser skips it — so it
        # lives in the residual half, not here.)
        "[Spacing]\n"
        "my key =spaced value  \n"
        "padded=  both sides  \n"
        "eq=a=b\n"
        "trail=name  \n"
    ),
    "syn-unicode.ini": (
        # non-ASCII values (no escapes needed; stored as UTF-8)
        "[Unicode]\n"
        "German=Groesse pfs\n"
        "Arrow=forward -> right\n"
        "CJK=synthetic corpus text\n"
    ),
    # --- residual half (normalised on save; golden pins the output) ----
    "syn-bom.ini": BOM + "[BOM]\nA=1\nB=wert\n",
    "syn-crlf.ini": "[CRLF]\r\nA=1\r\nB=2\r\n",
    "syn-comments.ini": (
        # comments are dropped on save (the parser skips `#` lines, the
        # writer never emits them), as are top-level junk, `=`-less
        # lines and empty-name lines
        "# leading comment\n"
        "[General]\n"
        "# a comment\n"
        "Name=Bob\n"
        "noequals\n"
        "= noname\n"
        "Count=3\n"
        "\n"
        "# trailing comment\n"
    ),
    "syn-missing-bracket.ini": (
        # Q-5: a header missing `]` still creates the section (closed
        # on save); a second header on the same line starts the next
        # section (the token-based parse, P1-09.5 fix)
        "[Open\n"
        "K=1\n"
        "[Closed][Next]\n"
        "L=2\n"
    ),
    "syn-escapes-raw.ini": (
        # non-canonical escapes: `\\q` is kept literally (backslash + q)
        # and a trailing lone backslash is kept — both re-escape to `\\\\`
        # on save, so the bytes differ from the input
        "[Raw]\n"
        "q=\\q\n"
        "t=tail\\\n"
    ),
    "syn-blanklines.ini": (
        # extra blank lines and a trailing blank line collapse to the
        # canonical form (exactly one blank line between sections, no
        # trailing blank line, §4.2)
        "[A]\n"
        "X=1\n"
        "\n"
        "\n"
        "[B]\n"
        "Y=2\n"
        "\n"
    ),
}


def main(argv):
    outdir = argv[0] if argv else os.path.join(
        os.path.dirname(os.path.abspath(__file__)), "config"
    )
    os.makedirs(outdir, exist_ok=True)
    for name, content in FILES.items():
        path = os.path.join(outdir, name)
        with open(path, "w", encoding="utf-8", newline="") as f:
            f.write(content)
        print(f"wrote {path} ({len(content.encode('utf-8'))} bytes)")
    print(f"{len(FILES)} files in {outdir}")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))