---
type: Crate
title: obs-util
description: "bmem/dstr/darray/circlebuf/threading/platform helpers (Phase 1)."
resource: https://github.com/ripmav/obs-rust/tree/HEAD/crates/obs-util
tags: [obs-rust, crate]
status: stable
generated: { by: pi-1.8.0/qwen3.8-27b, at: "2026-12-05T18:12:00Z" }
sources:
  - id: obs-util-toml
    resource: https://github.com/ripmav/obs-rust/blob/HEAD/crates/obs-util/Cargo.toml
    title: crates/obs-util/Cargo.toml
    author: "team:obs-rust"
---

crates/obs-util — Port of the C libobs/util helpers: allocator core, string and array builders, config, platform and threading. Phase 1.

# Modules

`bitstream, bmem, cf_lexer, cf_parser, cf_preprocessor, config, darray, deque, dl, dstr, hash, lexer, lib, os_dir, os_fs, os_inhibit, os_paths, os_proc, os_str, os_time, pipe, process_args, serializer, text_lookup, threading, utf8, winapi` (crates/obs-util/src/).

Conformance areas: `bmem`, `dstr`, `darray`, `deque`, `config`, `lexer`, `threading`, `utilrest` — see [conformance](../conformance.md).
