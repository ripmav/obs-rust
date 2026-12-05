---
type: Design Tenets
title: Tenets (T1–T11)
description: The design principles that override convenience in the obs-rust rewrite; when a change contradicts one, stop and ask.
resource: https://github.com/ripmav/obs-rust/blob/HEAD/docs/tenets.md
tags: [obs-rust, tenets, design]
status: stable
generated: { by: pi-1.8.0/qwen3.8-27b, at: "2026-12-05T18:12:00Z" }
sources:
  - id: obs-rust-tenets
    resource: https://github.com/ripmav/obs-rust/blob/HEAD/docs/tenets.md
    title: docs/tenets.md
    author: "team:obs-rust"
---

When a change seems to contradict a tenet, stop and ask.[^obs-rust-tenets]

| # | Tenet | One line |
|---|-------|----------|
| T1 | C and Rust coexist; every phase ships a working OBS. | Strangler-fig, not big-bang; a change that breaks the all-C build breaks T1. See [ADR 0001](decisions/0001-strangler-migration.md). |
| T2 | The C plugin ABI is a hard contract until Phase 7. | 41 in-tree plugins + third-party ones must load unchanged; ABI changes need the recorded deprecation path. See [ADR 0002](decisions/0002-plugin-abi.md). |
| T3 | Specs are the source of truth, C is the reference. | Ports implement the clean-room spec (S-xxx); the C code supplies conformance vectors, not requirements. |
| T4 | Parity is proven, not asserted. | "Done" means covered by a vector, golden, swap run or ABI test — see [conformance](conformance.md). |
| T5 | `unsafe` lives in named places and every block says why. | Confined to the ADR 0005 exception sets; every block carries a `// SAFETY:` comment (lint-enforced). See [ADR 0005](decisions/0005-code-policy.md). |
| T6 | The real-time hot path stays allocation- and lock-free. | No allocation, blocking lock or syscall on the audio/video hot path. |
| T7 | Concurrency follows the dedicated-RT-thread model. | crossbeam/lock-free on the hot path; tokio only for network. See [ADR 0006](decisions/0006-concurrency.md). |
| T8 | wgpu is the single graphics backend. | OpenGL stays C as fallback; D3D11/Metal are ported and retired, not kept in parallel. |
| T9 | Vendor SDKs are permanent FFI inputs. | FFmpeg, CEF, NVENC and friends are never "rewritten" and never count as rewrite progress. |
| T10 | Licence policy is GPL-2.0-or-later plus an allow-list. | Enforced by `cargo-deny` in CI. |
| T11 | Parity evidence is pinned to obs-studio 33.0.1. | Regenerating vectors against another tree requires an ODD entry. |

[^obs-rust-tenets]: docs/tenets.md
