/*
 * obs-ref-dump (WP-39, P0-14.4): media dump.
 *
 *  - mix_audio: the C function is `static inline` in libobs/obs-audio.c
 *    (33.0.1, line ~90) and needs the full obs_source_t. This is a
 *    verbatim copy of the function body with minimal stand-in types that
 *    keep every field access and every arithmetic step identical.
 *  - format-conversion.c: all six exported YUV compress/decompress
 *    functions over a generated 64x36 gradient, FNV-1a-64 hashed.
 *  - video-matrices.c (P2-02.3): all 54 conversion tables (the file is
 *    #included, not linked, so the dumper reaches the file-static tables)
 *    plus the video_format_get_parameters / _for_format grid — the same
 *    line format as the mediaconv runner's `vparams` command.
 *  - media-io/audio-math.h (P2-07.1): mul_to_db/db_to_mul (static inline,
 *    #included not linked) over the mediaconv/42-audio-db edge set plus a
 *    sample grid — the first libm-derived section in this dump (see the
 *    determinism note below for why that is deliberate here).
 *
 * Determinism: the "sine" waves are pure-arithmetic (fixed-point triangle
 * ramps), NOT libm sinf — libm sinf differs by ULPs across glibc/musl/
 * macOS and would break the 3-OS golden. The mix_audio arithmetic (the
 * behaviour under test) is waveform-independent.
 *
 * Exception (P2-07.1): the `# media/audio-math` section IS libm-dependent
 * (log10f/powf) — deliberately, because its edge block must stay
 * byte-identical to the committed conformance vector mediaconv/42-audio-
 * db, which is itself C log10f/powf output; the C cannot be byte-matched
 * without calling the same libm. The CI byte-diff (conformance job,
 * "reference dump") runs on x86_64 ubuntu-latest only — the 3-OS matrix
 * job runs the Rust tolerance tests (S-013 §2, 1e-6), never regenerates
 * this golden — so the section is pinned to one glibc today. A future
 * glibc log10f/powf ULP change would re-diff it (a false red, unrelated
 * to the port); the remedy is a golden regen via build.sh, as for any
 * ref-dump section. Tracked in docs/tests/media-audio-math.md.
 */
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "media-io/audio-io.h"
#include "media-io/audio-math.h"
#include "media-io/format-conversion.h"
#include "util/util_uint64.h"

/* P2-02.3: video-matrices.c is #included instead of linked (build.sh drops
 * it from the link line): the dumper must reach the file-static
 * format_info/bpp_info tables to dump all 54 matrices bit for bit — the
 * public API only exposes the bpc 8/10/12/16 tables. Same compile recipe
 * and headers as the conformance build. */
#include "media-io/video-matrices.c"

extern uint32_t next_u32(void);
extern void rd_reset_prng(void);

#define CASES 32
#define W 64
#define H 36
#define SR 48000

/* --- mix_audio: verbatim copy (obs-audio.c:90-124, 33.0.1) --- */
struct rd_audio_output_data
{
	float *data[MAX_AUDIO_CHANNELS];
};
struct rd_source
{
	uint64_t audio_ts;
	float *audio_output_buf[MAX_AUDIO_MIXES][MAX_AUDIO_CHANNELS];
};
struct rd_ts_info
{
	uint64_t start;
	uint64_t end;
};
static size_t convert_time_to_frames(size_t sample_rate, uint64_t t)
{
	return (size_t)util_mul_div64(t, sample_rate, 1000000000ULL);
}
static void mix_audio(struct rd_audio_output_data *mixes, struct rd_source *source, size_t channels, size_t sample_rate,
		      struct rd_ts_info *ts)
{
	size_t total_floats = AUDIO_OUTPUT_FRAMES;
	size_t start_point = 0;

	if (source->audio_ts < ts->start || ts->end <= source->audio_ts)
		return;

	if (source->audio_ts != ts->start) {
		start_point = convert_time_to_frames(sample_rate, source->audio_ts - ts->start);
		if (start_point == AUDIO_OUTPUT_FRAMES)
			return;

		total_floats -= start_point;
	}

