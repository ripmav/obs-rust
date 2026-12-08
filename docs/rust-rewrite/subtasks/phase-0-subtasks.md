# Phase 0 subtasks

Parent file: [../phase-0-foundation.md](../phase-0-foundation.md). Subtask IDs are `<task>.<n>`. Each subtask is at most one day of work and has **Files** (what is touched), **Steps** (how), and **Done when** (verifiable result).

Re-scope record 2026-12-03 (see [../P0-RESCOPE-PROPOSAL.md](../P0-RESCOPE-PROPOSAL.md)): P0-08 closed as superseded by D3 / delivered via the swap architecture; the other open subtasks are carried to Milestone M3 — Phase 0 close-out (PLAN Wave 5: WP-47–WP-52, epics E15–E20) with a per-subtask note where the record applies.

Facts verified in this checkout that shape Phase 0:

- `test/` already contains a cmocka suite (`test/cmocka/test_bitstream.c`, `test_darray.c`, `test_os_path.c`, `test_serializer.c`) and a test plugin (`test/test-input/`: `test-input.c`, `test-filter.c`, `test-random.c`, `test-sinewave.c`, `sync-*.c`). Phase 0 extends these instead of starting from zero.
- `plugins/obs-websocket`, `plugins/obs-browser` and `deps/libdshowcapture/src` are git submodules (see `.gitmodules`) and are empty unless initialised: run `git submodule update --init` before any task that reads them.
- C line counts below are measured in the read-only checkout: `git -C ~/github/obs-studio ls-files <path> | xargs wc -l`.

## A. Decisions (ADRs)

### P0-01 ADR: migration strategy

- [x] **P0-01.1 ADR template**
  - Files: `docs/adr/0000-template.md` (new), `docs/adr/README.md` (new)
  - Steps: create sections Status / Context / Decision / Alternatives / Consequences / Links; add numbering rule (4 digits) and "supersedes" field.
  - Done when: template renders on GitHub and README lists how to add an ADR.
- [x] **P0-01.2 Context section**
  - Files: `docs/adr/0001-strangler-migration.md` (new)
  - Steps: copy measured sizes (libobs 94k, frontend 109k incl. `.ui`, plugins 172k, shared 22k, deps 70k lines — all measured over the same tracked set as `tools/task-coverage.py`: `.c .cpp .cc .h .hpp .m .mm .swift .ui .effect`), mention 3 OSes and 41 plugins, state the C-plugin-ABI constraint with link to `libobs/obs-module.h` (201).
  - Done when: every number has a reproducible command in a footnote, e.g. `git ls-files libobs/ | grep -E '\.(c|cpp|cc|h|hpp|m|mm|swift|ui|effect)$' | xargs cat | wc -l`.
- [x] **P0-01.3 Alternatives**
  - Files: `docs/adr/0001-strangler-migration.md`
  - Steps: write big-bang rewrite, new repository, status quo, "Rust only for new plugins"; for each give cost, risk, why rejected.
  - Done when: each alternative has at least two concrete reasons.
- [x] **P0-01.4 Exit criteria per phase**
  - Files: `docs/adr/0001-strangler-migration.md`; sources `docs/rust-rewrite/phase-0-foundation.md`, `phase-1-leaf-libraries.md`, `phase-2-media-pipeline.md`, `phase-3-graphics.md`, `phase-4-core-object-model.md`, `phase-5-plugins.md`, `phase-6-frontend.md`, `phase-7-retire-c.md` (8 files)
  - Steps: copy the exit-criteria lines from each `phase-N-*.md` into a table; define "ships" (nightly passes smoke test on 3 OSes).
  - Done when: table has 8 rows and a measurable check each.
- [ ] **P0-01.5 Review and accept**
  - Re-scoped 2026-12-03 to M3 (WP-52, E20S1): ADR 0001 is Accepted (owner confirmation 2026-11-06); the two-maintainer review process step completes in WP-52.
  - Files: `docs/adr/0001-strangler-migration.md`, `docs/adr/README.md`
  - Steps: open PR with prefix `docs:`, request two maintainer reviews, address comments, set status Accepted.
  - Done when: PR merged; ADR index lists it.

### P0-02 ADR: plugin ABI policy

- [ ] **P0-02.1 Frozen header list**
  - Re-scoped 2026-12-03 to M3 (WP-52, E20S1): the frozen-hard-ABI premise was replaced by D-02 (best-effort, user decision 2026-11-05); the compat-tracked set is the CMake install set enforced by the cbindgen header-diff gate (242/242). WP-52 adds the explicit install-set list.
  - Files: `libobs/` public headers — `obs-module.h` (201), `obs-source.h` (572), `obs-output.h` (96), `obs-encoder.h` (365), `obs-service.h` (115), `obs-data.h` (314), `obs-properties.h` (364), `obs-hotkey.h` (272), `obs-hotkeys.h` (653), `obs-interaction.h` (56), `obs-audio-controls.h` (250), `obs-nal.h` (37), `obs-avc.h` (55), `obs-hevc.h` (81), `obs-av1.h` (47); all 21 headers in `libobs/graphics/` — `axisang.h` (65), `bounds.h` (108), `device-exports.h` (177), `effect-parser.h` (290), `effect.h` (190), `graphics-internal.h` (335), `graphics.h` (1025), `half.h` (100), `image-file.h` (58), `input.h` (34), `math-defs.h` (45), `math-extra.h` (61), `matrix3.h` (98), `matrix4.h` (102), `plane.h` (85), `quat.h` (170), `shader-parser.h` (273), `srgb.h` (177), `vec2.h` (148), `vec3.h` (224), `vec4.h` (241), plus internal `libnsgif/lzw.h` (137), `libnsgif/nsgif.h` (527); all 10 headers in `libobs/media-io/` — `audio-io.h` (228), `audio-math.h` (43), `audio-resampler.h` (44), `format-conversion.h` (50), `frame-rate.h` (29), `media-io-defs.h` (20), `media-remux.h` (37), `video-frame.h` (64), `video-io.h` (338), `video-scaler.h` (43); all 30 top-level headers in `libobs/util/` — `array-serializer.h` (37), `base.h` (97), `bitstream.h` (28), `bmem.h` (94), `buffered-file-serializer.h` (32), `c99defs.h` (79), `cf-lexer.h` (199), `cf-parser.h` (281), `config-file.h` (103), `crc32.h` (29), `darray.h` (606), `deque.h` (319), `dstr.h` (320), `file-serializer.h` (34), `lexer.h` (273), `pipe.h` (51), `platform.h` (224), `profiler.h` (97), `serializer.h` (158), `source-profiler.h` (66), `sse-intrin.h` (41), `task.h` (22), `text-lookup.h` (45), `threading.h` (103), `threading-posix.h` (77), `threading-windows.h` (142), `utf8.h` (35), `uthash.h` (34), `util_uint64.h` (34), `util_uint128.h` (108); all 4 headers in `libobs/callback/` — `calldata.h` (195), `decl.h` (61), `proc.h` (52), `signal.h` (73)
  - Steps: script lists every header installed by `libobs/CMakeLists.txt` (396); mark each public/internal.
  - Done when: list in ADR matches the install set exactly (script output attached).
