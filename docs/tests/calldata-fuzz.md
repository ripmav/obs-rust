# Test matrix: `calldata_ops` fuzz target (P1-20.3, fuzz half)

- Test file: `fuzz/fuzz_targets/calldata_ops.rs` (standalone `cargo-fuzz` crate, `fuzz/`)
- Task: P1-20.3 (the fuzz half; the recipe half — `abi_calldata` +
  exclusion of `calldata.c` — is WP-43)
- Golden files: none (seeds in `fuzz/corpus/calldata_ops/`)

The target applies a random **op sequence** (parsed from the fuzz input
as `op, p1, p2` triples) to the Rust `obs_signal::calldata` port and to
the pinned C `libobs/callback/calldata.c` (compiled into the harness by
`fuzz/build.rs` together with `fuzz/c/calldata-shim.c` — the
`static inline` header surface plus a `blog` stub recording the
fixed-stack overflow line). Two instances are driven in parallel: a
**growable** one (R11 first write, R12 in-place resize, R13 append,
Q-4 growth) and a **fixed** 256-byte one (R16, the R14 fixed overflow
incl. the Q-4 strict boundary, R21). After **every** op the two states
must agree: `size`, `capacity`, `fixed`, stack nullity and the bytes of
`[0, size)` (Q-5: beyond `size` is unspecified in both), plus a bounded
get-probe battery (all typed getters, `get_string`, `get_data` at
sizes 0/1/8/actual/±1) whose return values, out values and string
pointers must match, and the overflow log call-for-call (C `blog` vs
the port's log-sink emit). Runs under ASan+LSan.

| Case                      | Ops driven (16)                                                                                                | Invariant checked                                                                                                                                                           | Status |
| ------------------------- | -------------------------------------------------------------------------------------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ------ |
| typed/raw sets (growable) | `set_int`, `set_float`, `set_bool`, `set_ptr`, `set_string` (C-string + NULL), `set_data` (raw, NUL-inclusive) | `size`/`capacity`/`[0, size)` byte-identical after every op (R10–R16)                                                                                                       | pass   |
| typed/raw sets (fixed)    | the same seven setters on the fixed instance                                                                   | same; fixed never reallocates; overflow abandoned **before** any move (R14)                                                                                                 | pass   |
| in-place resize (R12)     | duplicate names with changed payload size (names from a small offset space)                                    | tail shift both directions byte-identical to C's `memmove`; the R11 boundary state (`size == capacity`, `total >= 128`) stays **within the allocation** (the finding below) | pass   |
| clear + lifecycle         | `clear` (either instance), `free` + re-init (growable), `init_fixed` (fixed), `init` (unallocated only)        | R21 (capacity kept); Q-2 stale fields mirrored by the harness re-init (the conformance runner's `memset` contract)                                                          | pass   |
| gets: typed (Q-1)         | `get_int`/`get_float`/`get_bool`/`get_ptr` on every probed record                                              | 8-byte reads succeed on each other's payloads, the 1-byte read on 1-byte payloads only; return + value identical                                                            | pass   |
| gets: raw + string (Q-3)  | `get_data` at 0/1/8/actual/actual±1; `get_string` on string, non-string and zero-size records                  | exact-size match only (R03); `get_string` succeeds on any record, C success-with-NULL (zero-size payload) ≡ port `None` (R05/Q-3); string pointer offset + bytes identical  | pass   |
| fixed overflow log (R14)  | fixed writes over the 256-byte limit (incl. the strict `new_size == capacity` boundary)                        | exact text `Tried to go above fixed calldata stack size!` at `LOG_ERROR`, call-for-call (counts + last line); no state change                                               | pass   |
| empty/missing names       | empty names (C-string view), a 200-byte guaranteed-missing name                                                | `!*name` guards: sets no-op (no allocation), gets fail (R01/R10)                                                                                                            | pass   |

Gates / caller-contract restrictions (documented in the target module):

- `init` only on an unallocated growable instance (the C `calldata_init`
  memsets without freeing — a re-init of an allocated instance leaks in C
  but not in the port, which frees first; a caller bug, same treatment
  as `dstr_ops`).
- `free` is followed by a full re-init of both sides (Q-2: the C
  `calldata_free` does not reset the fields — a further op on the
  dangling stack would be use-after-free in C; the conformance runner
  does the same `memset`).
- names are C-string views (the C `strlen` view; stored names end in
  exactly one NUL); `set_string` is a C-string op; `set_data` payloads
  are raw (explicit size, NULs in-domain).
- the C `bool` out of `get_bool` is received as a raw byte (the header
  inline memcpies the payload byte into a C `_Bool` — a non-canonical
  pattern when the payload is not 0/1, C-UB the reference itself has;
  the consumer value is `byte != 0` = `calldata_bool`, computed on the
  Rust side).

Finding the target caught (fixed in the port, regression test
`r12_resize_at_r11_boundary` in `crates/obs-signal/src/calldata.rs`):

- the R12 in-place resize shifted the tail **one byte long**
  (`size - (pos + W + cur) + 1`; the C `memmove` shifts `size - pos`
  bytes from `pos`; the extra byte being the field/payload region that
  is rewritten either way) — a 1-byte heap OOB **read** on a shrink
  that lands the stack exactly at the capacity (an R11 first write
  with `total >= 128`; the shrink keeps `capacity == size`, so the
  extra byte read is one past the allocation) and a 1-byte heap OOB
  **write** on a grow where `ensure` lands exactly at `new_size`
  (`new_size >= 2 * capacity` — the extra byte write lands at index
  `new_size`, one past the allocation). ASan-visible (the fuzzer found
  the shrink read in the first 20 s); the extra byte is outside the
  observable `[0, size)` either way, so the conformance vectors (C vs
  C-true bytes) could not see it — pinned by the regression test
  (byte-exact boundary dumps; Miri, a CI gate, catches the OOB) + the
  fuzzer instead. No conformance vector: the divergence is not
  byte-observable in the reference harness.

Verification: two 300 s runs (aarch64, ASan+LSan): 191,085 + 103,653
runs, zero crashes, zero leaks, zero divergences (after the fix); the
deliberate-divergence smoke (broken capacity / inverted `get_bool`)
crashed the target in under 20 s each, proving the comparisons are live.