	for (size_t mix_idx = 0; mix_idx < MAX_AUDIO_MIXES; mix_idx++) {
		for (size_t ch = 0; ch < channels; ch++) {
			register float *mix = mixes[mix_idx].data[ch];
			register float *aud = source->audio_output_buf[mix_idx][ch];
			register float *end;

			mix += start_point;
			end = aud + total_floats;

			while (aud < end)
				*(mix++) += *(aud++);
		}
	}
}

/* FNV-1a 64 */
static uint64_t fnv1a64(const uint8_t *data, size_t len)
{
	uint64_t h = 1469598103934665603ULL;
	for (size_t i = 0; i < len; i++) {
		h ^= data[i];
		h *= 1099511628211ULL;
	}
	return h;
}
static uint64_t fnv_f32(const float *data, size_t n)
{
	return fnv1a64((const uint8_t *)data, n * sizeof(float));
}

/* fixed-point triangle wave: period 1024 samples, amplitude 1.0, no libm */
static void fill_wave(float *buf, size_t n, int period, float gain)
{
	for (size_t i = 0; i < n; i++) {
		int p = (int)(i % (size_t)period);
		float t;
		if (p < period / 4)
			t = 4.0f * ((float)p / (float)period) + 0.5f;
		else if (p < period / 2)
			t = 1.0f;
		else if (p < 3 * period / 4)
			t = 3.0f - 4.0f * ((float)p / (float)period) - 0.5f;
		else
			t = -1.0f;
		buf[i] = t * gain;
	}
}

static void rd_dump_audio(void)
{
	printf("# media/mix_audio\n");
	rd_reset_prng();

	static float wave0[AUDIO_OUTPUT_FRAMES];
	static float wave1[AUDIO_OUTPUT_FRAMES];
	fill_wave(wave0, AUDIO_OUTPUT_FRAMES, 256, 0.5f);
	fill_wave(wave1, AUDIO_OUTPUT_FRAMES, 512, 0.25f);

	/* ts offsets: 0, 1 frame, quarter, half, near-end, outside */
	/* 0, 1 frame (25000ns -> 1), 2 frames, 512 frames, 1024 frames (start_point ==
	 * AUDIO_OUTPUT_FRAMES -> early return), outside the window */
	static const uint64_t ts_offsets[7] = {0, 25000ULL, 50000ULL, 10666667ULL, 21333333ULL, 21333334ULL, 2000000000ULL};
	static const uint64_t ts_start = 500000000ULL;
	/* wide window (the function does not check its length); offsets are kept to
	 * start_point <= 1024 because start_point > AUDIO_OUTPUT_FRAMES is an
	 * unguarded size_t underflow in the C (latent defect, pinned in the ODD) */
	static const uint64_t ts_end = 600000000ULL; /* start + 100 ms */

	for (int c = 0; c < CASES; c++) {
		uint64_t offset = ts_offsets[c % 7];
		int channels = 1 + (c % 3); /* 1..3 */
		static float mix_buf[MAX_AUDIO_MIXES][MAX_AUDIO_CHANNELS][AUDIO_OUTPUT_FRAMES];
		static float src_buf[MAX_AUDIO_MIXES][MAX_AUDIO_CHANNELS][AUDIO_OUTPUT_FRAMES];

		for (int mi = 0; mi < MAX_AUDIO_MIXES; mi++)
			for (int ch = 0; ch < MAX_AUDIO_CHANNELS; ch++) {
				memset(mix_buf[mi][ch], 0, AUDIO_OUTPUT_FRAMES * sizeof(float));
				if (ch < channels) {
					memcpy(src_buf[mi][ch], (ch == 0) ? wave0 : wave1, AUDIO_OUTPUT_FRAMES * sizeof(float));
				} else {
					memset(src_buf[mi][ch], 0, AUDIO_OUTPUT_FRAMES * sizeof(float));
				}
			}

		struct rd_source src;
		memset(&src, 0, sizeof(src));
		src.audio_ts = ts_start + offset;
		for (int mi = 0; mi < MAX_AUDIO_MIXES; mi++)
			for (int ch = 0; ch < MAX_AUDIO_CHANNELS; ch++)
				src.audio_output_buf[mi][ch] = src_buf[mi][ch];

		struct rd_audio_output_data mixes[MAX_AUDIO_MIXES];
		for (int mi = 0; mi < MAX_AUDIO_MIXES; mi++)
			for (int ch = 0; ch < MAX_AUDIO_CHANNELS; ch++)
				mixes[mi].data[ch] = mix_buf[mi][ch];

		struct rd_ts_info ts = {ts_start, ts_end};
		mix_audio(mixes, &src, (size_t)channels, (size_t)SR, &ts);

		printf("case %d: ts_offset=%llu channels=%d ch0_hash=0x%016llx ch1_hash=0x%016llx first8=%.9g %.9g %.9g %.9g %.9g %.9g %.9g %.9g\n",
		       c, (unsigned long long)offset, channels, (unsigned long long)fnv_f32(mix_buf[0][0], AUDIO_OUTPUT_FRAMES),
		       (unsigned long long)fnv_f32(mix_buf[0][1], AUDIO_OUTPUT_FRAMES), mix_buf[0][0][0], mix_buf[0][0][1],
		       mix_buf[0][0][2], mix_buf[0][0][3], mix_buf[0][0][4], mix_buf[0][0][5], mix_buf[0][0][6],
		       mix_buf[0][0][7]);
	}
}

