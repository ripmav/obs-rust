# Test matrix: `hevc` fuzz target (P2-19.3)

- Test file: `fuzz/fuzz_targets/hevc.rs` (standalone `cargo-fuzz` crate,
  `fuzz/`)
- Task: P2-19.3 (fuzz target; the "runs clean in CI" half is DEFERRED —
  see Notes)
- Golden files: none (seeds in `fuzz/corpus/hevc/`)

The target is a differential fuzz of the S-012 §5.4 HEVC helpers: the Rust
`obs_video_bitstream::hevc::{keyframe, parse_packet_priority, parse_packet, extract_headers}` vs the pinned C `libobs/obs-hevc.c`
(`libobs/util/array-serializer.c` compiled into the harness by
`fuzz/build.rs`, with the bmem stubs of `c/dstr-shim.c` and the
conformance suite's `obsconfig.h` stand-in for `obs.h`). Every fuzz input
drives all four entry points **twice** — once over a NAL-alphabet-biased
buffer (`b % 16` → `00`/`01`/`03`/`40`/`42`/`44`/`26`/`2a`/`02`/`4e`/`50`/
`a6`/passthrough), once over the raw input bytes — and the results must
agree exactly: the keyframe flag (R50), the priority (R52, source priority
0..=9 from the raw bytes), the length-prefixed conversion (R53: bytes +
sticky keyframe Q-6 + priority/drop_priority; the C's §3.2 refcount block
is freed through the harness `bfree`) and the three extraction outputs
(R54). There is no header-record entry point (obs-hevc.h has no
`obs_parse_hevc_header` — the AVC-only R30–R35 surface), so unlike the
`avc` target there are no D-4/D-6 defect paths. The
`struct encoder_packet` mirror of spec §3.1 carries const offset/size
asserts (88 bytes) — a layout drift fails the build.

| Case                      | Input driven                                                                                                                                           | Invariant checked                                                                                                                                                                                | Status |
| ------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------ | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ | ------ |
| alphabet bias             | every byte mapped through `b % 16` (dense `00` 3/16; the VPS/SPS/PPS/SEI/IDR/CRA/TRAIL_R NAL-header alphabet; 2/16 raw passthrough)                    | dense `00 00 01` occurrences, parameter-set/SEI/IRAP NALs and arbitrary payload bytes agree with C on every decision                                                                             | pass   |
| raw pass                  | the input bytes as-is (second `check` per input)                                                                                                       | arbitrary NAL types (incl. the unspecified 41..=63), arbitrary lengths and payload bytes agree with C                                                                                            | pass   |
| forbidden bit             | `a6`-biased NAL headers (seed `forbidden`)                                                                                                             | the `& 0x7f` mask drops bit 7 before the type shift — no Q-2-style priority boost as in AVC; both sides agree (keyframe + priority + extract)                                                    | pass   |
| Q-4 (zero-length NALs)    | adjacent start codes (seed `q4_adjacent`; dense `00` runs)                                                                                             | the empty NAL emits a be32(0) record; its type byte is the next start code's first byte; extract copies the merged chunk; keyframe skips it as `t = 0`                                           | pass   |
| Q-6 (sticky keyframe)     | source keyframe driven from the raw bytes (`input[1] & 1`) over IRAP-free and IRAP-bearing buffers (seeds `trail_sei`, `params_only`, `idr_au`, `cra`) | the keyframe flag is only ever raised; both sides agree on the converted packet                                                                                                                  | pass   |
| R50 skip rule             | parameter-set/SEI-only and mixed buffers (seeds `params_only`, `trail_sei`, `idr_au`)                                                                  | NALs with `t >= 24` never decide keyframe-ness; the first `t <= 23` NAL does; none → false                                                                                                       | pass   |
| R51 priority bands        | IRAP (16..=23), `_R` (1/3/5/7/9) and other types in every buffer                                                                                       | the priority max over all NALs + the kept initial value (0..=9 from the raw bytes) agree with C                                                                                                  | pass   |
| Q-1 (trailing start code) | a start code in the last three bytes (seed `tail_code`)                                                                                                | not found — its bytes stay in the previous NAL; both sides agree                                                                                                                                 | pass   |
| empty input               | the empty corpus seed (and every `n == 0` state)                                                                                                       | R80 on both sides; the C call gets a real static pointer (the `nal_startcode` dangling-pointer artifact — the harness gives the empty case a static byte; the Rust side runs on the empty slice) | pass   |
| seeds                     | 9 corpus seeds (`empty`, `idr_au`, `params_only`, `cra`, `trail_sei`, `forbidden`, `q4_adjacent`, `tail_code`, `zeros`)                                | all run clean at startup (`cargo fuzz run` runs the corpus first)                                                                                                                                | pass   |

Runs (aarch64 Pi 5 dev host, ASan+LSan, nightly toolchain — cargo-fuzz's
`--sanitizer=address`):

- first session: **1,282,143 runs in 91 s** — clean, zero artifacts.
- second session: **3,859,889 runs in 301 s** — clean, zero artifacts
  (5.1M clean ASan runs total; LeakSanitizer reports no leaks).

Notes:

- **Corpus hygiene.** Only the 9 named seeds above are committed — the
  hash-named corpus files cargo-fuzz grows at runtime are deleted after
  the sessions (the `dstr`/`calldata`/`nal_startcode`/`avc` precedent;
  `fuzz/.gitignore` covers `target/` + `artifacts/`).
- **The seeds are seed-space bytes.** The target remaps every input byte
  through the `b % 16` bias before the structured pass, so a seed is
  written in pre-image space (e.g. seed `forbidden` byte `0x0c` drives
  data `a6` — an IDR header with the forbidden bit set). The raw pass
  consumes the same seed bytes unrestricted.
- **CI wiring: DEFERRED (written reason).** No CI workflow in this repo
  runs any cargo-fuzz target today (the `dstr_ops`/`calldata_ops`/
  `nal_startcode`/`avc` targets were verified the same way: locally, with
  the run counts recorded here and in their matrices). Wiring P2-19.3
  into CI requires editing a CI workflow file, which is forbidden for this
  task; the done-when's substance ("fuzz green") is demonstrated by the
  5.1M clean ASan runs above. A follow-up with CI edit authority should
  add the job (recipe: nightly toolchain + `cargo +nightly fuzz run --sanitizer=address hevc -- -max_total_time=…`).
- **Harness memory.** Every C allocation the target drives is freed
  through the same stub allocator that made it (`bfree` for the §3.2
  refcount block — `out.data - 8` — and the three extraction outputs;
  `bfree(NULL)` is legal for the empty `da_init` outputs — the runner's
  `bfree((long *)out.data - 1)` pattern). ASan+LSan reported no leaks
  over both sessions.
- **No defect paths.** Unlike the AVC target, the HEVC surface has no
  UB/oversize defect (no bit-reader `ue()` path, no 16-bit length
  truncation): the four functions are pure byte scans over bounded
  buffers, so the differential comparison is exact on every input — no
  length-only or port-only exemptions are needed.
