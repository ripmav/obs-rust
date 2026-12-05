---
type: Architecture Decision
title: "0006 — Concurrency model"
description: Seven dedicated thread kinds (two real-time), a four-level lock hierarchy with downward-only acquisition, and lock-free RT hot paths.
resource: https://github.com/ripmav/obs-rust/blob/HEAD/docs/adr/0006-concurrency.md
tags: [obs-rust, adr, concurrency, real-time]
status: stable
generated: { by: pi-1.8.0/qwen3.8-27b, at: "2026-12-05T18:12:00Z" }
sources:
  - id: adr-0006
    resource: https://github.com/ripmav/obs-rust/blob/HEAD/docs/adr/0006-concurrency.md
    title: docs/adr/0006-concurrency.md
    author: "team:obs-rust"
---

Status: Accepted (target model per plan section 3.1; current-state mutex table
pending reference checkout).

# Decision

- **Thread model:** the same seven thread kinds as today — video (real-time),
  audio-io (real-time, highest priority), video/audio delivery (event-driven,
  never polling), per-encoder threads, output threads (network in `tokio`
  workers fed by an SPSC mailbox), hotkey thread, UI thread.
- **Lock hierarchy L0–L3** (RT hot path → per-object → collection →
  configuration). Downward acquisition only; the real-time threads hold **no
  lock at all** — producers and consumers exchange preallocated buffers through
  lock-free SPSC queues. Enforced by a debug-only lock-order assert.
- **Mutex replacements** are chosen per C construct in the ADR's table
  (channels, lock-free rings; `tokio` only for network outputs and services).

This is [tenet T7](../tenets.md) (and T6 for the hot path) in force.

[^adr-0006]: docs/adr/0006-concurrency.md