/* 64x36 uyvx gradient (u=y*2, v=x*2, lum=(x*3+y*5)&0xff) */
static void make_uyvx(uint8_t *out)
{
	for (int y = 0; y < H; y++) {
		for (int x = 0; x < W; x++) {
			uint8_t lum = (uint8_t)((x * 3 + y * 5) & 0xff);
			uint8_t u = (uint8_t)((y * 2) & 0xff);
			uint8_t v = (uint8_t)((x * 2) & 0xff);
			out[(y * W + x) * 4 + 0] = u;
			out[(y * W + x) * 4 + 1] = lum;
			out[(y * W + x) * 4 + 2] = v;
			out[(y * W + x) * 4 + 3] = lum;
		}
	}
}

#define PLANE(name) static uint8_t name[H * W]
PLANE(i420_y);
PLANE(i420_u);
PLANE(i420_v);
static uint8_t nv12_y[W * H];
static uint8_t nv12_uv[W * H];
PLANE(i444_y);
PLANE(i444_u);
PLANE(i444_v);
static uint8_t uyvx[W * H * 4];
static uint8_t out_uyvx[W * H * 4];
static uint8_t out_uyvx2[W * H * 4];
static uint8_t yuv422[W * H * 2]; /* per row: W/2 uint32 words [y0,u,y1,v] = 2W bytes (audit B1: W*H overflowed the fill loop) */

