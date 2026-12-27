#!/usr/bin/env bash
# P2-26 soak harness (obs-rust): the long unattended headless record.
#
#   bash run-soak.sh c      # all-C build (OBS_ENABLE_RUST "OFF")
#   bash run-soak.sh rust   # the swap: patched COPY of the pinned tree +
#                           # target/release/libobs_ffi.a (build.sh pattern)
#
# One script, two modes, mirroring test/headless/build.sh step for step
# (FFmpeg >= 8 prefix, pinned SIMDe, the rust-mode source copy + swap patch,
# the CMake-4 prefix-path quirk, the xvfb run) — plus the soak's own pieces:
# the test-input module target (the sync scene's sources) and the soak host
# (test/soak/soak-host.c, built against the OBS build tree like the smoke
# host). After the record it validates the MKV + the metrics CSV with
# ffprobe/wc and prints the compare.py command for the two runs.
#
# Usage:
#   bash run-soak.sh c|rust [--duration D] [--scene clock|sync] [--out DIR]
#
#   --duration D   record length: 24h (default), 5m, 90s, or bare seconds.
#                  The --duration 5m smoke mode is the pre-flight check the
#                  first real (24 h) run should pass through.
#   --scene        clock (default — colour + per-second clock text, the
#                  P2-26 soak) or sync (the test-input sync-pair sources,
#                  the P2-27 latency recording — record ~15 s, not hours).
#   --out DIR      output dir (default: <script dir>/out/soak/<mode>;
#                  gitignored). The build tree, the FFmpeg prefix and the
#                  recordings all live under it — reuse it across modes'
#                  second runs (the FFmpeg source build is the expensive
#                  part; point FFMPEG_PREFIX at an existing prefix to share
#                  it between modes).
#
# Environment (same names/defaults as test/headless/build.sh):
#   OBS            pinned obs-studio checkout (default: the repo's
#                  obs-studio link, else ../obs-studio)
#   SIMDE          pinned SIMDe source root (default: the repo-root simde
#                  checkout if present, else cloned at the CI pin)
#   FFMPEG_PREFIX  FFmpeg >= 8 prefix (default: built from source at
#                  $OUT/ffmpeg-pfx, pinned n8.1.4)
#   JANSSON        optional jansson prefix (via PKG_CONFIG_PATH)
#   CC             C compiler (default: cc)
#
# Unattended runs: this script runs the host in the FOREGROUND — wrap it in
# nohup/tmux/screen for the 24 h run (the host itself handles SIGINT/SIGTERM
# gracefully: it stops the muxer synchronously, flushing the container, so
# an interrupted run still leaves a playable file + its CSV rows).
set -eu

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
root="$(cd "$here/../.." && pwd)"

usage() {
	echo "usage: $(basename "$0") c|rust [--duration D] [--scene clock|sync] [--out DIR]" >&2
	exit 2
}

mode="${1:-}"
case "$mode" in
c | rust) ;;
*) usage ;;
esac
shift

duration="24h"
scene="clock"
out=""
while [ $# -gt 0 ]; do
	case "$1" in
	--duration)
		[ $# -ge 2 ] || usage
		duration="$2"
		shift 2
		;;
	--scene)
		[ $# -ge 2 ] || usage
		scene="$2"
		shift 2
		;;
	--out)
		[ $# -ge 2 ] || usage
		out="$2"
		shift 2
		;;
	*) usage ;;
	esac
done

case "$scene" in
clock | sync) ;;
*)
	echo "--scene must be clock or sync (got $scene)" >&2
	exit 2
	;;
esac

