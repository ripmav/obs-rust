---
type: Architecture Decision
title: "0001 — Strangler-fig migration strategy"
description: Rust and C coexist in one build for years; every phase ships a working OBS; the C ABI stays a stable compat layer until Phase 7.
resource: https://github.com/ripmav/obs-rust/blob/HEAD/docs/adr/0001-strangler-migration.md
tags: [obs-rust, adr, migration]
status: stable
generated: { by: pi-1.8.0/qwen3.8-27b, at: "2026-12-05T18:12:00Z" }
sources:
  - id: adr-0001
    resource: https://github.com/ripmav/obs-rust/blob/HEAD/docs/adr/0001-strangler-migration.md
    title: docs/adr/0001-strangler-migration.md
    author: "team:obs-rust"
    last_modified: "2026-11-10"
---

Status: Accepted (strategy confirmed with the project owner 2026-11-06; two-maintainer review pending, P0-01.5).

# Decision

- A Cargo workspace lives at the repo root next to the CMake build; CMake invokes
  Cargo via Corrosion during the transition (`OBS_ENABLE_RUST`, default OFF until
  Phase 4).
- **Every phase ships a working OBS** — no phase may leave the tree unbuildable or
  unshippable; each phase has explicit exit criteria (table in the ADR).
- The C ABI (`obs.h`, `obs-module.h`, `obs-source.h`, …) stays a **stable
  compatibility layer generated from Rust** (`#[no_mangle] extern "C"`, cbindgen)
  until a native Rust plugin API is proven — policy in
  [0002](0002-plugin-abi.md).
- "Everything in Rust" is the end state, reached incrementally: leaf libraries
  first, core second, plugins third, GUI last.

# Consequences

This is [tenet T1](../tenets.md) in force. See the
[overview](../getting-started.md) for how the coexistence works in the build, and
the [conformance harness](../conformance.md) for how "proven" is measured.

[^adr-0001]: docs/adr/0001-strangler-migration.md
