#!/usr/bin/env python3
"""E19S1 validation (WP-51, P0-16.4): the smoke MKV's four checks.

Runs ffprobe on the recorded file and asserts:
  1. duration 4.5-5.5 s (a 5 s record, muxer flush included)
  2. exactly one video stream, h264, 1280x720
  3. exactly one audio stream
  4. non-black frame: one mid-file frame decoded to RGB must be greenish
     (the scene's colour source is 0x00C853; a loose hue check, not an
     exact mean — the freetype text overlays it and the h264 round-trip
     shifts values a few units)

Usage:  validate.py smoke.mkv
Exit:   0 = all checks pass, 1 = a check failed, 2 = bad input (ffprobe/ffmpeg missing, no file).

Stdlib only (subprocess to the ffmpeg CLI, which the environment provides).
"""
import json
import shutil
import subprocess
import sys

DURATION_RANGE = (4.5, 5.5)
WIDTH, HEIGHT = 1280, 720
FRAME_T = 2.5  # mid-file: well inside the clip, after the initial keyframe


def fail(msg):
    print(f"validate FAIL: {msg}")
    sys.exit(1)


def ffprobe_json(path):
    try:
        out = subprocess.run(
            ["ffprobe", "-v", "error", "-show_format", "-show_streams", "-of", "json", path],
            check=True,
            capture_output=True,
            text=True,
        ).stdout
    except (OSError, subprocess.CalledProcessError) as e:
        fail(f"ffprobe: {e}")
    return json.loads(out)


def main():
    if len(sys.argv) != 2:
        print("usage: validate.py smoke.mkv", file=sys.stderr)
        sys.exit(2)
    path = sys.argv[1]
    if shutil.which("ffprobe") is None or shutil.which("ffmpeg") is None:
        fail("ffprobe/ffmpeg not found in PATH")

    doc = ffprobe_json(path)

    # check 1: duration
    duration = float(doc.get("format", {}).get("duration", -1))
    lo, hi = DURATION_RANGE
    print(f"duration: {duration:.3f} s (want {lo}-{hi})")
    if not lo <= duration <= hi:
        fail(f"duration {duration:.3f} s outside {lo}-{hi}")

    streams = doc.get("streams", [])
    video = [s for s in streams if s.get("codec_type") == "video"]
    audio = [s for s in streams if s.get("codec_type") == "audio"]

    # check 2: one h264 1280x720 video stream
    print(f"video streams: {len(video)} (want 1)")
    if len(video) != 1:
        fail(f"{len(video)} video streams, want 1")
    v = video[0]
    print(f"video: {v.get('codec_name')} {v.get('width')}x{v.get('height')}")
    if v.get("codec_name") != "h264" or int(v.get("width", 0)) != WIDTH or int(v.get("height", 0)) != HEIGHT:
        fail(f"video stream {v.get('codec_name')} {v.get('width')}x{v.get('height')}, want h264 {WIDTH}x{HEIGHT}")

    # check 3: exactly one audio stream
    print(f"audio streams: {len(audio)} (want 1): {audio[0].get('codec_name') if audio else '-'}")
    if len(audio) != 1:
        fail(f"{len(audio)} audio streams, want 1")

    # check 4: non-black (greenish) mid-file frame
    raw = subprocess.run(
        ["ffmpeg", "-v", "error", "-ss", str(FRAME_T), "-i", path, "-frames:v", "1",
         "-f", "rawvideo", "-pix_fmt", "rgb24", "-"],
        check=True,
        capture_output=True,
    ).stdout
    want = WIDTH * HEIGHT * 3
    if len(raw) != want:
        fail(f"decoded {len(raw)} bytes, want {want}")
    n = WIDTH * HEIGHT
    r_mean = sum(raw[0::3]) / n
    g_mean = sum(raw[1::3]) / n
    b_mean = sum(raw[2::3]) / n
    print(f"frame@{FRAME_T}s mean rgb: ({r_mean:.1f}, {g_mean:.1f}, {b_mean:.1f}) max: {max(raw)}")
    if max(raw) < 20:
        fail("frame is black (max pixel < 20)")
    # the colour source is 0x00C853: green must clearly dominate red and blue
    if not (g_mean > 100 and g_mean > r_mean + 50 and g_mean > b_mean + 50):
        fail(f"frame not greenish (mean rgb {r_mean:.1f},{g_mean:.1f},{b_mean:.1f})")

    print("validate OK: all four checks pass")


if __name__ == "__main__":
    main()
