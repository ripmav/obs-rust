/*
 * P2-03.2 scaler reference harness — the C side of the Rust-vs-C comparison.
 *
 * Compiles the pinned OBS C scaler itself (libobs/media-io/video-scaler-ffmpeg.c,
 * 33.0.1, read-only) against the host FFmpeg and runs the 8 conversions of
 * the P2-03.2 Done-when ("output hash for 8 conversions equals C"), printing
 * one line per conversion with an FNV-1a 64 hash of the output plane bytes.
 *
 * The Rust side replays the same conversions through the feature-gated
 * wrapper (crates/obs-media-io/src/scaler_ffmpeg.rs):
 *
 *  - automatically, behind the `swscale` feature, in
 *    crates/obs-media-io/tests/scaler_golden.rs (P2-03.4) — which gates the
 *    comparison on an exact FFmpeg-version match against this golden's
 *    provenance header (the ffmpeg/libswscale/libavutil lines below, read
 *    at runtime via av_version_info/swscale_version/avutil_version): a
 *    mismatch loud-skips (CI's ubuntu leg links a different FFmpeg), an
 *    exact match runs the real 8/8 hash comparison;
 *  - manually, as a line stream, with the `scaler_ref_compare` example —
 *    the two line streams are diff-able (the golden-regen workflow):
 *
 *   test/scaler-ref/build.sh
 *   test/scaler-ref/scaler_ref > /tmp/c-lines.txt
 *   cargo run -q -p obs-media-io --features swscale --example scaler_ref_compare \
 *       > /tmp/rust-lines.txt
 *   diff <(grep '^case ' /tmp/c-lines.txt) <(grep '^case ' /tmp/rust-lines.txt)
 *
 * Buffer conventions (shared with the Rust example — identical on both sides,
 * so the comparison exercises the scaler, not the harness):
 *
 *  - planes are allocated with the format's NATURAL stride (bytes-per-sample
 *    * chroma-aware width, no 32-alignment padding) and natural plane
 *    heights (h >> 1 for 4:2:0/4:2:2 chroma), so every output byte the
 *    scaler is supposed to write is written (the C scaler copies
 *    min(scaled_linesize, plane_linesize) per row — the natural stride is
 *    always <= the internal av_image_alloc stride). libswscale 7.1.5 leaves
 *    a few scattered bytes per row unwritten in some output formats (see
 *    the zero-fill note in run_case); the output blocks are zero-filled so
 *    those gap bytes are deterministic (0) on both sides. The INPUT planes
 *    live in one contiguous
 *    block at the video_frame_init (R23) plane offsets — 32-aligned plane
 *    sizes, back to back — plus 64 bytes of trailing slack, all LCG-filled
 *    with one continuous stream: libswscale 7.1.5's colourspace path reads
 *    one byte past the last input row on some conversions (valgrind: an OOB
 *    read inside sws_scale), which the contiguous layout + slack keeps in
 *    bounds and deterministic (in OBS's own video_frame_init buffers the
 *    read lands on the next plane — in bounds there too);
 *  - input planes are filled with a deterministic LCG (Knuth 64-bit
 *    multiplier, seed = 0x2545F4914F6CDD1D + case index, byte = state >> 33);
 *  - the hash is FNV-1a 64 over the output plane bytes in plane order
 *    (linesize * plane_height each).
 *
 * The libobs platform surface the scaler needs is stubbed here (blog/bmalloc/
 * bfree — the scaler only calls bzalloc (inline over bmalloc), bfree and
 * blog); video-frame.c is NOT linked (the harness allocates its own buffers,
 * per the convention above).
 */
#include <stdarg.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "video-scaler.h"

#include <libavutil/avutil.h>
#include <libswscale/swscale.h>

/* The linked-library versions the P2-03.4 golden test gates on (P2-03.2
 * recorded the compile-time macros; the runtime functions return exactly
 * what the linked .so reports — the same source the Rust gate reads via
 * FFI, so a header/library mismatch on the build host shows up here rather
 * than as a silently mis-attributed golden). Printed as 0xMMmmuu. */

/* ---- libobs platform stubs (the scaler's only external calls) ---- */

