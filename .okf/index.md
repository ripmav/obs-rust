---
okf_version: '0.3'
title: obs-rust
description: Crates, design tenets, ADR summaries and the conformance harness of the OBS Studio Rust rewrite. Use it when working in crates/, docs/adr, docs/tenets.md or test/conformance.
license: GPL-2.0-or-later
x-okf-skills-upkeep: enforced
---

# Overview

* [obs-rust — overview](getting-started.md) - what the repo is, how C and Rust coexist, and where everything lives.
* [Tenets](tenets.md) - the design principles that override convenience (T1–T11).
* [Conformance harness](conformance.md) - the executable definition of "done": vectors, goldens, the c-swap build.

# Crates

* [crates/](crates/) - one concept per workspace crate (17 crates).

# Decisions

* [decisions/](decisions/) - summaries of the accepted ADRs (0001, 0002, 0005, 0006).
