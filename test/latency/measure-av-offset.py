#!/usr/bin/env python3
"""P2-27.2/.3 A/V-offset measurement for the sync-pair recordings.

From a recording that contains the test-input sync-pair sources
(test/test-input/sync-pair-vid.c — the canvas flashes white on odd
seconds — and sync-pair-aud.c — a 261.63 Hz beep on the same odd
seconds), this measures the A/V offset:

  video:  ffmpeg signalstats + metadata=print — the first frame whose
          YAVG (mean luma, 0-255) crosses --video-threshold (default 128:
          between the limited-range black ~16 and white ~235) is the flash
          frame; its pts_time is the flash time. The frame count above the
          threshold is reported as a sanity check (the sync pattern flashes
          every 2 s — a count of 1 in a multi-second recording means the
          encoder softened the flash; lower the threshold and re-run).
  audio:  ffmpeg decodes the first audio track to mono s16le @ 48 kHz; the
          first --window-ms (default 5) window whose RMS crosses
          --audio-threshold (default 0.05 of full scale — the sync beep is
          ~0.35 RMS, silence encodes to ~0) is the beep onset. The stream's
          ffprobe start_time (AAC priming, typically ~-0.021 s) is added —
          without it the onset reads ~1 AAC frame late (verified on the
          fixture: -1 ms error with, +20 ms without).

  offset_ms = (t_flash - t_beep) * 1000   (negative = flash earlier)

Run over BOTH builds' recordings (the C build and the Rust-swap build, same
scene/duration/encoder settings): the report gives each build's offset and
the delta; the P2-27.3 gate is delta = 0 ms at defaults (--tolerance-ms,
default 0.0 — strict). Both builds run the same pipeline, so identical
container timestamps make the delta exactly 0; any non-zero delta is a
pipeline difference (or a measurement edge — re-run to confirm).

Precision caveats (documented, not hidden): the video side quantises to
frame periods (16.7 ms at 60 fps), the audio side to the RMS window
(5 ms default) plus the AAC encoder's ~1-frame onset smear; the ABSOLUTE
offsets carry those quantisations, the DELTA between two runs of the same
pipeline does not (both sides cancel).

Usage:
  measure-av-offset.py REC1.mkv [REC2.mkv] [--video-threshold 128]
                       [--audio-threshold 0.05] [--window-ms 5]
                       [--tolerance-ms 0.0] [--self-test]

  one recording:  reports its offset.
  two recordings: reports both offsets + the delta + the gate verdict.

Exit:
  0 = (with two recordings) the gate passes, 1 = the gate failed,
  2 = bad input (no flash / no beep found, missing file, ffmpeg error).

Stdlib only + the ffmpeg/ffprobe CLIs (the environment provides them).
"""
import argparse
import array
import math
import os
import re
import shutil
import subprocess
import sys
import tempfile

PTS_TIME_RE = re.compile(r"pts_time:([0-9.]+)")
YAVG_RE = re.compile(r"lavfi\.signalstats\.YAVG=([0-9.]+)")


class MeasureError(Exception):
    pass


def fail(msg, code=2):
    print(f"measure-av-offset FAIL: {msg}", file=sys.stderr)
    sys.exit(code)


def run(cmd, binary=False):
    try:
        proc = subprocess.run(cmd, check=True, capture_output=True)
    except FileNotFoundError as e:
        raise MeasureError(f"{cmd[0]}: not found in PATH") from e
    except subprocess.CalledProcessError as e:
        err = e.stderr.decode("utf-8", "replace").strip().splitlines()
        raise MeasureError(f"{cmd[0]} failed: {err[-1] if err else e}") from e
    return proc.stdout if binary else proc.stdout.decode("utf-8", "replace")


def audio_stream_start(ffprobe, path):
    """The first audio stream's start_time (s); 0.0 when unset."""
    out = run([ffprobe, "-v", "error", "-select_streams", "a:0",
               "-show_entries", "stream=start_time", "-of", "csv=p=0", path])
    text = out.strip()
    if not text or text == "N/A":
        return 0.0
    try:
        return float(text)
    except ValueError as e:
        raise MeasureError(f"ffprobe start_time {text!r} is not a number") from e


def detect_flash(ffmpeg, path, threshold):
    """-> (t_flash_s, n_frames_above_threshold, n_frames_scanned)."""
    t_flash = None
    n_above = 0
    n_frames = 0
    current_pts = None
    out = run([ffmpeg, "-v", "error", "-i", path, "-map", "0:v:0",
               "-vf", "signalstats,metadata=print:file=-", "-f", "null", "-"])
    for line in out.splitlines():
        m = PTS_TIME_RE.search(line)
        if m:
            current_pts = float(m.group(1))
            n_frames += 1
            continue
        m = YAVG_RE.search(line)
        if m and current_pts is not None:
            if float(m.group(1)) >= threshold:
                n_above += 1
                if t_flash is None:
                    t_flash = current_pts
    if t_flash is None:
        raise MeasureError(f"{path}: no frame with YAVG >= {threshold} in {n_frames} "
                           f"frames (no flash found — is this a sync-pair recording?)")
    return t_flash, n_above, n_frames


