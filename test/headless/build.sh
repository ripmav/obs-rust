#!/usr/bin/env bash
# E19 headless smoke (WP-51, P0-16): one script, two modes (the house
# abi-host contract).
#
#   OBS=... OUT=... bash build.sh c     # all-C build (OBS_ENABLE_RUST "OFF")
#   OBS=... OUT=... bash build.sh rust  # the swap: a patched COPY of the
#                                       # pinned tree (tar plain-file copy,
#                                       # no .git, + git apply
#                                       # test/conformance/obs-enable-rust.patch)
#                                       # + target/release/libobs_ffi.a
#
# Each mode: configure the pinned OBS with real CMake (out-of-tree; Qt6 is
# configured because the frontend add_subdirectory is unconditional, but only
# the smoke's targets are built), build the headless host against the build
# tree, run the smoke (xvfb-run when no display) and validate the MKV
# (validate.py: duration/codec/size/audio + non-black frame).
#
# Environment:
#   OBS            pinned obs-studio checkout (default: the repo's obs-studio
#                  link, else ../obs-studio)
#   OUT            output dir (default: <script dir>/out/<mode>; gitignored)
#   SIMDE          pinned SIMDe source root (default: the repo-root simde
#                  checkout if present, else cloned at the CI pin
#                  24fa5420cd413621648063f04a09fa35c7afacf7)
#   FFMPEG_PREFIX  FFmpeg >= 8 prefix (default: built from source at
#                  $OUT/ffmpeg-pfx, pinned n8.1.4 — libobs hard-requires
#                  FFmpeg 8.0 and no linux obs-deps prebuilt exists)
#   JANSSON        optional jansson prefix (CI passes the pinned 2.15.1
#                  prefix; the distro package is fine for a full build —
#                  BUILDING.md). Reached through PKG_CONFIG_PATH, NOT as
#                  a second CMAKE_PREFIX_PATH entry: see the CMake-4 note
#                  at the configure call below.
#   CC             C compiler (default: cc)
#
# rust mode builds the staticlib itself when missing:
#   cargo build -p obs-ffi --release --features c-swap,obs-rust-swap
# (obs-rust-swap keeps the abi_platform_nix bridge out — this build keeps
# platform-nix.c compiled; Stage 2 deferred. See the crate's Cargo.toml.)
set -eu

mode="${1:-}"
case "$mode" in
c | rust) ;;
*)
	echo "usage: $(basename "$0") c|rust" >&2
	exit 2
	;;
esac

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
root="$(cd "$here/../.." && pwd)"

OBS="${OBS:-}"
if [ -z "$OBS" ]; then
	if [ -e "$root/obs-studio/libobs" ]; then OBS="$root/obs-studio"
	else OBS="$root/../obs-studio"; fi
fi
OUT="${OUT:-$here/out/$mode}"
SIMDE="${SIMDE:-}"
FFMPEG_PREFIX="${FFMPEG_PREFIX:-}"
JANSSON="${JANSSON:-}"
SECONDS_RUN="${SECONDS_RUN:-5}"

[ -d "$OBS/libobs" ] || { echo "OBS checkout not found: $OBS" >&2; exit 1; }

mkdir -p "$OUT"

# --- FFmpeg >= 8 (libobs: find_package(FFmpeg 8.0 REQUIRED)) --------------
# No linux obs-deps prebuilts exist, so: pinned source build into a prefix.
# Shared, not static: FFmpeg assembles its aarch64 .S files with plain `as`
# (no -fPIC), which breaks a static-into-shared link on aarch64; shared is
# also how distro OBS consumes FFmpeg. GPL for the native aac encoder;
# obs-x264 uses system x264, not FFmpeg's. Rebuilt only when the prefix
# is absent. The smoke run carries its lib/ on LD_LIBRARY_PATH (below).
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

# --- source tree ------------------------------------------------------------
# rust mode builds a plain-file COPY (no git state): the pinned checkout is
# READ-ONLY, and .git (incl. the submodule .git files pointing into
# .git/modules) varies between checkouts — a partially initialized checkout
# corrupts a byte copy of the submodule worktrees. git apply works fine in
# a plain directory. The files the patch MODIFIES get fresh inodes anyway
# (plain copy), so the patch's in-place writes never reach $OBS.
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

