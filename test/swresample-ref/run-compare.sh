#!/usr/bin/env bash
# P2-06.2 — build the C reference dumper (the pinned
# audio-resampler-ffmpeg.c, compiled unmodified) and run the Rust
# wrapper's 1-LSB Done-when comparison against it on this host.
#
#   test/swresample-ref/run-compare.sh
#
# Env:
#   SWR_OBS_SOURCE  the OBS Studio checkout (default: <repo>/../obs-studio,
#                   the tools/link-obs-source.sh convention)
#
# The comparison itself lives in
# crates/obs-media-io/tests/resampler_swresample.rs
# (five_conversions_match_the_c_reference_within_one_lsb); this script
# only builds the dumper and points SWR_REF_DUMP at it. Requires
# libswresample-dev / libavutil-dev / libavformat-dev (FFmpeg headers +
# libs) and cc — the same host the wrapper's `swresample` feature builds
# against.
set -euo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
repo="$(cd "$here/../.." && pwd)"
obs_source="${SWR_OBS_SOURCE:-$repo/../obs-studio}"
if [ ! -f "$obs_source/libobs/media-io/audio-resampler-ffmpeg.c" ] && [ -e "$repo/libobs" ]; then
	# Fall back to the repo-root libobs link (tools/link-obs-source.sh).
	obs_source="$(cd "$repo/libobs/.." && pwd)"
fi

if [ ! -f "$obs_source/libobs/media-io/audio-resampler-ffmpeg.c" ]; then
	echo "no OBS Studio checkout at $obs_source (set SWR_OBS_SOURCE)" >&2
	exit 1
fi

cc -O2 -ffp-contract=off -Wall -Wextra \
	-o "$here/swr_ref_dump" \
	"$here/swr_ref.c" \
	-I"$obs_source/libobs/media-io" \
	$(pkg-config --cflags --libs libswresample libavutil libavformat)

export SWR_REF_DUMP="$here/swr_ref_dump"
cd "$repo"
exec cargo nextest run -p obs-media-io --features swresample \
	-E 'test(five_conversions_match_the_c_reference_within_one_lsb)' --nocapture