static void rd_dump_pixels(void)
{
	printf("# media/pixels\n");
	make_uyvx(uyvx);

	uint8_t *i420_out[3] = {i420_y, i420_u, i420_v};
	const uint8_t *i420_in[3] = {i420_y, i420_u, i420_v};
	uint32_t i420_linesize[3] = {W, W / 2, W / 2};
	uint8_t *nv12_out[2] = {nv12_y, nv12_uv};
	const uint8_t *nv12_in[2] = {nv12_y, nv12_uv};
	uint32_t nv12_linesize[2] = {W, W};
	uint8_t *i444_out[3] = {i444_y, i444_u, i444_v};
	uint32_t i444_linesize[3] = {W, W, W};

	memset(i420_y, 0, sizeof(i420_y));
	memset(i420_u, 0, sizeof(i420_u));
	memset(i420_v, 0, sizeof(i420_v));
	compress_uyvx_to_i420(uyvx, W * 4, 0, H, i420_out, i420_linesize);
	printf("i420: y=0x%016llx u=0x%016llx v=0x%016llx\n", (unsigned long long)fnv1a64(i420_y, sizeof(i420_y)),
	       (unsigned long long)fnv1a64(i420_u, sizeof(i420_u)), (unsigned long long)fnv1a64(i420_v, sizeof(i420_v)));

	memset(nv12_y, 0, sizeof(nv12_y));
	memset(nv12_uv, 0, sizeof(nv12_uv));
	compress_uyvx_to_nv12(uyvx, W * 4, 0, H, nv12_out, nv12_linesize);
	printf("nv12: y=0x%016llx uv=0x%016llx\n", (unsigned long long)fnv1a64(nv12_y, sizeof(nv12_y)),
	       (unsigned long long)fnv1a64(nv12_uv, sizeof(nv12_uv)));

	memset(i444_y, 0, sizeof(i444_y));
	memset(i444_u, 0, sizeof(i444_u));
	memset(i444_v, 0, sizeof(i444_v));
	convert_uyvx_to_i444(uyvx, W * 4, 0, H, i444_out, i444_linesize);
	printf("i444: y=0x%016llx u=0x%016llx v=0x%016llx\n", (unsigned long long)fnv1a64(i444_y, sizeof(i444_y)),
	       (unsigned long long)fnv1a64(i444_u, sizeof(i444_u)), (unsigned long long)fnv1a64(i444_v, sizeof(i444_v)));

	/* round trip nv12 -> uyvx */
	memset(out_uyvx, 0, sizeof(out_uyvx));
	decompress_nv12(nv12_in, nv12_linesize, 0, H, out_uyvx, W * 4);
	printf("nv12_roundtrip: uyvx=0x%016llx equal_to_source=%d\n", (unsigned long long)fnv1a64(out_uyvx, sizeof(out_uyvx)),
	       memcmp(out_uyvx, uyvx, sizeof(uyvx)) == 0);

	/* round trip i420 -> uyvx */
	memset(out_uyvx2, 0, sizeof(out_uyvx2));
	decompress_420(i420_in, i420_linesize, 0, H, out_uyvx2, W * 4);
	printf("i420_roundtrip: uyvx=0x%016llx equal_to_source=%d\n", (unsigned long long)fnv1a64(out_uyvx2, sizeof(out_uyvx2)),
	       memcmp(out_uyvx2, uyvx, sizeof(uyvx)) == 0);

	/* 422: interleaved little-endian 32-bit words [y0, u, y1, v] per
	 * pixel pair; row = W/2 words. With in_linesize=W the rows are read
	 * overlapping: the pinned hash pins C-vs-Rust equivalence for this
	 * input shape, not real non-overlapping 422 rows (audit S1). */
	for (int y = 0; y < H; y++) {
		for (int k = 0; k < W / 2; k++) {
			uint8_t y0 = uyvx[(y * W + 2 * k) * 4 + 1];
			uint8_t y1 = uyvx[(y * W + 2 * k + 1) * 4 + 1];
			uint8_t u = uyvx[(y * W + 2 * k) * 4 + 0];
			uint8_t v = uyvx[(y * W + 2 * k) * 4 + 2];
			((uint32_t *)yuv422)[y * (W / 2) + k] = (uint32_t)(y0 | (u << 8) | (y1 << 16) | (v << 24));
		}
	}
	for (int leading = 0; leading < 2; leading++) {
		memset(out_uyvx, 0, sizeof(out_uyvx));
		decompress_422(yuv422, W, 0, H, out_uyvx, W * 4, (bool)leading);
		printf("yuv422_leading_lum=%d: uyvx=0x%016llx equal_to_source=%d\n", leading,
		       (unsigned long long)fnv1a64(out_uyvx, sizeof(out_uyvx)), memcmp(out_uyvx, uyvx, sizeof(uyvx)) == 0);
	}
}

/* partial-range conversion: rows 4..8 only (exercises start_y/end_y) */
static void rd_dump_pixels_range(void)
{
	printf("# media/pixels_range\n");
	uint8_t *i420_out[3] = {i420_y, i420_u, i420_v};
	uint32_t linesize[3] = {W, W / 2, W / 2};
	memset(i420_y, 0, sizeof(i420_y));
	memset(i420_u, 0, sizeof(i420_u));
	memset(i420_v, 0, sizeof(i420_v));
	compress_uyvx_to_i420(uyvx, W * 4, 4, 8, i420_out, linesize);
	printf("i420 rows4..8: y=0x%016llx u=0x%016llx v=0x%016llx\n", (unsigned long long)fnv1a64(i420_y, sizeof(i420_y)),
	       (unsigned long long)fnv1a64(i420_u, sizeof(i420_u)), (unsigned long long)fnv1a64(i420_v, sizeof(i420_v)));
}

