# P0-17 Benchmarks (WP-41)

Benchmark harness + C baseline for the Rust rewrite (subtask P0-17,
`docs/rust-rewrite/subtasks/phase-0-subtasks.md`). Four tracked workloads
(P0-17.2/.3): matrix multiply, pixel format conversion, 8-track audio mix,
20-item scene render.

- **C baseline runner:** `test/ref-bench/ref-bench.c` (+ `build.sh`) —
  measures the pinned 33.0.1 libobs sources, prints canonical bench JSON.
- **Rust benches:** `crates/obs-math/benches/p017.rs` — criterion report
  (`cargo bench -p obs-math --bench p017`) + the same canonical JSON in
  `--gate` mode. The WP-35 SIMD benches (`benches/simd.rs`) are unchanged.
  P2-04.4 adds `crates/obs-media-io/benches/p204_convert.rs` (the six
  format converters — § P2-04.4 below).
- **Committed baseline:** `test/ref-bench/baseline.json` (machine-readable)
  - the table below (human-readable). Keep both in sync when regenerating.
- **Regression gate (P0-17.5):** `test/ref-bench/compare.py` — fails when a
  tracked **rust-side** bench is >2% slower than the baseline (same CPU
  model), or when a tracked bench is missing. Wired into the `benchmarks`
  CI job; **blocking since WP-46 (P1-32.1)** (`--no-fail` dropped). The
  **c-side** rows are the baseline reference — this repo's changes cannot
  move them (pinned C sources + pinned simde), so same-CPU deltas there
  are reported as `drift (c ref, informational)` and the remedy is a
  re-baseline, not a failed PR (found in the first blocking run).
- **Contract + usage:** `test/ref-bench/README.md` (JSON schema 1, gate
  semantics, baseline regeneration).

## Bench catalogue

`ns/op` is per work unit: per `matrix4_mul` (matmul4), per 1080p frame
(nv12_to_rgb), per 8-track × 1024-frame mix pass (audio_mix), per 20-item
scene frame (scene_render).

| bench          | workload                                                               |    C ns/op (CI x86_64)     | Rust ns/op (CI x86_64) | ratio Rust/C |
| -------------- | ---------------------------------------------------------------------- | :------------------------: | :--------------------: | :----------: |
| `matmul4`      | 1M dependent `matrix4_mul` (bounded affine chain)                      |             7              |         10.25          |     1.46     |
| `nv12_to_rgb`  | 1080p NV12 → packed 444 (`decompress_nv12`)                            |          1.1444e5          |    — (Phase 2 port)    |      —       |
| `audio_mix`    | 8 tracks × 1024 frames → 6 mixes × 2 ch (verbatim `mix_audio`)         |          4.067e3           |    — (Phase 2 port)    |      —       |
| `scene_render` | 20-item scene, per-item transform math (Rust stand-in, see deviations) | — (needs graphics runtime) |        1.372e3         |      —       |

**Authoritative numbers: the committed `test/ref-bench/baseline.json`**
(the table is regenerated from it). The committed baseline is the
**CI x86_64 runner** (GitHub Actions `benchmarks` job, run 46813835007,
AMD EPYC 9V45 — **re-baselined in the WP-41 bug-fix round** after the
runner image drifted again 4 days after the WP-46 re-baseline (run
46142227293), same 9V45 + same rustc 1.100.1, every workload 6–10% on
both sides — incl. byte-identical C workloads and the Rust
`scene_render`, which the bug-fix round's code does not touch; the
original WP-41 baseline was run 45958004554, same 9V45 CPU). The
host-aarch64 verification numbers are below.

Honest note: on the x86_64 runner Rust `matmul4` is 1.46× the C baseline
after the WP-41 bug-fix round re-baseline (the WP-46 baseline was 1.38×,
the WP-41 baseline 1.23×, the EPYC 7763 runner 1.15×, and the host
aarch64 run 0.67×) — the C side is 7 ns/mul, where a 1-ns step is 14%,
so the ratio at this scale is quantization-noisy. The P0-17.1 "not
slower than C" bar is per-machine and gets re-verified on each runner as
the port matures (P1-19.3); the finding stays open (P1-16.4/P1-19.3,
`PHASE-1-REVIEW.md`).