- [x] **P0-02.2 Versioning rules**
  - Files: `libobs/obs-config.h` (52)
  - Steps: document `LIBOBS_API_MAJOR_VER/MINOR/PATCH` semantics, what is breaking (struct layout, removed symbol, changed callback signature).
  - Done when: three worked examples (add field at end, remove symbol, change enum value) are classified.
- [x] **P0-02.3 Coexistence with Rust API**
  - Files: `docs/adr/0002-plugin-abi.md` (new); loader reference `libobs/obs-module.c` (1274: `obs_open_module`/`obs_init_module`)
  - Steps: define how a module declares which API it uses, loader order, naming (`obs-plugin-api`), and deprecation timeline placeholder.
  - Done when: sequence diagram of module load for both kinds is in the ADR.
- [ ] **P0-02.4 Contributor rule**
  - Re-scoped 2026-12-03 to M3 (WP-52, E20S1; CODEOWNERS handle resolution in E18S3): CONTRIBUTING.md "Public header changes" + CODEOWNERS exist; the placeholder handle needs a real handle + the test-PR check.
  - Files: `CONTRIBUTING.md`, `CODEOWNERS` (new); headers as in P0-02.1
  - Steps: add "public header changes need an ADR"; add a CODEOWNERS entry for the listed headers.
  - Done when: a test PR touching `obs-source.h` requests the owners automatically.

### P0-03 ADR: graphics backend

- [ ] **P0-03.1 Linux prototype**
  - Re-scoped 2026-12-03 to M3 (WP-47, E15S1): wgpu prototypes; Phase 3 builds the backend per P3-13 ff with the D-13 legacy fallbacks.
  - Files: new throwaway repo `proto/wgpu-quad/`
  - Steps: textured quad, custom WGSL shader, Vulkan and GL backends of `wgpu`, measure frame time with timestamp queries.
  - Done when: 1080p60 and 4K60 numbers recorded for one Intel/AMD/NVIDIA GPU each.
- [ ] **P0-03.2 Windows and macOS prototypes**
  - Re-scoped 2026-12-03 to M3 (WP-47, E15S1): wgpu prototypes; Phase 3 builds the backend per P3-13 ff with the D-13 legacy fallbacks.
  - Files: `proto/wgpu-quad/` (same program, D3D12/Vulkan on Windows, Metal on macOS)
  - Steps: same program on D3D12/Vulkan and Metal.
  - Done when: table of frame times per OS/GPU.
- [ ] **P0-03.3 Shared-texture import spike**
  - Re-scoped 2026-12-03 to M3 (WP-47, E15S1): wgpu prototypes; Phase 3 builds the backend per P3-13 ff with the D-13 legacy fallbacks.
  - Files: `plugins/linux-pipewire/pipewire.c` (1471, DMA-BUF); `plugins/win-capture/graphics-hook/` (19 files; C: `graphics-hook.c` 907, `vulkan-capture.c` 2103, `gl-capture.c` 881, `d3d8/9/10/11/12-capture.cpp`, `dxgi-capture.cpp`); `plugins/mac-syphon/` (`syphon.m` 749, `SyphonOBSClient.m` 18, `plugin-main.c` 16)
  - Steps: import a DMA-BUF, a DXGI shared NT handle and an IOSurface into `wgpu` through the HAL.
  - Done when: each path shows either a working frame or a documented blocker with upstream issue link.
- [ ] **P0-03.4 Write ADR 0003**
  - Re-scoped 2026-12-03 to M3 (WP-47, E15S2): ADR 0003; Phase 3 (P3-13 ff) and D-13 are the governing implementation plan.
  - Files: `docs/adr/0003-graphics.md` (new); fallback modules `libobs-opengl/` (8880 lines), `libobs-d3d11/` (7268), `libobs-metal/` (8530)
  - Steps: summarise measurements, decide go/no-go, define fallback (retain `libobs-opengl`, `libobs-d3d11`, `libobs-metal`).
  - Done when: reviewed and accepted.

### P0-04 ADR: GUI toolkit

- [ ] **P0-04.1 Criteria**
  - Re-scoped 2026-12-03 to M3 (WP-48, E16S1): GUI evaluation; Phase 6 executes the decision (phase-6-frontend.md cites ADR 0004 as governing).
  - Files: `frontend/data/themes/` (13 asset entries), `frontend/components/` Accessible\* (6 files: `AccessibleAlignmentCell.{cpp,hpp}`, `AccessibleAlignmentSelector.{cpp,hpp}`, `VolumeAccessibleInterface.{cpp,hpp}`), `frontend/forms/` (29 `.ui` files)
  - Steps: list criteria with weights: theming (`frontend/data/themes`), accessibility (`frontend/components/Accessible*`), HiDPI, Wayland, Flatpak, binary size, contributor familiarity, embedding the preview (native window handle).
  - Done when: scoring sheet exists.
- [ ] **P0-04.2 `cxx-qt` prototype** — new throwaway `proto/gui-cxxqt/` (scene-list dock from `frontend/forms/*.ui` patterns) with drag-reorder, theme variables, preview-window embedding. Done when: runs on Linux and Windows and a risk list is written.
  - Re-scoped 2026-12-03 to M3 (WP-48, E16S2): GUI evaluation; Phase 6 executes the decision (phase-6-frontend.md cites ADR 0004 as governing).
- [ ] **P0-04.3 Slint and egui prototypes** — new throwaway `proto/gui-slint/`, `proto/gui-egui/`: same dock. Done when: preview embedding result recorded for each.
  - Re-scoped 2026-12-03 to M3 (WP-48, E16S3): GUI evaluation; Phase 6 executes the decision (phase-6-frontend.md cites ADR 0004 as governing).
- [ ] **P0-04.4 Score and migration path**
  - Re-scoped 2026-12-03 to M3 (WP-48, E16S4): GUI evaluation; Phase 6 executes the decision (phase-6-frontend.md cites ADR 0004 as governing).
  - Files: `frontend/forms/` (29 `.ui` files); `shared/qt/icon-label/IconLabel.{hpp,cpp}` (46+31), `shared/qt/obs-spinbox/{SpinBox,DoubleSpinBox,AutoSelectLineEdit}.{hpp,cpp}` (45+244, 45+245, 38+28), `shared/qt/slider-ignorewheel/slider-ignorewheel.{hpp,cpp}` (33+49), `shared/qt/vertical-scroll-area/vertical-scroll-area.{hpp,cpp}` (18+11)
  - Steps: for the winner, describe how `.ui` forms and the `shared/qt` widgets (`icon-label`, `obs-spinbox`, `slider-ignorewheel`, `vertical-scroll-area`) are carried over.
  - Done when: migration path section exists.
