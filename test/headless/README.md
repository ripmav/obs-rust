# Headless smoke (E19, WP-51, P0-16)

The first end-to-end proof that a (possibly Rust-swapped) libobs build
**captures**: null-display startup (GL under `xvfb`/llvmpipe), a colour +
freetype-text scene as the video output, ~5 s of MKV through the
`ffmpeg_muxer` (x264 CRF + AAC), clean shutdown, then `ffprobe` validation.

## Layout

| File             | Role                                                                                                                                 |
| ---------------- | ------------------------------------------------------------------------------------------------------------------------------------ |
| `main.c`         | the smoke host (`obs_startup` → scene → record → teardown; 33.0.1 API, see the header notes)                                         |
| `CMakeLists.txt` | builds the host against an OBS build tree and places it in the rundir `bin/` (libobs data layout)                                    |
| `build.sh`       | one script, two modes: `c` (all-C) and `rust` (swap: patched copy of the pinned tree + `libobs_ffi.a`)                               |
| `validate.py`    | the four checks (stdlib + `ffprobe`): duration 4.5–5.5 s, one h264 1280×720 video stream, one audio stream, non-black mid-file frame |

## Run

```sh
# host requirements: the BUILDING.md full-build apt set + xvfb + ffmpeg
# (ffprobe) + FFmpeg 8 (libobs hard-requires 8.0; the distro FFmpeg is 7.x)
OBS=/path/to/obs-studio-33.0.1 OUT=/tmp/e19/out/c  bash build.sh c
OBS=/path/to/obs-studio-33.0.1 OUT=/tmp/e19/out/rust bash build.sh rust
```

Environment: `OBS` (pinned checkout, default the repo's `obs-studio` link),
`OUT` (default `out/<mode>`, gitignored), `FFMPEG_PREFIX` (FFmpeg ≥ 8 prefix,
default: built from source at the pinned `n8.1.4` into `$OUT/ffmpeg-pfx`),
`SIMDE` (pinned source root), `JANSSON` (optional prefix), `SECONDS_RUN`
(default 5).

`rust` mode builds a **copy** of the pinned tree (plain-file copy via
`tar`, excluding `.git`), applies `test/conformance/obs-enable-rust.patch`
to it, and passes
`-DOBS_ENABLE_RUST=ON -DOBS_RUST_FFI_LIB=<repo>/target/release/libobs_ffi.a`
(built via `cargo build -p obs-ffi --release --features c-swap,obs-rust-swap`
when missing — `obs-rust-swap` keeps the `abi_platform_nix` bridge out of
this build: it keeps `platform-nix.c` compiled and the bridge's C-named
`os_*` exports would collide with it; the conformance builds use plain
`c-swap` and keep the bridge).
The pinned checkout is never modified.

## CI

`.github/workflows/headless.yml` — path-gated (smoke files, `crates/**`, the
swap patch), runs **rust mode only** under `xvfb-run` on `ubuntu-latest`
(C-vs-Rust at the lib level is already the conformance job's job). Reuses the
WP-27 checkout pattern: `actions/checkout` obsproject/obs-studio @ 33.0.1 +
`tools/link-obs-source.sh` + pinned simde/jansson. Windows/macOS equivalents
are documented in the workflow header (run the host directly — no display
server required).

## Notes (33.0.1 API — verified against the tree, not memory)

- The scene is bound to the main canvas channel 0 with
  `obs_set_output_source(0, …)` (the frontend's `TestMode` pattern).
- The graphics module is a plain path: `gs_create()` `os_dlopen()`s
  `ovi.graphics_module`; the rundir copy carries the pinned SONAME
  (`libobs-opengl.so.30`), not the unversioned name.
- The main canvas (PROGRAM flags) **holds a strong ref to every scene on it**
  (`SCENE_REF`) — teardown must call `obs_canvas_scene_remove()` or the
  scene's refcount never reaches 0 and nothing is destroyed.
- Teardown order matters: source destroys are deferred onto one destroy
  task thread, and `obs_wait_for_destroy_queue()` only empties the queue up
  to its FIFO wait sentinel — destroys spawned by a running destroy (the
  scene's children) enqueue behind the sentinel and survive a single drain.
  The destroy chain is two levels deep (scene → children) and
  `obs_shutdown` performs exactly one drain (its first statement) before
  `free_module` runs `obs_module_unload` (for text-freetype2:
  `FT_Done_FreeType`), so a child destroy left pending would run on the
  destroy task thread after the plugin is unloaded — the text source would
  die in `FT_Done_Face`. The host therefore destroys the sources and drains
  twice (drain 1 runs the scene's destroy, drain 2 the children), then
  releases the encoders and lets `obs_shutdown` run its own drain on the
  now-empty queue. (Releasing the last video encoder does not stop the
  video thread — in 33.0.1 only `obs_shutdown`/`obs_reset_video` call
  `stop_video` — the destroy queue stays live for all of this.)
- The muxer spawns the `obs-ffmpeg-mux` helper binary from the exe dir —
  it must be built (build.sh target list) and lands in the rundir `bin/`.
- `obs.h` pulls SIMDe headers (`util/sse-intrin.h` → `<simde/...>`) — the
  host's CMakeLists takes `-DSIMDE_INCLUDE_DIR` (build.sh passes it); do
  not rely on a system simde include.
- CMake 4.x `find_path`/`find_library` miss the first entry of a
  multi-entry `CMAKE_PREFIX_PATH` (repro on 4.4.5/4.5.0, any second
  entry breaks the first search) — build.sh therefore passes only the
  FFmpeg prefix there and reaches the pinned jansson through
  `PKG_CONFIG_PATH`.
