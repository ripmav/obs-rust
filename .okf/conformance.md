---
type: Process
title: Conformance harness
description: The executable definition of "done" — hand-written scripts, C-reference vectors, and the c-swap build pinned to obs-studio 33.0.1.
resource: https://github.com/ripmav/obs-rust/tree/HEAD/test/conformance
tags: [obs-rust, conformance, testing]
status: stable
generated: { by: pi-1.8.0/qwen3.8-27b, at: "2026-12-05T18:12:00Z" }
sources:
  - id: conformance-readme
    resource: https://github.com/ripmav/obs-rust/blob/HEAD/test/conformance/README.md
    title: test/conformance/README.md
    author: "team:obs-rust"
---

# What it is

A *script* (input, a small command language) drives an area; the committed
*vector* (`vectors/<area>/<name>.expected`) is what the C reference printed for
it. A conforming implementation runs the same script and must produce
byte-identical output.[^conformance-readme] This is the definition of "done"
(tenets T3/T4/T11, see [tenets](tenets.md)).

# Layout

| Path | Role |
|------|------|
| `scripts/<area>/<name>.script` | hand-written input |
| `vectors/<area>/<name>.expected` | C-reference output (authoritative) |
| `gen/<area>_runner.c` | reference runner (links the C implementation) |
| `run.sh generate \| check` | (re)generate or verify vectors; needs a C compiler |
| `run.sh c-swap` | run against the Rust-swapped build |
| `nightly.sh` | soak: check + swap over every CI area |
| `ci-areas.txt` | the areas CI runs |

# Rules

- 60 areas, each mapped to a spec (S-001 `bmem` … S-063 `pyscript`).
- Vectors assume a 64-bit little-endian, POSIX-built reference; byte-exact
  dumps depend on it, and other targets must regenerate from the C reference.
- Output is line-oriented text, `-text` in `.gitattributes` so Windows
  checkouts stay byte-exact.
- The 33.0.1 reference needs simde headers (`CONFORMANCE_EXTRA_CFLAGS`
  workaround in the README).
- Clean-room porters need only `scripts/`, `vectors/`, the README and the spec —
  they write their own runner per area and compare output.
- Known deviations are recorded, not hidden: `known-c-bugs.txt`, `known-racy.txt`.

[^conformance-readme]: test/conformance/README.md
