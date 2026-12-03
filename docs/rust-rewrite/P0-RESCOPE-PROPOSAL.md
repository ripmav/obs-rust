# P0 re-scope record

Status: **RECORDED 2026-12-03** (proposal accepted; subtask notes, P0-08 supersession, E58S8 and the PLAN Wave-5 note landed in the same commit).
Supersedes nothing; it formalizes the re-scope that PLAN-2026-11-21.md (Wave 5)
and the PO epics E15–E20 (Milestone M3 — "Phase 0 close-out & future ADRs")
already carry, and it closes the one subtask family the rewrite outgrew
(P0-08, corrosion) against the recorded D3 decision.

## Context

Issue #2 (Phase 0 tracking) cannot be closed on the 2026-11-21 status alone:
`STATUS-REVIEW-2026-11-21.md` records "Exit criteria are not met" with 32 open
P0 subtasks. Since then the project did **not** drop those items — the
continuation plan scheduled them all as Wave 5 / Milestone M3:

| Wave 5 WP                 | Subtasks                                                   | PO epic (M3) |
| ------------------------- | ---------------------------------------------------------- | ------------ |
| WP-47 `docs/adr0003-wgpu` | P0-03.1–.4                                                 | E15          |
| WP-48 `docs/adr0004-gui`  | P0-04.1–.5                                                 | E16          |
| WP-49 `docs/building`     | P0-12.1–.3                                                 | E17          |
| WP-50 `ci/hygiene`        | P0-20.4, P0-11.2 (+ hygiene findings 10/11/13)             | E18          |
| WP-51 `p0/smoke`          | P0-16.1–.5                                                 | E19          |
| WP-52 `docs/phase0-close` | P0-01.5, P0-02.1/.4, P0-05.2, P0-06.2, P0-09.5, P0-21.1–.3 | E20          |

This record (a) makes that re-scope explicit in the subtask file itself, so the
checkboxes and the plan stop disagreeing, (b) closes P0-08 against D3 (the
corrosion approach was replaced before it was ever fetched), and (c) states the
owner-side item (P0-09.5 required checks) that no agent can perform.

## Disposition of the 32 open P0 subtasks

### A. Closed now — superseded by D3 / delivered through the swap architecture (4)