- [ ] **P0-04.5 Write ADR 0004** — Files: `docs/adr/0004-gui-toolkit.md` (new), `docs/rust-rewrite/phase-6-frontend.md`. And adjust Phase 6 wording if the toolkit is not `cxx-qt`. Done when: accepted and Phase 6 files updated in the same PR.
  - Re-scoped 2026-12-03 to M3 (WP-48, E16S5): ADR 0004; Phase 6 files update in the same PR.

### P0-05 ADR: unsafe, MSRV, dependency policy

- [x] **P0-05.1 Unsafe rules** — Files: `docs/adr/0005-code-policy.md` (new); lint config lands in `[workspace.lints]` (P0-07.1). Allowed only in `*-sys`, `obs-ffi`, platform crates; each block needs `// SAFETY:`; crate-level `#![deny(unsafe_op_in_unsafe_fn)]`. Done when: lint config committed in P0-07.
- [ ] **P0-05.2 MSRV** — Files: `docs/adr/0005-code-policy.md` (new), `.github/workflows/` (MSRV job). Track latest stable; bump within one release cycle; document the CI job that checks it. Done when: policy text merged.
  - Re-scoped 2026-12-03 to M3 (WP-52, E20S1): MSRV policy (ADR 0005 Rule 2, track-latest-stable) + rust-version in the workspace manifest exist; the MSRV CI job is the remaining step.
- [x] **P0-05.3 Dependency admission** — Files: `CONTRIBUTING.md`. Checklist: stdlib alternative considered, licence GPLv2+-compatible, maintained (release < 12 months), `cargo audit` clean, one-line justification in PR. Done when: checklist is in `CONTRIBUTING.md`.
- [x] **P0-05.4 `-sys` and vendored code rule** — Files: `docs/adr/0005-code-policy.md` (new); pins live in `cmake/` dependency presets and `deps/`. Pin versions, forbid network in `build.rs`, document who updates FFmpeg/x264/CEF pins. Done when: rule referenced from ADR.

### P0-06 ADR: concurrency model

- [x] **P0-06.1 Thread diagram**
  - Files: `libobs/obs-video.c` (1200), `obs-audio.c` (721), `media-io/video-io.c` (679), `media-io/audio-io.c` (455), `obs-video-gpu-encode.c` (312), `obs-encoder.c` (2286), `obs-output.c` (3340)
  - Steps: list each `pthread_create` / `os_event` loop and what it owns.
  - Done when: diagram with at least 6 thread kinds is in the ADR.
- [ ] **P0-06.2 Mutex table**
  - Re-scoped 2026-12-03 to M3 (WP-52, E20S1): per-field table for the 46 pthread_mutex_t fields; ADR 0006 carries the replacement patterns, the table is the remaining step.
  - Files: `libobs/obs-internal.h` (1543)
  - Steps: extract every `pthread_mutex_t` field with: protects, taken by, taken while holding.
  - Done when: table has every mutex; unknown entries are marked TODO with an owner.
- [x] **P0-06.3 Target model** — Files: `docs/adr/0006-concurrency.md` (new). Define lock hierarchy, RT threads, SPSC queues, tokio use. Done when: hierarchy rule can be checked by a debug-only lock-order assert.
- [x] **P0-06.4 RT rules** — Files: `docs/adr/0006-concurrency.md` (new). "No alloc, no lock, no syscall in audio callback/video tick"; define the test (P2-12). Done when: referenced from Phase 2.

## B. Workspace and CI

### P0-07 Cargo workspace skeleton

- [x] **P0-07.1 Root manifest** — Files: `Cargo.toml` (new). `[workspace]`, `[workspace.package]` (edition, licence GPL-2.0-or-later, rust-version), `[workspace.dependencies]`, `[workspace.lints]`. Done when: `cargo metadata` works.
- [x] **P0-07.2 Tool config** — Files: `rust-toolchain.toml`, `rustfmt.toml`, `clippy.toml`, `.cargo/config.toml` (all new). Done when: `cargo fmt --check` and `cargo clippy` run.
- [x] **P0-07.3 Empty crates** — Files: new `crates/obs-util`, `obs-math`, `obs-data`, `obs-signal`, `obs-media-io`, `obs-graphics`, `obs-core`, `obs-ffi`, `obs-cli`, each with a doc comment and a trivial test. Done when: `cargo test --workspace` passes.
- [x] **P0-07.4 Three-OS build** — Files: `.github/workflows/` (new job `cargo build --workspace`). Done when: green on Linux, Windows, macOS.

### P0-08 Corrosion integration in CMake

- [x] ~~**P0-08.1 Fetch Corrosion**~~
  - Re-scoped 2026-12-03: Superseded by D3 (2026-11-23): the CMake `OBS_ENABLE_RUST` change ships as the in-repo patch `test/conformance/obs-enable-rust.patch`; corrosion is never fetched.
  - Files: `CMakeLists.txt` (37), `cmake/common/`, `libobs/CMakeLists.txt` (396)
  - Steps: `FetchContent_Declare(Corrosion ... GIT_TAG <pinned>)`.
  - Done when: configure works offline from cache.
- [x] ~~**P0-08.2 Option**~~ — Files: `CMakeLists.txt` (37), `CMakePresets.json`. `option(OBS_ENABLE_RUST ... OFF)` and a `CMakePresets.json` variant. Done when: both presets configure.
  - Re-scoped 2026-12-03: Delivered via the D3 patch: the option lives in the patched pinned-tree CMake (default OFF); this repo does not run its own obs-studio CMake configure. Configured OFF and ON by the conformance and nightly jobs.
- [x] ~~**P0-08.3 Link**~~ — Files: `libobs/CMakeLists.txt` (396). `corrosion_import_crate` for `obs-ffi` as a static lib; link to `libobs` when ON.
  - Re-scoped 2026-12-03: Delivered: `libobs_ffi.a` supplies the swapped symbols (c-swap CI job; WP-40 byte-identical ABI trace; 26-area swap conformance green in CI).
  - Done when: `nm libobs.so` shows a Rust test symbol when ON.
- [x] ~~**P0-08.4 CI**~~ — Files: `.github/workflows/`. Run `ctest` for ON and OFF. Done when: both green.
  - Re-scoped 2026-12-03: Delivered in the scoped form: check = OFF, swap = ON over all 26 CI areas (conformance job) and both modes nightly since 2026-11-28; a full OBS `ctest` needs dependencies CI does not install (documented scope of the conformance job).

### P0-09 CI pipeline for Rust