def detect_beep(ffmpeg, ffprobe, path, threshold, window_ms):
    """-> (t_beep_s, stream_start_s, window_s)."""
    start = audio_stream_start(ffprobe, path)
    raw = run([ffmpeg, "-v", "error", "-i", path, "-map", "0:a:0",
               "-ac", "1", "-ar", "48000", "-f", "s16le", "-"], binary=True)
    if sys.byteorder != "little":
        raise MeasureError("big-endian host: the s16le decode needs a little-endian Python "
                           "(run the measurement on an x86_64/aarch64 host)")
    samples = array.array("h")
    try:
        samples.frombytes(raw)
    except ValueError as e:
        raise MeasureError(f"{path}: decoded audio has an odd byte count ({len(raw)})") from e
    window = max(1, round(48000 * window_ms / 1000.0))
    if len(samples) < window:
        raise MeasureError(f"{path}: audio track decoded to {len(samples)} samples "
                           f"(< one {window_ms} ms window) — too short / no audio track")
    limit = threshold * 32768.0
    for i in range(0, len(samples) - window + 1, window):
        chunk = samples[i:i + window]
        rms = math.sqrt(sum(v * v for v in chunk) / window)
        if rms >= limit:
            return start + i / 48000.0, start, window / 48000.0
    raise MeasureError(f"{path}: no audio window with RMS >= {threshold} in "
                       f"{len(samples)} samples (no beep found — is this a sync-pair recording?)")


def measure(ffmpeg, ffprobe, path, args):
    t_flash, n_above, n_frames = detect_flash(ffmpeg, path, args.video_threshold)
    t_beep, start, window_s = detect_beep(ffmpeg, ffprobe, path,
                                          args.audio_threshold, args.window_ms)
    offset_ms = (t_flash - t_beep) * 1000.0
    return {"path": path, "t_flash": t_flash, "n_above": n_above, "n_frames": n_frames,
            "t_beep": t_beep, "start": start, "window_s": window_s, "offset_ms": offset_ms}


def report_one(res):
    print(f"P2-27 A/V offset — {res['path']}")
    print(f"  video: first flash frame at t={res['t_flash']:.3f} s "
          f"(YAVG >= threshold; {res['n_above']} frames above in {res['n_frames']} scanned)")
    print(f"  audio: beep onset at t={res['t_beep']:.3f} s "
          f"(stream start {res['start']:.3f} s, {res['window_s'] * 1000:.0f} ms RMS windows)")
    print(f"  A/V offset: {res['offset_ms']:+.1f} ms  "
          f"(flash minus beep onset; negative = flash earlier)")


def main():
    ap = argparse.ArgumentParser(description="P2-27.2/.3 sync-pair A/V-offset measurement")
    ap.add_argument("recordings", nargs="*", help="one or two recording files (MKV)")
    ap.add_argument("--video-threshold", type=float, default=128.0,
                    help="YAVG (0-255) the flash frame must reach (default 128)")
    ap.add_argument("--audio-threshold", type=float, default=0.05,
                    help="RMS (0-1) the beep window must reach (default 0.05)")
    ap.add_argument("--window-ms", type=float, default=5.0,
                    help="RMS window length in ms (default 5)")
    ap.add_argument("--tolerance-ms", type=float, default=0.0,
                    help="the P2-27.3 gate: |delta| must be <= this (default 0.0 — strict)")
    ap.add_argument("--self-test", action="store_true",
                    help="generate synthetic fixtures with ffmpeg and verify the detectors")
    args = ap.parse_args()

    if args.self_test:
        return self_test(args)
    if not args.recordings:
        ap.error("one or two recordings required (or --self-test)")
    if len(args.recordings) > 2:
        ap.error("at most two recordings (the C run and the Rust run)")
    for path in args.recordings:
        if not os.path.isfile(path):
            fail(f"{path}: no such file")

    ffmpeg = shutil.which("ffmpeg")
    ffprobe = shutil.which("ffprobe")
    if not ffmpeg or not ffprobe:
        fail("ffmpeg/ffprobe not found in PATH")

    try:
        results = [measure(ffmpeg, ffprobe, p, args) for p in args.recordings]
    except MeasureError as e:
        fail(str(e))

    for res in results:
        report_one(res)
        print()

    if len(results) == 1:
        return 0

    delta = results[1]["offset_ms"] - results[0]["offset_ms"]
    gate_pass = abs(delta) <= args.tolerance_ms
    print(f"delta (second minus first): {delta:+.1f} ms")
    print(f"gate (P2-27.3, delta = 0 ms at defaults, tolerance {args.tolerance_ms} ms): "
          f"{'PASS' if gate_pass else 'FAIL'}")
    return 0 if gate_pass else 1


