---
type: Crate
title: obs-ffi
description: "C ABI surface: generated obs.h, vtable adapters for C plugins (Phase 4)."
resource: https://github.com/ripmav/obs-rust/tree/HEAD/crates/obs-ffi
tags: [obs-rust, crate]
status: stable
generated: { by: pi-1.8.0/qwen3.8-27b, at: "2026-12-05T18:12:00Z" }
sources:
  - id: obs-ffi-toml
    resource: https://github.com/ripmav/obs-rust/blob/HEAD/crates/obs-ffi/Cargo.toml
    title: crates/obs-ffi/Cargo.toml
    author: "team:obs-rust"
---

crates/obs-ffi — C ABI surface: #[no_mangle] extern "C" shims plus cbindgen-generated headers, and vtable adapters for C plugins. The c-swap feature lets CMake link the Rust statics into libobs.

# Modules

`abi_bitstream, abi_bmem, abi_bpm, abi_calldata, abi_cf_lexer, abi_cf_parser, abi_common, abi_crc32, abi_darray, abi_decl, abi_deque, abi_dstr, abi_file_updater, abi_happy_eyeballs, abi_hotkey_name_map, abi_lexer, abi_math, abi_opts, abi_pipe, abi_platform, abi_proc, abi_serializer, abi_signal, abi_source_profiler, abi_task, abi_text_lookup, abi_threading, lib, log_facade` (crates/obs-ffi/src/).
