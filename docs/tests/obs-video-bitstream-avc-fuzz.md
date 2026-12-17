# Test matrix: `avc` fuzz target (P2-18.4)

- Test file: `fuzz/fuzz_targets/avc.rs` (standalone `cargo-fuzz` crate,
  `fuzz/`)
- Task: P2-18.4 (fuzz target; the "runs clean in CI" half is DEFERRED —
  see Notes)
- Golden files: none (seeds in `fuzz/corpus/avc/`)

The target is a differential fuzz of the S-012 §5.3 AVC helpers: the Rust
`obs_video_bitstream::avc::{keyframe, parse_packet_priority, parse_packet, parse_header_detail, extract_headers}` vs the pinned C `libobs/obs-avc.c`
(`libobs/util/array-serializer.c` + `libobs/util/bitstream.c` compiled into
the harness by `fuzz/build.rs`, with the bmem stubs of `c/dstr-shim.c` and
the conformance suite's `obsconfig.h` stand-in for `obs.h`). Every fuzz
input drives all five entry points **twice** — once over a
NAL-alphabet-biased buffer (`b % 16` → `00`/`01`/`03`/`67`/`48`/`65`/`41`/
`06`/`09`/`e1`/`64`/`1e`/passthrough), once over the raw input bytes — and
the results must agree exactly: the keyframe flag (R10), the priority
(R20/R21, source priority 0..=9 from the raw bytes), the AVCC conversion
(R22: bytes + sticky keyframe Q-6 + priority/drop_priority; the C's §3.2
refcount block is freed through the harness `bfree`), the record (R30–R35)
and the three extraction outputs (R40). The `struct encoder_packet` mirror
of spec §3.1 carries const offset/size asserts (88 bytes) — a layout drift
fails the build.

| Case                      | Input driven                                                                                                                                            | Invariant checked                                                                                                                                                                                | Status |
| ------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ | ------ |
| alphabet bias             | every byte mapped through `b % 16` (dense `00` 3/16; the NAL header/SEI/AUD/profile alphabet; 1/8 raw passthrough)                                      | dense `00 00 01` occurrences, SPS/PPS/SEI/IDR NALs, EPB bytes and high-profile SPS attempts agree with C on every decision                                                                       | pass   |
| raw pass                  | the input bytes as-is (second `check` per input)                                                                                                        | arbitrary profiles (110/122/244 via passthrough), arbitrary lengths and payload bytes agree with C                                                                                               | pass   |
| Q-2 (priority 4..7)       | `e1`/raw bytes with bit 7 set as a NAL header (seed `forbidden`)                                                                                        | `nal_priority = hdr >> 5` yields 4..7 from every NAL type, both the priority probe and the packet conversion                                                                                     | pass   |
| Q-4 (zero-length NALs)    | adjacent start codes (seed `q4_adjacent`; dense `00` runs)                                                                                              | the empty NAL emits a be32(0) record; its priority byte is the next start code's first byte; extract copies the merged chunk                                                                     | pass   |
| Q-5 (exact copy)          | inputs with no start code at offset 0 (seed `q5_record`)                                                                                                | `parse_header` returns the exact copy with `ret = n` (C agrees byte-for-byte)                                                                                                                    | pass   |
| Q-6 (sticky keyframe)     | source keyframe driven from the raw bytes (`input[1] & 1`) over IDR-free and IDR-bearing buffers (seeds `idr`, `high_epb`)                              | the keyframe flag is only ever raised; both sides agree on the converted packet                                                                                                                  | pass   |
| R34 (EPB stripping)       | high-profile SPS with `00 00 03` inside (seed `high_epb`; bias alphabet carries `03` and `64`)                                                          | the RBSP strip + bit-reader fields match C on the four extra record bytes (except on D-4 inputs — see below)                                                                                     | pass   |
| D-4 (UB, length-only)     | high-profile SPS whose `ue()` sees 31+ zero bits or exhausted data (`parse_header_detail().d4_ub`)                                                      | the C evaluates `1 << 31`/`1 << 32` (UB): the target compares the output **length** only (the record length never depends on the UB field values); no crash either side                          | pass   |
| D-6 (oversize, port-only) | an SPS/PPS over 65535 bytes (`parse_header_detail().d6_oversize`) — unreachable at libFuzzer's default max input length (4 KiB) unless the corpus grows | the port returns `None` (R35's required behaviour) where the C writes the truncated-length corrupt record; the C's corrupt output is not compared. Pinned by the unit test instead               | pass   |
| empty input               | the empty corpus seed (and every `n == 0` state)                                                                                                        | R80 on both sides; the C call gets a real static pointer (the `nal_startcode` dangling-pointer artifact — the harness gives the empty case a static byte; the Rust side runs on the empty slice) | pass   |
| seeds                     | 8 corpus seeds (`empty`, `idr`, `high_epb`, `q4_adjacent`, `q5_record`, `forbidden`, `tail_code`, `zeros`)                                              | all run clean at startup (`cargo fuzz run` runs the corpus first)                                                                                                                                | pass   |

Runs (aarch64 Pi 5 dev host, ASan+LSan, nightly toolchain — cargo-fuzz's
`--sanitizer=address`):

- first session: **1,163,559 runs in 91 s** — clean, zero artifacts.
- second session: **4,643,140 runs in 301 s** — clean, zero artifacts
  (5.8M clean ASan runs total).

Notes:

- **Corpus hygiene.** Only the 8 named seeds above are committed — the
  hash-named corpus files cargo-fuzz grows at runtime are deleted after
  the sessions (the `dstr`/`calldata`/`nal_startcode` precedent;
  `fuzz/.gitignore` covers `target/` + `artifacts/`).
- **The seeds are seed-space bytes.** The target remaps every input byte
  through the `b % 16` bias before the structured pass, so a seed is
  written in pre-image space (e.g. seed `04` drives data `67` — an SPS
  header). The raw pass consumes the same seed bytes unrestricted.
- **CI wiring: DEFERRED (written reason).** No CI workflow in this repo
  runs any cargo-fuzz target today (the `dstr_ops`/`calldata_ops`/
  `nal_startcode` targets were verified the same way: locally, with the
  run counts recorded here and in their matrices). Wiring P2-18.4 into CI
  requires editing a CI workflow file, which is forbidden for this task;
  the done-when's substance ("fuzz green") is demonstrated by the 5.8M
  clean ASan runs above. A follow-up with CI edit authority should add the
  job (recipe: nightly toolchain + `cargo +nightly fuzz run --sanitizer= address avc -- -max_total_time=…`).
- **Harness memory.** Every C allocation the target drives is freed
  through the same stub allocator that made it (`bfree` for the §3.2
  refcount block — `out.data - 8` — the record and the three extraction
  outputs; the runner's `bfree((long *)out.data - 1)` pattern). ASan+LSan
  reported no leaks over both sessions.