/* ------------------------------------------------------------------------- P2-02.3: colour matrices */

/* All 54 tables: 3 format sets (601, 709, 2100_PQ) × bpc 8..16 × {partial,
 * full}, straight out of the C tables (R53 pins the construction order). */
static void rd_dump_matrices(void)
{
	printf("# media/matrices\n");
	/* The C builds the tables lazily on the first parameters call; trigger
	 * that here so the dump does not depend on the section order. */
	initialize_matrices();
	for (size_t i = 0; i < NUM_FORMATS; i++) {
		for (uint32_t bpc = 8; bpc <= 16; bpc++) {
			const uint32_t idx = bpc - 8;
			for (int full = 0; full <= 1; full++) {
				printf("m cs=%d bpc=%u full=%d\n", (int)format_info[i].color_space, bpc, full);
				for (int r = 0; r < 4; r++) {
					printf(" ");
					for (int c = 0; c < 4; c++)
						printf(" %.9g", format_info[i].matrix[idx][full][r * 4 + c]);
					printf("\n");
				}
			}
		}
	}
}

/* One vparams case in the mediaconv runner's line format
 * (gen/mediaconv_runner.c cmd_vparams); trailing `nomin`/`nomax` tokens
 * mark the NULL-pointer cases (R55), which the runner's output cannot
 * show (the sentinel does). */
static void rd_print_params(const char *cs, const char *range, const char *fmt, bool ok,
			    bool nomin_null, bool nomax_null, const float m[16], const float mn[3], const float mx[3])
{
	printf("vparams cs=%s range=%s fmt=%s ok=%d%s%s\n", cs, range, fmt, ok, nomin_null ? " nomin" : "",
	       nomax_null ? " nomax" : "");
	for (int r = 0; r < 4; r++) {
		printf("  row%d", r);
		for (int c = 0; c < 4; c++)
			printf(" %.9g", m[r * 4 + c]);
		printf("\n");
	}
	printf("  min");
	for (int i = 0; i < 3; i++)
		printf(" %.9g", mn[i]);
	printf("\n  max");
	for (int i = 0; i < 3; i++)
		printf(" %.9g", mx[i]);
	printf("\n");
}

/* The parameters API over the full (colorspace, range, format) grid:
 * every colourspace enumerator + the three unknown probes (6, 99, -1 —
 * R50 false path), every range value class (DEFAULT, PARTIAL, FULL, 7 —
 * R51/Q-5b), and the format classes covering every bit depth (R52:
 * I420/RGBA 8, I010 10, I412 12, P216 16). */
