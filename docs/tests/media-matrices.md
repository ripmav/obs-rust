# Test matrix: obs-media-io colour matrices (P2-02.1/.2)

- Test file / issue: `crates/obs-media-io/src/matrices.rs` (inline `#[cfg(test)] mod tests`)
- Task: P2-02.1/.2
- Golden files: `test/golden/ref-dump/media.golden` (`# media/matrices` +
  `# media/params` — the bit-for-bit diff lives in
  `crates/obs-media-io/tests/golden_refdump.rs`, matrix
  `obs-media-io-golden-refdump.md`)

Spec: S-013 R50–R55, D-4, Q-5b. Crate: `crates/obs-media-io`, module `matrices`.

| Case                                               | Input                                                                                                                                        | Expected                                                                                                                                                   | Platforms             | Status |
| -------------------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------- | --------------------- | ------ |
| `vector_30_601_partial_8bit`                       | vector 30's first case: cs=1 (601) range=1 (partial) bpc=8 — table + the `video_format_get_parameters` ranges                                | row 0..3 `1.16438353 0 1.59602666 -0.874202192` … ; min `0.0627451017`×3, max `0.921568632 0.941176474 0.941176474` (exact f32 bits via `%.9g` round-trip) | Linux, Windows, macOS | pass   |
| `vector_30_709_partial_8bit_row_r`                 | the spec's 8-bit 709 partial example (S-013 R53): cs=2 range=1 bpc=8                                                                         | row R `1.16438353 0 1.79274106 -0.972945154`                                                                                                               | Linux, Windows, macOS | pass   |
| `unknown_color_space_returns_false_writes_nothing` | cs ∈ {6, 99, -1} (both API variants), outputs pre-filled with the 7.0 sentinel                                                               | `false`; matrix/min/max keep every sentinel bit (R50: write nothing)                                                                                       | Linux, Windows, macOS | pass   |
| `null_range_pointers_are_not_written`              | `range_min`/`range_max` = `None` in every combination (R55)                                                                                  | `true`; the `None` outputs keep the sentinel, the written one carries the partial/float range                                                              | Linux, Windows, macOS | pass   |
| `range_default_selects_partial`                    | `video_format_get_parameters_for_format` with range 0 (DEFAULT) and 7, format RGBA (6)                                                       | identical bits to range 1 (PARTIAL) and different from the full table (R51/Q-5b: also RGB)                                                                 | Linux, Windows, macOS | pass   |
| `format_bit_depths`                                | for_format over I010/P010/I210/V210/R10L (→10), I412/YA2L (→12), P216/P416 (→16), I420/RGBA/NONE/unknown (→8); PQ + I420; HLG with no format | each result equals the `conversion_matrix` table of the matching bpc (R52; PQ + I420 = 8-bit table, vector 33)                                             | Linux, Windows, macOS | pass   |
| `conversion_matrix_clamps_and_refuses`             | bpc 1 and 99; colour spaces DEFAULT/SRGB/2100_HLG                                                                                            | bpc clamps to 8..=16 like the C; the non-set colours return `None` (no remap at this level)                                                                | Linux, Windows, macOS | pass   |
| `tables_are_thread_safe_and_identical`             | 4 threads race the first `conversion_matrix` access (D-4)                                                                                    | every thread gets the identical bits (`OnceLock` computes once)                                                                                            | Linux, Windows, macOS | pass   |

Notes: C `bpp_info`'s raw `range_min`/`range_max`/`black_levels` fields are
ported verbatim but unread by the parameters API (only the float ranges are
exposed) — kept because the port is the C table. The 54-table and 220-case
golden coverage lives in the ref-dump diff (see the other matrix).
