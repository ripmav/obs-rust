# Open decisions — obs-rust (Rust rewrite)

Decisions still open or answered but not yet recorded. Each row names what it blocks and what is
assumed until then. `Status` is `open` until the user answers; as soon as an answer arrives the row
becomes `answered — in progress` with the answer quoted, before any other work. Once the answer is
recorded (ADR, story, tenet or `AGENTS.md`), the row is deleted in that change.

| ID | Status | Decision | Options | Assumed until decided | Blocks |
|---|---|---|---|---|---|
| D-40 | open | **P2-04.3 SIMD approach** — the subtask prescribes "4-pixel-group `std::simd` loops", but `std::simd` (portable_simd) is **unstable** on the repo's stable-pinned toolchain (rustc 1.99.1; `rust-toolchain.toml` channel = stable; ADR 0005 rule 2: MSRV = latest stable) → `error[E0658]: use of unstable library feature 'portable_simd'`. How should the converter SIMD loops be implemented? | (a) **nightly override** for the media crate (`#![feature(portable_simd)]`) — contradicts ADR 0005 rule 2 + the stable pin (the fuzz crate runs nightly but is a separate workspace); (b) **portable SIMD crate** (`wide` / `pulp`) — stable + portable, but a new runtime dep → needs an ADR 0005 admission (record the std::simd rejection as "unstable", then admit the crate); (c) **manual `core::arch`** (x86_64 SSE/AVX + aarch64 NEON, cfg-gated) — stable + dependency-free (policy-clean) but platform-split + verbose; the C reference is SSE/x86-only and the P2-04.4 perf gate is x86_64; (d) **defer** P2-04.3/.4 until std::simd stabilizes | P2-04.3/.4 stay **deferred**: the scalar port (P2-04.1/.2) is complete + conformant and SIMD is a speed optimization only — no P2-04.3 work until this is answered | P2-04.3 (SIMD port), P2-04.4 (benchmark — done-when ≥ C speed on x86_64) |
