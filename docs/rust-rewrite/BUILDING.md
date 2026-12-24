# Building

Build documentation for this repository: Linux (E17S1 / P0-12.1) and
Windows/macOS (E17S2 / P0-12.2). The Linux section is host-verified; the
Windows and macOS sections are derived from the pinned 33.0.1 tree — see
[Verification status](#verification-status) for what was run and what is still
open.

"Build this repo" on Linux is three things:

1. Get the **pinned OBS Studio C reference** (33.0.1 + D3 patch) and link it
   into this repo.
1. Run the **conformance suite** (`test/conformance/run.sh`): the C reference
   check and the Rust swap check.
1. Build and test the **Rust workspace**.

Building the pinned OBS Studio itself (the full C frontend) is an optional
extra, not required to build this repo — see
[Building the pinned OBS (optional)](#building-the-pinned-obs-optional).

**Verified:** the steps below were run on Debian 13 (trixie) aarch64 (E17S1
host verification, 2026-12-05 — see [Verification status](#verification-status)).
**Outstanding verification:** the clean-container build — the E17S1 done-when —
because the dev host has no docker.

## Prerequisites

- `git`
- C/C++ toolchain and `pkg-config` (`build-essential`: gcc, g++, make)
- `cmake` ≥ 3.28 (builds the pinned jansson; the pinned OBS needs
  `cmake_minimum_required(VERSION 3.28...3.30)`)
- `python3` (conformance comparison scripts `math-diff.py`, `decl-diff.py`)
- Rust via `rustup`. `rust-toolchain.toml` pins `stable` with the `rustfmt`
  and `clippy` components (ADR 0005 rule 2: MSRV = latest stable); the first
  `cargo` invocation in the repo installs it automatically.

## Packages (Debian/Ubuntu)

Three groups: the subset the conformance build needs (what the CI conformance
job installs), the extras for running **all 60** conformance areas, and the
rest for a **full build of the pinned OBS** (derived from the pinned 33.0.1
CMake tree's `find_package … REQUIRED` calls — the list is what the CMake
actually demands, not a guess).

### Conformance subset (what the CI conformance job installs)

```sh
sudo apt-get install -y \
  build-essential cmake pkg-config python3 git \
  uthash-dev uuid-dev zlib1g-dev \
  libcurl4-openssl-dev libglib2.0-dev libpulse-dev
```

That is exactly the apt list of the conformance job in
`.github/workflows/rust.yml` plus the base tools the CI image already has
(`uuid-dev` is the `libuuid-dev` rename in Ubuntu 26.04). It covers the areas
in `test/conformance/ci-areas.txt` (26 of the 60).

`libpulse-dev` is also a **build** dependency of the `obs-audio-monitor-pulse`
crate (P2-15.2): its `build.rs` resolves libpulse via `pkg-config` (ADR 0005
rule 5 — a system package, nothing downloaded), and the crate is
`#[cfg(target_os = "linux")]` (a stub backend elsewhere). It is already
installed in the CI Rust jobs (`rust.yml`, `headless.yml`, `nightly.yml`), so
no workflow change accompanies the crate.

### Extras for all 60 conformance areas (optional)

`run.sh check` without an area argument builds every area; the ones outside
the CI subset each need a few more dev packages (the per-area mapping is in
`test/conformance/README.md`, "Assumptions of the committed vectors"):

```sh
sudo apt-get install -y \
  libavcodec-dev libavformat-dev libavutil-dev libswscale-dev \
  libswresample-dev libavdevice-dev \
  libx264-dev libluajit-5.1-dev libv4l-dev \
  libxcb-randr0-dev libxcb-xinput-dev libxcb1-dev \
  libdrm-dev libx11-xcb-dev libgl1-mesa-dev libegl1-mesa-dev \
  libpipewire-0.3-dev libmbedtls-dev python3-dev \
  libspeexdsp-dev librist-dev libpci-dev libva-dev
```

### Full build of the pinned OBS (optional)

For the optional full build of the pinned OBS Studio (see below), on top of
the conformance subset:

```sh
sudo apt-get install -y \
  ninja-build extra-cmake-modules \
  libavcodec-dev libavformat-dev libavutil-dev libswscale-dev \
  libswresample-dev libavdevice-dev libavfilter-dev \
  libx264-dev \
  qt6-base-dev qt6-svg-dev \
  libpipewire-0.3-dev libwayland-dev libxkbcommon-dev \
  libx11-dev libx11-xcb-dev libxcb1-dev libxcb-xinput-dev \
  libxcb-xfixes0-dev libxcb-randr0-dev libxcb-shm0-dev \
  libxcb-xinerama0-dev libxcb-composite0-dev \
  libgl1-mesa-dev libegl1-mesa-dev libdrm-dev \
  libasound2-dev libv4l-dev libudev-dev libspeexdsp-dev \
  libva-dev libpci-dev \
  libmbedtls-dev libjansson-dev nlohmann-json3-dev \
  libfreetype-dev libfontconfig-dev \
  libdatachannel-dev librist-dev libsrt-dev \
  swig libluajit-5.1-dev python3-dev
```

Derivation from the pinned 33.0.1 CMake tree (each `find_package … REQUIRED`
is a hard configure-time requirement):

| Dependency                                                                           | Where in the pinned tree (33.0.1)                                                                                       | Package                                                       |
| ------------------------------------------------------------------------------------ | ----------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------- |
| ECM (Extra CMake Modules)                                                            | `cmake/linux/ecmconfig.cmake` (via `cmake/linux/defaults.cmake`)                                                        | `extra-cmake-modules`                                         |
| FFmpeg ≥ 8.0 (avcodec, avdevice, avfilter, avformat, avutil, swscale, swresample)    | `libobs/CMakeLists.txt`, `frontend/CMakeLists.txt`, `plugins/obs-ffmpeg`, `plugins/linux-v4l2`, `shared/media-playback` | `libav*-dev`                                                  |
| x264                                                                                 | `plugins/obs-x264`                                                                                                      | `libx264-dev`                                                 |
| Qt6 (Widgets, Network, Svg, Xml; + Gui, DBus on Linux)                               | `frontend`, `plugins/frontend-tools`, `shared/qt/*`                                                                     | `qt6-base-dev`, `qt6-svg-dev`                                 |
| OpenGL + EGL (EGL under `ENABLE_WAYLAND`, default ON)                                | `deps/glad`, `libobs-opengl`                                                                                            | `libgl1-mesa-dev`, `libegl1-mesa-dev`                         |
| PipeWire ≥ 0.3.33, Libdrm, Gio ≥ 2.76                                                | `plugins/linux-pipewire`                                                                                                | `libpipewire-0.3-dev`, `libdrm-dev`, `libglib2.0-dev`         |
| PulseAudio (`ENABLE_PULSEAUDIO` default ON)                                          | `libobs/cmake/os-linux.cmake`, `plugins/linux-pulseaudio`                                                               | `libpulse-dev`                                                |
| Wayland Client + Xkbcommon (`ENABLE_WAYLAND` default ON)                             | `libobs/cmake/os-linux.cmake`                                                                                           | `libwayland-dev`, `libxkbcommon-dev`                          |
| X11, X11-XCB, XCB (Xinput optional; Xfixes/RandR/SHM/Xinerama/Composite for capture) | `libobs/cmake/os-linux.cmake`, `plugins/linux-capture`                                                                  | `libx11-dev`, `libx11-xcb-dev`, `libxcb1-dev`, `libxcb-*-dev` |
| ALSA (`ENABLE_ALSA` default ON)                                                      | `plugins/linux-alsa`                                                                                                    | `libasound2-dev`                                              |
| Libspeexdsp (`ENABLE_SPEEXDSP` default ON)                                           | `plugins/obs-filters`                                                                                                   | `libspeexdsp-dev`                                             |
| Libv4l2 (+ Libudev, `ENABLE_UDEV` default ON)                                        | `plugins/linux-v4l2`                                                                                                    | `libv4l-dev`, `libudev-dev`                                   |
| Libva, Libpci (+ Libdrm), Linux block                                                | `plugins/obs-ffmpeg` (Libpci also in `frontend`)                                                                        | `libva-dev`, `libpci-dev`                                     |
| MbedTLS 3, ZLIB, jansson                                                             | `plugins/obs-outputs`, `libobs`, `plugins/rtmp-services`                                                                | `libmbedtls-dev`, `zlib1g-dev`, `libjansson-dev`              |
| nlohmann_json ≥ 3.11                                                                 | `frontend` (plugin manager; WhatsNew with `ENABLE_BROWSER`)                                                             | `nlohmann-json3-dev`                                          |
| CURL                                                                                 | `frontend`, `plugins/obs-webrtc`, `shared/file-updater`                                                                 | `libcurl4-openssl-dev`                                        |
| LibDataChannel ≥ 0.20 (`ENABLE_WEBRTC` default ON)                                   | `plugins/obs-webrtc`                                                                                                    | `libdatachannel-dev`                                          |
| Librist + Libsrt (`ENABLE_NEW_MPEGTS_OUTPUT` default ON)                             | `plugins/obs-ffmpeg`                                                                                                    | `librist-dev`, `libsrt-dev`                                   |
| Freetype + Fontconfig (`ENABLE_FREETYPE` default ON)                                 | `plugins/text-freetype2`                                                                                                | `libfreetype-dev`, `libfontconfig-dev`                        |
| SWIG 4, Luajit, Python ≥ 3.8 (`ENABLE_SCRIPTING` default ON)                         | `shared/obs-scripting/*`                                                                                                | `swig`, `libluajit-5.1-dev`, `python3-dev`                    |
| SIMDe (header-only — pinned, see below)                                              | `libobs/CMakeLists.txt`                                                                                                 | (source, pinned)                                              |
| uthash (header-only)                                                                 | `libobs/CMakeLists.txt`                                                                                                 | `uthash-dev`                                                  |
| LibUUID                                                                              | `libobs/cmake/os-linux.cmake`                                                                                           | `uuid-dev`                                                    |

Caveats (checked against the distro package lists of Debian 13 / Ubuntu):

- **FFmpeg 8.** `find_package(FFmpeg 8.0 REQUIRED …)` — the full build
  hard-requires FFmpeg 8 dev headers. Debian 13 (trixie) ships 7.1: use a
  distro with FFmpeg 8 or build FFmpeg 8 from source (the pinned-prefix
  pattern below) and point CMake at it. The conformance subset above does not
  use system FFmpeg (the FFmpeg-dependent areas are not in the CI subset).
- **`libdatachannel-dev`** is not in Debian trixie. Without it, configure
  with `-DENABLE_WEBRTC=OFF` (OBS's own `ubuntu` preset sets
  `ENABLE_WEBRTC: false` too).
- Modules that are ON by default but need proprietary or hardware SDKs —
  disable them on a clean machine (see the optional build section):
  `ENABLE_NVENC` (NVIDIA FFnvcodec), `ENABLE_QSV11` (oneVPL; x86_64 only),
  `ENABLE_AJA` (AJA TV2), `ENABLE_VLC` (libvlc). Already OFF by default:
  `ENABLE_BROWSER` (CEF), `ENABLE_LIBFDK`, `ENABLE_SNDIO`, `ENABLE_JACK`.

### Pinned simde + jansson (conformance, exactly as CI)

The 33.0.1 reference needs the simde headers, and spec S-014 §6.2 pins
jansson 2.15.1 semantics (shortest round-trip reals) which distro packages do
not provide. The CI conformance job builds both from source at pinned
revisions — do the same, in any scratch directory you like (e.g. a `deps/`
sibling of the repo):

```sh
git clone -q https://github.com/simd-everywhere/simde.git
(cd simde && git checkout -q 24fa5420cd413621648063f04a09fa35c7afacf7)
git clone -q --depth 1 --branch v2.15.1 https://github.com/akheron/jansson.git
JANSSON_PFX="$PWD/jansson-pfx"
cmake -S jansson -B jansson/build -DCMAKE_BUILD_TYPE=Release \
  -DCMAKE_INSTALL_PREFIX="$JANSSON_PFX"
cmake --build jansson/build -j"$(nproc)" && cmake --install jansson/build
```

## Getting the pinned OBS reference

The C reference is obsproject/obs-studio pinned to tag `33.0.1` plus the D3
patch `test/conformance/obs-enable-rust.patch` (the `OBS_ENABLE_RUST`
option, obs-rust P1-08.5). The dev-machine convention is a sibling checkout
at `../obs-studio` (the `tools/link-obs-source.sh` default):

```sh
git clone https://github.com/obsproject/obs-studio.git ../obs-studio
git -C ../obs-studio checkout -q 33.0.1
git -C ../obs-studio apply test/conformance/obs-enable-rust.patch
tools/link-obs-source.sh
```

(The script links `libobs/`, `plugins/`, `shared/`, `deps/`, `frontend/`,
`cmake/` and friends into this repo's root; the links are git-ignored and
nothing is ever written through them.) On a machine that already carries the
pinned checkout, skip the first three commands and just re-run
`tools/link-obs-source.sh`.

## Conformance

`test/conformance/run.sh` builds the C reference runners and compares their
output against the committed vectors; the contract is in
`test/conformance/README.md`. Invoke it **from `test/conformance/`** (the
`gen/*.sources` use paths relative to that directory).

```sh
cd test/conformance
export CONFORMANCE_EXTRA_CFLAGS="-I$SIMDE -I$JANSSON_PFX/include -L$JANSSON_PFX/lib \
  $(pkg-config --cflags glib-2.0 gio-2.0)"

# the CI subset (test/conformance/ci-areas.txt) — needs only the conformance subset above:
status=0
for area in $(grep -vE '^[[:space:]]*(#|$)' ci-areas.txt); do
  (./run.sh check "$area") || status=1
done

# one area / all 60 areas (all-60 needs the extras above):
./run.sh check calldata
./run.sh check

# the Rust swap: builds target/release/libobs_ffi.a
# (cargo build -p obs-ffi --release --features c-swap) first, then checks
# with the ported C sources replaced by the Rust staticlib:
./run.sh swap signal
./run.sh swap
```

Notes:

- `CONFORMANCE_EXTRA_CFLAGS` carries the pinned simde/jansson and the glib
  includes the `utilrest` area needs. CI hardcodes the x86_64 glib include
  paths; `pkg-config --cflags glib-2.0 gio-2.0` is the same on any
  architecture.
- `run.sh` exports `CONFORMANCE_TMPDIR` (its own build directory) for the
  runners. If you invoke a prebuilt runner binary directly, set
  `CONFORMANCE_TMPDIR` yourself — the runners fall back to the CWD and write
  script temp files there (a known stray-artefact source).
- The build directory defaults to `mktemp -d` under `/tmp`. Where `/tmp` is a
  small tmpfs, point `CONFORMANCE_BUILD_DIR` at a larger filesystem (CI uses
  `$RUNNER_TEMP`).
- **aarch64:** expect the known aarch64-only local failures listed in the
  `ci-areas.txt` comments (`helpers/u128-defect-div0`, `lexer/03-strref-cmp`,
  `platform/06-07-utf8-encode`, `obsdata/01-scalars`,
  `utilrest/pipe_read`) — they pass on the x86_64 CI runner. They are
  reference/platform quirks, not doc or porting failures.

## Rust workspace

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo build --workspace
cargo test --workspace
```

(matches the `lint` and `test` jobs in `.github/workflows/rust.yml`; CI runs
the tests with `cargo nextest run --workspace --profile ci`, nextest 0.9.151 —
plain `cargo test` is the equivalent without the extra tool.)

## Building the pinned OBS (optional)

Only if you want to build the C reference itself (full frontend + plugins),
e.g. to regenerate vectors or inspect the app. On top of the packages above:

```sh
git -C ../obs-studio submodule update --init --recursive   # obs-browser, obs-websocket
cd ../obs-studio
cmake --preset ubuntu \
  -DSIMDe_INCLUDE_DIR="$SIMDE" \
  -DENABLE_NVENC=OFF -DENABLE_VLC=OFF \
  [-DENABLE_QSV11=OFF]                # x86_64 only; aarch64 skips the module
cmake --build --preset ubuntu
```

- `cmake --preset ubuntu` is OBS's own Linux preset (`CMakePresets.json`):
  Ninja generator, and `ENABLE_AJA: false` / `ENABLE_WEBRTC: false` already
  set. `ninja-build` is in the package list for its generator.
- `-DENABLE_NVENC=OFF` (NVIDIA FFnvcodec; ON by default), `-DENABLE_VLC=OFF`
  (libvlc; ON by default), `-DENABLE_QSV11=OFF` (oneVPL; ON by default on
  x86_64) — a clean machine does not have those SDKs.
- The browser plugin is OFF by default (`ENABLE_BROWSER: OFF` in
  obs-browser); enabling it needs a CEF 95 distribution: set
  `-DENABLE_BROWSER=ON` and `CEF_ROOT_DIR`, or use the preset's
  `dependencies` fetcher, which downloads the prebuilt CEF for the
  architecture.
- Distro jansson is fine for the full build — the 2.15.1 pin is a
  conformance-suite requirement (S-014 §6.2). To build the reference with
  the same jansson the conformance vectors were generated with, add
  `-C CMAKE_PREFIX_PATH=$JANSSON_PFX`.
- With the D3 patch applied, `-DOBS_ENABLE_RUST=ON` swaps the ported leaf
  modules to the Rust staticlib (see `test/conformance/nightly.sh` for the
  both-modes recipe).

### Headless smoke (test/headless)

The end-to-end capture proof (E19, WP-51) — a display-less host that
records a 5 s MKV through the real muxer/encoders and validates it with
`ffprobe`. The full OBS build above is the substrate; the smoke drives the
same targets (`libobs`, `libobs-opengl`, `obs-ffmpeg`, `obs-x264`,
`image-source`, `text-freetype2`, `obs-ffmpeg-mux`) through its own
script:

```sh
OBS=../obs-studio OUT=/tmp/e19/out/c    bash test/headless/build.sh c
OBS=../obs-studio OUT=/tmp/e19/out/rust bash test/headless/build.sh rust
```

- **FFmpeg 8 from source** is the one hard requirement the preset recipe
  above leaves implicit (libobs hard-requires FFmpeg 8.0; the distro FFmpeg
  is 7.x, and no linux obs-deps prebuilt exists). `build.sh` builds a
  pinned `n8.1.4` prefix into `$OUT/ffmpeg-pfx` when `FFMPEG_PREFIX` is
  unset — **shared, not static, on aarch64** (FFmpeg assembles its aarch64
  `.S` files with plain `as`, no `-fPIC`; a static-into-shared link breaks
  on `ADR_PREL_PG_HI21` relocations — x86_64 is unaffected), GPL for the
  native `ffmpeg_aac` encoder. The smoke run carries the prefix `lib/` on
  `LD_LIBRARY_PATH`.
- `rust` mode builds a plain-file copy of the pinned checkout (no `.git`),
  applies `test/conformance/obs-enable-rust.patch` to it, and links
  `target/release/libobs_ffi.a` (`cargo build -p obs-ffi --release --features c-swap,obs-rust-swap` — `obs-rust-swap` keeps the
  `abi_platform_nix` bridge out: this build keeps `platform-nix.c` compiled and the bridge's C-named `os_*` exports would
  collide with it; the conformance builds use plain `c-swap`) with `-DOBS_ENABLE_RUST=ON`. The pinned checkout is
  never modified. Note the rust link pulls the Rust port of
  `shared/file-updater` into `libobs`, which carries libcurl refs — the
  swap patch links `CURL::libcurl` into libobs when `OBS_ENABLE_RUST=ON`
  (the same target `shared/file-updater` itself uses).
- Teardown ordering (canvas `SCENE_REF`, deferred-destroy drain, encoder
  release order) is documented in `test/headless/README.md` — it is a
  33.0.1 landmine, not a smoke detail.
- CI: `.github/workflows/headless.yml` (path-gated, rust mode only, under
  `xvfb-run` on `ubuntu-latest`); the Windows/macOS equivalents are
  documented in the workflow header (run the host directly).

## Verification status

- **Host-verified (2026-12-05, Debian 13 trixie, aarch64):** pinned simde
  and jansson built from source; `run.sh check` over all 26 CI areas — 456
  ok, 7 skip, 4 FAIL, all 4 in the documented aarch64-known set above (0 on
  x86_64).
- **Rust gates (same host and date):** `cargo fmt --all --check`,
  `cargo clippy --workspace --all-targets -- -D warnings`,
  `cargo build --workspace` and `cargo test --workspace` (681 passed,
  0 failed) — all ok; exact outputs in the E17S1 ODD entry.
- **Outstanding verification (named):** the clean-container build — the
  E17S1 done-when. The dev host has no docker, so this was not executed
  here; the CI conformance job (fresh x86_64 VM on every PR) covers the
  conformance subset of this doc in the meantime.
- **Windows/macOS sections (E17S2, 2026-12-06): derived from source, not
  executed.** Both sections derive from the pinned 33.0.1 tree and its build
  material — `CMakePresets.json` (the `windows-x64` / `windows-arm64` /
  `macos` presets; dependency versions 2026-10-23 / 7871 with SHA-256
  hashes), `cmake/windows/compilerconfig.cmake` (Windows SDK ≥ 10.0.20348
  hard failure), `cmake/windows/buildspec.cmake` +
  `cmake/common/buildspec_common.cmake` (prebuilt obs-deps / Qt6 / CEF
  auto-download into `.deps/`), `cmake/macos/compilerconfig.cmake` (Xcode
  generator required; SDK / Xcode ≥ 26.5 hard failures),
  `cmake/macos/defaults.cmake` (ad-hoc codesigning default; Homebrew prefixes
  ignored) and `cmake/macos/buildspec.cmake` (quarantine strip) — plus OBS's
  own CI material (`.github/scripts/Build-Windows.ps1` + `.Wingetfile`,
  `.build.zsh` + `.Brewfile` + `check_macos`,
  `.github/workflows/build-project.yaml`: `windows-2025-vs2026` / `macos-26`
  runners, Xcode 26.5). No Windows or macOS exists on the dev host, so none
  of it was run.
- **Outstanding verification (named, E17S2 done-when):** the fresh-VM tests —
  a clean Windows VM (VS 2026 / Build Tools 2026) and a clean macOS VM
  (Xcode 26.5) running the two sections' procedures end to end (pinned OBS
  build + Rust gates). In the meantime the CI `test` job (fresh
  `windows-latest` / `macos-latest` VM on every PR) covers the Rust-side gates
  of both sections; the C conformance suite stays `ubuntu-latest`-only.

## Windows

Building this repo on Windows is the same three things as on Linux — with one
difference: the C reference part of the conformance suite does not run here
(POSIX-only, see the Conformance subsection below). The day-to-day gates are
the Rust workspace (CI: `test (windows-latest)`), plus an optional build of
the pinned OBS Studio itself.

**Verified:** nothing has been executed on Windows — the dev host is Debian
Linux with no Windows and no VMs. This section is derived from the pinned
33.0.1 tree and OBS's own build scripts (sources under [Verification
status](#verification-status)); the fresh-VM test is the open step.

### Prerequisites

- `git`
- **Visual Studio 2026 or Build Tools 2026**, “Desktop development with C++”
  workload (MSVC compiler + Windows SDK ≥ 10.0.20348 — the pinned tree
  hard-fails below that, `cmake/windows/compilerconfig.cmake`; the pinned
  `windows-x64` preset configures with SDK 10.0.26100.0). OBS's own CI builds
  on the `windows-2025-vs2026` runner with exactly this preinstalled.
- `cmake` ≥ 3.28 and **7-Zip** — the two packages OBS's own CI installs via
  winget (the pinned tree's `.github/scripts/.Wingetfile` lists nothing
  else): `winget install --silent cmake` + `winget install --silent 7zip.7zip`.
- PowerShell 7.2+, only if you use OBS's `Build-Windows.ps1` build script.
- Rust via `rustup`. `rust-toolchain.toml` pins `stable` with the `rustfmt`
  and `clippy` components (ADR 0005 rule 2: MSRV = latest stable); the first
  `cargo` invocation in the repo installs it automatically.

### Dependencies: prebuilt obs-deps (no vcpkg)

The subtask's “vcpkg or prebuilt deps” question resolves to **prebuilt
deps**: the pinned 33.0.1 tree contains no vcpkg reference at all. Every
third-party C/C++ library ships as `obs-deps` prebuilt archives
(obsproject/obs-deps), which CMake **downloads automatically at configure
time** into `<obs-studio>/.deps/` — there is no manual dependency-install
step. The pinned tree's `CMakePresets.json` (`dependencies` preset) pins:

| Archive (extracted under `.deps/`)    | Pinned     | Notes                                                                                                       |
| ------------------------------------- | ---------- | ----------------------------------------------------------------------------------------------------------- |
| `windows-deps-2026-10-23-x64.zip`     | 2026-10-23 | All third-party C/C++ libraries (FFmpeg, x264, jansson, simde, …)                                           |
| `windows-deps-qt6-2026-10-23-x64.zip` | 2026-10-23 | Qt 6 (frontend)                                                                                             |
| `cef_binary_7871_windows_x64.zip`     | 7871       | Only when `ENABLE_BROWSER` is ON (the pinned Windows presets set it true); skip with `-DENABLE_BROWSER=OFF` |

Each download is SHA-256 checked against the hashes in `CMakePresets.json`,
and CMake appends the extracted prefixes to `CMAKE_PREFIX_PATH`
(`cmake/common/buildspec_common.cmake`), so the `cmake/finders/` modules pick
them up. (The Win32/x86 path in `cmake/windows/buildspec.cmake` fetches the
prebuilt deps only — the pinned presets target x64 and arm64.)

### Getting the pinned OBS reference

Same commands as the Linux section (clone, `git checkout 33.0.1`, apply
`test/conformance/obs-enable-rust.patch`). `tools/link-obs-source.sh` is bash
— run it in Git Bash (it creates symlinks; Windows Developer Mode enables
them). The Rust workspace gates below do **not** need the OBS checkout; only
the C-side steps (conformance, header diff) do.

### Conformance

Plainly stated: **the C conformance build does not run on Windows in this
repo.** The CI conformance job runs on `ubuntu-latest` only; `run.sh` is a
bash script that compiles the POSIX reference sources (e.g.
`libobs/util/threading-posix.c`), and the committed vectors' assumptions are
stated as a “POSIX build of the reference (Linux)”
(`test/conformance/README.md`). There is no Windows recipe to document — the
Rust-side gates below are what CI runs on `windows-latest`.

### Rust workspace

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo build --workspace
cargo test --workspace
```

The fmt/clippy lines are the `lint` job's commands (OS-independent); the test
run is what CI's `test (windows-latest)` job does — with nextest 0.9.151,
`cargo nextest run --workspace --profile ci` (the `ci` profile only disables
fail-fast and writes the junit artifact; plain `cargo test` is equivalent).

### Building the pinned OBS (optional)

```sh
git -C ../obs-studio submodule update --init --recursive   # obs-browser, obs-websocket, libdshowcapture
cd ../obs-studio
cmake --preset windows-x64
cmake --build --preset windows-x64 --config RelWithDebInfo --parallel
```

- `windows-x64` is OBS's own preset (`CMakePresets.json`): “Visual Studio 18
  2026” generator, SDK 10.0.26100.0, `ENABLE_BROWSER: true`. The first
  configure downloads the archives above (one-time, hash-checked); later
  configures skip when the hashes match. The submodules are hard-required:
  `plugins/CMakeLists.txt` fails configure without `obs-browser` /
  `obs-websocket`, and the Windows-only `win-dshow` plugin links
  `libdshowcapture`.
- `windows-arm64` is the arm64 counterpart (with `ENABLE_AJA`,
  `ENABLE_SCRIPTING` and `ENABLE_VST` off).
- OBS's own CI uses the `windows-ci-*` preset variants (adds
  `CMAKE_COMPILE_WARNING_AS_ERROR`).
- With the D3 patch applied, `-DOBS_ENABLE_RUST=ON` swaps the ported leaf
  modules to the Rust staticlib (same note as the Linux section).

## macOS

Building this repo on macOS is the same three things as on Linux — with the
same difference as Windows: the C reference part of the conformance suite
does not run here (POSIX-only, see the Conformance subsection below). The
day-to-day gates are the Rust workspace (CI: `test (macos-latest)`), plus an
optional build of the pinned OBS Studio itself.

**Verified:** nothing has been executed on macOS — the dev host is Debian
Linux with no macOS and no VMs. (Same derivation story as the Windows
section; sources under [Verification status](#verification-status),
fresh-VM test open.)

### Prerequisites

- **macOS ≥ 26.0** and **Xcode 26.5** — the pinned tree hard-fails below the
  macOS 26.5 SDK / Xcode 26.5 (`cmake/macos/compilerconfig.cmake`) and
  requires the Xcode generator (same file). OBS's own CI builds on `macos-26`
  runners with `xcode-select` pointed at Xcode 26.5.
- `cmake` ≥ 3.28 and `git` — the Homebrew packages OBS's own CI installs
  (`brew install cmake git`; `.github/scripts/.Brewfile` also lists `jq` and
  `xcbeautify`, CI log-tooling extras, not needed for a local build).
- Rust via `rustup`. (Same `rust-toolchain.toml` note as the other sections.)

**Homebrew is for tools only — no libraries.**
`cmake/macos/defaults.cmake` explicitly ignores Homebrew prefixes for
dependency detection (`CMAKE_IGNORE_PREFIX_PATH /opt/homebrew /usr/local`);
every C dependency comes from the prebuilt obs-deps below.

### Dependencies: prebuilt obs-deps

Same mechanism as Windows (same `CMakePresets.json` `dependencies` preset:
auto-download at configure time into `<obs-studio>/.deps/`, SHA-256 checked,
extracted prefixes appended to `CMAKE_PREFIX_PATH`):

| Archive (extracted under `.deps/`)                         | Pinned     | Notes                                                                                                                     |
| ---------------------------------------------------------- | ---------- | ------------------------------------------------------------------------------------------------------------------------- |
| `macos-deps-2026-10-23-universal.tar.xz`                   | 2026-10-23 | All third-party C/C++ libraries, universal (arm64 + x86_64) — incl. the Sparkle updater framework                         |
| `macos-deps-qt6-2026-10-23-universal.tar.xz`               | 2026-10-23 | Qt 6 (frontend)                                                                                                           |
| `cef_binary_7871_macos_arm64.tar.xz` / `..._x86_64.tar.xz` | 7871       | One per architecture, only when `ENABLE_BROWSER` is ON (the pinned preset sets it true); skip with `-DENABLE_BROWSER=OFF` |

CMake also strips the macOS quarantine xattrs from the extracted deps
automatically (`cmake/macos/buildspec.cmake`).

### Getting the pinned OBS reference

Same commands as the Linux section (clone, `git checkout 33.0.1`, apply
`test/conformance/obs-enable-rust.patch`, `tools/link-obs-source.sh`) — native
bash, no caveats. The Rust workspace gates below do **not** need the OBS
checkout; only the C-side steps (conformance, header diff) do.

### Conformance

Plainly stated: **the C conformance build does not run on macOS in this
repo** — same reasons as Windows (CI `ubuntu-latest` only; POSIX reference
sources; “POSIX build of the reference (Linux)” vectors). The Rust-side gates
below are what CI runs on `macos-latest`.

### Rust workspace

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo build --workspace
cargo test --workspace
```

The fmt/clippy lines are the `lint` job's commands (OS-independent); the test
run is what CI's `test (macos-latest)` job does — with nextest 0.9.151,
`cargo nextest run --workspace --profile ci` (the `ci` profile only disables
fail-fast and writes the junit artifact; plain `cargo test` is equivalent).

### Building the pinned OBS (optional)

```sh
git -C ../obs-studio submodule update --init --recursive   # obs-browser, obs-websocket
cd ../obs-studio
cmake --preset macos -DCMAKE_OSX_ARCHITECTURES=arm64
cmake --build build_macos --config RelWithDebInfo
```

- `macos` is OBS's own preset (`CMakePresets.json`): Xcode generator,
  deployment target 13.0, `ENABLE_BROWSER: true`. Single-architecture builds
  only — pass `-DCMAKE_OSX_ARCHITECTURES=arm64` or `x86_64` (OBS's CI is a
  two-architecture matrix; the universal deps archives cover both). The
  resulting app runs on macOS 13+; the *build* needs the 26.x host above.
- Code signing: local builds are ad-hoc signed by default
  (`OBS_CODESIGN_IDENTITY` defaults to `-`, `cmake/macos/defaults.cmake`);
  Developer ID / provisioning profile only for signing and distribution, via
  the preset's `CODESIGN_IDENT` / `CODESIGN_TEAM` / `PROVISIONING_PROFILE`
  env vars.
- The build enables Swift (`enable_language(Swift)` in
  `cmake/macos/compilerconfig.cmake`) — that comes with Xcode.
- With the D3 patch applied, `-DOBS_ENABLE_RUST=ON` swaps the ported leaf
  modules to the Rust staticlib (same note as the Linux section).

OBS's own CI uses the `macos-ci` preset variant and drives `xcodebuild`
directly from `build_macos` (`cmake --build` is the equivalent wrapper):

```sh
xcodebuild -project obs-studio.xcodeproj -target obs-studio \
  -configuration RelWithDebInfo build
```
