# Test matrix: `av1` fuzz target (P2-20.3)

- Test file: `fuzz/fuzz_targets/av1.rs` (standalone `cargo-fuzz` crate,
  `fuzz/`)
- Task: P2-20.3 (fuzz target; the "runs clean in CI" half is DEFERRED —
  see Notes)
- Golden files: none (seeds in `fuzz/corpus/av1/`)

The target is a differential fuzz of the S-012 §5.5 AV1 helpers: the Rust
`obs_video_bitstream::av1::{keyframe, extract_headers, metadata_obu, metadata_obu_itu_t35}` vs the pinned C `libobs/obs-av1.c`
(`fuzz/build.rs` compiles it into the harness, with the bmem stubs of
`c/dstr-shim.c` and the conformance suite's `obsconfig.h` stand-in for
`obs.h`). Unlike the AVC/HEVC targets the C reference has **defect paths
that read out of bounds** (D-1/D-2) and **undefined behaviour** (D-3), so
every input first goes through `c_defined` — a port of the conformance
runner's safe-model walk (`gen/nal_runner.c` `m_*`) flagging exactly
those conditions: the keyframe/extract comparison runs only when no
D-1/D-2/D-3 condition is anywhere in the input (then every C entry point
reads in bounds and computes defined values — the conformance runner
cross-checks the same model against the C on every non-defect vector
line); on a flagged input the Rust side still runs (the panic-free domain
is the point) and the defect behaviour stays pinned by the C-generated
vector `17-defects-av1`. `metadata_obu`/`metadata_obu_itu_t35` (R73) have
no defect path (pure construction) and are compared on **every** input.
The R70 core (`parse_obu_header`/`leb128`) is file-local in the C (the
runner reaches the statics by `#include`-ing `obs-av1.c`), so it is not
differentially fuzzed here — vectors `12`/`17` + the unit tests pin it.