void blog(int log_level, const char *format, ...)
{
	va_list args;

	fprintf(stderr, "blog[%d]: ", log_level);
	va_start(args, format);
	vfprintf(stderr, format, args);
	va_end(args);
	fprintf(stderr, "\n");
}

void *bmalloc(size_t size)
{
	void *p = malloc(size);
	if (!p)
		abort();
	return p;
}

void bfree(void *ptr)
{
	free(ptr);
}

/* ---- the conversion table ---- */

struct plane_layout {
	int n_planes;
	/* per plane: bytes per sample, the chroma width divisor (stride =
	 * bps * (w >> width_div)) and the plane height divisor
	 * (height = h >> height_div). */
	int bps[4];
	int width_div[4];
	int height_div[4];
};

/* Natural-stride plane layouts for the formats the 8 cases use (the OBS
 * side: video_format; the FFmpeg side is the C scaler's own mapping).
 * stride = bps * (w >> width_div), height = h >> height_div: */
static const struct plane_layout LAY_I420 = {/* [w, w/2, w/2], [h, h/2, h/2] */
	3, {1, 1, 1, 0}, {0, 1, 1, 0}, {0, 1, 1, 0}};
static const struct plane_layout LAY_NV12 = {/* [w, w] (UV interleaved), [h, h/2] */
	2, {1, 2, 0, 0}, {0, 1, 0, 0}, {0, 1, 0, 0}};
static const struct plane_layout LAY_PACKED2 = {/* YUY2/UYVY: [2w], [h] */
	1, {2, 0, 0, 0}, {0, 0, 0, 0}, {0, 0, 0, 0}};
static const struct plane_layout LAY_RGBA = {/* [4w], [h] */
	1, {4, 0, 0, 0}, {0, 0, 0, 0}, {0, 0, 0, 0}};
static const struct plane_layout LAY_I444 = {/* [w, w, w], [h, h, h] */
	3, {1, 1, 1, 0}, {0, 0, 0, 0}, {0, 0, 0, 0}};
static const struct plane_layout LAY_I010 = {/* 10-bit planar: [2w, w, w], [h, h/2, h/2] */
	3, {2, 2, 2, 0}, {0, 1, 1, 0}, {0, 1, 1, 0}};
static const struct plane_layout LAY_P010 = {/* [2w, 2w], [h, h/2] */
	2, {2, 2, 0, 0}, {0, 0, 0, 0}, {0, 1, 0, 0}};

struct conv_case {
	const char *name;
	enum video_format src_format;
	uint32_t src_w, src_h;
	enum video_colorspace src_cs;
	enum video_range_type src_range;
	enum video_format dst_format;
	uint32_t dst_w, dst_h;
	enum video_colorspace dst_cs;
	enum video_range_type dst_range;
	enum video_scale_type type;
	const struct plane_layout *src_layout;
	const struct plane_layout *dst_layout;
};

/* The 8 conversions of the Done-when. They cover: the DEFAULT/POINT/BICUBIC
 * flag paths that this FFmpeg accepts (the subtask's pitfall — BICUBIC
 * included), down/up scaling, YUV<->RGB conversion, the range path
 * (partial->full), the colourspace path (601->709), chroma subsampling
 * (444->420), an unaligned-linesize geometry (66x34 — exercises the C
 * scaler's row-wise min-linesize copy) and a 10-bit conversion.
 *
 * NOT here: VIDEO_SCALE_BILINEAR. The pinned C maps it to
 * SWS_BILINEAR|SWS_AREA (34), which FFmpeg 7.1.5's sws_init_context
 * rejects — "Exactly one scaler algorithm must be chosen, got 22" (hex;
 * probed: every single algorithm flag is accepted, the combination is
 * not) — so video_scaler_create fails with VIDEO_SCALER_FAILED on the C
 * side too. The Rust wrapper copies the mapping verbatim and fails
 * identically (verified on the host); upstream OBS never passes BILINEAR
 * (video-io passes FAST_BILINEAR — S-044 R35), so the broken path is
 * unreachable in OBS's own pipeline. The mapping itself is pinned by the
 * scaler_ffmpeg unit tests. */