| Subtask                            | Disposition                                                                                                                                                                                                                                     | Evidence                                                                                                             |
| ---------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | -------------------------------------------------------------------------------------------------------------------- |
| P0-08.1 Fetch Corrosion            | **Superseded by D3** (decided 2026-11-23: `OBS_ENABLE_RUST` ships as the in-repo patch `test/conformance/obs-enable-rust.patch`; no corrosion fetch)                                                                                            | D3 in PLAN-2026-11-21.md §Decisions; ODD L89/L94; patch file + `regen-rust-patch.sh` in the repo                     |
| P0-08.2 Option `OBS_ENABLE_RUST`   | **Delivered via the D3 patch** (option lives in the patched pinned-tree CMake, default OFF; this repo never ran its own obs-studio CMake configure)                                                                                             | `test/conformance/obs-enable-rust.patch`; conformance + nightly jobs configure OFF and ON                            |
| P0-08.3 Link staticlib into libobs | **Delivered** (`libobs_ffi.a` replaces the swapped C sources' symbols)                                                                                                                                                                          | c-swap CI job; WP-40 byte-identical ABI trace; 26-area swap conformance green in CI                                  |
| P0-08.4 CI ctest ON + OFF          | **Delivered in the scoped form** (check = OFF, swap = ON over all 26 CI areas in the conformance job; both modes nightly since 2026-11-28; a full OBS `ctest` needs dependencies CI does not install — documented scope of the conformance job) | `.github/workflows/rust.yml` (conformance, c-swap), `.github/workflows/nightly.yml`, `test/conformance/ci-areas.txt` |

Mechanics per the D4 precedent (P0-18.2): original text struck through,
"Superseded by D3 (2026-11-23) / delivered via the swap architecture
(see evidence)" appended, box ticked.

### B. Carried to M3 — already scheduled, subtask notes to be appended (28)

| Subtasks   | Carried to                     | Note to append to each subtask                                                                                                                                                                                                                                                                                                                                                             |
| ---------- | ------------------------------ | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| P0-03.1–.4 | WP-47 / E15                    | "Re-scoped 2026-12-03 to M3 (WP-47, E15): wgpu prototypes + ADR 0003; Phase 3 builds the backend per P3-13 ff with the D-13 legacy fallbacks."                                                                                                                                                                                                                                             |
| P0-04.1–.5 | WP-48 / E16                    | "Re-scoped 2026-12-03 to M3 (WP-48, E16): GUI evaluation + ADR 0004; Phase 6 executes the decision (phase-6-frontend.md already cites ADR 0004 as the governing decision)."                                                                                                                                                                                                                |
| P0-12.1–.3 | WP-49 / E17                    | "Re-scoped 2026-12-03 to M3 (WP-49, E17): BUILDING.md + reproducible shell."                                                                                                                                                                                                                                                                                                               |
| P0-11.2    | WP-50 / E18S2                  | "Re-scoped 2026-12-03 to M3 (WP-50, E18S2): fixture audit; byte-exact fixture coverage meanwhile provided by the conformance vectors + P0-18 corpus."                                                                                                                                                                                                                                      |
| P0-20.4    | WP-50 / E18S1                  | "Re-scoped 2026-12-03 to M3 (WP-50, E18S1): test-matrix CI check (matrices themselves exist since the WP-27/29 era)."                                                                                                                                                                                                                                                                      |
| P0-16.1–.5 | WP-51 / E19                    | "Re-scoped 2026-12-03 to M3 (WP-51, E19): headless smoke + CI job; libobs-level headless verification meanwhile exists via test/abi-host (WP-40) and the swap conformance."                                                                                                                                                                                                                |
| P0-01.5    | WP-52 / E20S1                  | "Re-scoped 2026-12-03 to M3 (WP-52, E20S1): ADR 0001 is Accepted (owner confirmation 2026-11-06); the two-maintainer review process step completes in WP-52."                                                                                                                                                                                                                              |
| P0-02.1    | WP-52 / E20S1                  | "Re-scoped 2026-12-03 to M3 (WP-52, E20S1): the frozen-hard-ABI premise was replaced by D-02 (best-effort, user decision 2026-11-05); the compat-tracked set is the CMake install set enforced by the cbindgen header-diff gate (242/242). WP-52 adds the explicit install-set list."                                                                                                      |
| P0-02.4    | WP-52 / E20S1 (+ E18S3)        | "Re-scoped 2026-12-03 to M3 (WP-52, E20S1; CODEOWNERS handle resolution in E18S3): CONTRIBUTING.md 'Public header changes' + CODEOWNERS exist; placeholder handle `@obs-rust/abi` needs a real handle + the test-PR check."                                                                                                                                                                |
| P0-05.2    | WP-52 / E20S1                  | "Re-scoped 2026-12-03 to M3 (WP-52, E20S1): MSRV policy (ADR 0005 Rule 2, track-latest-stable) + `rust-version` in the workspace manifest exist; the MSRV CI job is the remaining step."                                                                                                                                                                                                   |
| P0-06.2    | WP-52 / E20S1                  | "Re-scoped 2026-12-03 to M3 (WP-52, E20S1): mutex table for the 46 `pthread_mutex_t` fields; ADR 0006 carries the replacement patterns, the per-field table is the remaining step."                                                                                                                                                                                                        |
| P0-09.5    | WP-52 / E20S1 — **owner-side** | "Re-scoped 2026-12-03 to M3 (WP-52, E20S1): branch protection / required checks are a GitHub owner-side setting — the bot token has no access (403 on `branches/main/protection`). Owner action: set the required checks (lint, test ×3 OSes, conformance, c-swap, supply chain, markdown, benchmarks) in the GitHub UI or grant the App `rulesets:write`, then WP-52 records the export." |
| P0-21.1–.3 | WP-52 / E20S2                  | "Re-scoped 2026-12-03 to M3 (WP-52, E20S2): the Phase 0 review pass; P0-21.3's re-estimate was effectively performed by PLAN-2026-11-21.md (wave/WP re-baseline) and the M1/M2 measured data — WP-52 formalizes the tick."                                                                                                                                                                 |

### C. Nothing else

No other P0 subtask is open. 32 = 4 (closed now) + 28 (carried).

## Concrete changes (executed when the proposal is accepted)

1. `docs/rust-rewrite/subtasks/phase-0-subtasks.md`
   - Header note under the STATUS-REVIEW line: re-scope record pointer (this file, applied date).
   - P0-08.1–.4: struck through + supersession note + ticked (section A mechanics).
   - The 28 carried subtasks: the section-B note appended to each.
1. `docs/epics/epic-58-phase-0-foundation.md`
   - E58S8 row → `done` (P0-08 closed against D3 / swap architecture delivered).
1. `docs/rust-rewrite/PLAN-2026-11-21.md`
   - One line under Wave 5: "P0-08 closed as superseded by D3 (record 2026-12-03); remaining Wave-5 WPs carry the 28 re-scoped subtasks."
1. (Done — this file's status flipped to RECORDED with the application date; the
   subtask notes above are the durable record.)
1. Issue #2 (Phase 0 tracking): owner closes it with the summary below —
   "Phase 0 foundation delivered; 4 subtasks closed against D3, the 28 remaining
   re-scoped to Milestone M3 (WP-47–52, epics E15–E20) which is now the tracking
   home; owner-side: P0-09.5 required checks."

## What is deliberately NOT decided here

- ADR 0003 / ADR 0004 stay **planned work** (WP-47/WP-48), not supersessions —
  Phase 3 (P3-13 ff) and Phase 6 (phase-6-frontend.md) still cite them as the
  governing decisions.
- The required-checks list for P0-09.5 is a choice the owner makes in the UI;
  the list above is the suggested default (the current blocking CI jobs).
- Whether M3 runs before, during or after Phase 2 (M4) is a scheduling
  decision for the owner — the plan marks Wave 5 as a "parallel track, no
  Phase 1 code dependency".