static void rd_dump_params(void)
{
	printf("# media/params\n");
	static const int cses[] = {0, 1, 2, 3, 4, 5, 6, 99, -1};
	static const int ranges[] = {0, 1, 2, 7};
	static const int fmts[] = {1, 6, 17, 20, 22}; /* I420, RGBA, I010, I412, P216 */

	for (size_t c = 0; c < sizeof(cses) / sizeof(cses[0]); c++) {
		for (size_t r = 0; r < sizeof(ranges) / sizeof(ranges[0]); r++) {
			char cs_s[16], range_s[16];
			snprintf(cs_s, sizeof(cs_s), "%d", cses[c]);
			snprintf(range_s, sizeof(range_s), "%d", ranges[r]);

			/* video_format_get_parameters (no format argument) */
			float m[16], mn[3], mx[3];
			for (int i = 0; i < 16; i++)
				m[i] = 7.0f; /* sentinel: shows whether the function wrote the value */
			for (int i = 0; i < 3; i++)
				mn[i] = mx[i] = 7.0f;
			bool ok = video_format_get_parameters(cses[c], ranges[r], m, mn, mx);
			rd_print_params(cs_s, range_s, "-", ok, false, false, m, mn, mx);

			/* video_format_get_parameters_for_format */
			for (size_t f = 0; f < sizeof(fmts) / sizeof(fmts[0]); f++) {
				for (int i = 0; i < 16; i++)
					m[i] = 7.0f;
				for (int i = 0; i < 3; i++)
					mn[i] = mx[i] = 7.0f;
				char fmt_s[16];
				snprintf(fmt_s, sizeof(fmt_s), "%d", fmts[f]);
				ok = video_format_get_parameters_for_format(cses[c], ranges[r], fmts[f], m, mn, mx);
				rd_print_params(cs_s, range_s, fmt_s, ok, false, false, m, mn, mx);
			}
		}
	}

	/* R55: NULL min_range/max_range pointers are legal (not written;
	 * the sentinel stays). The four NULL combinations of script 30. */
	struct null_case {
		int cs, range, fmt;
		bool use_format, nomin_null, nomax_null;
	};
	static const struct null_case nulls[] = {{2, 1, 0, false, true, false}, {2, 1, 0, false, false, true},
					     {2, 1, 0, false, true, true},  {2, 2, 17, true, true, true}};
	for (size_t n = 0; n < sizeof(nulls) / sizeof(nulls[0]); n++) {
		const struct null_case *nc = &nulls[n];
		float m[16], mn[3], mx[3];
		for (int i = 0; i < 16; i++)
			m[i] = 7.0f;
		for (int i = 0; i < 3; i++)
			mn[i] = mx[i] = 7.0f;
		char cs_s[16], range_s[16], fmt_s[16];
		snprintf(cs_s, sizeof(cs_s), "%d", nc->cs);
		snprintf(range_s, sizeof(range_s), "%d", nc->range);
		bool ok;
		if (nc->use_format) {
			snprintf(fmt_s, sizeof(fmt_s), "%d", nc->fmt);
			ok = video_format_get_parameters_for_format(nc->cs, nc->range, nc->fmt, m,
								    nc->nomin_null ? NULL : mn, nc->nomax_null ? NULL : mx);
		} else {
			snprintf(fmt_s, sizeof(fmt_s), "-");
			ok = video_format_get_parameters(nc->cs, nc->range, m, nc->nomin_null ? NULL : mn,
							nc->nomax_null ? NULL : mx);
		}
		rd_print_params(cs_s, range_s, fmt_s, ok, nc->nomin_null, nc->nomax_null, m, mn, mx);
	}
}

/* P2-06.3: the resampler mix tables from audio-resampler-ffmpeg.c. That
 * file needs the libswresample/libavutil headers (unavailable to the
 * dumper build — the P2-06.2 deferral), so this is a verbatim copy of the
 * file-local mono-upmix matrix constant + a name-mirror of
 * `convert_speaker_layout` (the C returns AV_CH_LAYOUT_* masks; the
 * dumper prints the mask symbols the C switch names — the OBS-side
 * mapping is what is pinned here, the mask values are FFmpeg's). Same
 * verbatim-copy precedent as mix_audio above. */
static const double rd_mono_upmix_matrix[MAX_AUDIO_CHANNELS][MAX_AUDIO_CHANNELS] = {
	{1},
	{1, 1},
	{1, 1, 0},
	{1, 1, 1, 1},
	{1, 1, 1, 0, 1},
	{1, 1, 1, 1, 1, 1},
	{1, 1, 1, 0, 1, 1, 1},
	{1, 1, 1, 0, 1, 1, 1, 1},
};

static const char *rd_speaker_av_layout(int layout)
{
	switch (layout) {
	case SPEAKERS_UNKNOWN:
		return "0";
	case SPEAKERS_MONO:
		return "AV_CH_LAYOUT_MONO";
	case SPEAKERS_STEREO:
		return "AV_CH_LAYOUT_STEREO";
	case SPEAKERS_2POINT1:
		return "AV_CH_LAYOUT_SURROUND";
	case SPEAKERS_4POINT0:
		return "AV_CH_LAYOUT_4POINT0";
	case SPEAKERS_4POINT1:
		return "AV_CH_LAYOUT_4POINT1";
	case SPEAKERS_5POINT1:
		return "AV_CH_LAYOUT_5POINT1_BACK";
	case SPEAKERS_7POINT1:
		return "AV_CH_LAYOUT_7POINT1";
	}
	return "0";
}

