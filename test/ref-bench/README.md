# ref-bench — P0-17 C baseline runner (WP-41)

Standalone C runner that measures the pinned **33.0.1 libobs** reference
workloads and prints the **canonical bench JSON** (schema 1) on stdout.
It is the C half of the P0-17 benchmark harness; the Rust half is
`crates/obs-math/benches/p017.rs` (`--gate` mode emits the same JSON).

Design precedent (WP-39/40): **standalone build, no in-tree CMake** — a
CMake target would need a full OBS configure (GL/glib/ffmpeg) that CI does
not verify. `build.sh` is the single build path, locally and in CI.

## Build / run

```sh
LIBOBS=/path/to/obs-studio/libobs \
OUT=test/ref-bench/ref-bench \
bash test/ref-bench/build.sh          # env: LIBOBS, OUT, CC, CONFORMANCE_EXTRA_CFLAGS
./test/ref-bench/ref-bench            # all benches, 30 runs each
./test/ref-bench/ref-bench --list
./test/ref-bench/ref-bench --runs 60 --bench matmul4
```

Env (same contract as `test/ref-dump/build.sh` and `test/abi-host/build.sh`):
`LIBOBS` (default: local `obs-studio-3301`), `OUT`, `CC` (cross builds),
`CONFORMANCE_EXTRA_CFLAGS` (CI passes the pinned simde include; the aarch64
local build uses the system simde). Builds with `-O3` (this is a
performance baseline — unlike ref-dump's `-O0` correctness dumps).

## Workloads

| bench                   | workload (fixed, deterministic, no libm)                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                            | C source under test                     |
| ----------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | --------------------------------------- |
| `matmul4`               | 1,000,000 **dependent** `matrix4_mul` — bounded affine matrix (rotation 1.0 rad about (0.3,0.5,0.7) + small translation) so the chain never overflows f32                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                           | `graphics/matrix4.c` (pinned)           |
| `nv12_to_rgb`           | one 1920×1080 frame through `decompress_nv12` — NV12 → the packed 444 output (4 B/px, `out_linesize` = 4W), the CPU step of the NV12→RGB pipeline in 33.0.1 (the YUV→RGB colour matrix is a shader there)                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                           | `media-io/format-conversion.c` (pinned) |
| `compress_uyvx_to_i420` | one 1920×1080 frame through `compress_uyvx_to_i420` — UYVX → I420 (the shared UYVX gradient input: the same deterministic formula family as the `nv12_to_rgb` input; `out_linesize` = `[W, W/2, W/2]`)                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                              | `media-io/format-conversion.c` (pinned) |
| `compress_uyvx_to_nv12` | one 1920×1080 frame through `compress_uyvx_to_nv12` — UYVX → NV12 (interleaved chroma, `out_linesize` = `[W, W]` bytes/row)                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                         | `media-io/format-conversion.c` (pinned) |
| `convert_uyvx_to_i444`  | one 1920×1080 frame through `convert_uyvx_to_i444` — UYVX → I444 (Q-3: U/V written with the luma stride, `out_linesize` = `[W, W, W]`)                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                              | `media-io/format-conversion.c` (pinned) |
| `decompress_420`        | one 1920×1080 frame through `decompress_420` — I420 → packed 32-bit (Q-1 `V U Y 0`; `in_linesize` = `[W, W/2, W/2]`, `out_linesize` = 4W)                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                           | `media-io/format-conversion.c` (pinned) |
| `decompress_422`        | one 1920×1080 frame through `decompress_422` — YUY2 (`leading_lum = true`) → packed 32-bit in the Q-4 linesize-as-pixel-count call shape (conformance vector 25: `in_linesize` = W bytes/row, overlapping rows) with a one-row input slack the last row's over-read lands in (the init fill's row windows cover it deterministically)                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                               | `media-io/format-conversion.c` (pinned) |
| `audio_mix`             | **the real mix path**: `mix_audio` (obs-audio.c:90–124) copied verbatim with minimal stand-in types (the ref-dump precedent); 8 input sources ("8 tracks") × 1024 frames × stereo into all `MAX_AUDIO_MIXES` (6) mixes, mix buffers zeroed per pass as in production                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                | `obs-audio.c` function, verbatim        |
| `audio_kernels`         | **the P2-16 obs-source kernels** (obs-source.c, verbatim copies — the `mix_audio` precedent): one kernel-suite pass = stereo 6-mix scalar gain (`apply_audio_volume` 5335 → `multiply_output_audio` 5252, vol 0.5) + stereo 1024-frame sine-law balance (`process_audio_balancing` 4000, balance 0.25 — the one libm-touched kernel; the self-check recomputes with the identical `sinf` calls) + 5.1 1024-frame downmix (`downmix_to_mono_planar` 3980) + stereo 6-mix mask replicate (the `process_audio_source_tick` block 5442); the destructive kernels' inputs are restored per pass by copying precomputed ramp planes (the `deque_peek_front` production shape — a copy, not a recompute). **Not baseline-tracked** (P2-16.2 report workload — `compare.py` ignores benches without baseline entries); numbers in `docs/rust-rewrite/benchmarks.md` § P2-16 | `obs-source.c` functions, verbatim      |