# duration -> seconds (24h / 5m / 90s / bare seconds). 10# forces decimal —
# a leading zero (08h) would otherwise parse as octal in $((...)) and kill the
# script under set -e; the bare branch normalises the same way so every
# downstream arithmetic use of $seconds (the validate section's want_rows)
# stays decimal-safe too.
if [[ "$duration" =~ ^([0-9]+)([hms])$ ]]; then
	case "${BASH_REMATCH[2]}" in
	h) seconds=$((10#${BASH_REMATCH[1]} * 3600)) ;;
	m) seconds=$((10#${BASH_REMATCH[1]} * 60)) ;;
	s) seconds=$((10#${BASH_REMATCH[1]})) ;;
	esac
elif [[ "$duration" =~ ^[0-9]+$ ]]; then
	seconds=$((10#$duration))
else
	echo "--duration must be like 24h / 5m / 90s / <seconds> (got $duration)" >&2
	exit 2
fi
[ "$seconds" -ge 1 ] || { echo "--duration must be at least 1 s" >&2; exit 2; }

OBS="${OBS:-}"
if [ -z "$OBS" ]; then
	if [ -e "$root/obs-studio/libobs" ]; then OBS="$root/obs-studio"
	else OBS="$root/../obs-studio"; fi
fi
OUT="${out:-$here/out/soak/$mode}"
SIMDE="${SIMDE:-}"
FFMPEG_PREFIX="${FFMPEG_PREFIX:-}"
JANSSON="${JANSSON:-}"

[ -d "$OBS/libobs" ] || { echo "OBS checkout not found: $OBS (set OBS=...)" >&2; exit 1; }

mkdir -p "$OUT"

# --- FFmpeg >= 8 (libobs: find_package(FFmpeg 8.0 REQUIRED)) --------------
# Same pinned source build as test/headless/build.sh (n8.1.4, shared+GPL,
# rebuilt only when the prefix is absent).
FFMPEG_PREFIX="${FFMPEG_PREFIX:-$OUT/ffmpeg-pfx}"
if [ ! -x "$FFMPEG_PREFIX/bin/ffmpeg" ]; then
	FFMPEG_TAG=n8.1.4
	[ -d "$OUT/ffmpeg-src" ] || \
		git clone -q --depth 1 --branch "$FFMPEG_TAG" https://github.com/FFmpeg/FFmpeg.git "$OUT/ffmpeg-src"
	(
		cd "$OUT/ffmpeg-src"
		./configure --prefix="$FFMPEG_PREFIX" --enable-gpl --disable-static --enable-shared \
			--enable-pic --disable-doc --disable-debug --disable-autodetect
		make -j"$(nproc)"
		make install
	)
fi
[ -x "$FFMPEG_PREFIX/bin/ffmpeg" ] || { echo "FFmpeg prefix missing after build: $FFMPEG_PREFIX" >&2; exit 1; }
echo "ffmpeg: $("$FFMPEG_PREFIX/bin/ffmpeg" -version 2>/dev/null | head -1)"

# --- pinned SIMDe (same pin as the CI conformance job) ----------------------
if [ -z "$SIMDE" ]; then
	if [ -f "$root/simde/simde/simde-common.h" ]; then
		SIMDE="$root/simde"
	else
		SIMDE="$OUT/simde"
		[ -d "$SIMDE" ] || git clone -q https://github.com/simd-everywhere/simde.git "$SIMDE"
		git -C "$SIMDE" checkout -q 24fa5420cd413621648063f04a09fa35c7afacf7
	fi
fi
[ -f "$SIMDE/simde/simde-common.h" ] || { echo "SIMDe not found at $SIMDE" >&2; exit 1; }

# --- source tree (build.sh pattern: rust mode = patched plain-file copy) ----
builddir="$OUT/build"
src="$OBS"
patch="$root/test/conformance/obs-enable-rust.patch"
if [ "$mode" = rust ]; then
	[ -f "$root/target/release/libobs_ffi.a" ] || {
		echo "building the Rust staticlib (cargo build -p obs-ffi --release --features c-swap,obs-rust-swap) ..."
		(cd "$root" && cargo build -p obs-ffi --release --features c-swap,obs-rust-swap)
	}
	src="$OUT/obs-src"
	rm -rf "$src"
	mkdir -p "$src"
	(cd "$OBS" && tar cf - --exclude=.git --exclude='*/.git' .) | (cd "$src" && tar xf -)
	if git -C "$src" apply --check "$patch" 2>/dev/null; then
		git -C "$src" apply "$patch"
		echo "swap patch: applied to the copy"
	elif git -C "$src" apply -R --check "$patch" 2>/dev/null; then
		echo "swap patch: already present in $OBS; building the copy as-is"
	else
		echo "cannot determine the swap-patch state of $OBS (forward and reverse apply both fail)" >&2
		exit 1
	fi
fi

# --- submodules (plugins/CMakeLists.txt FATAL_ERRORs without them) ----------
if [ ! -f "$src/plugins/obs-browser/CMakeLists.txt" ] || [ ! -f "$src/plugins/obs-websocket/CMakeLists.txt" ]; then
	if [ "$mode" = rust ]; then
		echo "submodules obs-browser/obs-websocket missing from $OBS — initialize them in the pinned checkout" >&2
		exit 1
	fi
	git -C "$src" submodule update --init plugins/obs-browser plugins/obs-websocket
fi

# --- configure (build.sh's options + ENABLE_TEST_INPUT for the sync scene;
# --- the target list below builds it in BOTH modes — cheap, and it keeps
# --- one configure for both scenes) -----------------------------------------
cmake_opts=(
	-DCMAKE_BUILD_TYPE=Release
	-DCMAKE_INSTALL_PREFIX="$OUT/prefix"
	-DSIMDe_INCLUDE_DIR="$SIMDE"
	# CMake 4.x find_path/find_library MISS the first entry of a
	# multi-entry CMAKE_PREFIX_PATH — only the FFmpeg prefix goes here;
	# jansson reaches the finder through PKG_CONFIG_PATH (build.sh notes).
	-DCMAKE_PREFIX_PATH="$FFMPEG_PREFIX"
	-DENABLE_AJA=OFF -DENABLE_WEBRTC=OFF -DENABLE_NVENC=OFF -DENABLE_QSV11=OFF
	-DENABLE_VLC=OFF -DENABLE_BROWSER=OFF -DENABLE_SCRIPTING=OFF
	-DENABLE_NEW_MPEGTS_OUTPUT=OFF
	-DENABLE_TEST_INPUT=ON
)
if [ "$mode" = rust ]; then
	cmake_opts+=(-DOBS_ENABLE_RUST=ON -DOBS_RUST_FFI_LIB="$root/target/release/libobs_ffi.a")
fi
if [ -n "$JANSSON" ]; then
	CC="${CC:-cc}" PKG_CONFIG_PATH="$JANSSON/lib/pkgconfig${PKG_CONFIG_PATH:+:$PKG_CONFIG_PATH}" \
		cmake -G Ninja -S "$src" -B "$builddir" "${cmake_opts[@]}"
else
	CC="${CC:-cc}" cmake -G Ninja -S "$src" -B "$builddir" "${cmake_opts[@]}"
fi

# --- build (smoke targets + test-input) --------------------------------------
cmake --build "$builddir" -j"$(nproc)" \
	--target libobs --target libobs-opengl \
	--target obs-ffmpeg --target obs-x264 \
	--target image-source --target text-freetype2 \
	--target obs-ffmpeg-mux --target test-input

# --- the soak host (against the build tree; lands in the rundir bin/) --------
cmake -G Ninja -S "$here" -B "$OUT/host" \
	-DOBS_BUILD_DIR="$builddir" -DOBS_SRC_DIR="$src" -DOBS_CONFIG=Release \
	-DSIMDE_INCLUDE_DIR="$SIMDE"
cmake --build "$OUT/host" -j"$(nproc)"

run_dir="$builddir/rundir/Release"
host="$run_dir/bin/obs-soak-host"
[ -x "$host" ] || { echo "soak host not found at $host" >&2; exit 1; }

# --- test-input module path (sync scene only) --------------------------------
test_input=""
if [ "$scene" = sync ]; then
	# the rundir copy of a MODULE target lands at
	# rundir/<CONFIG>/${CMAKE_INSTALL_LIBDIR}/obs-modules/core (pinned
	# cmake/linux/defaults.cmake OBS_PLUGIN_DESTINATION + helpers.cmake
	# MODULE_LIBRARY) — lib* covers lib/lib64; the build-tree path is the
	# fallback (it always worked — candidate 1 below never matched).
	for cand in "$run_dir"/lib*/obs-modules/core/test-input* "$builddir/test/test-input/test-input"*; do
		if [ -f "$cand" ]; then test_input="$cand"; break; fi
	done
	[ -n "$test_input" ] || {
		echo "test-input module not found under $run_dir or $builddir/test/test-input (was -DENABLE_TEST_INPUT=ON honoured?)" >&2
		exit 1
	}
	echo "test-input: $test_input"
fi

# --- run ----------------------------------------------------------------------
recordings="$OUT/recordings"
mkdir -p "$recordings"
stamp="$(date +%Y%m%d-%H%M%S)"
mkv="$recordings/soak-$scene-${seconds}s-$stamp.mkv"
csv="$recordings/soak-$scene-${seconds}s-$stamp.csv"

echo "soak: mode=$mode scene=$scene duration=${seconds}s"
echo "  mkv: $mkv"
echo "  csv: $csv"

host_args=("$mkv" "$seconds" "$csv" --scene "$scene" --interval 60)
if [ -n "$test_input" ]; then
	host_args+=(--test-input "$test_input")
fi
if [ "$scene" = sync ] && [ "$seconds" -gt 300 ]; then
	echo "warning: --scene sync records the P2-27 flash+beep pattern — ${seconds}s is far longer than the ~15 s a latency measurement needs" >&2
fi

if [ -n "${DISPLAY:-}" ]; then
	LD_LIBRARY_PATH="$FFMPEG_PREFIX/lib${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}" "$host" "${host_args[@]}"
else
	command -v xvfb-run >/dev/null 2>&1 || { echo "no display and no xvfb-run (apt install xvfb)" >&2; exit 1; }
	LD_LIBRARY_PATH="$FFMPEG_PREFIX/lib${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}" xvfb-run -a "$host" "${host_args[@]}"
fi

# --- validate (ffprobe + CSV shape) -------------------------------------------
command -v ffprobe >/dev/null 2>&1 || { echo "ffprobe not found in PATH" >&2; exit 1; }

streams="$(ffprobe -v error -show_entries stream=codec_type,codec_name,width,height -of csv=p=0 "$mkv")"
n_video=$(printf '%s\n' "$streams" | grep -c '^video' || true)
n_audio=$(printf '%s\n' "$streams" | grep -c '^audio' || true)
vdesc=$(printf '%s\n' "$streams" | grep '^video' | head -1)
echo "streams: $n_video video ($vdesc), $n_audio audio"
[ "$n_video" -eq 1 ] || { echo "validate FAIL: want 1 video stream" >&2; exit 1; }
[ "$n_audio" -eq 6 ] || { echo "validate FAIL: want 6 audio streams (the 6-track config)" >&2; exit 1; }
case "$vdesc" in
*h264*1920,1080*) ;;
*) echo "validate FAIL: video stream is not h264 1920x1080: $vdesc" >&2; exit 1 ;;
esac

dur="$(ffprobe -v error -show_entries format=duration -of csv=p=0 "$mkv")"
if ! awk -v d="$dur" -v w="$seconds" 'BEGIN {
	diff = d - w; if (diff < 0) diff = -diff;
	tol = w * 0.02; if (tol < 5) tol = 5;
	exit (diff <= tol) ? 0 : 1
}'; then
	echo "validate FAIL: duration $dur s, want ~$seconds s (+-max(2%, 5 s))" >&2
	exit 1
fi
echo "duration: $dur s (want ~$seconds s)"

want_rows=$((seconds / 60 + 2))
have_rows=$(($(wc -l <"$csv") - 1))
[ "$have_rows" -ge $((want_rows - 2)) ] || {
	echo "validate FAIL: metrics CSV has $have_rows rows, want >= $((want_rows - 2)) (interval 60 s)" >&2
	exit 1
}
echo "metrics rows: $have_rows"

echo "soak ($mode/$scene) OK: $mkv"
echo "next: run the other mode, then compare the two CSVs:"
echo "  python3 test/soak/compare.py <c.csv> <rust.csv> --markdown report.md"