# Test matrix: obs-media-io golden ref-dump (P2-02.3)

- Test file: `crates/obs-media-io/tests/golden_refdump.rs` (WP-52)
- Task: P2-02.3 — the colour matrices + parameters API compared against the
  C ref-dump **bit for bit** (no tolerance: `%.9g` round-trips f32 exactly)
- Golden file: `test/golden/ref-dump/media.golden`, sections
  `# media/matrices` + `# media/params` (P0-14; pinned 33.0.1 C sources;
  the existing `mix_audio`/`pixels`/`pixels_range` sections are untouched)

| Case                                    | Input                                                                                                                                                                                                                        | Expected                                                                                                                                       | Platforms          | Status |
| --------------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------- | ------------------ | ------ |
| `matrices_match_c_golden_bit_for_bit`   | all 54 `# media/matrices` tables (cs {1, 2, 4} = 601/709/2100_PQ × bpc 8..16 × {full=0, full=1}) replayed through `matrices::conversion_matrix`                                                                              | every float equal to the C table bit for bit (`to_bits`); exactly 54 tables, 18 per colour space (R53 construction)                            | Linux (local + CI) | pass   |
| `parameters_match_c_golden_bit_for_bit` | all 220 `# media/params` cases: cs {0, 1, 2, 3, 4, 5, 6, 99, -1} × range {0, 1, 2, 7} × {no-format, I420, RGBA, I010, I412, P216} + the 4 NULL-pointer cases, replayed through `video_format_get_parameters` / `_for_format` | return value + all 22 floats equal bit for bit; the sentinel 7 survives wherever C wrote nothing (R50 false path: 72 cases; R55 NULL: 4 cases) | Linux (local + CI) | pass   |

Notes:

- The test always runs: the golden is committed to the repo.
- The C dumper `#include`s `video-matrices.c` (instead of linking it) so the
  golden holds all 54 tables, not just the bpc 8/10/12/16 the public API
  exposes; `initialize_matrices()` is called explicitly (the C builds the
  tables lazily on the first parameters call).
- The D-4 deviation (C: lazy unsynchronised statics; Rust: `OnceLock`)
  changes no output — identical bits, which is what the diff pins.
- Cross-check chain: Rust port == golden == C ref-dump == the committed
  mediaconv vectors 30/31/32/33 (`run.sh check mediaconv`, all four green
  locally; vector 41 is the known host-dependent aarch64 UB case).