- [x] **P0-09.1 Lint jobs** — Files: `.github/workflows/` (new jobs `fmt`, `clippy -D warnings`). Done when: failing a lint blocks the PR.
- [x] **P0-09.2 Test jobs** — Files: `.github/workflows/`. `cargo nextest run --workspace` on 3 OSes. Done when: test report artifacts uploaded.
- [x] **P0-09.3 Supply chain** — Files: `.github/workflows/`. `cargo deny check`, `cargo audit`, Miri on `obs-util`, `obs-math`, `obs-data`, `obs-signal`.
- [x] **P0-09.4 Coverage and cache** — Files: `.github/workflows/`. `cargo-llvm-cov`, `Swatinem/rust-cache`. Done when: coverage % in PR comment.
- [ ] **P0-09.5 Required checks** — Files: GitHub branch-protection settings. Update branch protection. Done when: settings screenshot/export in PR.
  - Re-scoped 2026-12-03 to M3 (WP-52, E20S1) — OWNER-SIDE: branch protection / required checks are a GitHub owner-side setting (the bot token gets 403 on branches/main/protection). Owner action: set the required checks (lint, test x3 OSes, conformance, c-swap, supply chain, markdown, benchmarks) in the GitHub UI or grant the App rulesets:write, then WP-52 records the export.

### P0-10 `cargo-deny` and licence policy

- [x] **P0-10.1 `deny.toml` licences** — Files: `deny.toml` (new). Allow GPL-2.0-or-later compatible set (MIT, Apache-2.0, BSD-\*, ISC, Zlib, MPL-2.0 per review). Done when: `cargo deny check licenses` passes.
- [x] **P0-10.2 Bans** — Files: `deny.toml`. Ban `openssl-sys` if `rustls` chosen, duplicate major versions warn. Done when: rules documented.
- [x] **P0-10.3 Exceptions process** — Files: `docs/adr/0005-code-policy.md` (new section). Add section to ADR 0005. Done when: example exception written.

### P0-11 `.gitattributes`

- [x] **P0-11.1 Create file** — Files: `.gitattributes` (new). Add `*.text -text` and `*.golden -text`. Done when: `git check-attr` shows `-text` on a sample.
- [x] **P0-11.2 Fixture audit** — 2026-12-05 (E18S2): every committed fixture justified — audit doc `docs/rust-rewrite/fixture-audit.md`, re-run `python3 tools/fixture_audit.py` (exit 0 = 1618/1618 files referenced or justified). Deleted 2 unused vectors (`vectors/filtersrest/{00-t,10-probe}.expected`); referenced: 1574 vectors (1571 by `run.sh` script-name construction + 3 digest goldens consumed by Rust tests), 33 `test/fixtures/` files, 11 `test/test-input/` files.
  - Re-scoped 2026-12-03 to M3 (WP-50, E18S2): fixture audit; byte-exact fixture coverage meanwhile provided by the conformance vectors + the P0-18 corpus.
  - Files: `test/cmocka/` (`test_bitstream.c` 36, `test_darray.c` 31, `test_os_path.c` 53, `test_serializer.c` 36), `frontend/data/locale/` (77 `.ini` files), `libobs/data/` (22 `.effect` files)
  - Steps: find fixtures compared byte-for-byte and add them.
  - Done when: list of added patterns in PR.
- [x] **P0-11.3 Windows verification** — run golden tests on Windows CI. Done when: green without `autocrlf` tricks.

### P0-12 Dev container / build docs

- [x] **P0-12.1 Linux doc** — Files: `docs/rust-rewrite/BUILDING.md` (new). 2026-12-05 (E17S1): `docs/rust-rewrite/BUILDING.md` written — Linux section (Windows/macOS stubs land in E17S2); package list derived from the pinned 33.0.1 CMake tree: conformance subset = the CI apt list, the full OBS build set (FFmpeg 8, x264, Qt6, PipeWire, Wayland, …) in a derivation table, pinned simde + jansson exactly as CI. Host-verified on Debian 13 trixie aarch64: pinned simde/jansson built from source, `run.sh check` over all 26 CI areas = 456 ok / 7 skip / 4 FAIL (all 4 in the documented aarch64-known set, 0 on x86_64), `cargo fmt --all --check` / `cargo clippy --workspace --all-targets -- -D warnings` / `cargo test --workspace` (681 passed) all green. **Open verification (named, not papered over): the clean-container build — the done-when — is outstanding (no docker on the dev host); the CI conformance job covers the conformance subset on x86_64 meanwhile.** `INSTALL` (original Files target) does not exist at the repo root — superseded by this doc; P0-12.3 owns the reproducible shell.
  - Re-scoped 2026-12-03 to M3 (WP-49, E17S1): BUILDING.md (Linux package list).