| Case                  | Input driven                                                                                                                                                                                                                                              | Invariant checked                                                                                                                                                                                                                          | Status |
| --------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ | ------ |
| OBU bias              | every byte mapped through `b % 16` (`00` 3/16 — zero size bytes / type-0 OBUs; the TD/seq-header/FRAME/FRAME_HEADER/METADATA/TILE_GROUP/PADDING header bytes; the extension-flag headers `0e`/`36`; the small size bytes `01`/`05`; 2/16 raw passthrough) | the well-formed corner of the alphabet (TD/seq-header/frame chains with small sizes) agrees with C on every decision                                                                                                                       | pass   |
| raw pass              | the input bytes as-is (second `check` per input)                                                                                                                                                                                                          | arbitrary OBU types (incl. the unnamed 0/9..=14), arbitrary LEB128 sizes and payload bytes agree with C wherever the C is defined                                                                                                          | pass   |
| D-1 gate (extent)     | OBUs whose declared extent reaches past the end (seeds `truncated`, `big_size`; the fuzzer's short buffers)                                                                                                                                               | `c_defined` flags the extent → the C comparison is skipped (the C's `da_push_back_array` would copy beyond the buffer); the Rust side clamps to the data present — pinned by vector `17` "D-1-\*"                                          | pass   |
| D-1 gate (underflow)  | the extension flag with the extension byte missing (`0e`/`36`/`0c` alone; the bias alphabet's `0e`/`36` bytes)                                                                                                                                            | `c_defined` flags `start > avail` (the C computes the LEB128 window `size - start` with unsigned wrap-around and reads the whole address space); the Rust LEB128 read window is clamped — pinned by vector `17` "D-1-extension-flag-alone" | pass   |
| D-2 gate              | FRAME/FRAME_HEADER with a non-zero size whose first payload byte is not present (the bias alphabet's frame headers + truncated tails)                                                                                                                     | `c_defined` flags `start >= avail` → the C comparison is skipped (the C reads 1 byte past the end); the Rust side returns `false` — pinned by vector `17` "D-2-\*"                                                                         | pass   |
| D-3 gate              | LEB128 groups 5..8 with a payload above the C's `int` shift (the fuzzer's `ff` runs; the bias alphabet's passthrough bytes)                                                                                                                               | `c_defined` flags the runner's `*ub` conditions (group 5 payload > 7, groups 6..8 payload ≠ 0) → the C comparison is skipped (UB values); the Rust side produces the exact 64-bit value — pinned by vector `17` "D-3-\*"                   | pass   |
| R71 decision          | TD + sequence header + FRAME/FRAME_HEADER chains (seeds `td_seq_key`, `inter_after_key`, `frame_header_obu`; the bias alphabet's `32`/`1a` headers + `10`/`20` payload bytes)                                                                             | the first FRAME(6)/FRAME_HEADER(3) OBU with a non-zero size decides via its first payload byte (show_existing_frame / frame_type == 0); the other OBUs are skipped; both sides agree                                                       | pass   |
| R72 extract + Q-3     | streams with sequence-header/metadata OBUs (seeds `td_seq_key`, `metadata_obu_stream`, `ext_flag`)                                                                                                                                                        | both extraction outputs (bytes + sizes) agree with C; `new` is the whole input (Q-3 — the header OBUs and the TDs included), `header` the seq-header/metadata chunks; the C's DARRAY blocks are freed through the harness `bfree`          | pass   |
| R73 metadata builders | every input (the payload from the input bytes, the metadata type from the raw bytes)                                                                                                                                                                      | `metadata_obu`/`metadata_obu_itu_t35` bytes + sizes agree with C on every input (no defect path — compared unconditionally); the C's `bzalloc` block is freed through `bfree` in every arm                                                 | pass   |
| empty input           | the empty corpus seed (and every `n == 0` state)                                                                                                                                                                                                          | R80 on both sides; the C call gets a real static pointer (the `nal_startcode`/`hevc` dangling-pointer artifact — the harness gives the empty case a static byte; the Rust side runs on the empty slice)                                    | pass   |
| seeds                 | 9 corpus seeds (`empty`, `td_seq_key`, `inter_after_key`, `frame_header_obu`, `metadata_obu_stream`, `ext_flag`, `truncated`, `big_size`, `zeros`)                                                                                                        | all run clean at startup (`cargo fuzz run` runs the corpus first); the well-formed seeds drive the C comparison, the defect seeds exercise the Rust-side clamping domain                                                                   | pass   |

Runs (aarch64 Pi 5 dev host, ASan+LSan, nightly toolchain — cargo-fuzz's
`--sanitizer=address` default):

- sanity session: **1,406,258 runs in 26 s** — clean, zero artifacts
  (the 9 seeds + exploration).
- first session: **2,453,294 runs in 91 s** — clean, zero artifacts.
- second session: **7,446,396 runs in 301 s** — clean, zero artifacts
  (9.9M clean ASan runs in the two bounded sessions; LeakSanitizer
  reports no leaks — every C-allocated block is freed in every arm).

Notes:

- **Corpus hygiene.** Only the 9 named seeds above are committed — the
  hash-named corpus files cargo-fuzz grows at runtime are deleted after
  the sessions (the `dstr`/`calldata`/`nal_startcode`/`avc`/`hevc`
  precedent; `fuzz/.gitignore` covers `target/` + `artifacts/`).
- **The seeds are raw OBU bytes.** The target remaps every input byte
  through the `b % 16` bias before the structured pass, so a seed is
  written in pre-image space for that pass; the raw pass consumes the same
  seed bytes unrestricted (the seeds are meaningful OBU streams as-is —
  e.g. `td_seq_key` = TD `1200` + seq-header `0a03010203` + FRAME
  `320510aabbccdd`).
- **The gate is conservative.** `c_defined` walks the whole input with
  the safe-model walk (clamped chunks) and skips the C comparison on
  *any* defect condition — including the cases where only the extract
  side would read out of bounds (the keyframe side might be safe). The
  cost is a slightly smaller differential domain; the benefit is that the
  harness never feeds the C an input its own defect paths would crash on
  (the conformance runner needs a fork-per-line + guard page for the
  same reason).
- **CI wiring: DEFERRED (written reason).** No CI workflow in this repo
  runs any cargo-fuzz target today (the `dstr_ops`/`calldata_ops`/
  `nal_startcode`/`avc`/`hevc` targets were verified the same way:
  locally, with bounded ASan sessions). Follow-up: add the CI fuzz job
  when workflow-edit authority exists (the P2-19.3 deferral carries
  forward unchanged).