static const struct conv_case CASES[] = {
    {"i420_down_default", VIDEO_FORMAT_I420, 640, 480, VIDEO_CS_709, VIDEO_RANGE_PARTIAL,
     VIDEO_FORMAT_I420, 320, 240, VIDEO_CS_709, VIDEO_RANGE_PARTIAL, VIDEO_SCALE_DEFAULT,
     &LAY_I420, &LAY_I420},
    {"nv12_to_yuy2_point", VIDEO_FORMAT_NV12, 1920, 1080, VIDEO_CS_709, VIDEO_RANGE_PARTIAL,
     VIDEO_FORMAT_YUY2, 1280, 720, VIDEO_CS_709, VIDEO_RANGE_PARTIAL, VIDEO_SCALE_POINT,
     &LAY_NV12, &LAY_PACKED2},
    {"yuy2_to_rgba_upscale", VIDEO_FORMAT_YUY2, 320, 240, VIDEO_CS_709, VIDEO_RANGE_PARTIAL,
     VIDEO_FORMAT_RGBA, 640, 480, VIDEO_CS_709, VIDEO_RANGE_PARTIAL, VIDEO_SCALE_FAST_BILINEAR,
     &LAY_PACKED2, &LAY_RGBA},
    {"rgba_down_bicubic", VIDEO_FORMAT_RGBA, 640, 480, VIDEO_CS_709, VIDEO_RANGE_PARTIAL,
     VIDEO_FORMAT_RGBA, 320, 240, VIDEO_CS_709, VIDEO_RANGE_PARTIAL, VIDEO_SCALE_BICUBIC,
     &LAY_RGBA, &LAY_RGBA},
    {"i420_unaligned_range_full", VIDEO_FORMAT_I420, 66, 34, VIDEO_CS_709, VIDEO_RANGE_PARTIAL,
     VIDEO_FORMAT_I420, 32, 16, VIDEO_CS_709, VIDEO_RANGE_FULL, VIDEO_SCALE_FAST_BILINEAR,
     &LAY_I420, &LAY_I420},
    {"i420_cs601_to_709", VIDEO_FORMAT_I420, 320, 240, VIDEO_CS_601, VIDEO_RANGE_PARTIAL,
     VIDEO_FORMAT_I420, 320, 240, VIDEO_CS_709, VIDEO_RANGE_PARTIAL, VIDEO_SCALE_FAST_BILINEAR,
     &LAY_I420, &LAY_I420},
    {"i444_to_i420", VIDEO_FORMAT_I444, 320, 240, VIDEO_CS_709, VIDEO_RANGE_PARTIAL,
     VIDEO_FORMAT_I420, 320, 240, VIDEO_CS_709, VIDEO_RANGE_PARTIAL, VIDEO_SCALE_FAST_BILINEAR,
     &LAY_I444, &LAY_I420},
    {"i010_to_p010", VIDEO_FORMAT_I010, 320, 240, VIDEO_CS_709, VIDEO_RANGE_PARTIAL,
     VIDEO_FORMAT_P010, 160, 120, VIDEO_CS_709, VIDEO_RANGE_PARTIAL, VIDEO_SCALE_DEFAULT,
     &LAY_I010, &LAY_P010},
};

/* ---- deterministic input fill (shared with the Rust example) ---- */

static uint64_t lcg_state;

static uint8_t lcg_byte(void)
{
	lcg_state = lcg_state * 6364136223846793005ULL + 1442695040888963407ULL;
	return (uint8_t)(lcg_state >> 33);
}

/* ---- FNV-1a 64 (shared with the Rust example) ---- */

static uint64_t fnv1a_64_continue(uint64_t h, const uint8_t *data, size_t len)
{
	for (size_t i = 0; i < len; i++) {
		h ^= data[i];
		h *= 0x100000001b3ULL;
	}
	return h;
}

/* ---- the golden line's name vocabulary (shared with the Rust example) ---- */