### CI cross-check numbers (x86_64, current runner AMD EPYC 7763, WP-46)

From the `benchmarks` job of run
[46130478940](https://github.com/ripmav/obs-rust/actions/runs/46130478940/job/140934278372)
(30-run medians, both sides on the same runner):

| bench          |          C ns/op           | Rust ns/op (CI x86_64) | ratio Rust/C |
| -------------- | :------------------------: | :--------------------: | :----------: |
| `matmul4`      |             13             |         14.95          |     1.15     |
| `nv12_to_rgb`  |          3.1605e5          |    — (Phase 2 port)    |      —       |
| `audio_mix`    |          1.1151e4          |    — (Phase 2 port)    |      —       |
| `scene_render` | — (needs graphics runtime) |        2.134e3         |      —       |

The 7763 is ~1.5–3× the baseline's 9V45 on the C workloads, so these C
numbers are not comparable to the committed baseline — they exist to give
the same-machine Rust-vs-C pair on the current runner (the matmul4 1.15×
row above). The `compare.py` rows of that run are all `info (different CPU)` (baseline CPU ≠ runner CPU) — the 2% threshold does not apply
cross-model (ODD L91).

### Local verification numbers (host aarch64, governor `performance`, 30-run medians)

| bench          | C ns/op | Rust ns/op | ratio Rust/C |
| -------------- | :-----: | :--------: | :----------: |
| `matmul4`      |  22.0   |   14.83    |     0.67     |
| `nv12_to_rgb`  | 2.122e6 |     —      |      —       |
| `audio_mix`    | 2.676e4 |     —      |      —       |
| `scene_render` |    —    |  2.259e3   |      —       |

Stability (3 consecutive runner invocations, same day; re-run for WP-46,
2026-11-28): matmul4 22/22/22 (±0.0%), nv12_to_rgb 2.09–2.19e6 (±1.1%),
audio_mix 26.76–27.28e3 (±1.0%), Rust matmul4 14.82–14.84 (±0.05%),
scene_render 2259/2259/2259 (±0.0%) — all within the ±3% P0-17.2
Done-when bar.

## P2-16 audio kernels (P2-16.2)

The P2-16.2 bench: the four ported obs-source audio kernels
(`apply_audio_volume`/`multiply_output_audio`, `process_audio_balancing`
(sine law), `downmix_to_mono_planar` (5.1) and the
`process_audio_source_tick` mask block) vs the C baseline — the
`audio_kernels` workload added to `test/ref-bench/ref-bench.c` (verbatim
kernel copies, the `mix_audio` precedent) and mirrored by
`crates/obs-audio-mix/benches/p216_kernels.rs` (criterion + `--gate`
JSON). One pass = the stereo 6-mix gain (vol 0.5) + the stereo
1024-frame sine balance (0.25) + the 5.1 1024-frame downmix + the stereo
6-mix mask replicate, with the destructive kernels' inputs restored per
pass by copying precomputed ramp planes (the `deque_peek_front`
production shape; the restore is part of both sides' measured pass and
uses the same primitive — an earlier recompute-based restore measured a
2× LLVM-vs-GCC mod-256 strength-reduction artifact, not the kernels).

**Not baseline-tracked:** the workload has no `test/ref-bench/baseline.json`
entry (the P0-17.4 baseline follows its own re-baseline protocol — the
WP-41/WP-46 runner-drift history; `compare.py` ignores current-side
benches without baseline entries, so the CI gate is unaffected). The
numbers below are the P2-16.2 report; a CI re-baseline can adopt the
workload later if the maintainers want it tracked.

Local numbers (host aarch64 — Raspberry Pi 5, governor `performance`,
30-run medians, same machine + day as the table above):

| side                       | ns/op per pass | stability (3 runs)         |
| -------------------------- | :------------: | -------------------------- |
| C (ref-bench)              |     8.30e3     | 8314 / 8297 / 8296 (±0.2%) |
| Rust (p216_kernels --gate) |     7.76e3     | 7778 / 7759 / 7741 (±0.5%) |

Ratio Rust/C ≈ **0.93** — the Rust kernels are ~7% faster than the C
baseline on this machine (within the ±3% run-to-run stability bar on
both sides; the gap is consistent across runs). The per-kernel picture
(scratch per-kernel breakdown, same machine): the mask pass is
memcpy/memset-bound and identical on both sides (1186/1186 ns); the
pure-arithmetic gain/downmix kernels are at parity or slightly faster
from Rust; the balance kernel is at parity (both compilers hoist the
loop-invariant `sinf`). The C side runs `-O3` (build.sh), the Rust side
the cargo bench profile (opt-level 3), both x86_64/aarch64-baseline ISA
(no `-march=native`) — the same comparability contract as P0-17.

Reproduce:

```sh
LIBOBS=/path/to/obs-studio/libobs OUT=/tmp/ref-bench bash test/ref-bench/build.sh
/tmp/ref-bench --bench audio_kernels --runs 30          # C side
cargo bench -p obs-audio-mix --bench p216_kernels -- --gate   # Rust side
python3 test/ref-bench/compare.py test/ref-bench/baseline.json \
  --current /tmp/ref-bench.json --no-fail               # gate check (audio_kernels untracked)
```

## P2-04.4 format converters (six)

The P2-04.4 bench: **all six** pure converters of
`libobs/media-io/format-conversion.c` (the P2-04.1/.2 ports in
`crates/obs-media-io/src/convert.rs`) vs the C baseline — five new
workloads added to `test/ref-bench/ref-bench.c` (the `nv12_to_rgb` workload
already measures the sixth, `decompress_nv12`) and mirrored by
`crates/obs-media-io/benches/p204_convert.rs` (criterion + `--gate` JSON —
the first benches in obs-media-io). One 1920×1080 frame per run, the
`nv12_to_rgb` pattern; the buffers, deterministic gradient fills and
arguments mirror the C harness exactly (keep them in sync).

| bench (JSON key)        | workload (1080p frame)                                                                                                                                         | C fn (pinned)           | Rust fn           |
| ----------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------- | ----------------------- | ----------------- |
| `compress_uyvx_to_i420` | UYVX → I420 (R30–R33; shared UYVX gradient input)                                                                                                              | `compress_uyvx_to_i420` | same name         |
| `compress_uyvx_to_nv12` | UYVX → NV12 (R30–R34)                                                                                                                                          | `compress_uyvx_to_nv12` | same name         |
| `convert_uyvx_to_i444`  | UYVX → I444 (R30/R31/R35, Q-3: U/V use the luma stride)                                                                                                        | `convert_uyvx_to_i444`  | same name         |
| `decompress_420`        | I420 → packed 32-bit (R37, Q-1 `V U Y 0`)                                                                                                                      | `decompress_420`        | same name         |
| `nv12_to_rgb`           | NV12 → packed 444 (R38, Q-1 `Y U V 0`) — the P0-17 workload                                                                                                    | `decompress_nv12`       | `decompress_nv12` |
| `decompress_422`        | YUY2 → packed 32-bit (R39; the Q-4 linesize-as-pixel-count call shape, vector 25, `leading_lum = true`; one-row input slack the last row's over-read lands in) | `decompress_422`        | same name         |

**Not baseline-tracked yet:** the six converter benches have no
`test/ref-bench/baseline.json` entries (no x86_64 numbers exist for them —
the P2-16 precedent: `compare.py` ignores current-side benches without
baseline entries, so the CI gate is unaffected). The same-run `--ratio`
report of the `benchmarks` CI job (added with P2-04.4) IS the done-when
evidence; a CI re-baseline can adopt the workloads later (both sides),
which is when the 2% regression threshold starts to see them.

**The x86_64 done-when ("≥ C speed") is CI-verified, not local** — this
host is aarch64 and the committed baseline is the CI x86_64 runner. The
`benchmarks` job runs both sides on the same x86_64 runner and
`compare.py --ratio` prints the same-run ratio table (ratio ≤ 1.0 = at
least C speed); the job **reports, it does not fail on the ratio**. Note
the Rust side is the **scalar** converter port — P2-04.3's `std::simd` port
is still deferred — so the ratio may exceed 1.0 on x86_64 until P2-04.3
lands; that is the report answering the question, not a gate failure.

Local numbers (host aarch64 — Raspberry Pi 5, governor `performance`,
30-run medians, one invocation pair; the same session showed up to ~40%
run-to-run drift on the memory-bound converter workloads — these are
sanity numbers, not criterion numbers):

| bench                   | C ns/op | Rust ns/op | ratio Rust/C |
| ----------------------- | :-----: | :--------: | :----------: |
| `compress_uyvx_to_i420` | 2.915e6 |  5.677e6   |     1.95     |
| `compress_uyvx_to_nv12` | 2.229e6 |  5.709e6   |     2.56     |
| `convert_uyvx_to_i444`  | 3.557e6 |  6.438e6   |     1.81     |
| `decompress_420`        | 2.084e6 |  3.993e6   |     1.92     |
| `nv12_to_rgb`           | 2.154e6 |  3.996e6   |     1.86     |
| `decompress_422`        | 1.090e6 |  4.348e6   |     3.99     |

The scalar Rust port is ~1.8–4× the C baseline on this machine (C's
compressors are SSE via simde→NEON here; the decoders are scalar C on both
sides — the `decompress_422` gap is the port's per-word slice writes vs
C's `uint32_t` pointer arithmetic). The x86_64 ratio (where the C decoders
are plain scalar too, and the compressors are real SSE) is what the CI
`--ratio` table reports.

Reproduce:

```sh
LIBOBS=/path/to/obs-studio/libobs OUT=/tmp/ref-bench bash test/ref-bench/build.sh
/tmp/ref-bench --runs 30 > /tmp/ref-bench.json                     # C side (all nine)
cargo bench -p obs-media-io --bench p204_convert -- --gate > /tmp/rust-gate-media.json
cargo bench -p obs-math --bench p017 -- --gate > /tmp/rust-gate.json
python3 test/ref-bench/compare.py test/ref-bench/baseline.json \
  --current /tmp/ref-bench.json --current /tmp/rust-gate.json \
  --current /tmp/rust-gate-media.json --ratio   # gate + the done-when ratio table
```

## Machine spec

### CI (source of the committed baseline)

GitHub Actions `ubuntu-latest`, **x86_64**, job `benchmarks` in
`.github/workflows/rust.yml`. Committed baseline: **AMD EPYC 9V45
96-Core** (run 45958004554; the exact CPU string is recorded in the job
log and in the JSON artifact `p017-bench-json`). C side compiled `-O3`
with the pinned simde 24fa5420 (GCC's libobs build path); Rust side in
the cargo bench profile (opt-level 3). Both are x86-64-baseline ISA (no
`-march=native` / no `target-feature=native`), so the two sides are
ISA-comparable.

**Runner heterogeneity:** `ubuntu-latest` rotates between CPU models
**per run** — consecutive `benchmarks` jobs have landed on **AMD EPYC
9V45** and **AMD EPYC 7763** (1.5–3× apart), and the runner toolchain
moves on between days (rustc 1.100.0 → 1.100.1 moved every workload by
2–13% on the same CPU — the first blocking run, 46142227293, caught it
on the baseline's 9V45: +4.4% C-side drift, −4.7% Rust `scene_render`;
and 4 days later, the WP-41 bug-fix round's first CI run 46813835007
drifted again on the SAME 9V45 with the SAME rustc 1.100.1 — the
runner image itself (GCC/glibc/OS) moved every workload 6–10% on both
sides, incl. byte-identical C workloads (audio_mix −5.79%, nv12_to_rgb
+8.18%) and the Rust `scene_render`, which that PR's code does not
touch — environmental drift, handled by re-baselining, not a failed
PR).
The gate therefore only enforces the 2% threshold on the *same* CPU model
(rust side only — c-side rows are the baseline reference, drift is
informational; missing benches fail on any CPU; ODD L91, `compare.py`
CPU + side awareness). The committed baseline is run 46813835007
(9V45, rustc 1.100.1, re-baselined in the WP-41 bug-fix round after
the second runner-image drift; the WP-46 re-baseline was run
46142227293), so a PR run that lands on 9V45 is gated directly and a
run that lands on 7763 (or any other model) reports all rows as
informational while still catching missing benches. Pinning the runner
image / re-baselining per CPU model is the open follow-up, recorded as a
finding in `PHASE-1-REVIEW.md`.

### Host (local verification only)

- **CPU:** Raspberry Pi 5 Model B Rev 1.0 — 4× ARM Cortex-A76, up to 2.4 GHz
  (governor `ondemand` by default; measurements above taken with
  `performance` — DVFS noise otherwise exceeds the ±3% bar).
- **Arch / OS:** aarch64, Linux 6.18.50+rpt-rpi-2712, 8 GB RAM.
- C side: system simde (the aarch64 build path of `util/sse-intrin.h`);
  Rust side: NEON via the WP-35 `obs_math::simd` dispatch is *not* used by
  these workloads (they exercise the scalar ported kernels).

## Deviations (P0-17.2/.3 text → delivered)

1. **No C `scene_render` bench** — the C per-item render path needs the
   full graphics runtime (texrender/shaders/GL), which the standalone
   runner deliberately avoids (same scope cut as the WP-40 ABI harness,
   which also runs headless without a graphics module). The Rust bench is
   the **smallest faithful stand-in over already-ported code**: the exact
   per-item CPU math of `obs-scene.c` (33.0.1) — `set_item_transform`
   (lines 657–661) + per-frame `gs_matrix_mul(&item->draw_transform)`
   (line 964) — for 20 items, all in `obs-math`.
1. **`nv12_to_rgb` = the CPU step of the pipeline** — in 33.0.1 the
   YUV→RGB colour matrix is a shader; the CPU conversion of an NV12 frame
   is `decompress_nv12` (NV12 → packed 444, 4 B/px). The baseline measures
   that real function over a full 1080p frame.
1. **`audio_mix` uses the real mix path** — `mix_audio`
   (`libobs/obs-audio.c:90–124`, 33.0.1) copied **verbatim** with minimal
   stand-in types (the ref-dump precedent; the function is `static inline`
   in the pinned file). "8 tracks" = 8 input sources; the mixes are the
   real `MAX_AUDIO_MIXES` (6) × `MAX_AUDIO_CHANNELS` (8, stereo used) ×
   `AUDIO_OUTPUT_FRAMES` (1024).
1. **Rust benches for `nv12_to_rgb` / `audio_mix` are not in this WP** —
   `obs-media-io` is a Phase 0 skeleton; the ports (and their criterion
   benches in `crates/obs-media-io/benches/`) land in Phase 2, where this
   baseline is the "not slower than C" bar. The P0-17.1 file list
   anticipated that end state.
1. **No CMake/ctest** — standalone `build.sh` (WP-39/40 precedent; a CMake
   target needs a full OBS configure that CI does not verify).
1. **Gate in report mode for the first baseline commit** — the user rule
   for WP-41; **WP-46 flipped it to blocking** (drop `--no-fail` in the
   `benchmarks` job, P1-32.1). The first blocking run (46142227293) hit
   the baseline's 9V45 CPU with the runner toolchain moved on (rustc
   1.100.1): the C-side rows showed +4.4% drift that no repo change could
   cause — so WP-46 also (a) re-baselined to that run (9V45, rustc
   1.100.1) and (b) made the threshold rust-side-only, c rows being the
   baseline reference (drift informational, missing benches still
   fail; `compare.py` side awareness, self-test 6/6).

## Known reference findings (for the Phase 2 spec, S-013)

- `decompress_nv12` (33.0.1) outputs packed pixels as **[Y, U, V, 0]**
  (byte-verified against the pinned code), while
  `compress_uyvx_to_nv12` reads Y from **byte 1** — the pair is **not an
  inverse** in the pinned tree. The Phase 2 port must mirror the actual
  per-function byte layout (pinned by the ref-bench self-check).