No `scene_render` C bench: the C per-item render path
(`obs-scene.c` → `obs_source_video_render`) needs the full graphics
runtime (texrender/shaders), which this standalone build does not have
(documented deviation, P0-17.3). The Rust stand-in in
`crates/obs-math/benches/p017.rs` mirrors the per-item CPU math of
`obs-scene.c` (33.0.1): `set_item_transform` lines 657–661
(identity → `scale3f` → `translate3f(-origin)` → `rotate_aa4f(0,0,1,RAD(rot))`
→ `translate3f(pos)`) + the per-frame `gs_matrix_mul(&item->draw_transform)`
(line 964).

Each bench: 2 untimed warmup runs, then `--runs` (default 30) timed runs
with `CLOCK_MONOTONIC`; `ns_per_op` = **median** run time / work units
(`matmul4`: per multiply, others: per frame/pass). An untimed self-check
(validates the `decompress_nv12` pixel layout, the `mix_audio` result, the
`audio_kernels` outputs against identical-order / identical-libm-call
recomputes, and the five P2-04.4 converter outputs against the fill
formulas + an alignment guard for the compressors' aligned SSE loads)
runs before any measurement. The five converter workloads (P2-04.4) are
mirrored by `crates/obs-media-io/benches/p204_convert.rs` (the `nv12_to_rgb`
workload is its `nv12_to_rgb` gate entry).

## Canonical bench JSON (schema 1)

Both runners (C `ref-bench`, Rust `p017 --gate`) emit the same shape —
this is the input of the regression gate:

```json
{
  "schema": 1,
  "side": "c",                  // "c" | "rust"
  "os": "linux",
  "arch": "x86_64",
  "cpu": "<model name / Model / Hardware line of /proc/cpuinfo, else \"unknown\">",
  "benches": {
    "matmul4": {"iters": 1000000, "runs": 30, "ns_per_op": 2.2},
    "nv12_to_rgb": {"iters": 1, "runs": 30, "ns_per_op": 1234.5},
    "audio_mix": {"iters": 1, "runs": 30, "ns_per_op": 98.7},
    "scene_render": {"iters": 1, "runs": 30, "ns_per_op": 12.3}
  }
}
```

- `iters` = work units of one measured run (so `ns_per_op` is comparable
  across benches: per multiply for `matmul4`, per 1080p frame for
  `nv12_to_rgb`, per 8-track mix pass for `audio_mix`, per 20-item frame
  for `scene_render`).
- `ns_per_op` is a number in every case (no units field needed).
- Rust numbers use `{:.9e}` (10 significant digits — 9 fraction digits;
  Rust has no `%g`); C uses `%.9g` (9 significant digits). Both are valid
  JSON (the Rust side carries one extra digit).

## Regression gate (P0-17.5)

`compare.py` compares current JSON against the committed baseline
(`baseline.json` — `{"schema": 1, "benches": {<name>: {"rust": x, "c": y}}}`)
and **fails when a tracked rust-side bench is more than 2% slower**
(same CPU model); improvements never fail, a tracked bench missing from
the current output fails (on any CPU). **Blocking in CI since WP-46
(P1-32.1)** (`--no-fail` dropped).

```sh
python3 test/ref-bench/compare.py --self-test                 # built-in synthetic checks
python3 test/ref-bench/compare.py baseline.json \
  --current ref-bench.json --current rust-gate.json            # fails > +2% (rust side)
python3 test/ref-bench/compare.py baseline.json \
  --current ref-bench.json --no-fail                           # report mode
python3 test/ref-bench/compare.py baseline.json \
  --current ref-bench.json --current rust-gate-media.json --ratio  # + the same-run rust/c
                                                                 #   ratio table (P2-04.4)
```

**Same-run ratio** (P2-04.4): `--ratio` prints the rust/c ratio table for
the benches the current run measured on **both** sides (informational —
never affects the exit code). The six format-converter benches have no
baseline entries yet (no x86_64 numbers exist for them — the P2-16
precedent), so the 2% threshold cannot see them; the same-run pair is the
comparison that matters, and the table IS the P2-04.4 done-when report
(ratio ≤ 1.0 = at least C speed on that runner). A CI re-baseline can
adopt the workloads later (both sides), which is when the regression gate
starts to see them.

**CPU awareness** (ODD L91, found in the first CI push): GitHub's
`ubuntu-latest` runners are **heterogeneous** — consecutive runs have
landed on AMD EPYC 9V45 and EPYC 7763, 1.5–3× apart, and the runner
**rotates per run**. A percentage threshold across different CPU models
is hardware noise, not a code regression, so the gate only enforces the
threshold when the current JSON's `cpu` matches the baseline's
`generated.cpu`; cross-model deltas are printed as `info (different CPU)`
and never fail. A **missing** tracked bench still fails on any CPU.

**Side awareness** (WP-46, found in the first blocking run): the
threshold is enforced on the **rust** side only. The **c** side is the
baseline reference — this repo's changes cannot move it (pinned 33.0.1
sources + pinned simde), only a runner/toolchain change can. The first
blocking run (46142227293, back on the baseline's 9V45 after the
rustc 1.100.0 → 1.100.1 bump) showed +4.4% C-side drift that no PR could
cause or fix — so large same-CPU deltas on c rows are reported as
`drift (c ref, informational)`, and the remedy is a re-baseline (below),
not a failed PR.

CI wiring: the `benchmarks` job in `.github/workflows/rust.yml` builds +
runs both sides (x86_64 runner) and runs `compare.py` **blocking**. If a
runner lands on a different CPU model than the baseline, all rows are
informational (the gate then enforces missing-bench detection only) —
pinning the runner image / re-baselining per CPU model is the open
follow-up (ODD L91, PHASE-1-REVIEW.md §Findings B).
Deliberate-slowdown demonstration (the P0-17.5 Done-when): see
`docs/tests/ref-bench.md` row T-06.

## Updating the baseline

```sh
# on the machine the baseline should represent (CI: the benchmarks job's
# runner; locally: with the CPU governor set to performance):
bash test/ref-bench/build.sh && ./test/ref-bench/ref-bench --runs 30 > /tmp/c.json
cargo bench -p obs-math --bench p017 -- --gate > /tmp/r.json
# merge /tmp/c.json + /tmp/r.json into baseline.json (keep schema 1),
# update docs/rust-rewrite/benchmarks.md, commit both.
```