static const char *format_name(enum video_format f)
{
	switch (f) {
	case VIDEO_FORMAT_I420:
		return "i420";
	case VIDEO_FORMAT_NV12:
		return "nv12";
	case VIDEO_FORMAT_YUY2:
		return "yuy2";
	case VIDEO_FORMAT_UYVY:
		return "uyvy";
	case VIDEO_FORMAT_RGBA:
		return "rgba";
	case VIDEO_FORMAT_I444:
		return "i444";
	case VIDEO_FORMAT_I010:
		return "i010";
	case VIDEO_FORMAT_P010:
		return "p010";
	default:
		return "?";
	}
}

static const char *range_name(enum video_range_type r)
{
	switch (r) {
	case VIDEO_RANGE_DEFAULT:
		return "default";
	case VIDEO_RANGE_PARTIAL:
		return "partial";
	case VIDEO_RANGE_FULL:
		return "full";
	default:
		return "?";
	}
}

static const char *cs_name(enum video_colorspace cs)
{
	switch (cs) {
	case VIDEO_CS_DEFAULT:
		return "default";
	case VIDEO_CS_601:
		return "601";
	case VIDEO_CS_709:
		return "709";
	default:
		return "?";
	}
}

static const char *type_name(enum video_scale_type t)
{
	switch (t) {
	case VIDEO_SCALE_DEFAULT:
		return "default";
	case VIDEO_SCALE_POINT:
		return "point";
	case VIDEO_SCALE_FAST_BILINEAR:
		return "fast_bilinear";
	case VIDEO_SCALE_BILINEAR:
		return "bilinear";
	case VIDEO_SCALE_BICUBIC:
		return "bicubic";
	default:
		return "?";
	}
}

/* ---- one conversion ---- */

