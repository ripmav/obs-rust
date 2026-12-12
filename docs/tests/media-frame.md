# Test matrix: obs-media-io video frames (P2-03.3)

- Test file / issue: `crates/obs-media-io/src/frame.rs` (inline `#[cfg(test)] mod tests`)
- Task: P2-03.3
- Golden files: the committed conformance vectors
  `test/conformance/vectors/mediaconv/04-linesizes.expected`,
  `05-plane-heights.expected`, `06-frame-init.expected`,
  `07-frame-copy.expected`, `08-frame-free.expected` and
  `01-enums-layouts.expected` (the `video_frame` layout lines) — the
  scripts are replayed through the port and diffed byte for byte.

Spec: S-013 R20–R26, D-1, Q-2. Crate: `crates/obs-media-io`, module `frame`.

The test module carries a mini re-implementation of the C reference runner
(`test/conformance/gen/mediaconv_runner.c`) for the frame commands
(`linesizes`, `heights`, `frame_init`, `frame_fill`, `frame_copy`,
`frame_dump`, `frame_free`, plus the `forked` prefix → `result crash`), so
every vector line is produced by the Rust port, not copied.

| Case                                      | Input                                                                                                                                                                                          | Expected                                                                                                                                                                          | Platforms             | Status |
| ----------------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | --------------------- | ------ |
| `linesizes_match_vector_04`               | every `linesizes` line of script `04` (formats 0..26 + 99 at widths 6/5/0; the V210 sweep w ∈ {0, 1, 6, 47, 48, 49, 96, 97, 1920}; the wrap probes `0x40000000`/`0x3fffffff`)                  | runner output byte-identical to `04-linesizes.expected` (R20 table; R21/Q-2 V210 expression; u32-wrapping products)                                                               | Linux, Windows, macOS | pass   |
| `plane_heights_match_vector_05`           | every `heights` line of script `05` (formats 0..26 + 99 at heights 4/5/0/1)                                                                                                                    | byte-identical to `05-plane-heights.expected` (R22 table; only I420/I010/NV12/P010/I40A subsample)                                                                                | Linux, Windows, macOS | pass   |
| `frame_init_matches_vector_06`            | every `frame_init` line of script `06` (all 26 formats at 10x4 + odd sizes) + the 5 `forked` zero-size lines                                                                                   | byte-identical to `06-frame-init.expected` (R23: linesizes, `aligned32=1`, cumulative plane offsets; D-1: `result crash` for the zero-size cases)                                 | Linux, Windows, macOS | pass   |
| `frame_copy_matches_vector_07`            | the `frame_init`/`frame_fill`/`frame_copy`/`frame_dump`/`frame_free` sequence of script `07` (equal/narrower/wider dst linesizes, odd heights, `h=0`, 4-plane I40A, packed 4:2:2 cross-format) | byte-identical to `07-frame-copy.expected` (R26: block copy on equal linesizes, row-wise `min` otherwise, height-driven plane set)                                                | Linux, Windows, macOS | pass   |
| `frame_free_matches_vector_08`            | script `08` (`frame_free` after init for I420 and RGBA)                                                                                                                                        | byte-identical to `08-frame-free.expected` (R25: `frame_free zeroed=1`; the `null-frame ok` NULL no-ops are the future C-ABI wrapper's — `&mut VideoFrame` is never NULL)         | Linux, Windows, macOS | pass   |
| `video_frame_layout_matches_vector_01`    | the three `video_frame` lines of vector `01-enums-layouts.expected` vs `size_of`/`offset_of`                                                                                                   | `sizeof(struct video_frame)=96`, `offsetof(...,data)=0`, `offsetof(...,linesize)=64` (compile-time `const` asserts pin the same values)                                           | Linux, Windows, macOS | pass   |
| `zero_size_init_is_an_error_not_an_abort` | `video_frame_init` with NONE/26/99 formats, zero width, zero height, and RGBA 0x0 (sentinel-pre-filled frame)                                                                                  | `Err(ZeroFrameSize)` (D-1/R24 — the C aborts the allocator); the frame is left fully zeroed (data NULL, linesize 0)                                                               | Linux, Windows, macOS | pass   |
| `free_zeroes_and_tolerates_zeroed`        | `video_frame_free` on a zeroed frame, then on an initialised I420 8x8 frame                                                                                                                    | no-op on the zeroed frame; after free the struct is fully zeroed again (R25)                                                                                                      | Linux, Windows, macOS | pass   |
| `v210_linesize_quirk`                     | V210 linesizes at w ∈ {0, 1, 47, 48, 49, 96, 97, 1920}                                                                                                                                         | {0, 48, 224, 224, 176, 352, 384, 5120} — `a = (w+47) & ~47` in u32 (clears bits 0-3 **and** bit 5), `((a+5)/6)*16`; w=49 → 176 is smaller than a real 256-byte V210 row (R21/Q-2) | Linux, Windows, macOS | pass   |
| `linesize_products_wrap_in_u32`           | RGBA (6) at w = `0x40000000` and `0x3fffffff`                                                                                                                                                  | `4w` wraps to 0 and `4294967292` (vector `04`: the products must not be widened — S-013 §2)                                                                                       | Linux, Windows, macOS | pass   |
| `tables_do_not_touch_unlisted_entries`    | `video_frame_get_linesizes`/`_get_plane_heights` with sentinel-filled output arrays; I420, NV12, NONE and format 99                                                                            | only the format's planes are written; every other entry keeps its sentinel (the C "assumes already-zeroed array" contract)                                                        | Linux, Windows, macOS | pass   |
| `init_single_block_layout_i420_6x5`       | `video_frame_init` I420 6x5                                                                                                                                                                    | one 32-byte-aligned block; linesizes `[6, 3, 3]`; plane offsets 0/32/64 (30→32, 9→32, 9→32 — the spec §4.2 worked example, R23)                                                   | Linux, Windows, macOS | pass   |

Notes:

- The vectors are 64-bit little-endian (LP64) per the conformance README;
  the crate targets that ABI (the layout asserts are compile-time).
- The mini runner prints `result crash` for a `forked` command whose result
  is `Err` (the vector form of the C allocator abort) and panics on a
  non-forked `Err` (the C process would die there; no committed script does
  it).
- `frame_fill`/`frame_dump` are runner commands, not library functions; the
  test implements them over the ported plane pointers under the runner
  contract (planes cover the filled/dumped geometry).
- The allocation carries a 32-byte size header in front of the plane block
  (the S-001 bmem pattern, kept crate-local); `data[0]` itself is
  32-aligned and the block uninitialised, as R23/S-013 §9 require.
