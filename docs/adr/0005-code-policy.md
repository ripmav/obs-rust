# 0005. Code policy: unsafe, MSRV, dependencies

- Status: Accepted (decisions confirmed 2026-11-05/06: D-07, D-24; rules from `docs/rust-rewrite-plan.md` §3.7 and P0-05 subtasks). Rule 1 amended 2026-11-22 (Amendment 1, decision D1); the Amendment-1 tables were rescaned and extended 2026-11-29.
- Date: 2026-11-10
- Supersedes: —
- Superseded by: —

## Context

The rewrite produces a Rust workspace next to a C build that will coexist for
years (ADR 0001). Four things need to be pinned down before any crate lands,
because every later crate inherits them: where `unsafe` may live (memory safety
is the point of the rewrite), how old the toolchain is allowed to get, which
third-party crates are admissible (the project is GPL-2.0-or-later, D-07), and
how native/vendor dependencies are pinned and updated. The lint enforcement for
the first three lands in `[workspace.lints]` with the workspace skeleton (P0-07.1);
the `deny.toml` allow-list lands in P0-10.

## Decision

### Rule 1 — `unsafe` boundaries (P0-05.1, as amended 2026-11-22 — see Amendment 1)

`unsafe` is allowed **only** in:

- `*-sys` crates (FFI bindings to native libraries),
- `obs-ffi` (the C ABI surface),
- platform capture/audio crates (WASAPI, DirectShow, PipeWire, V4L2, CoreAudio, AVFoundation, hardware-encoder SDKs),
- the two named exception sets of [Amendment 1](#amendment-1-2026-11-22-rule-1-c-abi-layout-and-platform-tier-exceptions-d1): the C-ABI layout modules and the platform-tier modules.

Every `unsafe` block requires a `// SAFETY:` comment stating the invariant, enforced by `clippy::undocumented_unsafe_blocks` in `[workspace.lints.clippy]` (warn; the CI lint job runs clippy with `-D warnings`, so it is deny in CI). Crate-level `#![deny(unsafe_op_in_unsafe_fn)]` applies everywhere. Pure crates (`obs-util`, `obs-math`, `obs-data`, `obs-signal`) run under Miri in CI (P0-09.3); a pure crate containing `unsafe` **outside the named exception sets** fails review by definition. Lint config is committed in P0-07.1.

### Amendment 1 (2026-11-22) — Rule 1: C-ABI layout and platform-tier exceptions (D1)

**Trigger:** the 2026-11-21 status review (finding 1, blocker) measured ~737 `unsafe` lines in pure crates against the "any `unsafe` fails review" sentence. A per-module scan shows every one of them falls into a named category. The original scan (2026-11-22) counted 314 lines in 15 files; the 2026-11-29 rescan (after the post-WP-28 WPs WP-30…WP-46 landed) counts 588 `unsafe`-keyword lines in 25 files (577 at the 2026-11-29 rescan; +11 from the WP-30 Windows os_fs half). Reproducible with `grep -rcE '\bunsafe\b' crates/*/src/*.rs` (`obs-ffi` removed; the rescan counts every line mentioning the keyword, comment lines included — the original 314 excluded them):

| Category                                         | Module (pure crate)                                  | `unsafe` lines |
| ------------------------------------------------ | ---------------------------------------------------- | -------------- |
| C-ABI layout / raw buffer state                  | `obs-util::dstr`                                     | 77             |
|                                                  | `obs-signal::signal` (incl. 2 C callback type decls) | 52             |
|                                                  | `obs-util::bmem` (allocator core)                    | 43             |
|                                                  | `obs-util::darray`                                   | 35             |
|                                                  | `obs-util::deque`                                    | 29             |
|                                                  | `obs-signal::calldata`                               | 18             |
|                                                  | `obs-util::bitstream`                                | 13             |
|                                                  | `obs-signal::typed`                                  | 6              |
|                                                  | `obs-signal::decl`                                   | 5              |
|                                                  | `obs-signal::log`                                    | 4              |
|                                                  | `obs-signal::proc`                                   | 4              |
|                                                  | `obs-util-small::source_profiler`                    | 4              |
| Platform tier (platform syscalls and intrinsics) | `obs-util::os_inhibit`                               | 84             |
|                                                  | `obs-util::threading`                                | 53             |
|                                                  | `obs-math::simd`                                     | 40             |
|                                                  | `obs-util::pipe`                                     | 30             |
|                                                  | `obs-util::os_dir`                                   | 18             |
|                                                  | `obs-util::os_fs`                                    | 28             |
|                                                  | `obs-util::os_paths`                                 | 17             |
|                                                  | `obs-util::dl`                                       | 16             |
|                                                  | `obs-util::os_time`                                  | 6              |
|                                                  | `obs-util::os_proc`                                  | 2              |
|                                                  | `obs-util::winapi`                                   | 1              |
| Opaque C handle, never dereferenced              | `obs-properties::model` (`from_ptr`)                 | 1              |
| Test-only `env::set_var`/`remove_var`            | `obs-golden` (test code)                             | 2              |
| **Total**                                        |                                                      | **588**        |

The ADR was also internally inconsistent: the `libc` admission below already concedes that "only these two platform-helper modules in `obs-util` touch libc, each block with a `// SAFETY:` comment" while Rule 1 forbade any `unsafe` in pure crates.

**Decision:** Rule 1 gains two named exception sets, plus two narrow allowances. Adding a module to an exception set requires a one-line note in the PR and a row in the tables below.

1. **C-ABI layout exception.** A `#[repr(C)]` struct whose memory is allocated and/or passed across the FFI boundary by C code (not-yet-ported `libobs` during the strangler migration, ADR 0001, or ecosystem plugins, ADR 0002) must keep the C layout — raw pointer fields are the only representation. `unsafe` in these modules is restricted to accessing that raw state (alloc/free through the S-001 allocator, `from_raw_parts` views, pointer arithmetic within the buffer, the NUL terminator), to the `unsafe extern "C" fn` type declarations mirroring C function pointers (including word-sized copies of C function-pointer values, e.g. stored in a `usize`), and to the `Send`/`Sync` assertions over that raw state (the state is mutex-guarded or holds only pointer values):

   | Module                               | C struct                                                                                                                                                                                                                                                                                                                                       | Added      |
   | ------------------------------------ | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ---------- |
   | `obs-util::bmem`                     | S-001 allocator core: `bmalloc_raw`/`brealloc_raw`/`bfree_raw` are the source of every raw buffer above; raw `std::alloc` calls                                                                                                                                                                                                                | 2026-11-22 |
   | `obs-util::dstr`                     | `struct dstr { char *array; size_t len, capacity; }` — plugins read the fields directly                                                                                                                                                                                                                                                        | 2026-11-22 |
   | `obs-util::darray`                   | `DARRAY(T).da { T *array; size_t num, capacity; }`                                                                                                                                                                                                                                                                                             | 2026-11-22 |
   | `obs-util::deque`                    | `struct deque { void *data; size_t start_pos, size, capacity; }`                                                                                                                                                                                                                                                                               | 2026-11-22 |
   | `obs-signal::signal`                 | `struct signal { … callback array … }` + `signal_callback_t`                                                                                                                                                                                                                                                                                   | 2026-11-22 |
   | `obs-signal::calldata`               | `calldata_t { uint8_t *stack; size_t size, capacity; }`                                                                                                                                                                                                                                                                                        | 2026-11-22 |
   | `obs-signal::decl`                   | `decl_param_t.name` / `decl_t.name` (bmem-allocated C strings)                                                                                                                                                                                                                                                                                 | 2026-11-22 |
   | `obs-util::bitstream`                | C-owned `struct bitstream_reader` byte buffer (S-010 §3.3); pointer reads over C bytes                                                                                                                                                                                                                                                         | 2026-11-29 |
   | `obs-signal::typed`                  | the S-004 handler + S-002 `calldata_t` stack view; the closure `Box` raw ownership (`Box::from_raw` on drop)                                                                                                                                                                                                                                   | 2026-11-29 |
   | `obs-signal::log`                    | the C `blog` sink: the `CLogFn` decl + the C function pointer stored word-sized in an `AtomicUsize`                                                                                                                                                                                                                                            | 2026-11-29 |
   | `obs-util-small::source_profiler`    | S-055 U3 profiler: opaque `obs_source_t*` keys, the `profiler_result_t` mirror, the C task fn-pointer mirror (`task_delete`)                                                                                                                                                                                                                   | 2026-11-29 |
   | `obs-media-io::scaler_ffmpeg`        | P2-03.2 swscale wrapper (feature `swscale`): the opaque `struct SwsContext` handle + the `av_image_alloc` plane buffer (C-allocated; the handle is never dereferenced as Rust state), the `sws_*`/`av_*` `extern "C"` declarations, the `AVPixFmtDescriptor` repr(C) mirror, the `Send` assertion over the mutex-guarded raw state             | 2026-12-25 |
   | `obs-media-io::resampler_swresample` | P2-06.2 swresample wrapper (feature `swresample`): the opaque `SwrContext` handle + the `av_samples_alloc` plane buffer (C-allocated; the handle is never dereferenced as Rust state), the `swr_*`/`av_*` `extern "C"` declarations, the `AVChannelLayout` repr(C) mirror, the `from_raw_parts` output-plane views over the C-allocated buffer | 2026-12-25 |

   The fallback remains available: if a layout module grows beyond raw-state access, its raw layer moves to `obs-ffi` and the safe API stays in the pure crate (rejected now: it would change every caller and still leave the `extern "C"` boundary unsafe).

1. **Platform-tier exception.** Modules whose sole purpose is platform syscalls and platform intrinsics may use `unsafe` exclusively for those platform calls (`libc::`, Win32 `extern "system"`, `std::arch` SIMD intrinsics) and the `MaybeUninit` storage they require, each block with a `// SAFETY:` comment:

   | Module                 | Syscalls                                                                                                                                                                                                                                | Added      |
   | ---------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ---------- |
   | `obs-util::threading`  | sem\_*, pthread\_*, (S-023 R095–R106)                                                                                                                                                                                                   | 2026-11-22 |
   | `obs-util::pipe`       | pipe/fork/exec/waitpid/fcntl/close/access (S-055 U2)                                                                                                                                                                                    | 2026-11-22 |
   | `obs-util::dl`         | dlopen/dlsym/dlclose/dlerror (S-023 R107)                                                                                                                                                                                               | 2026-11-22 |
   | `obs-util::os_time`    | clock_gettime/nanosleep/usleep (S-023 R100–R102)                                                                                                                                                                                        | 2026-11-22 |
   | `obs-util::os_proc`    | (reserved for S-024 M3 process args)                                                                                                                                                                                                    | 2026-11-22 |
   | `obs-util::os_fs`      | fopen/fclose/fread/fwrite/feof/mkdir/rename/unlink (P1-07.1, S-023 §5.6)                                                                                                                                                                | 2026-11-29 |
   | `obs-util::os_dir`     | opendir/readdir/closedir/stat/glob/globfree (P1-07.2, S-023 §5.6)                                                                                                                                                                       | 2026-11-29 |
   | `obs-util::os_paths`   | realpath/statvfs (P1-07.3, S-023 §5.6)                                                                                                                                                                                                  | 2026-11-29 |
   | `obs-util::os_inhibit` | dlopen/dlsym of libgio-2.0 (GLib/D-Bus + xdg-desktop-portal sleep inhibition, S-055 U4/U5) + `GError.message` read                                                                                                                      | 2026-11-29 |
   | `obs-util::winapi`     | the kernel32/kernelbase/ucrtbase `extern "system"` surface (the Windows side of threading/pipe/dl/os_proc, WP-38; the os_fs fs calls — `_wfopen`/`CreateDirectoryW`/`DeleteFileW`/`MoveFileExW`/`CopyFileW` — WP-30 completion round 2) | 2026-11-29 |
   | `obs-math::simd`       | `std::arch` SSE2/AVX2 (x86_64) + NEON (aarch64) intrinsics — the `sse-intrin.h` port (P1-19)                                                                                                                                            | 2026-11-29 |
   | `obs-math::matrix4`    | `std::arch` SSE2 intrinsics — the x86_64 `matrix4_mul` row-combination path only (P1-16.4 option B; the scalar form stays on every other architecture)                                                                                  | 2026-12-11 |

1. **Narrow allowances (no module list):** opaque C handle wrappers that never dereference their pointer (e.g. `obs-properties::model::from_ptr`); test-only `std::env` mutation (`obs-golden`).

**transmute/asm (2026-11-29 rescan):** the original scan reported zero `transmute`/`asm`; that no longer holds. `transmute` is restricted to the named sites below — every one a same-size bitcast or a word-sized function-pointer copy, each behind a `// SAFETY:` comment: `obs-math::simd` (4: `M128F` ↔ `__m128`/`float32x4_t`, mirroring the C `m`-union member casts), `obs-signal::log` (1: the C log fn pointer, `usize` ↔ `CLogFn`), `obs-util::os_inhibit` (1: the `dlsym` pointer copy, `transmute_copy`), `obs-util::threading` (1: the Windows `GetProcAddress` → `SetThreadDescription` fn-pointer cast) — plus the `obs-ffi` C-ABI surface (`abi_source_profiler`, 2: the C fn-pointer and `profiler_result` pointer casts; `obs-ffi` is permitted wholesale by Rule 1). There is still no `asm!`/`global_asm!` anywhere in the workspace.

**Consequence added:** the two exception tables are standing maintenance, like the dependency exceptions table — a new module needs the PR note and a row.

### Rule 2 — MSRV (P0-05.2, D-24)

**Track latest stable.** MSRV = the current stable toolchain at release time;
bump within one release cycle. Enforced by `rust-toolchain.toml` +
`rust-version` in the workspace manifest (P0-07.2) and an MSRV CI job (lands in
P0-09; no `.github/` in this checkout yet). Rationale: a 3–4 year project (ADR

1. should not pin a 2026 toolchain; "latest stable" keeps `cargo deny`/audit
   and stdlib fixes flowing, at the cost of periodic CI churn.

### Rule 3 — License allow-list (D-07)

The project is **GPL-2.0-or-later**. Dependency allow-list:
**MIT, Apache-2.0, BSD (all variants), ISC, Zlib, MPL-2.0**. Anything else is
rejected by `cargo deny` (P0-10.1) unless it passes the exception process below.
GPL-2.0-or-later code is admissible (same license family) but is listed in the
`deny.toml` exceptions section so it is visible.

### Rule 4 — stdlib first (plan §3)

Before admitting any dependency: the standard-library / platform alternative is
considered and the rejection recorded in the PR description. The dependency
admission checklist below is the gate (P0-05.3, `CONTRIBUTING.md`).

### Rule 5 — `-sys` and vendored code (P0-05.4)

- All native/vendor dependencies (FFmpeg, x264, CEF, srt/rist, libvlc, RNNoise,
  vendor SDKs per D-04/D-09/D-10/D-11) are consumed through `-sys` crates or
  hand-written FFI inside platform crates — never re-implemented.
- **Media-pipeline reading (reconciled 2026-12-25, P2-03.2 / P2-06.2):** the media
  pipeline consumes FFmpeg through hand-written FFI inside `obs-media-io` (the
  media-pipeline crate) against the system FFmpeg packages resolved by `pkg-config`
  — not `-sys` crates; `obs-media-io` is the media pipeline's FFI host, and its
  FFI/`unsafe` modules are rowed in the Amendment-1 C-ABI layout exception table
  (this PR adds `obs-media-io::resampler_swresample`; P2-03.2 / #177 adds the
  sibling `obs-media-io::scaler_ffmpeg` — the two rows land together). This is the
  governing reading of the bullet above for the media pipeline.
- **Pins:** native dependency versions are pinned in the CMake dependency
  presets (`cmake/`) and in `deps/` for vendored sources; `-sys` crate versions
  are pinned exactly in `[workspace.dependencies]`; `Cargo.lock` is committed
  (binary project — `guides/phase-0-guide.md`).
- **No network in `build.rs`:** builds never download anything; artifacts come
  from the CMake presets / system packages / pinned vendored trees.
- **Pin owners:** FFmpeg — P2/P5-15 media-pipeline and `obs-ffmpeg-mux` owners;
  x264 — P5-07 (`obs-x264`) owner; CEF — P5-45 (`obs-browser`) owner. A pin bump
  is a `build:` PR with a one-line note added to this section.

### Dependency admission checklist (P0-05.3 — mirrored in `CONTRIBUTING.md`)

A dependency may be added only when all five hold:

1. stdlib alternative considered (Rule 4),
1. licence GPLv2+-compatible (Rule 3),
1. maintained (release < 12 months),
1. `cargo audit` clean,
1. one-line justification in the PR.

### Exceptions process (P0-10.3)

A dependency outside the allow-list requires, in one PR: (1) an entry in the
table below with crate, licence, justification, owner, and review-by date;
(2) a matching `[exceptions]` entry in `deny.toml`; (3) reviewer approval.
Exceptions expire at the review-by date and must be renewed or the dependency
removed.

| Crate                                                           | Licence | Justification | Owner | Review by |
| --------------------------------------------------------------- | ------- | ------------- | ----- | --------- |
| _(none yet — illustrative row removed on first real exception)_ |         |               |       |           |

Example of a correctly recorded exception (illustrative format):
`libfoo` — AGPL-3.0 — "no GPL-compatible implementation of X exists; network
surface isolated behind trait Y" — owner P5-20 — review 2027-11-01.

## Alternatives

1. **Freeze MSRV at 2026 stable** (e.g. one-year-old toolchain).
   Rejected: (a) a 3–4 year project on a frozen toolchain accumulates
   `cargo audit` debt and stdlib fixes that must be backported forever;
   (b) CI matrix cost (testing two toolchains) for a benefit — old-cargo
   compatibility — that no downstream user of a *release* binary needs.
1. **Permissive (MIT/Apache) project licence.**
   Rejected: (a) OBS is GPLv2+ and linking its code/headers would force the
   constraint anyway (D-07 confirmed 2026-11-05); (b) the ecosystem plugins
   and the C tree are already GPL.
1. **Ban all `unsafe` (safe Rust only, no FFI crates).**
   Rejected: (a) the entire point is to wrap FFmpeg/CEF/platform APIs that are
   C — an `unsafe`-free rewrite is impossible by construction; (b) banning it
   wholesale would push FFI into macro-generated code that hides the same
   unsafety with worse tooling. The boundary policy above is the standard
   mitigation (SAFETY comments, Miri on pure crates, `-sys` crate isolation).

### Admitted dependencies (log)

| Dependency                          | Licence                   | Admitted                                  | Reason (Rule 4 checklist)                                                                                                                                                                                                                                                                                                                                                       |
| ----------------------------------- | ------------------------- | ----------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `crc32fast` 1.5.x                   | MIT                       | 2026-11-11 (P1-10, S-055 U1)              | `calc_crc32` is the whole of `libobs/util/crc32.c`; the stdlib has no CRC-32; the crate is the table-driven reference implementation with the running-state API the C signature needs (S-055-R01/R02)                                                                                                                                                                           |
| `blake2` 0.11.x (feature `blake2b`) | MIT                       | 2026-11-11 (P1-10)                        | Rust side of the vendored `deps/blake2` (blake2b-512); the frontend keeps the C copy until Phase 6 (P6-32/P6-23); no reimplementation of a published hash standard                                                                                                                                                                                                              |
| `parking_lot` 0.13.x                | MIT OR Apache-2.0         | 2026-11-11 (P1-22, S-004)                 | `ReentrantMutex` is a direct requirement of S-004 (per-signal and global-callback recursive locks; procs R60); std has no reentrant mutex; both licences on the D-07 allow-list                                                                                                                                                                                                 |
| `libc` 0.2.x                        | MIT OR Apache-2.0         | 2026-11-12 (P1-11, S-023 R107 + S-055 U2) | `dlopen/dlsym/dlclose` and `pipe/fork/exec/waitpid` are the platform FFI of S-023/S-055; the stdlib has no dlopen or low-level child-pipe API; the `extern "C"` surface stays in `obs-ffi` (Rule 1) — only these two platform-helper modules in `obs-util` touch libc, each block with a `// SAFETY:` comment                                                                   |
| `loom` 0.7.x                        | MIT                       | 2026-11-26 (WP-36, P1-22.3)               | model-checking the S-004 lock structure (P1-22.3 Done-when: no deadlock for connect-from-other-thread-during-emit); dev-dependency of `obs-signal` only (test-only, never a production dep); the production `parking_lot::ReentrantMutex` is invisible to loom → a lock-order test double in the `obs-signal` tests (documented deviation, ODD L86)                             |
| `log` 0.4.x                         | MIT OR Apache-2.0         | 2026-11-26 (WP-37, P1-13.3)               | the `log` facade (P1-13.3): Rust `log` records forwarded to `blog` through `obs_ffi_log` (S-001 §4.2); the stdlib has no logging facility and the C `blog` is the process-wide sink; `obs-ffi` only (the FFI boundary crate that owns the `base-logging.c` shim); already a transitive dep (pinned in Cargo.lock) — no new supply-chain surface                                 |
| `wide` 1.8.x                        | Zlib OR Apache-2.0 OR MIT | 2026-12-19 (P2-04.3, D-40)                | portable 128-bit SIMD for the format-converter 4-pixel-group loops (UYVX demux + 2x2 chroma averaging are byte shuffles): `u8x16`/`u16x8` lanes, operators, `shuffle_zeroing` (pshufb on SSSE3+, `vqtbl1q` on NEON, exact scalar fallback elsewhere); one dep (`bytemuck`, re-exported); release 2026-12-13 < 12 months; `std::simd` rejected first — see below (D-40 option b) |

P2-04.3 **std::simd: rejected (unstable) — `wide` admitted** — the P2-04.3 subtask
prescribes "4-pixel-group `std::simd` loops", but `std::simd` (`portable_simd`) is
**unstable** on the repo's stable-pinned toolchain (rustc 1.99.1; Rule 2: MSRV =
latest stable) — `error[E0658]: use of unstable library feature 'portable_simd'`.
D-40 answered it with option (b): a portable SIMD crate, the new runtime dep
accepted. Rule 4 record: the stdlib alternative (`std::simd`) was considered and
rejected as unstable; `wide` 1.8.x is admitted for `obs-media-io`'s converters
(the six format-conversion ports). `pulp` 0.22.3 was the runner-up and rejected:
no portable byte-shuffle primitive (the UYVX demux would degrade to lane-wise
scalar) and eight transitive deps vs one. All three licences are on the D-07
allow-list, so no `deny.toml` exception is needed; `cargo deny`/`cargo audit`
run in the CI supply-chain job.

P1-10.1 **base64: skip** — there is no base64 in `libobs/`; the only in-tree
copy is the librtmp vendored `cencode.c` (a Phase 5 concern, P5-17.4). No Rust
base64 dependency is admitted for Phase 1; the absence re-verification by grep
is the C-checkout substep.

P1-14.4 **curl: stays FFI until Phase 6** — `libobs/util/curl/curl-helper.h`
(the Windows-only `curl_obs_set_revoke_setting` wrapper) is not ported:
its users are the Phase 5 network plugins (obs-webrtc `whip-output`,
rtmp-services), and the curl integration is Phase 6 network-stack work. No
curl Rust dependency is admitted for Phase 1.

## Consequences

- Easier: reviewers have a mechanical checklist for deps and unsafe; Miri gives
  pure crates a real safety net; pin owners make vendor updates a named
  responsibility.
- Harder: "latest stable" MSRV means periodic churn when the toolchain bumps;
  the exceptions table is permanent maintenance.
- Revisit: if two or more exceptions are live simultaneously, reopen Rule 3
  (the allow-list is too tight for the dependency set); if Miri finds a
  systemic class of bugs in a "pure" crate, add that crate to the `-sys`
  boundary rules instead of exempting it.

## Links

- D-07, D-24 (`docs/rust-rewrite/DECISIONS-NEEDED.md`); plan §3 item 7
  (`docs/rust-rewrite-plan.md`); P0-05.1–P0-05.4, P0-10.1/.3
  (`docs/rust-rewrite/subtasks/phase-0-subtasks.md`); `CONTRIBUTING.md`
  (checklist); P0-07.1 (lint config), P0-09.3 (Miri/audit jobs).
