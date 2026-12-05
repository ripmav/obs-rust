---
type: Architecture Decision
title: "0005 — Code policy: unsafe, MSRV, dependencies"
description: unsafe is confined to named exception sets with mandatory SAFETY comments; MSRV is the latest stable; licensing is GPL-2.0-or-later plus an allow-list.
resource: https://github.com/ripmav/obs-rust/blob/HEAD/docs/adr/0005-code-policy.md
tags: [obs-rust, adr, code-policy, unsafe]
status: stable
generated: { by: pi-1.8.0/qwen3.8-27b, at: "2026-12-05T18:12:00Z" }
sources:
  - id: adr-0005
    resource: https://github.com/ripmav/obs-rust/blob/HEAD/docs/adr/0005-code-policy.md
    title: docs/adr/0005-code-policy.md
    author: "team:obs-rust"
---

Status: Accepted (D-07, D-24 confirmed 2026-11-05/06). Rule 1 amended
2026-11-22 (Amendment 1, D1); the Amendment-1 tables were rescanned and extended
2026-11-29.

# Decision

- **Rule 1 — `unsafe` boundaries.** `unsafe` is allowed only in `*-sys` crates,
  `obs-ffi`, the platform capture/audio crates, and the two named Amendment-1
  exception sets (C-ABI layout modules, platform-tier modules — both are
  per-module tables with line counts, rescannable via the grep in the ADR).
  Every `unsafe` block requires a `// SAFETY:` comment, enforced by
  `clippy::undocumented_unsafe_blocks` (warn locally, deny in CI);
  `unsafe_op_in_unsafe_fn` is denied workspace-wide. Pure crates run under Miri
  in CI; a pure crate with `unsafe` outside the named sets fails review.
- **Rule 2 (D-24) — MSRV.** The latest stable Rust; bumped within one release
  cycle (currently 1.99 in the workspace).
- **Rule 3 (D-07) — Licensing.** The project is GPL-2.0-or-later; dependencies
  follow that plus an allow-list (tenet T10, `cargo-deny` in CI).

This is [tenet T5](../tenets.md) in force.

[^adr-0005]: docs/adr/0005-code-policy.md