# --- submodules (plugins/CMakeLists.txt FATAL_ERRORs on Linux without
# --- obs-browser + obs-websocket — the browser UI itself stays disabled) ---
if [ ! -f "$src/plugins/obs-browser/CMakeLists.txt" ] || [ ! -f "$src/plugins/obs-websocket/CMakeLists.txt" ]; then
	if [ "$mode" = rust ]; then
		echo "submodules obs-browser/obs-websocket missing from $OBS — initialize them in the pinned checkout (git submodule update --init); the rust copy carries the checkout's submodule state as plain files" >&2
		exit 1
	fi
	git -C "$src" submodule update --init plugins/obs-browser plugins/obs-websocket
fi

# --- configure ----------------------------------------------------------------
# The frontend add_subdirectory is unconditional, so Qt6 must be present; the
# UI is never built (only the smoke's targets below). Disables are the pinned
# tree's own options: webrtc (libdatachannel), nvenc/qsv11/vlc/aja (SDKs),
# scripting (swig/luajit/python), browser (CEF), new mpegts output (srt/rist).
cmake_opts=(
	-DCMAKE_BUILD_TYPE=Release
	-DCMAKE_INSTALL_PREFIX="$OUT/prefix"
	-DSIMDe_INCLUDE_DIR="$SIMDE"
	# CMake 4.x find_path/find_library MISS the first entry of a
	# multi-entry CMAKE_PREFIX_PATH (reproduced on 4.4.5 and 4.5.0 with a
	# 4-line project: any second entry — even a non-existent one — breaks
	# the search for the first), so only the FFmpeg prefix goes here.
	# The jansson prefix goes through PKG_CONFIG_PATH below (both finders
	# prefer pkg-config; OBS's Findjansson is module-mode and ignores
	# jansson_DIR). FFmpeg's own .pc files are useless to the finder
	# (n8.x installs them as lib*.pc while the finder queries avutil.pc).
	-DCMAKE_PREFIX_PATH="$FFMPEG_PREFIX"
	-DENABLE_AJA=OFF -DENABLE_WEBRTC=OFF -DENABLE_NVENC=OFF -DENABLE_QSV11=OFF
	-DENABLE_VLC=OFF -DENABLE_BROWSER=OFF -DENABLE_SCRIPTING=OFF
	-DENABLE_NEW_MPEGTS_OUTPUT=OFF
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

# --- build (smoke targets only) ------------------------------------------------
cmake --build "$builddir" -j"$(nproc)" \
	--target libobs --target libobs-opengl \
	--target obs-ffmpeg --target obs-x264 \
	--target image-source --target text-freetype2 \
	--target obs-ffmpeg-mux

# --- headless host (against the build tree; lands in the rundir bin/) ---------
cmake -G Ninja -S "$here" -B "$OUT/host" \
	-DOBS_BUILD_DIR="$builddir" -DOBS_SRC_DIR="$src" -DOBS_CONFIG=Release \
	-DSIMDE_INCLUDE_DIR="$SIMDE"
cmake --build "$OUT/host" -j"$(nproc)"

# --- run + validate -------------------------------------------------------------
run_dir="$builddir/rundir/Release"
host="$run_dir/bin/obs-headless-smoke"
mkv="$OUT/smoke.mkv"
rm -f "$mkv"

if [ -n "${DISPLAY:-}" ]; then
	LD_LIBRARY_PATH="$FFMPEG_PREFIX/lib${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}" "$host" "$mkv" "$SECONDS_RUN"
else
	command -v xvfb-run >/dev/null 2>&1 || { echo "no display and no xvfb-run (apt install xvfb)" >&2; exit 1; }
	LD_LIBRARY_PATH="$FFMPEG_PREFIX/lib${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}" xvfb-run -a "$host" "$mkv" "$SECONDS_RUN"
fi

python3 "$here/validate.py" "$mkv"
echo "smoke ($mode) OK: $mkv"
