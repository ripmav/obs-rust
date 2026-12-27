# Soak harness (P2-26) — the 24 h headless record

The P2-26 harness: a long unattended headless OBS recording (1080p60, x264,
six audio tracks) with per-minute process metrics to CSV, plus the compare
step that turns the C-run and Rust-run CSVs into the P2-26.3 gate report.
Built on the `test/headless/` smoke infrastructure — `run-soak.sh` mirrors
`test/headless/build.sh` step for step (same FFmpeg 8 source build, same
pinned SIMDe, same rust-mode patched-tree copy, same xvfb run) and adds the
soak host (`soak-host.c`, a sibling of the smoke's `main.c` — same startup,
same teardown order, see `test/headless/README.md` for the API notes that
apply verbatim) and the `test-input` module target (the sync scene's
sources, also built for the P2-27 latency recording — see
`test/latency/README.md`).

**Status: the harness is delivered; the runs are the user's.** The first
real run needs the full OBS build (FFmpeg 8 from source — tens of minutes),
which this host did not perform; run the `--duration 5m` smoke mode first
(see below), then the 24 h run.

## Layout

| File             | Role                                                                                        |
| ---------------- | ------------------------------------------------------------------------------------------- |
| `run-soak.sh`    | build-or-reuse the OBS build (modes `c` / `rust`), run the host, validate the artifacts     |
| `soak-host.c`    | the record host: 1080p60 scene, 6 audio encoders, per-minute metrics CSV, graceful shutdown |
| `CMakeLists.txt` | builds the host against an OBS build tree (mirrors `test/headless/CMakeLists.txt`)          |
| `compare.py`     | the P2-26.3 compare: two metrics CSVs → RSS-growth + dropped-frames gates, report           |
| `.gitignore`     | `out/` (build trees + recordings)                                                           |

## Prerequisites