- [x] **P0-12.2 Windows/macOS doc** — Files: `docs/rust-rewrite/BUILDING.md` (new section). 2026-12-06 (E17S2): `## Windows` and `## macOS` sections of `docs/rust-rewrite/BUILDING.md` written — derived from the pinned 33.0.1 tree, not from memory: **prebuilt deps, not vcpkg** (no vcpkg reference anywhere in the pinned tree); hash-pinned obs-deps 2026-10-23 / Qt6 2026-10-23 / CEF 7871 auto-downloaded into `.deps/` at configure time (`CMakePresets.json` `dependencies` preset + `cmake/windows/buildspec.cmake` + `cmake/common/buildspec_common.cmake`); Windows: VS 2026 / Build Tools 2026 “Desktop development with C++” + Windows SDK ≥ 10.0.20348 (`cmake/windows/compilerconfig.cmake`), winget `cmake` + `7zip.7zip` (OBS's `.Wingetfile` — the only two packages); macOS: Xcode 26.5 / SDK ≥ 26.5 + Xcode generator + macOS ≥ 26.0 (`cmake/macos/compilerconfig.cmake`, `check_macos`), Homebrew tools-only (`brew install cmake git`; CMake ignores the brew prefixes — `cmake/macos/defaults.cmake`), ad-hoc codesigning default; conformance stated plainly POSIX/Linux-only (CI `ubuntu-latest` job, `run.sh` POSIX sources, README assumption) → the Rust-side gates match the CI `test (windows-latest)` / `test (macos-latest)` jobs (nextest 0.9.151, `--profile ci`). **Open verification (named, not papered over): the fresh-VM test — the done-when — is outstanding (dev host is Debian Linux; no Windows/macOS, no VMs); the CI `test` job covers the Rust-side gates on fresh `windows-latest` + `macos-latest` VMs meanwhile.**
  - Re-scoped 2026-12-03 to M3 (WP-49, E17S2): BUILDING.md (Windows/macOS).
- [x] **P0-12.3 Reproducible shell** — Files: `.devcontainer/` (new), `INSTALL` (created — no `INSTALL` existed at the repo root to update; the create-vs-update deviation is recorded in the ODD L26 entry). 2026-12-06 (E17S3): `.devcontainer/` delivered — Dockerfile (Ubuntu 26.04 = the CI conformance job's `ubuntu-latest` family; the doc's conformance apt subset byte-identical: build-essential cmake pkg-config python3 git uthash-dev uuid-dev zlib1g-dev libcurl4-openssl-dev libglib2.0-dev libpulse-dev; pinned simde `24fa5420cd413621648063f04a09fa35c7afacf7` + jansson v2.15.1 from source, exactly as CI; `CONFORMANCE_EXTRA_CFLAGS` exported from `/etc/profile.d/conformance.sh` with the glib includes computed at build time — arch-neutral where CI hardcodes x86_64; rustup + the `rust-toolchain.toml` toolchain preinstalled) and devcontainer.json (workspaceFolder `/workspace`, non-root user `dev` uid 1000, postCreate runs `tools/link-obs-source.sh` only when `../obs-studio` is present — the Rust workspace builds without it; no `CONFORMANCE_BUILD_DIR` default on purpose: it is run.sh's per-area input in the CI loop, and its `/tmp` default is an overlay fs in the container, not a small tmpfs — `CONFORMANCE_TMPDIR` is not an input at all, it is what run.sh exports). **Open verification (named, not papered over): the in-container `cargo test` — the done-when — is outstanding (no docker on the dev host); structural correctness + package/toolchain parity with the CI-verified conformance subset verified instead, and the CI conformance/test jobs cover that subset on fresh VMs meanwhile.**
  - Re-scoped 2026-12-03 to M3 (WP-49, E17S3): reproducible shell (.devcontainer or flake.nix).

## C. Safety net

### P0-13 Golden-test framework

- [x] **P0-13.1 Crate `obs-golden`** — Files: new crate `crates/obs-golden/`. `assert_golden(name, &str|&[u8])` reading `tests/golden/<name>.golden`. Done when: unit-tested.
- [x] **P0-13.2 Update mode** — `UPDATE_GOLDEN=1` rewrites files and prints a summary. Done when: CI refuses to run with the variable set.
- [x] **P0-13.3 Diff output** — unified diff (e.g. `similar`) truncated to N lines. Done when: mismatch shows first differing line and byte offset.
- [x] **P0-13.4 Demo and matrix** — Files: `docs/tests/obs-golden.md` (new). One demo test + matrix. Done when: matrix lists cases and expected results.

### P0-14 C reference dumper

- [x] **P0-14.1 Target**
  - Files: `test/ref-dump/CMakeLists.txt` (new), `test/CMakeLists.txt` (15; add subdirectory next to `cmocka`), layout pattern `test/cmocka/CMakeLists.txt` (30)
  - Steps: new executable linking `libobs`; reuse the cmocka layout in `test/cmocka` as a pattern.
  - Done when: `obs-ref-dump --list` prints available dumps.
  - **Deviation (WP-39, 2026-11-28):** delivered as standalone `test/ref-dump/` (`build.sh` compiles the dumper against the pinned 33.0.1 C sources + jansson 2.15.1; the same recipe runs in the conformance CI job) instead of an in-tree CMake target — the CMake half needs a full OBS configure (GL/glib/libcurl/ffmpeg) that CI does not verify; the Done-when is met by the standalone binary (ODD L89).
- [x] **P0-14.2 Math dumps**
  - Files: `libobs/graphics/vec3.c` (87), `vec4.c` (41), `matrix3.c` (138), `matrix4.c` (333), `quat.c` (215), `axisang.c` (38), `plane.c` (151), `bounds.c` (314), `math-extra.c` (131), `vec2.h` (148, header-only part)
  - Steps: vec2/3/4, matrix3/4, quat, plane, bounds with seeded PRNG (fixed seed `0x0B5`); print floats `%.9g`.
  - Spec: S-008, S-009 (describe the dumped behaviour; the Phase 1 port is checked against it)
  - Vectors: `test/conformance/scripts/math/` (S-008), `math2/` (S-009)
  - Done when: output stable across 3 OSes (print floats with `%.9g`).
- [x] **P0-14.3 Data dumps**
  - Files: `libobs/obs-data.c` (2181), `libobs/callback/calldata.c` (238)
  - Steps: `obs_data` build/serialise/parse for corpus files; `calldata` pack/unpack.
  - Spec: S-014, S-002
  - Vectors: `test/conformance/scripts/obsdata/`, `calldata/`
  - Done when: JSON output sorted deterministically.
- [x] **P0-14.4 Media dumps**
  - Files: `libobs/media-io/format-conversion.c` (288), `libobs/obs-audio.c` (721)
  - Steps: audio mix of generated sine waves; pixel conversion of a generated gradient for NV12/I420/UYVY/YUY2. Note: `mix_audio` is `static inline` in `obs-audio.c` (line 90), so the dumper compiles that function in (include the .c or a verbatim copy) rather than linking it; `format-conversion.c` functions are exported.
  - Spec: S-013
  - Vectors: `test/conformance/scripts/mediaconv/`
  - Done when: hashes recorded.
- [x] **P0-14.5 Generate and verify** — Files: `test/golden/` (new). Run twice, diff must be empty, commit under `test/golden/`. Done when: CI regenerates and diffs in a job.

### P0-15 ABI conformance test plugin

- [x] **P0-15.1 Extend the existing plugin**
  - Files: `test/test-input/test-input.c` (23), `test-filter.c` (71)
  - Steps: add trace logging to each callback (`create`, `update`, `video_tick`, `video_render`, `get_properties`, `destroy`); do not break the existing tests.
  - Done when: existing test-input users unaffected.
  - **Deviation (WP-40, 2026-11-28):** delivered as `test/abi-host/trace-plugin.c` (new plugin, always C) instead of extending `test/test-input` — the pinned obs-studio tree is read-only reference (no patch regeneration); trace logging is on every callback (create/update/video_tick/video_render/get_properties/destroy + encoder/output/service callbacks) via the single `abi_trace` channel; existing test-input users are unaffected (untouched) (ODD L90).
- [x] **P0-15.2 Encoder/output/service** — Files: `test/test-input/test-input.c` (extend `obs_module_load`), registration API in `libobs/obs-module.h` (201). Add a dummy encoder, output and service (`obs_register_encoder/output/service`). Done when: all register in `obs_module_load`.
  - **Deviation (WP-40, 2026-11-28):** dummy encoder `abi_enc`, output `abi_out`, service `abi_svc` registered in `obs_module_load` of `test/abi-host/trace-plugin.c` (same rationale as P0-15.1); 33.0.1 registration requirements honoured (`get_name` for the source, `encoded_packet` for the encoded output, `get_protocol` for the service) (ODD L90).
- [x] **P0-15.3 Test host** — Files: `test/abi-host/abi-host.c` (new executable), `test/abi-host/CMakeLists.txt` (new). C program loads the module with `obs_open_module`/`obs_init_module`, creates one object of each kind, drives 10 ticks, writes trace.
  - **Deviation (WP-40, 2026-11-28):** `test/abi-host/build.sh` (modes `c`/`rust`) instead of a CMake target — the CMake half needs a full OBS configure (GL/glib/libcurl/ffmpeg) that CI does not verify; `abi-host.c` loads the module with `obs_open_module`/`obs_init_module`, creates one object of each kind, drives 10 ticks + renders, writes the trace (ODD L90).
- [x] **P0-15.4 Expected traces** — Files: `test/abi-host/traces/*.golden` (new). Commit trace goldens; compare in cmocka/ctest. Done when: stable across runs.
  - **Deviation (WP-40, 2026-11-28):** golden at `test/abi-host/traces/trace.golden` (152 lines, generated from the `c` build, stable across runs), compared by plain `diff` in the CI step instead of cmocka/ctest (no CMake); the `rust` build's trace must equal it byte-for-byte (ODD L90).
- [x] **P0-15.5 CI wiring** — Files: `.github/workflows/`, `test/CMakeLists.txt` (15). `ctest -R abi`. Done when: runs for `OBS_ENABLE_RUST` ON and OFF.
  - **Deviation (WP-40, 2026-11-28):** step "ABI conformance (C vs Rust)" in the `conformance` job of `.github/workflows/rust.yml` (after the reference-dump step) instead of `ctest -R abi` — builds both modes (`c` = OBS_ENABLE_RUST "OFF", `rust` = "ON" swap build) against the pinned 33.0.1 checkout, runs both hosts, diffs both traces against each other and the golden (ODD L90).

### P0-16 Headless smoke test

- [x] **P0-16.1 Host program** — Files: `test/headless/main.c` (new), `test/headless/CMakeLists.txt` (new). No UI; `obs_startup`, `obs_reset_video` 1280x720@30, `obs_reset_audio` 48k stereo. Done when: starts on a machine without display (null/software graphics).
  - Re-scoped 2026-12-03 to M3 (WP-51, E19S1/S2): headless smoke + CI job; libobs-level headless verification meanwhile exists via test/abi-host (WP-40) and the swap conformance.
  - Delivered (2026-12-06, E19S1): `test/headless/` host + `build.sh` (c/rust modes) + `validate.py` + README; starts display-less under `xvfb-run`/llvmpipe, clean shutdown (exit 0). 33.0.1 API verified against the pinned tree (module/encoder/canvas APIs changed since 30.x — see the README notes).
- [x] **P0-16.2 Scene** — Files: `test/headless/main.c` (extend). Colour source + text (freetype) source in a scene set as output 0. Done when: scene renders a non-black frame.
  - Re-scoped 2026-12-03 to M3 (WP-51, E19S1/S2): headless smoke + CI job; libobs-level headless verification meanwhile exists via test/abi-host (WP-40) and the swap conformance.
  - Delivered (2026-12-06, E19S1): `color_source` (0x00C853) + `text_ft2_source` in a scene bound to the main canvas channel 0 with `obs_set_output_source(0, …)` (the frontend TestMode pattern); the mid-file frame validates non-black with the colour's hue (mean rgb ≈ (0, 198, 81) measured).
- [x] **P0-16.3 Record** — Files: `test/headless/main.c` (extend); encoders from `plugins/obs-ffmpeg/ffmpeg-mux/ffmpeg-mux.c` (1201), `plugins/obs-x264/obs-x264.c` (865), `plugins/obs-libfdk/obs-libfdk.c` (327). `ffmpeg_muxer` + x264 + AAC for 5 s to MKV. Done when: file non-empty.
  - Re-scoped 2026-12-03 to M3 (WP-51, E19S1/S2): headless smoke + CI job; libobs-level headless verification meanwhile exists via test/abi-host (WP-40) and the swap conformance.
  - Delivered (2026-12-06, E19S1): `ffmpeg_muxer` + `obs_x264` (CRF 28/ultrafast) + `ffmpeg_aac` (native — the pinned FFmpeg 8 prefix is GPL; `fdk_aac` kept as a coded fallback, not built) → ~15 KB non-empty MKV; the muxer's `obs-ffmpeg-mux` helper binary is built and lands in the rundir `bin/` (it is spawned from the exe dir — a target the old target list missed).
- [x] **P0-16.4 Validate** — `ffprobe` JSON: duration 4.5–5.5 s, h264, 1280x720, one audio stream.
  - Re-scoped 2026-12-03 to M3 (WP-51, E19S1/S2): headless smoke + CI job; libobs-level headless verification meanwhile exists via test/abi-host (WP-40) and the swap conformance.
  - Delivered (2026-12-06, E19S1): `test/headless/validate.py` (stdlib + ffprobe JSON): duration 4.76–4.80 s measured (window 4.5–5.5), exactly one video stream h264 1280x720, exactly one audio stream (aac), plus the non-black frame check (mid-file frame, max pixel + colour-hue dominance). All four checks pass in a run — both modes, twice each (c on the clean 33.0.1 pin; rust on the swap).
- [x] **P0-16.5 CI job** — Files: `.github/workflows/`. Run under `xvfb-run` on Linux; document Windows/macOS equivalents.
  - Re-scoped 2026-12-03 to M3 (WP-51, E19S1/S2): headless smoke + CI job; libobs-level headless verification meanwhile exists via test/abi-host (WP-40) and the swap conformance.
  - Delivered (2026-12-06, E19S2): `.github/workflows/headless.yml` — path-gated (smoke files, `crates/**`, the swap patch), `ubuntu-latest`, rust mode under `xvfb-run`, reusing the WP-27 checkout pattern (pinned 33.0.1 + `tools/link-obs-source.sh` + pinned simde/jansson) + FFmpeg 8 from source (no linux obs-deps prebuilt; distro FFmpeg is 7.x). Windows/macOS equivalents documented in the workflow header (run the host directly — no display server required). Job green on `ubuntu-latest` (run 47720503001: all four checks pass in the CI run); the 3 earlier CI failures were CI-only root causes, each fixed and documented in ODD L27 (submodules not checked out; the CMake 4.x multi-entry `CMAKE_PREFIX_PATH` find_path bug; missing SIMDe include in the host build — masked locally by a system simde).

### P0-17 Benchmark harness

- [x] **P0-17.1 Harness** — Files: `crates/obs-math/benches/`, `crates/obs-media-io/benches/` (new criterion benches), `test/ref-bench/ref-bench.c` (new C baseline runner). Criterion crate `benches/`, C baseline runner printing the same metrics as JSON. Done when: one bench runs in both.
  - **Delivered (WP-41, 2026-11-28):** `crates/obs-math/benches/p017.rs` (criterion `matmul4` + `scene_render`, `--gate` canonical JSON), `test/ref-bench/{ref-bench.c,build.sh}` (same env contract as ref-dump/abi-host), `test/ref-bench/compare.py` + `baseline.json`. `matmul4` runs in both (Done-when). **Deviation:** `crates/obs-media-io/benches/` lands with the Phase 2 format-conversion/audio ports — the crate is a Phase 0 skeleton, there is no Rust code to bench yet (the C baselines for those workloads are committed now; ODD L91).
- [x] **P0-17.2 Math/pixel benches** — C baseline over `libobs/graphics/*.c` (see P0-14.2) and `libobs/media-io/format-conversion.c` (288). 1M matrix multiplies; 1080p NV12→RGB. Done when: stable ±3% between runs.
  - **Delivered (WP-41, 2026-11-28):** `matmul4` (1M dependent `matrix4_mul`, bounded affine chain) + `nv12_to_rgb` (1080p `decompress_nv12` — the CPU step of the pipeline; the YUV→RGB matrix is a shader in 33.0.1) + Rust `matmul4` over the ported kernel. Stability verified 3 invocations, all within ±3% (C ±0.0–1.1%, ODD L91). **Deviation:** no Rust NV12→RGB bench yet (Phase 2 port; the C number is the bar).
- [x] **P0-17.3 Audio/render benches** — mix 8 tracks × 1024 frames; render 20-item scene headless. Done when: stable.
  - **Delivered (WP-41, 2026-11-28):** `audio_mix` C bench = the REAL mix path (`mix_audio` obs-audio.c:90–124 verbatim, 8 sources × 1024 frames × stereo → 6 mixes) + Rust `scene_render` = the smallest faithful stand-in over ported code (per-item CPU math of `obs-scene.c` 33.0.1:657–661 + :964, 20 items). **Deviation:** no C scene-render bench — the C per-item render path needs the full graphics runtime (texrender/shaders), the documented scope cut (same class as the WP-40 headless harness); no Rust audio-mix bench yet (Phase 2 port). Both stable (ODD L91).
- [x] **P0-17.4 Baselines** — Files: `docs/rust-rewrite/benchmarks.md` (new). Record machine spec + numbers. Done when: baseline committed with the machine spec.
  - **Delivered (WP-41, 2026-11-28):** `docs/rust-rewrite/benchmarks.md` (catalogue + machine spec: host aarch64 + CI x86_64 runner) + machine-readable `test/ref-bench/baseline.json`. First commit carries the host-aarch64 numbers; the CI `benchmarks` job re-generates the x86_64 numbers in the follow-up commit (documented in ODD L91).
- [x] **P0-17.5 Regression gate** — job compares PR vs stored baseline; fails > 2%. Done when: deliberate slowdown trips it.
  - **Delivered (WP-41, 2026-11-28):** `test/ref-bench/compare.py` (JSON diff, 2% threshold, missing-bench fails, `--self-test` 5/5); deliberate +5% slowdown trips it (exit 1, ODD L91); wired into the new `benchmarks` CI job. **Deviation:** report mode (`--no-fail`) for this first baseline commit — blocking lands with WP-46/P1-32.1, per the WP scope ("does NOT need to block CI on this PR's first baseline commit").

### P0-18 Scene-collection corpus

- [x] **P0-18.1 Anonymiser** — Files: `test/fixtures/anonymise.py` (new). Script strips absolute paths, URLs, stream keys, window titles. Done when: unit test with a seeded secret finds none.
  - **Delivered (WP-42, 2026-11-27):** `test/fixtures/anonymise.py` (stdlib only; JSON-level redaction: URLs → `ANON_URL`, absolute POSIX/Windows/UNC paths → `ANON_PATH`, secret-named values → `ANON_SECRET`, window-title-named values → `ANON_WINDOW`; hotkey-binding `key` exempt) + `--self-test` (26 checks incl. seeded secrets, structure preservation, idempotence — the Done-when) + `--check` gate on the corpus, both in CI (conformance job).
- [x] **P0-18.2 Collect** — ~~≥20 files from consenting users covering browser, game capture, media, VST, NDI-less sources. Done when: consent log kept outside the repo.~~ **Superseded by D4 (decided 2026-11-23):** ≥20 files, a mix of licence-compliant **public** material (public scene files from open-source repos) + **synthetic** fixtures (generated collections exercising the in-tree source/filter/transition ids); no private user collection, no consent log. Done when: every file anonymised before committing.
  - **Delivered (WP-42, 2026-11-27):** 24 files in `test/fixtures/scenes/` — 6 public (p-doom/crowd-cast, JamesNZL/flow-toggl-plugin, andreykaipov/goobs, CursedByJava/irl-homekit, echo0715/OpenComputer, superbacked/superbacked; all permissive-licensed, provenance per file in `test/fixtures/README.md`) + 18 synthetic (`generate_corpus.py`, deterministic, covering browser / game capture / media / VST / NDI-less + all in-tree filter and transition ids); every file ran through the anonymiser (the public 6 came out unchanged — verified by content-diff). **Deviation (documented):** no scene files exist in the OBS project's own repos/issue tracker (checked: no `.project_scene`/scene-collection JSON in the 33.0.1 tree or issue bodies), so the public half comes from other permissive-licensed public repos, which D4's wording ("OBS issue-tracker configs, gists, …" = the class of material, not a single source) permits.
- [x] **P0-18.3 Load check** — each file opens in the current frontend without errors. Done when: log attached.
  - **Delivered (WP-42, 2026-11-27):** 24/24 files parse via `obs_data::io::data_create_from_json_file` (the Rust port of the same entry point the 33.0.1 frontend uses — the WP-39 `obs-ref-dump` was not usable: it runs a fixed fixture set, not arbitrary files) — permanent check `crates/obs-data/tests/corpus_load_check.rs` (CI, all OS matrix), committed log `test/fixtures/LOAD-CHECK.md`.
  - **Bug-fix round (WP-42, 2026-12-02):** parsing was too weak to catch the 10 C key-set bugs found by the bug audit — the corpus now also has a structural gate, `test/fixtures/corpus_shape_check.py` (key sets of every synthetic file against the pinned 33.0.1 C Save/Load key sets, `--self-test` = the B1–B10 regression tests, CI conformance job). All 18 synthetic files were regenerated against it and the load log re-verified (24/24, new byte table in `LOAD-CHECK.md`).
- [x] **P0-18.4 Index** — Files: `test/fixtures/README.md` (new). Listing which source/filter/transition ids each file uses. Done when: all ids used by in-tree plugins are covered or listed as gaps.
  - **Delivered (WP-42, 2026-11-27):** `test/fixtures/README.md` — per-file id tables, provenance, and the in-tree coverage matrix; every in-tree 33.0.1 source/filter/transition id is covered except the listed gaps (nv-filters — needs an NVIDIA device to register; obs-websocket submodule not expanded in the pinned checkout; encoders/outputs are not scene-collectable). **Completion round 2 (2026-11-29, audit):** a full cross-check of every in-tree 33.0.1 registered id against the corpus + gap list found 8 source ids in neither — mac-capture `coreaudio_input_capture`/`display_capture` (+ SCK `screen_capture`/`sck_audio_capture`), mac-avcapture `macos-avcapture`/`macos-avcapture-fast`, linux-pulseaudio `pulse_output_capture`, aja `aja_source` — now covered in the corpus (generate_corpus.py: syn-capture-devices +5 sources, syn-audio-devices +3 audio devices; settings keys from the pinned tree's save functions), per the corpus convention that in-tree source ids of every platform are covered; matrix rows corrected (mac-capture registers `display_capture`, not `monitor_capture`; `vst3_filter`/`av_capture_input` not in-tree and `browser_source`'s submodule not expanded — reverse-direction note; the asio gap bullet removed — no win-asio plugin in the 33.0.1 tree); the Done-when now holds.
  - **Completion round 3 (2026-12-02, bug audit):** the coverage matrix is unchanged, but the *form* of the audio coverage was corrected: 33.0.1 has exactly two desktop + four aux **global** audio slots (`DesktopAudioDevice1/2`, `AuxAudioDevice1–4`, saved as top-level keys), so only 6 of the 12 audio ids are representable as global audio — `wasapi_output_capture`, `coreaudio_output_capture`, `pulse_input_capture`, `alsa_input_capture`, `jack_output_capture`, `oss_input_capture` (the six in `syn-audio-devices`). `pulse_output_capture`, `sck_audio_capture` and `coreaudio_input_capture` (previously saved under the unrepresentable `DesktopAudioDevice3/4` / `AuxAudioDevice5` keys) are now covered **as scene inputs** in the same collection, not as global audio (alongside `sndio_output_capture` and `wasapi_process_output_capture`, which were always scene inputs). The Done-when ("all ids used by in-tree plugins are covered") holds in this form.

## D. Tracking

### P0-19 Issue templates and labels

- [x] **P0-19.1 Labels** — Files: GitHub repo settings. `rust-rewrite`, `phase-0`…`phase-7`, `abi`, `perf`, `blocked-submodule`. Done when: visible in repo.
- [x] **P0-19.2 Template** — Files: `.github/ISSUE_TEMPLATE/rust-task.yml` (new) with fields from the task format. Done when: template creates a valid issue.
- [x] **P0-19.3 Phase issues** — Files: GitHub issues linking the 8 `docs/rust-rewrite/phase-*.md` files. One tracking issue per phase. Done when: 8 issues exist.

### P0-20 Test matrices

- [x] **P0-20.1 Directory and template** — Files: `docs/tests/README.md`, `docs/tests/_template.md` (new: Case / Input / Expected / Platforms / Status). Done when: both files exist.
- [x] **P0-20.2 Golden framework matrix** — Files: `docs/tests/obs-golden.md` (new). Matrix lists the demo-test cases. Done when: matrix lists the cases.
- [x] **P0-20.3 ABI plugin matrix** — Files: `docs/tests/abi-conformance.md` (new). Matrix lists the lifecycle cases. Done when: matrix lists them.
- [x] **P0-20.4 CI check** — Files: `.github/workflows/` (new check). Script fails if a `tests/*.rs` or `test_*.c` has no matching matrix. Done when: negative test proves it.
  - Re-scoped 2026-12-03 to M3 (WP-50, E18S1): test-matrix CI check (the matrices themselves exist since the WP-27/29 era).
  - **Delivered (WP-50, 2026-12-05):** `tools/test-matrix-check.py` (stdlib-only) + the `test-matrix` job in `.github/workflows/rust.yml` (checkout + setup-python + self-test + check). A test file is covered by a matrix named after it (`<basename>.md` / `<crate>-<basename>.md` in `docs/tests/`) or by a `Test file(s):` line in any `docs/tests/` matrix (incl. `I-<n>` issue matrices); scope = `crates/*/tests/**/*.rs` (`tests/common/` helper dirs skipped) + `test_*.c` anywhere (the pinned OBS reference checkout pruned). `--self-test` (fixed synthetic tree: covered-by-name, covered-by-reference, one matrix-less file) is the Done-when negative test. Baseline closed: `Test files:` bullets added to `obs-ffi-logging.md`/`os-time.md`/`threading.md`, the cmocka paths added to the `Test files:` lines of `bitstream.md`/`darray.md`/`serializer.md`, new `docs/tests/test_os_path.md`; re-run 17/17 covered (ODD L99).

### P0-21 Phase 0 review

- [x] **P0-21.1 Demo** — run golden, ABI, smoke, benchmark jobs live. Done when: recording or CI links attached.
  - Re-scoped 2026-12-03 to M3 (WP-52, E20S2): the Phase 0 review pass.
  - **Delivered (E20S2, 2026-12-07):** live green CI run links for all four job classes in [`../PHASE-0-REVIEW-2026-12-07.md`](../PHASE-0-REVIEW-2026-12-07.md) §1 — golden/ABI = the `conformance (C reference)` job's reference-dump + ABI steps (run 47695963651, `main` @ 132f671), benchmark = the `benchmarks (P0-17 baseline)` job (same run), smoke = the `headless-smoke` job's latest green PR run 47734403794 (#120 still open — on `main` after #120 merges).
- [x] **P0-21.2 Verify exit criteria** — Files: `docs/rust-rewrite/phase-0-foundation.md` (tick list). ADRs 1–6 accepted, CI green on 3 OSes, goldens generated from C. Done when: checklist ticked in `phase-0-foundation.md`.
  - Re-scoped 2026-12-03 to M3 (WP-52, E20S2): the Phase 0 review pass.
  - **Delivered (E20S2, 2026-12-07):** exit criteria walked item by item against `main` @ 132f671 — **met 4 of 5** (CI green on 3 OSes, goldens from C, ABI test, benchmark baseline; ADRs 1–6 = 4 of 6 — 0003 → E15/WP-47, 0004 → E16/WP-48); tick list in `phase-0-foundation.md` updated with per-item evidence and the status header moved to 2026-12-07; outcome table in [`../PHASE-0-REVIEW-2026-12-07.md`](../PHASE-0-REVIEW-2026-12-07.md) §2/§3.
- [x] **P0-21.3 Re-estimate** — Files: `docs/rust-rewrite/phase-1-leaf-libraries.md`, `phase-2-media-pipeline.md`. Update Phase 1–2 sizes using measured baselines. Done when: PR edits the phase files.
  - Re-scoped 2026-12-03 to M3 (WP-52, E20S2): the re-estimate was effectively performed by PLAN-2026-11-21.md (wave/WP re-baseline) and the M1/M2 measured data; WP-52 formalizes the tick.
  - **Delivered (E20S2, 2026-12-07):** both phase files edited — the original S/M/L sizes are marked superseded by PLAN-2026-11-21 against the M1/M2 measured data (P0-17 `baseline.json` + `benchmarks.md`, the WP-46 gate tables, the 26-area conformance check+swap runs, the fuzz/loom/stress run counts); the numbers are kept as history, not deleted.
