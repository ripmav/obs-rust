# Decisions

Summaries of the accepted ADRs in [docs/adr/](https://github.com/ripmav/obs-rust/tree/HEAD/docs/adr).
The ADR files remain the source of truth; these concepts summarize.

* [0001 — Strangler-fig migration strategy](0001-strangler-migration.md) - Rust and C coexist in one build; every phase ships a working OBS.
* [0002 — C plugin ABI policy](0002-plugin-abi.md) - The C ABI is actively maintained; breakage only via a deprecation path.
* [0005 — Code policy: unsafe, MSRV, dependencies](0005-code-policy.md) - unsafe confined to named sets; MSRV is latest stable; GPL-2.0-or-later plus allow-list.
* [0006 — Concurrency model](0006-concurrency.md) - Seven thread kinds, L0–L3 lock hierarchy, lock-free RT hot paths.