The `test/headless/` set: the BUILDING.md full-build apt set + `xvfb` +
`ffmpeg`/`ffprobe` (for the post-run validation — the distro 7.x is fine
for probing; libobs itself uses the FFmpeg 8 that `run-soak.sh` builds from
source at the pinned `n8.1.4` into `$OUT/ffmpeg-pfx`, rebuilt only when the
prefix is absent). A pinned `obs-studio` checkout (default resolution: the
repo's `obs-studio` link, else `../obs-studio`; override with `OBS=...`).
SIMDe is cloned at the CI pin when not found. Disk: the build tree + FFmpeg
prefix are a few GB per mode — share one `FFMPEG_PREFIX` between the two
modes if space is tight (`FFMPEG_PREFIX=... bash run-soak.sh rust`).

## Run

```sh
# pre-flight: the 5-minute smoke mode, both builds (the first thing a new
# host should pass — mechanics, encoder, muxer, CSV, validation)
OBS=/path/to/obs-studio bash run-soak.sh c    --duration 5m
OBS=/path/to/obs-studio bash run-soak.sh rust --duration 5m

# the P2-26.1 run: 24 h, unattended (wrap in nohup/tmux — the script runs
# the host in the foreground; the host handles SIGINT/SIGTERM gracefully:
# it stops the muxer synchronously, flushing the container, so an
# interrupted run still leaves a playable file + its CSV rows)
OBS=/path/to/obs-studio bash run-soak.sh c    --duration 24h
OBS=/path/to/obs-studio bash run-soak.sh rust --duration 24h

# the P2-26.3 compare (once both CSVs exist):
python3 compare.py out/soak/c/recordings/soak-clock-86400s-<stamp>.csv \
                  out/soak/rust/recordings/soak-clock-86400s-<stamp>.csv \
                  --markdown soak-comparison.md
```

Environment (same names/defaults as `test/headless/build.sh`): `OBS`,
`SIMDE`, `FFMPEG_PREFIX`, `JANSSON`, `CC`. Flags: `--duration` (`24h`
default; `5m`/`90s`/bare seconds), `--scene clock|sync` (default `clock`;
`sync` is the P2-27 latency recording — record ~15 s, not hours), `--out`
(default `out/soak/<mode>`, gitignored). `rust` mode builds
`target/release/libobs_ffi.a` when missing
(`cargo build -p obs-ffi --release --features c-swap,obs-rust-swap`).

## The OBS config, every choice and why

The user runs this unattended for 24 h — a wrong setting wastes a day, so
every choice below is deliberate and verified against the pinned 33.0.1
tree (not memory):

| Setting              | Value                                                              | Why                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                         |
| -------------------- | ------------------------------------------------------------------ | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Video                | 1920×1080@60, RGBA, OpenGL under xvfb                              | the P2-26 spec (1080p60); the smoke's display story (llvmpipe under `xvfb-run`)                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                             |
| Scene (`clock`)      | colour source + text clock, updated 1/s                            | the P2-26 spec needs sustained encode load: a static colour frame lets x264 go cold (near-zero per-frame work). The per-second text change keeps real pixels moving AND churns the swapped `obs-data`/text path once a second — the soak then exercises the swap under steady load, not just at startup                                                                                                                                                                                                                                                                                                                                                                                     |
| Scene sources        | `color_source` (image-source) + `text_ft2_source` (text-freetype2) | the smoke's two plugin sources — no new modules for the clock scene                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                         |
| Video encoder        | `obs_x264`, ultrafast, CRF 28, keyint 2 s                          | the smoke's exact settings, unchanged: the C-vs-Rust comparison must measure the libobs swap, not an encoder re-tune; ultrafast keeps the encode cheap enough that 60 fps never starves on modest hardware                                                                                                                                                                                                                                                                                                                                                                                                                                                                                  |
| Audio output         | 48 kHz stereo, no device                                           | the smoke pattern (`obs_reset_audio`, zero sources) — proven in CI to feed the muxer                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                        |
| Audio encoders       | SIX `ffmpeg_aac` @ 128 kbps, mixer indices 0–5, muxer tracks 0–5   | the frontend's 6-track recording wiring verbatim (`frontend/utility/SimpleOutput.cpp`: one encoder per selected track, `obs_output_set_audio_encoder(fileOutput, audioTrack[i], idx)`; `ffmpeg_muxer` carries `OBS_OUTPUT_MULTI_TRACK`, obs-ffmpeg-mux.c:866) — this is the "6 audio mixes" of the P2-26 spec, headless                                                                                                                                                                                                                                                                                                                                                                     |
| Audio content        | SILENT mixes                                                       | a headless build has no audio device and no audio sources. Every per-mix output path still runs: the audio-io thread mixes all six mixer buffers every block (audio-io.c `input_and_output` iterates `MAX_AUDIO_MIXES` unconditionally) and all six encoders encode. `test-input`'s sinewave source was considered for content and REJECTED: its thread timestamps batches from 0 (`test/test-input/test-sinewave.c` `ts = 0` + 10 ms increments), which the source-timing machinery (`libobs/obs-source.c` `source_output_audio_data`) would have to smooth or drop — unverified behaviour is not worth risking a 24 h run over; the gates (RSS, dropped frames) do not need audio content |
| Muxer                | `ffmpeg_muxer` → MKV                                               | the smoke's muxer; MKV survives an interrupted write better than MP4 (no final-index rewrite dependency)                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                    |
| Metrics interval     | 60 s                                                               | the P2-26.2 spec ("every minute")                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                           |
| Early-stop detection | output-not-active check after 2 s grace                            | an unattended run must not spin on a dead muxer for 23 h; an encoder/muxer error ends the run with exit 1                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                   |
| Shutdown             | SIGINT/SIGTERM → flag → synchronous `obs_output_stop`              | the container is flushed before the file is considered done; the CSV is flushed every row, so a killed run keeps its rows                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                   |

## The metrics CSV (P2-26.2)

One header + one row per interval, flushed every row:

```
elapsed_s,unix_ts,cpu_pct,rss_kb,threads,vid_rendered,vid_lagged,out_total,out_dropped,venc_encoded,aud0_encoded,...,aud5_encoded
```

- `cpu_pct` — process CPU (utime+stime from `/proc/self/stat`, delta over
  the interval; can exceed 100 on multicore). `-1` on the first row (no
  baseline yet).
- `rss_kb` / `threads` — `/proc/self/status` (`VmRSS`, `Threads`).
- `vid_rendered` / `vid_lagged` — `obs_get_total_frames` /
  `obs_get_lagged_frames` (render-side totals; `vid_lagged` is the
  render-side drop counter).
- `out_total` / `out_dropped` — `obs_output_get_total_frames` /
  `obs_output_get_frames_dropped` on the muxer (the encode-side counters —
  `out_dropped` is what the P2-26.3 gate reads).
- `venc_encoded`, `aud0..5_encoded` — `obs_encoder_get_encoded_frames` per
  encoder (a stalled encoder shows up as a flat column while the others
  grow).

## The compare step (P2-26.3)

`compare.py C.csv RUST.csv` evaluates the two gates on the **Rust** run,
with the C run as the reference:

- **G1 — RSS growth < 1 %/h**: least-squares slope of `rss_kb` over the
  post-warmup window (`--warmup-min`, default 5 — skips startup
  allocations), as a percent of the fitted RSS at the window start, per
  hour. Strict `<`.
- **G2 — dropped frames not worse**: the Rust run's total `out_dropped`
  delta `<=` the C run's, plus `--drop-tolerance` (default 0 — strict).

Exit 0 = both pass, 1 = a gate failed, 2 = bad input. `--markdown PATH`
writes the commit-ready P2-26.3 comparison report (commit that file when
the runs are done — the subtask's Done-when). `--self-test` runs the
synthetic-CSV self-check (flat / leaking / dropping / tolerance /
malformed — five scenarios, deterministic, no fixtures on disk).

## Artifacts + disk

Under `--out` (default `out/soak/<mode>`): `build/` (the OBS build tree +
rundir), `ffmpeg-pfx/` (FFmpeg 8), `ffmpeg-src/`, `simde/`, `host/` (the
soak host build), `recordings/soak-<scene>-<seconds>s-<stamp>.{mkv,csv}`.
The clock scene is mostly-static content — a 24 h CRF-28 ultrafast 1080p60
record lands in the low single-digit GB; check `df` before the run. The
post-run validation checks: exactly 1 h264 1920×1080 video stream + 6
audio streams, duration within max(2 %, 5 s) of the requested length, and
the CSV row count for a 60 s interval.

## Self-checks this harness carries (host-verified)

- `soak-host.c` compiles clean (`-Wall -Wextra`) against the pinned 33.0.1
  headers (the full build/run is the user's — see Status above).
- `compare.py --self-test` — five scenarios, including the two gate FAIL
  paths and the malformed-CSV exit 2.
- `run-soak.sh` — `bash -n` + `shellcheck` clean.
