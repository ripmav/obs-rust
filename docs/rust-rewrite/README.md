# Rust rewrite: task breakdown

Detailed, single-task breakdown for the strategy in [`../rust-rewrite-plan.md`](../rust-rewrite-plan.md).

| Phase | File                                                         | Theme                                            |
| ----- | ------------------------------------------------------------ | ------------------------------------------------ |
| 0     | [phase-0-foundation.md](phase-0-foundation.md)               | ADRs, workspace, CI, golden and ABI test harness |
| 1     | [phase-1-leaf-libraries.md](phase-1-leaf-libraries.md)       | util, math, signal/proc/calldata, obs-data       |
| 2     | [phase-2-media-pipeline.md](phase-2-media-pipeline.md)       | video/audio IO, conversion, mixer, NAL parsers   |
| 3     | [phase-3-graphics.md](phase-3-graphics.md)                   | effect language, `gs_*` trait, wgpu backend      |
| 4     | [phase-4-core-object-model.md](phase-4-core-object-model.md) | sources, scenes, outputs, encoders, C ABI        |
| 5     | [phase-5-plugins.md](phase-5-plugins.md)                     | every plugin, one task each                      |
| 6     | [phase-6-frontend.md](phase-6-frontend.md)                   | GUI, scripting, packaging                        |
| 7     | [phase-7-retire-c.md](phase-7-retire-c.md)                   | remove C/C++ and CMake, SDK 1.0                  |

## Task format

Every task is a checkbox with a stable ID (`P<phase>-<nn>`) and a size — S (\<=2 days), M (\<=1 week), L (\<=3 weeks), XL (split further before starting) — naming the C files it replaces and a verifiable acceptance criterion:

```
- [ ] **P<N>-<nn> Name** (M): <files and work>. Done when: <verifiable result>.
```

Dependencies are stated inline where non-obvious (and in the per-phase "Dependency note"/guide); the day-sized subtasks below carry the precise **Files**, **Steps** and **Done when**.

## Rules that apply to every task

1. One task is one PR (or one PR stack if it is L/XL). Branch: `<prefix>/<issue>-<short-description>`.
1. Work starts with the test: add or extend a golden/unit test that fails against the Rust code, then implement.
1. Keep the C ABI compatible (best-effort, D-02). A task that changes a public header needs an ADR; breaking changes additionally need a deprecation path (D-05).
1. Tick the checkbox in this file in the same PR that finishes the task.
1. Every test file gets a test matrix in `docs/tests/`; every issue gets `docs/tests/I-<n>-<name>.md`.
1. Update README/rustdoc/comments with each change.
1. Gate before commit: `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo deny check`, `cargo audit`, `cargo test --workspace`, plus the C build (`cmake --build`) and `ctest` while C code remains.
1. Commit footer: `Assisted-by: [Model] ([Effort]) via [Tool]` (omit the effort brackets when the model has no effort setting).

## Subtasks

Every task is broken into day-sized subtasks (`P<phase>-<nn>.<m>`) in [`subtasks/`](subtasks/): `phase-0-subtasks.md` … `phase-7-subtasks.md`. Each subtask lists **Files**, **Steps** and **Done when**; file and API names were checked against this checkout, including the initialized submodules (`obs-websocket` 5.7.6, `obs-browser` 2.23.4, `libdshowcapture` no-atl — 141 of the 1,929 tracked source files). Tick a subtask in its file; tick the parent task in the phase file once all of its subtasks are done.

## Developer guides

Start with [`guides/00-developer-primer.md`](guides/00-developer-primer.md) (build the C OBS, vocabulary, threads, FFI rules, test strategy), then the guide for your phase: [`guides/phase-0-guide.md`](guides/phase-0-guide.md) … [`guides/phase-7-guide.md`](guides/phase-7-guide.md). Each guide explains how the existing C code works (with file and line references), the Rust design, ordering, pitfalls and a verification checklist. Where a guide corrects a task or subtask (for example the Phase 2/3 dependency notes), the correction is also written into the phase and subtask files.

## Clean-room specifications and conformance suite

For work that must be done **without reading the C implementation** (by any engineer or AI agent):

- Process, roles, forbidden paths, provenance: [`clean-room/PROCESS.md`](clean-room/PROCESS.md); AI-agent prompt block: [`clean-room/AGENT-BRIEF.md`](clean-room/AGENT-BRIEF.md).
- Specifications (S-001 … S-087; S-064…S-067 written in the E21 batch 2026-11-28): [`specs/README.md`](specs/README.md).
- Executable conformance suite (1,561 scripts / 1,554 vectors, 59 areas): `test/conformance/README.md`; verify with `test/conformance/run.sh check`.
- Coverage: every file of the C reference mapped to a task in [`coverage/coverage-matrix.md`](coverage/coverage-matrix.md) (regenerate with `python3 tools/task-coverage.py --write`); line-level spec/test coverage with `python3 tools/coverage.py`.
- Decisions that need user/maintainer input, each with a default so work is never blocked: [`DECISIONS-NEEDED.md`](DECISIONS-NEEDED.md).

Task files reference the spec that applies (for Phase 1: P1-01 → S-001, P1-03/P1-04 → S-005, P1-20 → S-002, P1-21 → S-003, P1-22/P1-23 → S-004).
