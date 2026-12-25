#!/usr/bin/env bash
# Build the P2-03.2 scaler reference harness (the C side of the Rust-vs-C
# comparison): compiles the pinned OBS C scaler (video-scaler-ffmpeg.c) from
# the read-only libobs checkout against the host FFmpeg and links the
# harness (test/scaler-ref/scaler_ref.c), which runs the 8 Done-when
# conversions and prints their output hashes.
#
# Overrides via env:
#   LIBOBS   libobs media-io parent (default: the dev host's pinned 33.0.1)
#   OUT      output binary          (default: test/scaler-ref/scaler_ref)
#   CC       C compiler             (default: cc)
#
# The harness stubs the libobs platform surface the scaler needs
# (blog/bmalloc/bfree) — see scaler_ref.c — so no other libobs file is
# linked. -O0 -g matches the conformance/ref-dump build convention; the
# output bytes are the library's, not the build flags'.
set -eu

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"

LIBOBS="${LIBOBS:-/home/ripmav/projects/obs-studio/libobs}"
OUT="${OUT:-$here/scaler_ref}"
cc="${CC:-cc}"

# Word-split (not mapfile — pkg-config prints one line; the shell splits on
# whitespace, which is exactly the pkg-config word boundary here).
# shellcheck disable=SC2206
ffmpeg_cflags=($(pkg-config --cflags libswscale libavutil))
# shellcheck disable=SC2206
ffmpeg_libs=($(pkg-config --libs libswscale libavutil))

"$cc" -std=gnu11 -O0 -g -Wall -Wno-unused-function \
	-I"$LIBOBS/media-io" \
	"$here/scaler_ref.c" \
	"$LIBOBS/media-io/video-scaler-ffmpeg.c" \
	"${ffmpeg_cflags[@]}" \
	"${ffmpeg_libs[@]}" \
	-o "$OUT"

echo "built $OUT (libswscale $(pkg-config --modversion libswscale))" >&2