# ---------------------------------------------------------------------------
# self-test: synthetic fixtures generated with ffmpeg (no binaries in the repo)

def _make_fixture(ffmpeg, path, flash, tone_ms):
    """black 64x64@30, 6 s; optional single white frame at t=3.0;
    261.63 Hz tone starting at tone_ms ms; AAC 48 kHz stereo (the shape the
    real sync recording has: one flash frame + one beep onset)."""
    vf = ("drawbox=x=0:y=0:w=64:h=64:color=white:t=fill:"
          "enable='between(t,3.0,3.033)'") if flash else "null"
    base = [ffmpeg, "-y", "-v", "error",
            "-f", "lavfi", "-i", "color=black:s=64x64:r=30:d=6",
            "-f", "lavfi", "-i", "sine=frequency=261.63:sample_rate=48000:duration=6",
            "-map", "0:v", "-map", "1:a",
            "-vf", vf, "-af", f"adelay={tone_ms}|{tone_ms}", "-shortest"]
    for enc in (["-c:v", "libx264", "-preset", "veryfast", "-crf", "20", "-pix_fmt", "yuv420p"],
                ["-c:v", "mpeg4", "-q:v", "5", "-pix_fmt", "yuv420p"]):
        cmd = base + enc + ["-c:a", "aac", "-b:a", "128k", path]
        try:
            subprocess.run(cmd, check=True, capture_output=True)
            return
        except subprocess.CalledProcessError:
            continue
    raise MeasureError("fixture generation failed with both libx264 and mpeg4")


def self_test(args):
    ffmpeg = shutil.which("ffmpeg")
    ffprobe = shutil.which("ffprobe")
    if not ffmpeg or not ffprobe:
        fail("ffmpeg/ffprobe not found in PATH (the self-test generates its fixtures)")

    checks = 0
    failures = []

    def check(cond, msg):
        nonlocal checks
        checks += 1
        if not cond:
            failures.append(msg)

    with tempfile.TemporaryDirectory() as tmp:
        a = os.path.join(tmp, "fixture-a.mkv")  # flash at 3.0, tone at 3.05
        b = os.path.join(tmp, "fixture-b.mkv")  # no flash, tone at 1.0
        c = os.path.join(tmp, "fixture-c.mkv")  # flash at 3.0, tone at 3.10
        try:
            _make_fixture(ffmpeg, a, flash=True, tone_ms=3050)
            _make_fixture(ffmpeg, b, flash=False, tone_ms=1000)
            _make_fixture(ffmpeg, c, flash=True, tone_ms=3100)
        except MeasureError as e:
            fail(f"fixture generation: {e}")

        # 1. known-offset fixture: the detector recovers the injected offset.
        #    Design: flash frame at ~3.0 (the first frame at/after 3.0 —
        #    pts 3.021 at 30 fps), tone at 3.05 -> design offset ~-29 ms;
        #    the tolerance covers the frame-pts artifact + window/AAC edges.
        res_a = measure(ffmpeg, ffprobe, a, args)
        check(abs(res_a["offset_ms"] - (-50.0)) <= 40.0,
              f"known offset: measured {res_a['offset_ms']:+.1f} ms, want within 40 ms of -50")
        check(res_a["n_above"] >= 1, "known offset: flash frame not counted")

        # 2. no-flash fixture: a clean error, not a wrong number.
        try:
            measure(ffmpeg, ffprobe, b, args)
            check(False, "no-flash fixture must raise (flash not found)")
        except MeasureError as e:
            check("no frame with YAVG" in str(e), f"no-flash error text: {e}")

        # 3. delta path: the same file twice -> delta exactly 0 -> gate PASS.
        res_a2 = measure(ffmpeg, ffprobe, a, args)
        delta_same = res_a2["offset_ms"] - res_a["offset_ms"]
        check(delta_same == 0.0, f"same-file delta must be 0.0, got {delta_same}")

        # 4. delta path: the tone moved 50 ms later -> delta ~-50 ms ->
        #    gate FAIL at tolerance 0, PASS at tolerance 100.
        res_c = measure(ffmpeg, ffprobe, c, args)
        delta = res_c["offset_ms"] - res_a["offset_ms"]
        check(abs(delta - (-50.0)) <= 15.0,
              f"moved-tone delta: measured {delta:+.1f} ms, want within 15 ms of -50")
        check(abs(delta) > args.tolerance_ms,
              "moved-tone delta must fail the default (0 ms) gate")
        check(abs(delta) <= 100.0, "moved-tone delta must pass a 100 ms tolerance")

    if failures:
        for f in failures:
            print(f"self-test FAIL: {f}")
        return 1
    print(f"self-test: ok ({checks}/{checks})")
    return 0


if __name__ == "__main__":
    sys.exit(main())