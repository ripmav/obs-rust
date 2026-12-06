# Building on Linux

Linux build documentation for this repository (E17S1 / P0-12.1). `## Windows`
and `## macOS` land with E17S2 (P0-12.2).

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

## Windows

Coming in E17S2 (P0-12.2).

## macOS

Coming in E17S2 (P0-12.2).
