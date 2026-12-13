# Test matrix: obs-media-io audio maths (P2-07.1/.2/.3)

- Test file: `crates/obs-media-io/tests/audio_math_golden.rs`
- Task: P2-07.1 (dB conversion port), P2-07.2 (mediaconv conformance),
  P2-07.3 (standalone unit tests)
- Golden files: `test/golden/ref-dump/media.golden`, section
  `# media/audio-math` (P0-14 ref-dump; pinned 33.0.1 C sources — the dumper
  `#include`s `libobs/media-io/audio-math.h`, whose `mul_to_db`/`db_to_mul`
  are `static inline`, so the header compiles the C reference into the
  dumper exactly like the mediaconv conformance runner does)

Spec: S-013 R10 (`mul_to_db` / `db_to_mul`, f32) + §2 (the comparison rule:
relative or absolute tolerance 1e-6 — the results come from the platform
libm; `nan`/`inf`/`-inf` exact; `-0` equals `0`). Crate:
`crates/obs-media-io`, module `audio_math` (`src/audio_math.rs`, inline
`#[cfg(test)] mod tests` — out of the mechanical scope of
`tools/test-matrix-check.py`, listed for completeness).

| Case                                                                                                                                                                                                                                                   | Input                                                                                                                                                                                                                                  | Expected                                                                                                                                                                                                                                                                                                                         | Platforms             | Status |
| ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | --------------------- | ------ |
| `audio_math_golden_matches_c`                                                                                                                                                                                                                          | all 55 `# media/audio-math` golden lines (27 edge-value lines in the `42-audio-db` input order + an 11-point `mul_to_db` grid 1e-44…3e38 + a 17-point `db_to_mul` grid -950…900) replayed through `audio_math::{mul_to_db, db_to_mul}` | every value within the S-013 §2 tolerance of the C golden (1e-6 relative/absolute; `nan`/`±inf` exact); the grid pins the subnormal conversion (1e-44 → ≈ -880.17), the f32 overflow boundary (db 770 finite / 771 `inf`) and the underflow boundary (db -950 → 0)                                                               | Linux, Windows, macOS | pass   |
| `golden_edge_block_matches_conformance_vector`                                                                                                                                                                                                         | the committed vector `test/conformance/vectors/mediaconv/42-audio-db.expected` (27 lines) vs the golden section                                                                                                                        | every vector line appears in the golden section **byte for byte** (the dumper prints the runner's tokens/order/`%.9g` format) — the two C-derived artifacts must not drift; the 10 structural R10 edge lines (0/-0 → `-inf`, -1 → `nan`, `inf` → `inf`, `nan` → `nan`, db ±inf/`nan` → 0, db 1000 → `inf`, db -1000 → 0) present | Linux, Windows, macOS | pass   |
| `audio_math` unit `mul_to_db_zero_is_negative_infinity`, `mul_to_db_negative_and_non_finite`, `mul_to_db_positive_infinity`, `db_to_mul_non_finite_is_zero`, `db_to_mul_overflow_and_underflow`, `mul_to_db_anchors`, `db_to_mul_anchors`, `roundtrip` | R10 edge set + decimal anchors + round trips (`src/audio_math.rs` inline tests)                                                                                                                                                        | structural exactness where no libm is involved (`0`/`-0` → `-inf`, negative/`-inf`/`nan` → `nan`, `+inf` → `+inf`, non-finite db → 0, `powf` overflow/underflow), S-013 §2 tolerance for the libm values, `db_to_mul(mul_to_db(m)) ≈ m` / inverse on the normal-`f32` grid                                                       | Linux, Windows, macOS | pass   |
| `audio_math` unit `audio_db_vector_42`                                                                                                                                                                                                                 | the committed script `test/conformance/scripts/mediaconv/42-audio-db.script` replayed through the port (mini script runner, the `convert.rs`/`frame.rs` pattern)                                                                       | one output line per script command, each within the S-013 §2 tolerance of the committed C vector (P2-07.2: the dB-maths mediaconv script against the Rust runner)                                                                                                                                                                | Linux (local + CI)    | pass   |

Notes:

- The port is a faithful transcription of the two `static inline` C
  functions (S-013 R10): `mul_to_db(m) = (m == 0.0f) ? -INFINITY : (20.0f * log10f(m))` — the `== 0.0f` test catches `-0.0`, negative `m`
  (and `-inf`) fall into `log10` → `NaN`, `+inf` stays `+inf`;
  `db_to_mul(db) = isfinite((double)db) ? powf(10.0f, db / 20.0f) : 0.0f` —
  every non-finite `db` → 0, large finite `db` overflows to `+inf`, very
  negative finite `db` underflows to 0. Rust `f32::log10` / `f32::powf`
  delegate to the same platform libm.
- Cross-arch: the golden section was generated on aarch64 and verified
  byte-identical on x86_64 (cross-gcc + qemu user-mode, `-cpu max` and the
  default CPU) — the CI `reference dump` regenerate-and-diff step (x86_64)
  holds. The Rust replay itself compares with the S-013 §2 tolerance, so a
  1-ulp libm drift on an exotic platform shows as a tolerance failure only
  if it exceeds 1e-6.
- Cross-check chain: Rust port == golden == C ref-dump == the committed
  mediaconv vector `42-audio-db` (`run.sh check mediaconv`, green locally —
  vector `41-audio-time` is the known host-dependent aarch64 case, not this
  area's). The mediaconv area is excluded from the CI conformance job (the
  C reference's UB-crash class, `test/conformance/ci-areas.txt`); the golden
  - this test are the CI-side pin.
- Regenerate the golden: `bash test/ref-dump/build.sh && ./test/ref-dump/obs-ref-dump media`
  (the whole `media.golden` is rewritten; the diff must stay confined to the
  `# media/audio-math` section).
- Platforms: both golden tests live in `crates/obs-media-io/tests/audio_math_golden.rs`
  and run via `cargo nextest run --workspace` on all three CI OSes
  (ubuntu/windows/macos), not just Linux. The two
  subnormal-input grid lines (`mul_to_db 1e-44: -880.167358`,
  `mul_to_db 1e-40: -800.000061`) require a subnormal-capable `log10f`:
  with FTZ/DAZ enabled a platform would return `-inf` and the S-013 §2
  comparison would fail on the infinite-vs-finite branch. Subnormals are
  enabled by default on all three CI OSes (Rust sets no FTZ/DAZ).
- Libm pinning (known risk, review G4): `# media/audio-math` is the first
  libm-derived section in `media.golden` — deliberately: its edge block
  must stay byte-identical to the C conformance vector
  `mediaconv/42-audio-db`, which is itself `log10f`/`powf` output, so the
  dependency is inherent (the C cannot be byte-matched without calling the
  same libm). The CI `reference dump` byte-diff runs on x86_64
  ubuntu-latest only (the 3-OS matrix runs the tolerance tests, never
  regenerates the golden), so the section is pinned to one glibc today; a
  future glibc `log10f`/`powf` ULP change would re-diff it — a false red
  unrelated to the port, remedy: regenerate via `build.sh` (the recipe
  above). The Rust replays are tolerance-based, so cross-OS ULP drift does
  not fail them. The review's stricter option (splitting the libm-valued
  lines out of the byte-diffed golden) was considered and deliberately not
  taken: it would break the golden↔vector byte-identity pin that the
  drift test enforces.