static void run_case(size_t index, const struct conv_case *c)
{
	struct video_scale_info src = {
	    .format = c->src_format,
	    .width = c->src_w,
	    .height = c->src_h,
	    .range = c->src_range,
	    .colorspace = c->src_cs,
	};
	struct video_scale_info dst = {
	    .format = c->dst_format,
	    .width = c->dst_w,
	    .height = c->dst_h,
	    .range = c->dst_range,
	    .colorspace = c->dst_cs,
	};

	/* Natural-stride buffers: linesize = ls_factor * width, plane height
	 * = height >> log2_div. The input planes share one contiguous block at
	 * the video_frame_init (R23) offsets (32-aligned plane sizes) plus 64
	 * bytes of trailing slack — see the file header; the output planes are
	 * per-plane malloc blocks (every byte is scaler-written). */
	const size_t SLACK = 64;
	uint8_t *in_ptrs[4] = {0};
	uint32_t in_linesizes[4] = {0};
	size_t in_offsets[4] = {0};
	uint8_t *out_ptrs[4] = {0};
	uint32_t out_linesizes[4] = {0};
	uint8_t *out_blocks[4] = {0};

	size_t in_total = 0;
	for (int p = 0; p < c->src_layout->n_planes; p++) {
		uint32_t ls =
			(uint32_t)c->src_layout->bps[p] * (c->src_w >> c->src_layout->width_div[p]);
		uint32_t h = c->src_h >> c->src_layout->height_div[p];
		in_linesizes[p] = ls;
		in_offsets[p] = in_total;
		size_t plane_size = (size_t)ls * h;
		in_total += (plane_size + 31) & ~(size_t)31; /* align32, R23 */
	}
	uint8_t *in_block = malloc(in_total + SLACK);
	if (!in_block)
		abort();
	for (int p = 0; p < c->dst_layout->n_planes; p++) {
		uint32_t ls =
			(uint32_t)c->dst_layout->bps[p] * (c->dst_w >> c->dst_layout->width_div[p]);
		uint32_t h = c->dst_h >> c->dst_layout->height_div[p];
		out_linesizes[p] = ls;
		out_blocks[p] = malloc((size_t)ls * h);
		if (!out_blocks[p])
			abort();
		/* Zero-fill: libswscale 7.1.5 leaves a handful of scattered bytes
		 * per row unwritten in some output formats (verified directly:
		 * NV12->YUY2 POINT leaves 7200 of 1843200 bytes at 0xCD prefill;
		 * valgrind confirms they are genuinely uninit, not written
		 * values). The C scaler's copy passes them through untouched, so
		 * both this harness and the Rust example zero-fill their output
		 * buffers — the gap bytes are then deterministic (0) on both
		 * sides and the hashes stay comparable. The Rust side's
		 * `vec![0u8]` is the same zero-fill. */
		memset(out_blocks[p], 0, (size_t)ls * h);
		out_ptrs[p] = out_blocks[p];
	}

	/* Deterministic LCG fill of the whole input block (one continuous
	 * stream over plane bytes in plane order, the R23 alignment gaps and
	 * the slack; the slack absorbs libswscale's one-byte-past-the-row
	 * read deterministically). */
	lcg_state = 0x2545F4914F6CDD1DULL + (uint64_t)(index + 1);
	for (size_t i = 0; i < in_total + SLACK; i++)
		in_block[i] = lcg_byte();
	for (int p = 0; p < c->src_layout->n_planes; p++)
		in_ptrs[p] = in_block + in_offsets[p];

	video_scaler_t *scaler = NULL;
	int ret = video_scaler_create(&scaler, &dst, &src, c->type);
	if (ret != VIDEO_SCALER_SUCCESS || !scaler) {
		fprintf(stderr, "case %zu %s: video_scaler_create failed: %d\n", index + 1, c->name,
			ret);
		exit(1);
	}

	bool ok = video_scaler_scale(scaler, out_ptrs, out_linesizes,
				     (const uint8_t *const *)in_ptrs, in_linesizes);
	if (!ok) {
		fprintf(stderr, "case %zu %s: video_scaler_scale failed\n", index + 1, c->name);
		exit(1);
	}

	/* FNV-1a 64 over the output plane bytes (plane order, continued). */
	uint64_t h = 0xcbf29ce484222325ULL;
	for (int p = 0; p < c->dst_layout->n_planes; p++) {
		h = fnv1a_64_continue(h, out_ptrs[p],
				      (size_t)out_linesizes[p] *
					      (c->dst_h >> c->dst_layout->height_div[p]));
	}
	video_scaler_destroy(scaler);

	printf("case %zu %s src=%s:%ux%u:%s:%s dst=%s:%ux%u:%s:%s type=%s fnv=%016llx\n", index + 1,
	       c->name, format_name(c->src_format), c->src_w, c->src_h, range_name(c->src_range),
	       cs_name(c->src_cs), format_name(c->dst_format), c->dst_w, c->dst_h,
	       range_name(c->dst_range), cs_name(c->dst_cs), type_name(c->type),
	       (unsigned long long)h);

	free(in_block);
	for (int p = 0; p < 4; p++)
		free(out_blocks[p]);
}

int main(void)
{
	printf("# P2-03.2 scaler reference goldens — generated by test/scaler-ref/scaler_ref.c\n");
	printf("# C reference: libobs/media-io/video-scaler-ffmpeg.c (pinned OBS 33.0.1, read-only)\n");
#if defined(__aarch64__)
	printf("# arch: aarch64\n");
#elif defined(__x86_64__)
	printf("# arch: x86_64\n");
#else
	printf("# arch: other\n");
#endif
	printf("# libswscale 0x%06x / libavutil 0x%06x\n", swscale_version(), avutil_version());
	/* The exact linked FFmpeg version string (av_version_info — e.g. the
	 * Debian package version of an upstream release; compared verbatim, not
	 * parsed, by the P2-03.4 golden test's version gate). */
	printf("# ffmpeg %s\n", av_version_info());
	printf("# regen: LIBOBS=<libobs> test/scaler-ref/build.sh && test/scaler-ref/scaler_ref > test/scaler-ref/conversions.golden\n");
	printf("# buffers: natural strides, LCG fill (seed 0x2545F4914F6CDD1D + case index, byte = state >> 33);\n");
	printf("#          hash: FNV-1a 64 over output plane bytes (plane order, linesize*height each)\n");
	for (size_t i = 0; i < sizeof(CASES) / sizeof(CASES[0]); i++)
		run_case(i, &CASES[i]);
	return 0;
}