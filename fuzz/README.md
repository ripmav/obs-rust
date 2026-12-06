# `obs-rust-fuzz`

`cargo-fuzz` targets for the Rust rewrite (P1-02.4). The harness is a
standalone crate (excluded from the workspace by its own `[workspace]`
table) — run it from this directory with a **nightly** toolchain:

```sh
cd fuzz
cargo +nightly fuzz build          # compile the target(s)
cargo +nightly fuzz run dstr_ops   # run until a crash (Ctrl-C to stop)
cargo +nightly fuzz run dstr_ops -- -max_total_time=30   # bounded smoke run
```

Seeds live in `corpus/dstr_ops/`; `cargo fuzz` keeps interesting new
inputs there (the corpus grows at runtime — commit only seeds, and
`target/`/`artifacts/` are git-ignored).

## `dstr_ops` (P1-02.4)

Random **op sequences** for `dstr`, Rust vs C. Each fuzz input is parsed
as an op stream (`op, p1, p2` triples); the same sequence is applied to
the Rust `obs_util::dstr` and to the pinned C `libobs/util/dstr.c`
(compiled into the harness by `build.rs`, together with
`libobs/util/utf8.c` and the real `os_utf8_to_wcs`/`os_utf8_to_wcs_ptr`
from `platform.c` — a NULL-returning conversion stub makes the C case
ops no-ops and silently hides every case-op divergence). After every
op the two states must agree byte-for-byte: `len`, `capacity`, content,
and the NUL terminator (for `len > 0`), plus a secondary dstr pair used
by the `*_dstr` ops. Runs under ASan+LSan.

The 16 ops: `init`, `free`, `copy`, `ncopy`, `cat`, `ncat`, `insert`,
`insert_ch`, `insert_dstr`, `reserve`, `resize`, `ensure`, `cat_ch`,
`depad`, `to_upper`, `to_lower`.

Caller-contract restrictions (the C reference corrupts or leaks outside
these; the port's defensive deviations are documented in
`fuzz_targets/dstr_ops.rs` and S-006):

- `init` on an unallocated dstr only (C `dstr_init` zeroes without
  freeing — a re-init of an allocated dstr leaks in C but not in the
  port, which frees first).
- `insert*` with `idx <= len` (with `idx > len` the C shift count
  `len - idx + 1` double-wraps to 0 — silent corruption in C).
- `resize` with `n <= len` (an extending resize leaves `[old_len, n)`
  uninitialised in C, S-006-R03, while the port zero-fills).
- `depad` skipped on a reserved-but-empty state (C runs `strlen` over
  the uninitialised buffer).
- the case ops (`to_upper`/`to_lower`) on **NUL-free ASCII** content
  only: S-006-R24 specifies ASCII behaviour (Q-7: non-ASCII mapping is
  locale-dependent in the C reference), and the C wide round-trip
  additionally truncates at the first embedded NUL — both off-domain for
  the byte-wise port.

C `dstr_insert_ch` non-fast path (S-006 Q-8): the C reference shifts one
byte past the guaranteed tail when the block has no slack (1-byte heap
over-read + over-write). The port is correct; the harness gives the C
block one grown generation of headroom for those ops and normalises the
observable capacity afterwards, so the stray byte lands past the NUL
(unobservable).

Findings (all fixed in the port, regression tests in
`crates/obs-util/src/dstr.rs`):

- the NUL-leading `!array || !*array` guards missing from `copy` /
  `ncat` / `insert` (C treats a NUL-leading buffer as empty);
- `cat_dstr` / `insert_dstr` delegating to the guarded paths (C copies
  `str->len` bytes verbatim — no guard);
- `depad` working on the len-bounded view instead of C's strlen view.

Status: two 300 s runs (2,182,909 runs, aarch64, ASan+LSan) — zero
crashes, leaks, or divergences. Matrix:
[`docs/tests/dstr-fuzz.md`](../docs/tests/dstr-fuzz.md).

## `calldata_ops` (P1-20.3)

Random **op sequences** for `calldata`, Rust vs C. Each fuzz input is
parsed as an op stream (`op, p1, p2` triples); the same sequence is
applied to the Rust `obs_signal::calldata` port and to the pinned C
`libobs/callback/calldata.c` (compiled into the harness by `build.rs`
together with `c/calldata-shim.c` — the `static inline` header surface
and the `blog` record; the bmem stubs are shared with `c/dstr-shim.c`).
Two instances run in parallel — a **growable** one (R11 first write,
R12 in-place resize, R13 append, Q-4 growth) and a **fixed** 256-byte
one (R16, the R14 fixed overflow incl. the Q-4 strict boundary, R21).
After **every** op the two states must agree: `size`, `capacity`,
`fixed`, stack nullity, the bytes of `[0, size)` (Q-5), a bounded
get-probe battery (all typed getters, `get_string`, `get_data` at
0/1/8/actual/±1) and the overflow log line (C `blog` vs the port's
log-sink emit, call-for-call). Runs under ASan+LSan. Caller-contract
restrictions (re-init / free / C-string names) are documented in the
target module.

The 16 ops: `set_int`, `set_float`, `set_bool`, `set_ptr`,
`set_string`, `set_string(NULL)`, `set_data` (growable), the same seven
on the fixed instance, `clear`, and a lifecycle op (`free` + re-init,
`init_fixed`, `init` unallocated-only).

Finding (fixed in the port, regression test
`r12_resize_at_r11_boundary` in `crates/obs-signal/src/calldata.rs`):

- the R12 in-place resize shifted the tail one byte long (`size - (pos + W + cur) + 1` vs the C `memmove`'s `size - pos` from `pos`) —
  a 1-byte heap OOB read on a shrink / OOB write on a grow once a
  preceding write landed the stack exactly at the capacity (R11 first
  write with `total >= 128`, or a grow with `new_size >= 2 * capacity`).
  Not byte-observable in the C reference harness (the conformance
  vectors could not see it) — pinned by the regression test + the
  fuzzer + Miri.

Status: two 300 s runs (191,085 + 103,653 runs, aarch64, ASan+LSan)
— zero crashes, leaks, or divergences. Matrix:
[`docs/tests/calldata-fuzz.md`](../docs/tests/calldata-fuzz.md).