static void rd_dump_resampler(void)
{
	printf("# media/resampler\n");
	for (int row = 0; row < MAX_AUDIO_CHANNELS; row++) {
		printf("matrix row=%d\n", row);
		printf(" ");
		for (int ch = 0; ch < MAX_AUDIO_CHANNELS; ch++)
			printf(" %g", rd_mono_upmix_matrix[row][ch]);
		printf("\n");
	}
	static const int spks[] = {SPEAKERS_UNKNOWN, SPEAKERS_MONO, SPEAKERS_STEREO, SPEAKERS_2POINT1,
				   SPEAKERS_4POINT0, SPEAKERS_4POINT1, SPEAKERS_5POINT1, SPEAKERS_7POINT1};
	for (size_t i = 0; i < sizeof(spks) / sizeof(spks[0]); i++)
		printf("layout spk=%d av=%s\n", spks[i], rd_speaker_av_layout(spks[i]));
}

/* P2-07.1: audio-math.h's mul_to_db/db_to_mul are static inline — the
 * header is included (not linked), so the dumper calls the C reference
 * directly, exactly like the mediaconv conformance runner does. The first
 * 27 lines mirror the committed vector mediaconv/42-audio-db (same tokens,
 * same order, same pf format → byte-identical lines); the grid lines add
 * sample points across the subnormal / f32-overflow (db ≈ 770.6) /
 * f32-underflow (db ≲ -903.09, half the smallest subnormal) edges. Values
 * print with the runner's pf(...,
 * 0): nan/inf/-inf words, else %.9g of the f32. */
static void rd_print_db(float v)
{
	if (isnan(v))
		fputs("nan", stdout);
	else if (isinf(v))
		fputs(v < 0 ? "-inf" : "inf", stdout);
	else
		printf("%.9g", (double)v);
}

static void rd_dump_audio_math(void)
{
	printf("# media/audio-math\n");
	static const char *const mul_tokens[] = {"1", "0", "-0", "0.5", "2",
						 "10", "0.1", "0.001", "1e-30",
						 "100", "-1", "inf", "nan"};
	static const char *const db_tokens[] = {"0", "-6", "6", "20", "-20",
						"-60", "3.0103", "-96", "40",
						"1000", "-1000", "inf", "-inf", "nan"};
	static const char *const grid_mul_tokens[] = {"1e-44", "1e-40", "1e-20", "1e-10", "1e-5",
						      "0.01", "3", "1e10", "1e20",
						      "1e30", "3e38"};
	static const char *const grid_db_tokens[] = {"-950", "-900", "-800", "-700", "-500",
						     "-300", "-100", "-50", "50",
						     "100", "300", "500", "700", "770",
						     "771", "800", "900"};
	for (size_t i = 0; i < sizeof(mul_tokens) / sizeof(mul_tokens[0]); i++) {
		printf("mul_to_db %s: ", mul_tokens[i]);
		rd_print_db(mul_to_db((float)strtod(mul_tokens[i], NULL)));
		printf("\n");
	}
	for (size_t i = 0; i < sizeof(db_tokens) / sizeof(db_tokens[0]); i++) {
		printf("db_to_mul %s: ", db_tokens[i]);
		rd_print_db(db_to_mul((float)strtod(db_tokens[i], NULL)));
		printf("\n");
	}
	for (size_t i = 0; i < sizeof(grid_mul_tokens) / sizeof(grid_mul_tokens[0]); i++) {
		printf("mul_to_db %s: ", grid_mul_tokens[i]);
		rd_print_db(mul_to_db((float)strtod(grid_mul_tokens[i], NULL)));
		printf("\n");
	}
	for (size_t i = 0; i < sizeof(grid_db_tokens) / sizeof(grid_db_tokens[0]); i++) {
		printf("db_to_mul %s: ", grid_db_tokens[i]);
		rd_print_db(db_to_mul((float)strtod(grid_db_tokens[i], NULL)));
		printf("\n");
	}
}

void obs_ref_dump_media(void)
{
	rd_dump_audio();
	rd_dump_pixels();
	rd_dump_pixels_range();
	rd_dump_matrices();
	rd_dump_params();
	rd_dump_resampler();
	rd_dump_audio_math();
}
