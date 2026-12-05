---
type: Architecture Decision
title: "0002 — C plugin ABI policy"
description: The C plugin ABI is actively maintained through obs-ffi; breakage only via a recorded deprecation path; the contract is proven mechanically in CI.
resource: https://github.com/ripmav/obs-rust/blob/HEAD/docs/adr/0002-plugin-abi.md
tags: [obs-rust, adr, abi]
status: stable
generated: { by: pi-1.8.0/qwen3.8-27b, at: "2026-12-05T18:12:00Z" }
sources:
  - id: adr-0002
    resource: https://github.com/ripmav/obs-rust/blob/HEAD/docs/adr/0002-plugin-abi.md
    title: docs/adr/0002-plugin-abi.md
    author: "team:obs-rust"
---

Status: Accepted (D-02, D-05, D-06 confirmed 2026-11-05; policy text per P0-02).
Typed Rust signal API per Amendment 1 (2026-11-25, P1-23).

# Decision

1. `obs-ffi` ([crates/obs-ffi](../crates/obs-ffi.md)) serves the C ABI from Phase 1
   onward; compatibility is **actively maintained**, not fossilised.
2. **Breakage is allowed only with a deprecation path**: announcement + migration
   docs at the time of the breaking change, removal governed by D-05 ("announce
   with SDK 1.0, remove after 3 Rust releases").
3. Every change to a compat-tracked header requires an ADR; `CODEOWNERS` routes
   such PRs.
4. The compatibility contract is proven mechanically: the ABI conformance plugin
   (P0-15) + golden traces in CI from Phase 0; symbol/layout tests from Phase 4.

The compat-tracked ABI is the install set of `libobs/CMakeLists.txt` at the
33.0.1 snapshot; the ADR carries the full header list (public vs internal).

This is [tenet T2](../tenets.md) in force.

[^adr-0002]: docs/adr/0002-plugin-abi.md
