---
type: Reference
title: obs-rust — overview
description: What the obs-rust repository is, how C and Rust coexist in one build, and where everything lives.
resource: https://github.com/ripmav/obs-rust
tags: [obs-rust, overview, rewrite]
status: stable
generated: { by: pi-1.8.0/qwen3.8-27b, at: "2026-12-05T18:12:00Z" }
sources:
  - id: obs-rust-arch
    resource: https://github.com/ripmav/obs-rust/blob/HEAD/docs/architecture.md
    title: docs/architecture.md
    author: "team:obs-rust"
  - id: obs-rust-plan
    resource: https://github.com/ripmav/obs-rust/blob/HEAD/docs/rust-rewrite-plan.md
    title: docs/rust-rewrite-plan.md
    author: "team:obs-rust"
---

# What this repo is

A **strangler-fig rewrite of OBS Studio in Rust**, replacing the C/C++ codebase
(reference pin **obs-studio 33.0.1**) in place: a Rust Cargo workspace lives at
the repo root next to the CMake build, and CMake invokes Cargo via Corrosion
behind the `OBS_ENABLE_RUST` option.[^obs-rust-arch] Every phase must ship a
working OBS; the C plugin ABI is the stable compatibility layer throughout
until Phase 7 retires the C sources.[^obs-rust-plan]

The C reference tree (cmake/, deps/, frontend/, libobs/, plugins/, shared/,
libobs-*) is **not in this repo** — it is a read-only sibling checkout of
obs-studio 33.0.1 wired in via symlinks, and the `OBS_ENABLE_RUST` hook is an
in-repo patch applied by CI/nightly.

# Layout

| Path | What it is |
|------|------------|
| `crates/` | the 17 workspace crates — see [crates/](crates/) |
| `test/conformance/` | the conformance harness — see [conformance](conformance.md) |
| `docs/` | architecture, tenets, epics, ADRs, specs (`rust-rewrite/`), test matrices |
| `docs/adr/` | the accepted ADRs — see [decisions/](decisions/) |
| `odd/tasks/` | the ODD log: what shipped, what was skipped |
| `.github/workflows/rust.yml` | the CI gate every code PR must pass |

# Planes

- **Leaf crates** (`crates/`): ports of `libobs/util` and friends (Phase 1), byte-compatible
  where C callers touch the layout.
- **C ABI surface** (`crates/obs-ffi`): `#[no_mangle] extern "C"` shims + cbindgen-generated
  headers; the `c-swap` feature lets CMake link Rust statics into `libobs`.
- **Conformance harness** (`test/conformance/`): C reference + golden dumps — the definition
  of done.
- **Future planes** (phases 2–7): media pipeline, wgpu graphics, core object model,
  41 plugins, cxx-qt frontend.

# How a C module becomes Rust (the recipe)

1. The clean-room spec (S-xxx) is the source of truth — see [tenet T3](tenets.md).
2. The port lands in its crate with conformance vectors from the 33.0.1 reference.
3. `obs-ffi` shims expose the C entry points; the CMake swap set gains the file.
4. One work package = one branch + one PR, with the subtask tick and ODD entry in the same PR.

# CI gate (code PRs)

`cargo fmt --check` → `cargo clippy --workspace --all-targets -- -D warnings` →
`cargo nextest run --workspace` → `cargo deny check` + `cargo audit` → Miri on the
pure crates → conformance `check` against the 33.0.1 reference + `c-swap` lint.
Docs-only changes run only the markdown format check.[^obs-rust-arch]

[^obs-rust-arch]: docs/architecture.md
[^obs-rust-plan]: docs/rust-rewrite-plan.md
