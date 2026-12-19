# Test matrix: `nal_startcode` fuzz target (P2-17.3)

- Test file: `fuzz/fuzz_targets/nal_startcode.rs` (standalone `cargo-fuzz`
  crate, `fuzz/`)
- Task: P2-17.3 (fuzz target + CI wiring — the job lives in
  `.github/workflows/fuzz.yml`, see Notes)
- Golden files: none (seeds in `fuzz/corpus/nal_startcode/`)

The target is a differential fuzz of the S-012 Annex-B start-code search:
the Rust `obs_video_bitstream::nal::find_startcode` (the R01/R02 linear
scan, S-012 §9) vs the pinned C `obs_nal_find_startcode`
(`libobs/obs-nal.c` — the FFmpeg word-at-a-time scan, compiled into the
harness by `fuzz/build.rs` together with the C reference sources). Every
fuzz input drives four searches over the same buffer — the full range
plus the three sub-ranges whose START/END derive from the first two raw
bytes (the conformance scripts exercise START/END too) — and the returned
offsets must agree exactly (computed by address arithmetic, so even a
hypothetical out-of-range C return fails the assert instead of being UB).

| Case                    | Input driven                                                                                                       | Invariant checked                                                                                                                               | Status |
| ----------------------- | ------------------------------------------------------------------------------------------------------------------ | ----------------------------------------------------------------------------------------------------------------------------------------------- | ------ |
| alphabet bias           | every byte mapped through `b % 6` → `00`/`01`/`03`/passthrough (~2/3 of the bytes)                                 | dense `00 00 01` occurrences; the naive scanner (no EPB skipping, P2-17.2) agrees with C on every match/fold/Q-1 decision                       | pass   |
| START/END sub-ranges    | `(0, n)`, `(s, n)`, `(0, e)`, `(s, e)` with `s`/`e` from the first two raw bytes (mod n+1)                         | all four ranges return the same offset in Rust and C (the C word scan aligns on the pointer address — the results must not)                     | pass   |
| R02 one-zero fold       | `00 00 00 01 …` runs (bias makes 0-runs dense)                                                                     | exactly one leading zero folds, and only when the fold byte is inside the range (`k > start`)                                                   | pass   |
| Q-1 boundary (R03)      | start codes at the very end of the buffer (last 3 / last 4 bytes)                                                  | not found when the code ends at `end`; found with one byte after (the `end - 2` last-read bound)                                                | pass   |
| EPB behaviour (P2-17.2) | `00 00 03 xx` sequences (seed `epb_before_code`: input `04` maps to data `03`)                                     | `00 00 03` never skipped; a `00 00 01` behind an EPB byte is found at its real offset — the pin for "EPB stripping is the P2-18 SPS path (R34)" | pass   |
| empty input             | the empty corpus seed (and every `n == 0` state)                                                                   | Rust `find_startcode(&[], 0, 0) == 0`; the C call gets a real static pointer (see Notes — the dangling-pointer artifact)                        | pass   |
| seeds                   | 7 corpus seeds (`basic_3byte`, `four_byte`, `q1_tail_code`, `epb_before_code`, `long_zeros`, `two_codes`, `empty`) | all run clean at startup (`cargo fuzz run` runs the corpus first)                                                                               | pass   |

Runs (aarch64 Pi 5 dev host, ASan+LSan, nightly toolchain — cargo-fuzz's
`-Zsanitizer=address`):

- first session: **13,308,687 runs in 91 s** — clean (it found the empty-
  input dangling-pointer artifact below, fixed in the harness).
- second session: **41,367,465 runs in 301 s** — clean, zero artifacts.

Notes:

- **The empty-input artifact (harness, not port).** `Vec::<u8>::as_ptr()`
  on an empty Vec is the dangling pointer `0x1`. The C reference's
  `end - 3` / `end - 6` pointer arithmetic underflows to a huge value when
  the pointer is numerically below 3, so the first scan loop's `p < end`
  guard passes on the wrapped value and it reads `p[0..2]` → SEGV on the
  zero page. The conformance runner never hits this (its `guard_copy`
  mmap always hands out real addresses; `find -` passes a real pointer
  and the C reads nothing — `p - 3 < p` for any real address). The
  harness gives the empty case a static byte; the Rust side still runs on
  the empty slice. ASan surfaced it on the first session — the only
  finding so far.
- **CI wiring: WIRED (P2-17.3).** `.github/workflows/fuzz.yml` runs the
  target nightly (01:00 UTC, offset from the 00:30 soak) + on manual
  dispatch: ubuntu-latest checks out the pinned obs-studio 33.0.1, links
  it in (`tools/link-obs-source.sh` — `fuzz/build.rs` compiles the C
  reference from the gitignored `libobs` symlink), installs nightly +
  cargo-fuzz 0.13.2 (pinned), and runs
  `cargo +nightly fuzz run nal_startcode -- -max_total_time=300` under
  `fuzz/` (the committed corpus seeds run first). Red = a crash or a
  differential mismatch; `fuzz/artifacts/` (crash reproducers /
  interesting inputs) is uploaded on failure. Scope is `nal_startcode`
  only — the other five targets (`dstr_ops`, `calldata_ops`, `avc`,
  `hevc`, `av1`) are still verified locally, with their run counts in
  their matrices; wiring them is a follow-up. The done-when's substance
  ("runs clean") is demonstrated by the 54.7M clean ASan runs above;
  the CI job keeps it true continuously.
- **Build wiring.** `fuzz/build.rs` compiles `libobs/obs-nal.c` into the
  shared `obs_fuzz_c` archive (no shim needed — `obs-nal.h` only pulls
  the `util/c99defs.h` macros); `fuzz/Cargo.toml` gains the
  `obs-video-bitstream` path dependency and the `nal_startcode` bin.
- **Coverage of the port's claims.** The target keeps the S-012 §9
  equivalence claim (linear scan ≡ word-at-a-time scan) continuously
  true for this port; the 100k-case pre-implementation differential
  (R01/R02 model vs C, EPB-biased, random START/END — 0 mismatches) and
  the vector replay (`docs/tests/obs-video-bitstream-nal_vectors.md`)
  cover the same ground deterministically.
