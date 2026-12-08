# Phase 0: Foundation

Goal: decisions recorded, tooling in place, and a safety net (golden and ABI tests) that proves later phases did not change behaviour. No product code is replaced in this phase.

Start the PR stack with the `docs:` tasks (P0-01 to P0-06).

**Status 2026-12-07 (E20S2 phase-0 review, verified against `main` at `132f671`, see [`PHASE-0-REVIEW-2026-12-07.md`](PHASE-0-REVIEW-2026-12-07.md)):** done = P0-01, P0-02, P0-05, P0-06 (ADRs accepted), P0-07, P0-08 (superseded by D3), P0-10, P0-11, P0-13, P0-14, P0-15, P0-17, P0-18, P0-19, P0-20, P0-21. Partly done = P0-09 (P0-09.5 required checks, owner-side), P0-12 (clean-environment verification). Not done = P0-03, P0-04 (E15/E16), P0-16 (E19, PR #120 in review). Exit criteria: met 4 of 5 — the ADR remainder is booked to E15/E16.

## A. Decisions (ADRs, `docs/adr/`)

- [x] **P0-01 ADR: migration strategy** (S)
  - Do: record the strangler-fig decision, the "every phase ships" rule, and the exit criteria per phase.
  - Deliverables: `docs/adr/0001-strangler-migration.md`.
  - Done when: reviewed by two maintainers; alternatives (big-bang, new-repo) are listed with reasons for rejection.
  - 2026-12-07 review: ADR 0001 exists, lists the alternatives, and its status line is Accepted (owner confirmation 2026-11-06); the two-maintainer-review process tail (P0-01.5) stays open, booked to E20S1 (WP-52).
- [x] **P0-02 ADR: plugin ABI policy** (S)
  - Source: `libobs/obs-module.h`, `obs-source.h`, `obs-output.h`, `obs-encoder.h`, `obs-service.h`.
  - Do: define the C ABI compatibility policy — **best-effort** per D-02 (not a frozen hard requirement: compatibility is actively maintained, breakage allowed only with a deprecation path per D-05), how versions are bumped (`LIBOBS_API_VER`), and how a native Rust plugin API coexists.
  - Deliverables: `docs/adr/0002-plugin-abi.md`.
  - Done when: lists every header in the compat-tracked ABI and the ADR/deprecation rules for changes.
  - 2026-12-07 review: ADR 0002 status line is Accepted (D-02/D-05/D-06 confirmed 2026-11-05); the explicit install-set header list (P0-02.1) and contributor rule (P0-02.4) stay open, booked to E20S1 (WP-52).
- [ ] **P0-03 ADR: graphics backend** (M)
  - Do: prototype a textured quad plus a custom effect in `wgpu` on Linux, Windows and macOS; measure frame time; test DMA-BUF, DXGI shared handle and IOSurface import.
  - Deliverables: `docs/adr/0003-graphics.md` with measurements and a go/no-go.
  - Done when: decision covers fallback (keep GL/D3D11/Metal) if import is not possible.
  - 2026-12-07 review: NOT done — no `0003` file, no prototypes. Booked to E15 (WP-47); blocks Phase 3.
- [ ] **P0-04 ADR: GUI toolkit** (M)
  - Do: build a throwaway dock with a scene list in `cxx-qt`, Slint and egui; compare effort, accessibility, theme support (`frontend/data/themes`), HiDPI, and Flatpak packaging.
  - Deliverables: `docs/adr/0004-gui-toolkit.md`.
  - Done when: one toolkit is chosen with a migration path for `.ui` forms.
  - 2026-12-07 review: NOT done — no `0004` file, no prototypes. Booked to E16 (WP-48); blocks Phase 6.
- [x] **P0-05 ADR: unsafe, MSRV, dependency policy** (S)
  - Do: define `unsafe` rules (FFI and platform boundaries only, `// SAFETY:` required), MSRV (latest stable), licence allow-list (GPLv2+ compatible), and "stdlib first" for deps.
  - Deliverables: `docs/adr/0005-code-policy.md`.
  - Done when: ADR 0005 merged with all five rules and the dependency checklist (P0-05.3).
  - 2026-12-07 review: ADR 0005 status line is Accepted (D-07/D-24 confirmed 2026-11-05/06; Rule 1 Amendment 1 2026-11-22, enforced by `clippy::undocumented_unsafe_blocks`); the MSRV CI-job tail (P0-05.2) stays open, booked to E20S1 (WP-52).
- [x] **P0-06 ADR: concurrency model** (S)
  - Source: `libobs/obs-video.c`, `obs-audio.c`, `media-io/video-io.c`, `audio-io.c`.
  - Do: document the current thread layout (graphics thread, audio thread, encoder threads, output threads) and the target one (real-time threads, lock-free queues, tokio only for network).
  - Done when: lists every lock in `obs-internal.h` and its replacement.
  - 2026-12-07 review: ADR 0006 status line is Accepted (target model per plan §3.1); the per-field mutex table (P0-06.2) stays open, booked to E20S1 (WP-52).

## B. Workspace and CI

- [x] **P0-07 Cargo workspace skeleton** (S) (ODD L10/L13; three-OS build gate green in CI run 47695963651)
  - Do: root `Cargo.toml` with `[workspace]`, `rust-toolchain.toml`, `rustfmt.toml`, `clippy.toml`, empty crates `obs-util`, `obs-math`, `obs-data`, `obs-signal`, `obs-media-io`, `obs-graphics`, `obs-core`, `obs-ffi`, `obs-cli`.
  - Done when: `cargo build --workspace` passes on all three OSes.
- [x] **P0-08 Corrosion integration in CMake** (M)
  - Source: `CMakeLists.txt`, `cmake/`, `libobs/CMakeLists.txt`.
  - Do: add Corrosion, expose a CMake option `OBS_ENABLE_RUST` (default OFF) that links the Rust static libs into `libobs`.
  - Done when: both `ON` and `OFF` build and pass `ctest` on CI.
  - 2026-12-07 review: closed as superseded by D3 — PLAN-2026-11-21.md §2 ("D3 DECIDED 2026-11-23": the option ships as the in-repo patch `test/conformance/obs-enable-rust.patch`; no Corrosion fetch), PLAN:103 ("P0-08 closed as superseded by D3"), P0-RESCOPE-PROPOSAL.md:36.
- [ ] **P0-09 CI pipeline for Rust** (M)
  - Source: `.github/workflows/`, `CMakePresets.json`.
  - Do: jobs for fmt, clippy `-D warnings`, `cargo deny`, `cargo audit`, `cargo test`, Miri on pure crates, coverage; matrix Linux, macOS, Windows.
  - Done when: required checks block merging.
  - 2026-12-07 review: jobs P0-09.1–.4 delivered and green on `main` (run 47695963651; WP-27 era, ODD L77; E18S1 test-matrix job, ODD L21); P0-09.5 (required checks) is an owner-side branch-protection setting (bot gets 403) — stays open, booked to E20S1 (WP-52).
- [x] **P0-10 `cargo-deny` and licence policy** (S) (ODD L12/L13; `cargo deny check` green in the supply-chain job, run 47695963651)
  - Deliverables: `deny.toml` with licence allow-list and banned crates.
  - Done when: `cargo deny check` passes on the workspace and is wired into CI (P0-09.3).
- [x] **P0-11 `.gitattributes`** (S)
  - Do: add `*.text -text` and `*.golden -text` so Windows tests do not break on line endings; review other text fixtures.
  - Done when: Windows CI passes golden tests unchanged.
  - 2026-12-07 review: file (P0-11.1), fixture audit 1618/1618 (P0-11.2, E18S2, ODD L23) and Windows CI green without `autocrlf` tricks (P0-11.3, `test (windows-latest)` in run 47695963651) — all three met.
- [ ] **P0-12 Dev container / build docs** (S)
  - Do: document `cargo`, `cmake`, FFmpeg and Qt prerequisites in `INSTALL` and `docs/rust-rewrite/BUILDING.md`.
  - Done when: a clean environment builds the repo following only the doc.
  - 2026-12-07 review: docs delivered (BUILDING.md all three OSes + `.devcontainer/` + `INSTALL`, ODD L24–L26), but the clean-container / fresh-VM build — the Done-when — is outstanding (no docker/VMs on the dev host); stays open, booked to E17S2/S3 (CI conformance/test jobs cover the subset meanwhile).

## C. Safety net

- [x] **P0-13 Golden-test framework** (M) (ODD L12/L13; `UPDATE_GOLDEN` refusal enforced in CI)
  - Do: a `obs-golden` crate: reads/writes `*.golden`, `UPDATE_GOLDEN=1` regenerates, shows readable diffs.
  - Done when: used by one demo test.
- [x] **P0-14 C reference dumper** (L)
  - Source: `libobs/graphics/{vec3,vec4,matrix3,matrix4,quat,axisang,plane,bounds,math-extra}.c` (1,448) + their headers, `libobs/obs-data.c` (2,181), `libobs/callback/{calldata,decl,proc,signal}.c` (988), `libobs/media-io/format-conversion.c` (288), `libobs/obs-audio.c` (721, `mix_audio`).
  - Do: a C test executable `obs-ref-dump` that runs fixed inputs through the C implementation and prints canonical output (math, `obs_data` JSON round trips, calldata, audio mixing, pixel conversion).
  - Deliverables: `test/golden/*.golden` produced from the C code.
  - Done when: re-running produces byte-identical files (deterministic).
  - 2026-12-07 review: WP-39 (ODD L89) — `obs-ref-dump` over the pinned 33.0.1 C sources; goldens committed under `test/golden/ref-dump/`; the CI `reference dump` step regenerates and diffs them (green, run 47695963651) — met.
- [x] **P0-15 ABI conformance test plugin** (M)
  - Source: `test/test-input/` (11 files, 1013 lines: `test-input.c`, `test-filter.c`, `test-random.c`, `test-sinewave.c`, `sync-*.c`, 2 `.effect`), `libobs/obs-module.h` (201).
  - Do: a small C plugin registering a source, filter, encoder, output and service; loaded by a test host, checks lifecycle callbacks (create, update, video_tick, video_render, destroy).
  - Done when: passes against the current `libobs` and is wired into CI.
  - 2026-12-07 review: WP-40 (ODD L90) — `test/abi-host/` trace plugin + host; CI step "ABI conformance (C vs Rust)" builds both modes and diffs the traces against the 162-line golden byte-for-byte (green, run 47695963651) — met.
- [ ] **P0-16 Headless smoke test** (M)
  - Do: script that starts OBS with `--headless`-equivalent (via test host), builds a scene with a colour source and a text source, records 5 s with `obs-ffmpeg-mux`, and checks the output with `ffprobe`.
  - Done when: runs in CI without a display (Xvfb or no-GUI host).
  - 2026-12-07 review: NOT on `main` yet — E19 (WP-51, PR #120) is in review; host + `headless-smoke` CI job delivered on the branch with a green PR run (47734403794, latest of the #120 branch). Ticks land on `main` after #120 merges.
- [x] **P0-17 Benchmark harness** (M) (WP-41, 2026-11-28: `test/ref-bench` C runner + `obs-math/benches/p017.rs` criterion benches + `compare.py` 2% gate in report mode + `docs/rust-rewrite/benchmarks.md` baseline; deviations: no C scene-render bench — graphics runtime wall, Rust stand-in over ported math; `obs-media-io/benches/` + Rust pixel/audio benches land with the Phase 2 ports; ODD L91)
  - Do: `criterion` benches plus a C baseline for: matrix multiply, pixel format conversion, audio mix of 8 tracks, scene render of 20 items.
  - Deliverables: baseline numbers stored in `docs/rust-rewrite/benchmarks.md`.
  - Done when: CI fails a PR on >2% regression of a tracked bench.
- [x] **P0-18 Real-world scene-collection corpus** (M)
  - Do: collect (anonymised, with consent) 20+ scene-collection and profile JSON files that cover many source types.
  - Done when: stored under `test/fixtures/` and loadable by the current frontend.
  - 2026-12-07 review: WP-42 (ODD L92) — 24 files in `test/fixtures/scenes/` (6 public per D4 + 18 synthetic), anonymised, load check 24/24 (`corpus_load_check.rs` in CI, `LOAD-CHECK.md`) — met.

## D. Tracking

- [x] **P0-19 Issue templates and labels** (S): `rust-rewrite`, `phase-N`, `abi`, `perf`. Done when: labels exist and the template creates a valid issue. (ODD L11: 12 labels, template, 8 phase tracking issues #2–#9.)
- [x] **P0-20 Test matrices** (S): create `docs/tests/` and the first matrix files for the golden framework and the ABI test. Done when: both matrix files exist and the CI check (P0-20.4) passes.
  - 2026-12-07 review: matrices exist since the WP-27/29 era; P0-20.4 CI check delivered by E18S1 (ODD L21) and the `test-matrix` job is green (run 47695963651) — met.
- [x] **P0-21 Phase 0 review** (S): demo the safety net, confirm exit criteria, tick this file. Done when: exit-criteria checklist ticked and the review PR merged.
  - 2026-12-07 review (E20S2, this PR): demo with live CI links, exit criteria verified item by item, re-estimate formalized — record: [`PHASE-0-REVIEW-2026-12-07.md`](PHASE-0-REVIEW-2026-12-07.md).

Exit criteria: ADRs 1-6 merged, CI green on 3 OSes with Rust jobs, golden files generated from C, ABI plugin test passing, benchmark baseline stored.
