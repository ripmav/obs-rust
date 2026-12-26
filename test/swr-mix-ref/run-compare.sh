#!/usr/bin/env bash
# P2-06.3 follow-up — build the general up/down-mix coefficient golden
# generator and (re)generate / verify the committed golden.
#
#   test/swr-mix-ref/run-compare.sh           build + print the golden (stdout)
#   test/swr-mix-ref/run-compare.sh --regen   build + write mix-coefficients.golden
#   test/swr-mix-ref/run-compare.sh --check   build + diff a fresh generation
#                                             against the committed golden
#                                             (exit 1 on drift)
#
# The generator (swr_mix_ref.c) derives the effective matrices by impulse
# probing swr contexts configured exactly like the delivered resampler
# (crates/obs-media-io/src/resampler_swresample.rs), resolves the
# swr_build_matrix2 parameter set empirically (grid search, agreement
# required on all six pairs before anything is emitted), and prints the
# golden deterministically. The version-gated replay lives in
# crates/obs-media-io/tests/resampler_mix_coefficients.rs — this script
# only builds + regenerates the C side.
#
# Requires libswresample-dev / libavutil-dev (the dev host: FFmpeg 7.1.5)
# + cc. The golden records the generating FFmpeg release + the linked
# library versions (provenance header); the Rust test compares only on an
# exact version match and loud-skips otherwise.
set -euo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"

cc -std=gnu11 -O2 -ffp-contract=off -Wall -Wextra \
	-o "$here/swr_mix_ref" \
	"$here/swr_mix_ref.c" \
	$(pkg-config --cflags --libs libswresample libavutil)

case "${1:-}" in
--regen)
	"$here/swr_mix_ref" >"$here/mix-coefficients.golden"
	echo "regenerated $here/mix-coefficients.golden" >&2
	;;
--check)
	tmp="$(mktemp)"
	trap 'rm -f "$tmp"' EXIT
	"$here/swr_mix_ref" >"$tmp"
	if diff -u "$here/mix-coefficients.golden" "$tmp"; then
		echo "regen diff-clean: the committed golden reproduces byte-for-byte" >&2
	else
		exit 1
	fi
	;;
*)
	exec "$here/swr_mix_ref"
	;;
esac