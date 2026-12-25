/* P2-06.2 — the C reference dumper for the swresample wrapper's 1-LSB
 * Done-when ("output within 1 LSB of C for 5 conversions").
 *
 * This harness compiles the **pinned C reference itself** —
 * /home/ripmav/projects/obs-studio/libobs/media-io/audio-resampler-ffmpeg.c
 * (read-only pin, OBS 33.0.1) — via `#include`, unmodified. Its only
 * libobs dependencies are the allocator (bmem.h: bmalloc/brealloc/bfree;
 * bzalloc is a static inline there) and the log function (base.h: blog),
 * shimmed below — everything else (the speaker-layout → swr channel
 * mapping, the format mapping, the ts-offset arithmetic, the mono-upmix
 * matrix) is the real pinned C, compiled against the host FFmpeg 7.1.5
 * headers + libraries, exactly like the Rust wrapper under test.
 *
 * Usage: swr_ref_dump <id>   (id 1..5 — see the `conv` table below)
 *
 * Output protocol (consumed by
 * crates/obs-media-io/tests/resampler_swresample.rs):
 *
 *   spec <id> <src_rate> <src_fmt> <src_spk> <dst_rate> <dst_fmt> <dst_spk> <calls> <in_frames>
 *   call <i> frames <n> ts_offset <ns>
 *   hex <...4096 hex chars...>        (zero or more lines; the output
 *                                      planes 0..output_planes-1 of that
 *                                      call, concatenated, hex-encoded)
 *
 * The enum values printed in `spec` are the C enums' numeric values
 * (enum audio_format / enum speaker_layout); the Rust side mirrors them
 * and asserts the parsed spec equals its own conversion table — the two
 * sides cannot drift silently.
 *
 * Input generation (mirrored bit-for-bit in the Rust test): xorshift64,
 * seed 0x2545F4914F6CDD1D, one draw per sample (frame-major, then
 * channel); integer formats take the low bits of the draw, f32 inputs are
 * built from the draw's bits (mantissa (x>>32)&0x7FFFFF → [1,2), sign
 * bit (x>>20)&1, then an exact ×0.5 halving → [-1,-0.5] ∪ [0.5,1]). No
 * f32 arithmetic beyond the exact halving, so -ffp-contract (or anything
 * else FP-contracty) cannot perturb the input.
 *
 * Build (see run-compare.sh):
 *   cc -O2 -ffp-contract=off -o swr_ref_dump swr_ref.c \
 *      -I$OBS_SOURCE/libobs/media-io \
 *      $(pkg-config --cflags --libs libswresample libavutil libavformat)
 */
#include <stdarg.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

/* ------------------------------------------------------- libobs shims */

/* audio-resampler-ffmpeg.c pulls in ../util/bmem.h (allocator) and, via
 * it, util/base.h (blog). Only these three symbols + blog are needed. */
void *bmalloc(size_t size)
{
	return malloc(size);
}

void *brealloc(void *ptr, size_t size)
{
	return realloc(ptr, size);
}

void bfree(void *ptr)
{
	free(ptr);
}

void blog(int log_level, const char *format, ...)
{
	(void)log_level;
	(void)format;
	va_list ap;
	va_start(ap, format);
	va_end(ap);
}

/* --------------------------------------------- the pinned C, verbatim */

#include "audio-resampler-ffmpeg.c"

/* ------------------------------------------------------ conversion ids */

struct conv {
	uint32_t src_rate;
	enum audio_format src_fmt;
	enum speaker_layout src_spk;
	uint32_t dst_rate;
	enum audio_format dst_fmt;
	enum speaker_layout dst_spk;
	uint32_t calls;
	uint32_t in_frames;
};

/* The 5 conversions (the Done-when axes — see the Rust test + the
 * P2-06.2 report for the coverage rationale):
 *  1 mono→stereo S16 44100→48000: layout mapping + upmix row 1 + rate up
 *  2 stereo→5.1 FLT 48000→44100: default rematrix + rate down (delay)
 *  3 stereo→5.1 S16→S16P 44100→48000: planar dst + format mapping + rate up
 *  4 mono→4.1 S16 48000→48000: the AV_CHANNEL_LAYOUT_4POINT1 override +
 *    upmix row 4 (LFE zeroed)
 *  5 stereo→stereo S32→FLT 22050→44100, 3 calls: rate up + int→float +
 *    multi-call delay / ts_offset accumulation */
static const struct conv convs[] = {
	{44100, AUDIO_FORMAT_16BIT, SPEAKERS_MONO, 48000, AUDIO_FORMAT_16BIT, SPEAKERS_STEREO, 1, 1024},
	{48000, AUDIO_FORMAT_FLOAT, SPEAKERS_STEREO, 44100, AUDIO_FORMAT_FLOAT, SPEAKERS_5POINT1, 1, 1024},
	{44100, AUDIO_FORMAT_16BIT, SPEAKERS_STEREO, 48000, AUDIO_FORMAT_16BIT_PLANAR, SPEAKERS_5POINT1, 1, 1024},
	{48000, AUDIO_FORMAT_16BIT, SPEAKERS_MONO, 48000, AUDIO_FORMAT_16BIT, SPEAKERS_4POINT1, 1, 1024},
	{22050, AUDIO_FORMAT_32BIT, SPEAKERS_STEREO, 44100, AUDIO_FORMAT_FLOAT, SPEAKERS_STEREO, 3, 512},
};

/* --------------------------------------------------- input generation */

static uint64_t rs_state = 0x2545F4914F6CDD1DULL;

static uint64_t rnd(void)
{
	rs_state ^= rs_state << 13;
	rs_state ^= rs_state >> 7;
	rs_state ^= rs_state << 17;
	return rs_state;
}

