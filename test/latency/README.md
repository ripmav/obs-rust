# Latency harness (P2-27) — the A/V-offset measurement

The P2-27 harness: measures the audio/video offset in sync-pair recordings
of both builds (the C build and the Rust-swap build) and gates the delta at
0 ms at defaults (P2-27.3). The recording side is the soak host's `sync`
scene (`test/soak/run-soak.sh --scene sync` — the sync-pair sources come
from the `test-input` module); this directory carries the measurement and
this runbook.

**Status: the harness is delivered; the measurement is the user's.** The
detector mechanics are fixture-verified on this host (below); the real
OBS recordings need the full OBS build, which this host did not perform.

## Layout

| File                   | Role                                                              |
| ---------------------- | ----------------------------------------------------------------- |
| `measure-av-offset.py` | the measurement: flash frame + beep onset → offset → delta → gate |

## P2-27.1 — the signal sources (verified, not rebuilt)

The flash+beep sources pre-exist in this repo and in the pinned tree,
byte-identical (verified on the host with a file diff — not rebuilt):

- `test/test-input/sync-pair-vid.c` — `sync_video`: draws the canvas white
  on odd seconds, black on even (`whitelist_time`: `sec % 2 == 1`).
- `test/test-input/sync-pair-aud.c` — `sync_audio`: a 261.63 Hz (middle C)
  tone at 0.5 amplitude on the same odd seconds, timestamped from the
  video frame clock.
- both are listed in `test/test-input/CMakeLists.txt` and registered by
  `test/test-input/test-input.c` (`obs_register_source(&sync_video)` /
  `(&sync_audio)`); the module builds behind
  `-DENABLE_TEST_INPUT=ON` (default OFF) — `test/soak/run-soak.sh` passes
  it in BOTH modes and builds the `test-input` target, so the sources are
  one flag away in every build the harness produces.

The soak host's `--scene sync` composes them: `sync_video` scaled 60× (the
32×32 source fills the 1920-wide canvas — the whole frame flashes, giving
the detector maximum contrast) + `sync_audio` on the stereo mixer, recorded
1080p60 through the same x264/AAC/6-track config as the soak (so the
measurement sees the real pipeline, not a stripped one).

## Run

```sh
# record the sync scene on BOTH builds (~15 s = several flash/beep cycles)
OBS=/path/to/obs-studio bash ../soak/run-soak.sh c    --duration 15s --scene sync --out out/lat-c
OBS=/path/to/obs-studio bash ../soak/run-soak.sh rust --duration 15s --scene sync --out out/lat-rust

# measure: each recording's offset, the delta, the P2-27.3 gate
python3 measure-av-offset.py \
    ../soak/out/soak/lat-c/recordings/soak-sync-15s-<stamp>.mkv \
    ../soak/out/soak/lat-rust/recordings/soak-sync-15s-<stamp>.mkv
```

The gate: `|delta| <= --tolerance-ms` (default `0.0` — strict, the
P2-27.3 "delta = 0 ms at defaults"). Exit 0 = pass, 1 = gate failed, 2 =
bad input (no flash / no beep found — wrong scene or too short a recording).
A non-zero delta on identical pipelines is a measurement edge — re-run both
recordings before believing it (the container timestamps should be
bit-identical between two runs of the same build; the delta test then
becomes exact, and only a C-vs-Rust pipeline difference moves it).

## The method (documented, with its precision)

Per recording (`measure-av-offset.py`):

- **Flash frame (video)**: `ffmpeg -vf signalstats,metadata=print` — the
  first frame whose `YAVG` (mean luma, 0–255) reaches `--video-threshold`
  (default 128: between the limited-range black ~16 and white ~235; the
  full-canvas flash lands at ~235) is the flash; its `pts_time` is the
  flash time. The count of frames above the threshold is reported as a
  sanity check — the sync pattern flashes every 2 s, so a 15 s recording
  should show ~7; a count of 1 means the encoder softened the flash (lower
  the threshold and re-run).
- **Beep onset (audio)**: `ffmpeg` decodes the first audio track to mono
  s16le @ 48 kHz; the first `--window-ms` (default 5) window whose RMS
  reaches `--audio-threshold` (default 0.05 of full scale — the sync beep
  is ~0.35 RMS, encoded silence is ~0) is the onset. The stream's
  `ffprobe start_time` (AAC priming, typically ~-0.021 s) is ADDED to the
  window time — verified on the fixture: with the correction the onset
  lands within 1 ms of the injected tone start, without it ~1 AAC frame
  (20 ms) late.
- **Offset**: `offset_ms = (t_flash - t_beep) * 1000` (negative = flash
  earlier). **Delta**: second recording minus first; the gate reads the
  delta, not the absolute offsets.

Precision caveats (they cancel in the delta, they do not hide): the video
side quantises to frame periods (16.7 ms at 60 fps), the audio side to the
RMS window (5 ms) plus the AAC encoder's ~1-frame onset smear. The
ABSOLUTE offsets therefore carry ~±20 ms of quantisation; two runs of the
SAME pipeline quantise identically, so their delta is exact — which is why
the gate is on the delta.

One known startup race is the exception — the pinned sync-pair sources
(`test/test-input/sync-pair-{vid,aud}.c`, upstream, not modified here)
compute the odd-second schedule as `(ts - starting_time) / interval` in
uint64, with `starting_time` set by `sync_video`'s FIRST render. A 10 ms
audio batch straddling that render can carry `ts` earlier than
`starting_time`, wrapping the subtraction to a huge count and beeping on
the wrong parity — a stray beep at t≈0–20 ms (~0.5% of runs; loud, and
self-mitigating — only the first batch is affected). Signature: an
implausible +1 s absolute offset (onset at t≈0 against the first flash at
t≈1 s), or a beep-only recording. If it lands on only one of the two
recordings the delta gate fails spuriously — re-run that recording (same
pipeline, same command — the Run section's re-run guidance applies) before
believing the delta.

## Recording the result (P2-27.2/.3)

Commit the measurement output as the report: paste the two
`P2-27 A/V offset —` blocks + the `delta` + `gate` lines into the P2-27.2
subtask note (the Done-when "A/V offset measured on both builds"), and the
gate verdict into P2-27.3 ("delta = 0 ms at defaults, reported"). Record
the recording stamps + the exact command lines with them — a delta is only
meaningless without the two inputs it came from.

## Self-checks this harness carries (host-verified)

- `measure-av-offset.py --self-test` — generates three synthetic fixtures
  with ffmpeg (64×64@30 black video, one white frame at t=3.0 via drawbox;
  261.63 Hz tone via `sine` + `adelay`; AAC 48 kHz — the shape the real
  recording has) and proves: the known-offset fixture recovers the injected
  offset within 40 ms; the no-flash fixture errors cleanly (exit 2); the
  same-file delta is exactly 0.0 (gate PASS); a 50 ms tone shift moves the
  delta by -50.0 ± 15 ms (gate FAIL at the default tolerance, PASS at
  100 ms). Seven checks, deterministic, no fixture binaries in the repo.
- On this host the self-test passes 7/7 and the two-file report path was
  exercised end-to-end (delta -50.0 ms for an injected 50 ms shift; gate
  FAIL → exit 1, tolerance → PASS → exit 0).
- NOT verified here: the real OBS sync-scene recording (the full OBS build
  is the user's — see Status above). The fixture proves the detector
  mechanics (thresholds, stream-start correction, window math, gate); the
  user's run proves the scene composition.
