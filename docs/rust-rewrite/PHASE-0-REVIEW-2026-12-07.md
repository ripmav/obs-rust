# Phase 0 review (P0-21, 2026-12-07)

The Phase 0 review pass (E20S2, WP-52). Reviewed: `main` at `132f671` (all of #110–#119 merged; #120 still open at review time). Follows [`STATUS-REVIEW-2026-11-21.md`](STATUS-REVIEW-2026-11-21.md) (prior review pass) and the re-scope record in [`P0-RESCOPE-PROPOSAL.md`](P0-RESCOPE-PROPOSAL.md); the re-estimate is formalized per [`PLAN-2026-11-21.md`](PLAN-2026-11-21.md).

House rule applied throughout: a tick needs evidence (run, ODD L-number or PR); what is not met is said, with the booking (epic/WP) that owns it.

## 1. Demo (P0-21.1) — live CI links

The four job classes, each with the most recent **green** run as of 2026-12-07:

| Job class | Job / step                                                                                                                      | Latest green run                                                                                                                             |
| --------- | ------------------------------------------------------------------------------------------------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------- |
| golden    | `conformance (C reference)` job, step "reference dump (P0-14.5): regenerate goldens + diff" (plus the committed `test/golden/`) | <https://github.com/ripmav/obs-rust/actions/runs/47695963651> (`main` @ 132f671, ci workflow)                                                |
| ABI       | `conformance (C reference)` job, step "ABI conformance (C vs Rust): build both modes, run, diff traces"                         | same run, <https://github.com/ripmav/obs-rust/actions/runs/47695963651>                                                                      |
| smoke     | `headless-smoke` workflow, job "smoke (rust swap, xvfb, ubuntu-latest)" (E19)                                                   | <https://github.com/ripmav/obs-rust/actions/runs/47734403794> (branch `test/e19-headless-smoke` @ aece1fb) — **on `main` after #120 merges** |
| benchmark | `benchmarks (P0-17 baseline)` job of the `ci` workflow                                                                          | same run, <https://github.com/ripmav/obs-rust/actions/runs/47695963651>                                                                      |

What each proves (from the job/step definitions in `.github/workflows/rust.yml` and `.github/workflows/headless.yml`):

- **golden** — the step builds `obs-ref-dump` against the pinned 33.0.1 C sources, regenerates the math/data/media dumps, and diffs them against the committed goldens in `test/golden/ref-dump/` (red on any drift). The goldens are C-generated (WP-39, ODD L89).
- **ABI** — the step builds the trace plugin + host in both modes (`c` = `OBS_ENABLE_RUST` OFF, `rust` = ON swap with `libobs_ffi.a`), runs both, and diffs both traces against each other and the 162-line `test/abi-host/traces/trace.golden` (WP-40, ODD L90).
- **smoke** — #120 is open at review time, so its first **main** run does not exist yet; the linked run is the latest green PR run of #120 (all four checks: duration 4.5–5.5 s, h264 1280×720 video stream, AAC audio stream, non-black frame). The job lands on `main` when #120 merges.
- **benchmark** — `compare.py` 2% gate against `test/ref-bench/baseline.json` (committed snapshot self-identifies as run 46821009069 — the third re-baseline, 2026-12-02, CI x86_64 EPYC 9V45; the superseded second re-baseline 46813835007 is what the stale ODD L91 / benchmarks.md prose still names) (WP-41, ODD L91).

## 2. Exit criteria (P0-21.2) — item by item against `main` @ 132f671

The exit-criteria line of [`phase-0-foundation.md`](phase-0-foundation.md): *"ADRs 1-6 merged, CI green on 3 OSes with Rust jobs, golden files generated from C, ABI plugin test passing, benchmark baseline stored."*

| Criterion                         | Verdict                        | Evidence                                                                                                                                                                                                                                              |
| --------------------------------- | ------------------------------ | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| ADRs 1–6 merged                   | **4 of 6** — 0003/0004 missing | ADR status lines: 0001 Accepted (owner confirmation 2026-11-06), 0002 Accepted (D-02/D-05/D-06 confirmed 2026-11-05), 0005 Accepted (D-07/D-24; Amendment 1 2026-11-22), 0006 Accepted; `docs/adr/` contains no `0003`/`0004` files                   |
| CI green on 3 OSes with Rust jobs | met                            | run 47695963651 (`gh run list --branch main`): all 10 jobs success — `test (ubuntu-latest)` / `test (macos-latest)` / `test (windows-latest)`, `conformance (C reference)`, `c-swap`, `benchmarks`, `supply chain`, `coverage`, `test-matrix`, `lint` |
| Golden files generated from C     | met                            | the `reference dump` step (green in 47695963651) regenerates every dump from the C build and diffs the committed `test/golden/ref-dump/*.golden`; provenance: WP-39 built them from the pinned 33.0.1 C sources (ODD L89)                             |
| ABI plugin test passing           | met                            | the `ABI conformance (C vs Rust)` step (green in 47695963651): byte-identical C-vs-Rust trace vs the committed golden                                                                                                                                 |
| Benchmark baseline stored         | met                            | `docs/rust-rewrite/benchmarks.md` + machine-readable `test/ref-bench/baseline.json` (WP-41, ODD L91)                                                                                                                                                  |

**Exit criteria: met 4 of 5.** The ADR remainder is booked: **0003 → E15** (WP-47, P0-03 — blocks Phase 3), **0004 → E16** (WP-48, P0-04 — blocks Phase 6).

## 3. Tick-list outcome ([`phase-0-foundation.md`](phase-0-foundation.md))

- **Ticked in this PR:** P0-01, P0-02, P0-05, P0-06 (ADRs accepted per their status lines; the named process tails — P0-01.5, P0-02.1/.4, P0-05.2, P0-06.2 — stay open in the subtask file and are booked to **E20S1**, WP-52 admin items), P0-08 (closed as superseded by D3: PLAN-2026-11-21.md §2 "D3 DECIDED 2026-11-23", PLAN:103, P0-RESCOPE-PROPOSAL.md:36), P0-11 (ODD L23 + `test (windows-latest)` green), P0-14 (WP-39), P0-15 (WP-40), P0-18 (WP-42), P0-20 (E18S1, ODD L21), P0-21 (this pass).
- **Already ticked, re-verified:** P0-07, P0-10, P0-13, P0-17 (WP-41), P0-19 (ODD L11).
- **Left open, with booking:** P0-03 → **E15** (WP-47); P0-04 → **E16** (WP-48); P0-09 → jobs P0-09.1–.4 delivered and green, P0-09.5 (required checks) is an owner-side branch-protection setting (bot gets 403) → **E20S1** (WP-52); P0-12 → docs delivered (ODD L24–L26) but the clean-container / fresh-VM build is outstanding → **E17S2/S3**; P0-16 → **E19** (PR #120 in review; green PR run 47734403794 — on `main` after merge).

## 4. Re-estimate (P0-21.3)

Formalized in the two phase files (one paragraph each, original size letters kept as history): the original S/M/L estimates in [`phase-1-leaf-libraries.md`](phase-1-leaf-libraries.md) and [`phase-2-media-pipeline.md`](phase-2-media-pipeline.md) are marked **superseded by PLAN-2026-11-21** (wave/WP re-baseline) against the M1/M2 measured data the PLAN actually used — the P0-17 C baselines (`test/ref-bench/baseline.json`, `benchmarks.md`), the WP-46 same-machine gate tables, the 26-area conformance check+swap runs, and the fuzz/loom/stress run counts.

## 5. Findings — booked, not fixed in this (docs-only) PR

1. **P0-09.5 required checks** — owner-side (GitHub branch protection; the bot token gets 403). Booked to **E20S1** (WP-52).
1. **P0-12 clean-environment verification** — no docker/VMs on the dev host; the CI conformance/test jobs cover the subset meanwhile. Booked to **E17S2/S3** (already partial in the E17 epic).
1. **P0-16 not on `main`** until #120 merges. Booked to **E19** (WP-51).
1. **ADRs 0003/0004 missing** — Phase 3/6 blockers. Booked to **E15/E16** (WP-47/WP-48).

No code findings: the pass read docs, ADRs, workflow definitions and CI runs; nothing to fix in Rust/C/CI surfaced.