/* One draw → a deterministic f32 in [-1,-0.5] ∪ [0.5,1] (bit-built, then
 * an exact ×0.5; no rounding-sensitive arithmetic). */
static float rnd_f32(uint64_t x)
{
	uint32_t bits = 0x3F000000u | ((uint32_t)(x >> 32) & 0x7FFFFFu);
	if ((x >> 20) & 1u)
		bits |= 0x80000000u;
	float v;
	memcpy(&v, &bits, sizeof(v));
	return v * 0.5f;
}

static void put_sample(uint8_t *dst, int fmt, uint64_t x)
{
	switch (fmt) {
	case AV_SAMPLE_FMT_U8:
	case AV_SAMPLE_FMT_U8P:
		dst[0] = (uint8_t)x;
		break;
	case AV_SAMPLE_FMT_S16:
	case AV_SAMPLE_FMT_S16P: {
		int16_t v = (int16_t)(uint16_t)x;
		memcpy(dst, &v, sizeof(v));
		break;
	}
	case AV_SAMPLE_FMT_S32:
	case AV_SAMPLE_FMT_S32P: {
		int32_t v = (int32_t)(uint32_t)x;
		memcpy(dst, &v, sizeof(v));
		break;
	}
	case AV_SAMPLE_FMT_FLT:
	case AV_SAMPLE_FMT_FLTP: {
		float v = rnd_f32(x);
		memcpy(dst, &v, sizeof(v));
		break;
	}
	default:
		fprintf(stderr, "bad fmt %d\n", fmt);
		exit(1);
	}
}

/* ------------------------------------------------------------- output */

static void print_hex(const uint8_t *buf, size_t len)
{
	static const char digits[] = "0123456789abcdef";
	size_t i = 0;
	while (i < len) {
		size_t chunk = len - i < 2048 ? len - i : 2048;
		fputs("hex ", stdout);
		for (size_t j = 0; j < chunk * 2; j++)
			putchar(digits[(buf[i + j / 2] >> (4 * (1 - j % 2))) & 0xF]);
		putchar('\n');
		i += chunk;
	}
	if (len == 0)
		fputs("hex\n", stdout);
}

int main(int argc, char **argv)
{
	if (argc != 2) {
		fprintf(stderr, "usage: %s <id 1..%zu>\n", argv[0], sizeof(convs) / sizeof(convs[0]));
		return 2;
	}
	int id = atoi(argv[1]);
	if (id < 1 || (size_t)id > sizeof(convs) / sizeof(convs[0])) {
		fprintf(stderr, "id out of range\n");
		return 2;
	}
	const struct conv *c = &convs[id - 1];

	printf("spec %d %u %d %d %u %d %d %d %d\n", id, c->src_rate, (int)c->src_fmt, (int)c->src_spk,
	       c->dst_rate, (int)c->dst_fmt, (int)c->dst_spk, c->calls, c->in_frames);

	/* The input planes — the src geometry, generated deterministically. */
	size_t n_planes = get_audio_planes(c->src_fmt, c->src_spk);
	uint32_t n_ch = get_audio_channels(c->src_spk);
	int src_fmt_av = convert_audio_format(c->src_fmt);
	bool src_planar = is_audio_planar(c->src_fmt);
	int bpc = (int)get_audio_bytes_per_channel(c->src_fmt);

	uint8_t **in = calloc(n_planes, sizeof(*in));
	for (size_t p = 0; p < n_planes; p++)
		in[p] = calloc((size_t)c->in_frames * (src_planar ? bpc : n_ch * bpc), 1);
	for (uint32_t f = 0; f < c->in_frames; f++) {
		for (uint32_t ch = 0; ch < n_ch; ch++) {
			uint64_t x = rnd();
			uint8_t *plane = in[src_planar ? ch : 0];
			size_t off = (size_t)f * (src_planar ? bpc : n_ch * bpc) +
				     (src_planar ? 0 : ch * bpc);
			put_sample(plane + off, src_fmt_av, x);
		}
	}

	struct resample_info dst = {c->dst_rate, c->dst_fmt, c->dst_spk};
	struct resample_info src = {c->src_rate, c->src_fmt, c->src_spk};
	bool dst_planar = is_audio_planar(c->dst_fmt);
	uint32_t dst_ch = get_audio_channels(c->dst_spk);
	size_t dst_bpc = get_audio_bytes_per_channel(c->dst_fmt);
	audio_resampler_t *rs = audio_resampler_create(&dst, &src);
	if (!rs) {
		fprintf(stderr, "audio_resampler_create failed\n");
		return 1;
	}

	for (uint32_t i = 0; i < c->calls; i++) {
		uint8_t *output[MAX_AV_PLANES] = {0};
		uint32_t out_frames = 0;
		uint64_t ts_offset = 0;
		bool ok = audio_resampler_resample(rs, output, &out_frames, &ts_offset,
						   (const uint8_t *const *)in, c->in_frames);
		if (!ok) {
			fprintf(stderr, "audio_resampler_resample failed\n");
			return 1;
		}
		printf("call %d frames %u ts_offset %llu\n", i, out_frames,
		       (unsigned long long)ts_offset);
		for (uint32_t p = 0; p < rs->output_planes; p++) {
			size_t plane_len = dst_planar ? (size_t)out_frames * dst_bpc
						  : (size_t)out_frames * dst_ch * dst_bpc;
			print_hex(output[p], plane_len);
		}
	}

	audio_resampler_destroy(rs);
	for (size_t p = 0; p < n_planes; p++)
		free(in[p]);
	free(in);
	return 0;
}