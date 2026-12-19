/*
 * P0-17 C baseline runner (WP-41).
 *
 * Measures the pinned 33.0.1 C reference workloads with a fixed workload +
 * a fixed number of timed runs (no adaptive iteration), and prints the
 * canonical bench JSON (schema 1 — see test/ref-bench/README.md) on stdout.
 *
 * Workloads:
 *   matmul4     — 1,000,000 dependent matrix4_mul over the pinned
 *                 libobs/graphics/matrix4.c. The multiplier is a bounded
 *                 affine matrix (rotation + small translation) so the
 *                 dependent chain never overflows f32.
 *   nv12_to_rgb — one 1920x1080 frame through decompress_nv12
 *                 (libobs/media-io/format-conversion.c): NV12 -> the packed
 *                 444 output, the CPU step of the NV12 -> RGB pipeline in
 *                 33.0.1 (the YUV -> RGB colour matrix is a shader there).
 *   compress_uyvx_to_i420 / compress_uyvx_to_nv12 /
 *   convert_uyvx_to_i444 / decompress_420 / decompress_422
 *               — P2-04.4: the five format converters of
 *                 libobs/media-io/format-conversion.c without a workload
 *                 yet (nv12_to_rgb already measures the sixth,
 *                 decompress_nv12), one 1920x1080 frame per run each (the
 *                 nv12_to_rgb pattern). The UYVX input is the same
 *                 deterministic gradient family as the nv12_to_rgb input.
 *                 decompress_422 uses the Q-4 linesize-as-pixel-count call
 *                 shape (conformance vector 25) with leading_lum = true
 *                 (YUY2) and a one-row input slack the last row's
 *                 over-read lands in (the init fill's row windows cover it
 *                 deterministically). The Rust-side mirrors live in
 *                 crates/obs-media-io/benches/p204_convert.rs (P2-04.4).
 *   audio_mix   — the REAL mix path: mix_audio (libobs/obs-audio.c:90-124,
 *                 33.0.1) copied VERBATIM with minimal stand-in types (the
 *                 ref-dump precedent, test/ref-dump/ref-dump-media.c).
 *                 Workload: 8 input sources ("8 tracks"), each contributing
 *                 AUDIO_OUTPUT_FRAMES (1024) frames at 48 kHz stereo into
 *                 all MAX_AUDIO_MIXES (6) mixes.
 *   audio_kernels — the P2-16 obs-source kernels (libobs/obs-source.c,
 *                 33.0.1): apply_audio_volume (5335, buffer half — which
 *                 calls multiply_output_audio 5252), process_audio_balancing
 *                 (4000, sine law), downmix_to_mono_planar (3980, 5.1) and
 *                 the process_audio_source_tick mask block (5442), copied
 *                 VERBATIM with minimal stand-in types (the same precedent;
 *                 the golden generator test/golden/gen/p216_kernels.c pins
 *                 these kernels' OUTPUTS, this workload measures their
 *                 SPEED). Workload: one kernel-suite pass — stereo 6-mix
 *                 gain (vol 0.5), stereo 1024-frame sine balance (0.25),
 *                 5.1 1024-frame downmix, stereo 6-mix mask replicate —
 *                 with the destructive kernels' inputs restored per pass
 *                 by copying precomputed ramp planes (the
 *                 deque_peek_front production shape; the restore is part
 *                 of both sides' measured pass).
 *
 * No scene-render bench: the C per-item render path (obs-scene.c ->
 * obs_source_video_render) needs the full graphics runtime (texrender,
 * shaders) which this standalone build does not have (documented
 * deviation, README). The Rust-side stand-in lives in
 * crates/obs-math/benches/p017.rs and mirrors the per-item CPU math of
 * obs-scene.c (33.0.1: set_item_transform lines 657-661 + the per-frame
 * gs_matrix_mul(&item->draw_transform) at line 964).
 *
 * Usage: ref-bench [--list] [--runs N] [--bench NAME]
 *
 * Build: test/ref-bench/build.sh (env: LIBOBS, OUT, CC, CONFORMANCE_EXTRA_CFLAGS).
 */
#include <errno.h>
#include <math.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>

#include "graphics/axisang.h"
#include "graphics/matrix4.h"
#include "media-io/audio-io.h"
#include "media-io/format-conversion.h"
#include "util/util_uint64.h"

#define MMUL_ITERS 1000000u
#define NV12_W 1920u
#define NV12_H 1080u
#define MIX_SOURCES 8
#define MIX_CHANNELS 2
#define SAMPLE_RATE 48000
#define DEFAULT_RUNS 30
#define WARMUP_RUNS 2

/* ------------------------------------------------------------------ */
/* audio_mix: the real mix path                                        */
/* ------------------------------------------------------------------ */

/* mix_audio is `static inline` in libobs/obs-audio.c (33.0.1, lines
 * 90-124) and is the function the production audio tick calls per
 * source. Verbatim copy of the function body (same precedent as
 * test/ref-dump/ref-dump-media.c); `struct audio_output_data` and the
 * MAX_AUDIO_MIXES/MAX_AUDIO_CHANNELS/AUDIO_OUTPUT_FRAMES constants are
 * the real ones from media-io/audio-io.h. Only `struct obs_source_t` is
 * a stand-in with the two fields mix_audio touches. */
struct rb_source
{
	uint64_t audio_ts;
	float *audio_output_buf[MAX_AUDIO_MIXES][MAX_AUDIO_CHANNELS];
};
struct rb_ts_info
{
	uint64_t start;
	uint64_t end;
};
static size_t convert_time_to_frames(size_t sample_rate, uint64_t t)
{
	return (size_t)util_mul_div64(t, sample_rate, 1000000000ULL);
}
static void mix_audio(struct audio_output_data *mixes, struct rb_source *source, size_t channels, size_t sample_rate,
		      struct rb_ts_info *ts)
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

/* ------------------------------------------------------------------ */
/* audio_kernels: the P2-16 obs-source kernels                         */
/* ------------------------------------------------------------------ */

/* obs-source.h: the balance types. */
enum rb_balance_type
{
	RB_BALANCE_TYPE_SINE_LAW,
	RB_BALANCE_TYPE_SQUARE_LAW,
	RB_BALANCE_TYPE_LINEAR,
};

/* STAND-IN: the obs_source_t fields the kernels touch. */
struct rb_gk_source
{
	float *audio_output_buf[MAX_AUDIO_MIXES][MAX_AUDIO_CHANNELS];
};

/* obs-source.c:5252 (`static inline`). */
static inline void rb_multiply_output_audio(struct rb_gk_source *source, size_t mix, size_t channels, float vol)
{
	register float *out = source->audio_output_buf[mix][0];
	register float *end = out + AUDIO_OUTPUT_FRAMES * channels;

	while (out < end)
		*(out++) *= vol;
}

/* obs-source.c:5335 — the buffer-arithmetic half of apply_audio_volume
 * (the action-queue dispatch is stateful; out of scope). STAND-IN:
 * `audio_mixers` a parameter. */
static void rb_apply_audio_volume(struct rb_gk_source *source, uint32_t audio_mixers, uint32_t mixers,
				  size_t channels, float vol)
{
	if (vol == 1.0f)
		return;

	if (vol == 0.0f || mixers == 0) {
		memset(source->audio_output_buf[0][0], 0,
		       AUDIO_OUTPUT_FRAMES * sizeof(float) * MAX_AUDIO_CHANNELS * MAX_AUDIO_MIXES);
		return;
	}

	for (size_t mix = 0; mix < MAX_AUDIO_MIXES; mix++) {
		uint32_t mix_and_val = (1 << mix);
		if ((audio_mixers & mix_and_val) != 0 && (mixers & mix_and_val) != 0)
			rb_multiply_output_audio(source, mix, channels, vol);
	}
}

/* obs-source.c:5442 — the mask block of process_audio_source_tick.
 * STAND-IN: `audio_mixers` a parameter; the buffers are
 * `source->audio_output_buf[mix][ch]`. */
static void rb_clear_or_replicate_mixes(struct rb_gk_source *source, uint32_t audio_mixers, uint32_t mixers,
					size_t channels, size_t size, bool audio_submix)
{
	for (size_t mix = 1; mix < MAX_AUDIO_MIXES; mix++) {
		uint32_t mix_and_val = (1 << mix);

		if (audio_submix) {
			if (mix > 1)
				break;

			mixers = 1;
			mix_and_val = 1;
		}

		if ((audio_mixers & mix_and_val) == 0 || (mixers & mix_and_val) == 0) {
			memset(source->audio_output_buf[mix][0], 0, size * channels);
			continue;
		}

		for (size_t ch = 0; ch < channels; ch++)
			memcpy(source->audio_output_buf[mix][ch], source->audio_output_buf[0][ch], size);
	}

	if (audio_submix)
		return;

	if ((audio_mixers & 1) == 0 || (mixers & 1) == 0)
		memset(source->audio_output_buf[0][0], 0, size * channels);
}

/* obs-source.c:4000. STAND-IN: `data` a parameter. Body verbatim. */
static void rb_process_audio_balancing(float **data, uint32_t frames, float balance,
				       enum rb_balance_type type)
{
	switch (type) {
	case RB_BALANCE_TYPE_SINE_LAW:
		for (uint32_t frame = 0; frame < frames; frame++) {
			data[0][frame] = data[0][frame] * sinf((1.0f - balance) * (M_PI / 2.0f));
			data[1][frame] = data[1][frame] * sinf(balance * (M_PI / 2.0f));
		}
		break;
	case RB_BALANCE_TYPE_SQUARE_LAW:
		for (uint32_t frame = 0; frame < frames; frame++) {
			data[0][frame] = data[0][frame] * sqrtf(1.0f - balance);
			data[1][frame] = data[1][frame] * sqrtf(balance);
		}
		break;
	case RB_BALANCE_TYPE_LINEAR:
		for (uint32_t frame = 0; frame < frames; frame++) {
			data[0][frame] = data[0][frame] * (1.0f - balance);
			data[1][frame] = data[1][frame] * balance;
		}
		break;
	default:
		break;
	}
}

/* obs-source.c:3980. STAND-IN: `channels`/`data` parameters. Body verbatim. */
static void rb_downmix_to_mono_planar(float **data, size_t channels, uint32_t frames)
{
	const float channels_i = 1.0f / (float)channels;

	for (size_t channel = 1; channel < channels; channel++) {
		for (uint32_t frame = 0; frame < frames; frame++)
			data[0][frame] += data[channel][frame];
	}

	for (uint32_t frame = 0; frame < frames; frame++)
		data[0][frame] *= channels_i;

	for (size_t channel = 1; channel < channels; channel++) {
		for (uint32_t frame = 0; frame < frames; frame++)
			data[channel][frame] = data[0][frame];
	}
}

/* The workload buffers + the golden generator's deterministic input fills
 * (test/golden/gen/p216_kernels.c — the same inputs the committed goldens
 * pin; keep the formulas in sync). */
#define AK_BALANCE 0.25f
#define AK_VOL 0.5f
#define AK_MIXERS 0xFFu
#define AK_MONO_CHANNELS 6 /* 5.1 */

static float vol_buf[MAX_AUDIO_MIXES][MAX_AUDIO_CHANNELS][AUDIO_OUTPUT_FRAMES];
static float bal_buf[2][AUDIO_OUTPUT_FRAMES];
static float mono_buf[MAX_AUDIO_CHANNELS][AUDIO_OUTPUT_FRAMES];
static float mask_buf[MAX_AUDIO_MIXES][MAX_AUDIO_CHANNELS][AUDIO_OUTPUT_FRAMES];
/* The precomputed reset sources (the ramp values, filled once in
 * init_data): the per-pass restore copies them into the kernel buffers —
 * the `deque_peek_front` production shape (a copy, not a recompute). */
static float vol_reset_src[MAX_AUDIO_MIXES][2][AUDIO_OUTPUT_FRAMES];
static float bal_reset_src[2][AUDIO_OUTPUT_FRAMES];
static float mono_reset_src[AK_MONO_CHANNELS][AUDIO_OUTPUT_FRAMES];
static struct rb_gk_source vol_src;
static struct rb_gk_source mask_src;
static float *bal_planes[2];
static float *mono_planes[MAX_AUDIO_CHANNELS];
static volatile float audio_kernels_sink;

static float ak_ramp(int ch, uint32_t f)
{
	return (float)((ch * 131 + f) % 256) / 255.0f - 0.5f;
}

static float ak_full_ramp(int mix, int ch, uint32_t f)
{
	return (float)((mix * 17 + ch * 53 + f) % 256) / 255.0f - 0.5f;
}

static uint64_t work_audio_kernels(void)
{
	/* The destructive kernels' inputs are restored per pass by copying
	 * the precomputed ramp planes (vol_reset_src/bal_reset_src/mono_reset_src, filled once
	 * in init_data) — the `deque_peek_front` production shape (the FIFO
	 * peek is a copy, not a recompute); the restore is part of BOTH
	 * sides' measured pass and uses the same primitive on both. Only the
	 * kernel footprint is restored (stereo planes 0-1 — contiguous per
	 * mix — and the 6 mono planes). The mask buffer is stable (mix 0 is
	 * the read-only copy source; mixes 1-5 planes 0-1 are overwritten
	 * every pass) and needs no reset. */
	for (int mix = 0; mix < MAX_AUDIO_MIXES; mix++)
		memcpy(&vol_buf[mix][0][0], &vol_reset_src[mix][0][0], 2 * AUDIO_OUTPUT_FRAMES * sizeof(float));
	memcpy(&bal_buf[0][0], &bal_reset_src[0][0], 2 * AUDIO_OUTPUT_FRAMES * sizeof(float));
	memcpy(&mono_buf[0][0], &mono_reset_src[0][0], AK_MONO_CHANNELS * AUDIO_OUTPUT_FRAMES * sizeof(float));

	rb_apply_audio_volume(&vol_src, AK_MIXERS, AK_MIXERS, 2, AK_VOL);
	rb_process_audio_balancing(bal_planes, AUDIO_OUTPUT_FRAMES, AK_BALANCE, RB_BALANCE_TYPE_SINE_LAW);
	rb_downmix_to_mono_planar(mono_planes, AK_MONO_CHANNELS, AUDIO_OUTPUT_FRAMES);
	rb_clear_or_replicate_mixes(&mask_src, AK_MIXERS, AK_MIXERS, 2, AUDIO_OUTPUT_FRAMES * sizeof(float), false);

	audio_kernels_sink += vol_buf[MAX_AUDIO_MIXES - 1][1][AUDIO_OUTPUT_FRAMES - 1] + bal_buf[0][0] +
		      mono_buf[AK_MONO_CHANNELS - 1][AUDIO_OUTPUT_FRAMES - 1] +
		      mask_buf[MAX_AUDIO_MIXES - 1][1][AUDIO_OUTPUT_FRAMES - 1];
	return 1; /* one kernel-suite pass */
}

/* ------------------------------------------------------------------ */
/* workload data (deterministic, no libm — ULP-portable)               */
/* ------------------------------------------------------------------ */

static struct matrix4 mmul_a;
static volatile float sink;

static uint8_t nv12_y[NV12_W * NV12_H];
static uint8_t nv12_uv[NV12_W * NV12_H / 2];
static uint8_t packed444[NV12_W * NV12_H * 4]; // packed 444: 4 bytes/pixel

/* ------------------------------------------------------------------ */
/* format converters (P2-04.4): the five converters without a workload */
/* yet, one 1920x1080 frame per run each                               */
/* ------------------------------------------------------------------ */

#define CONV_W 1920u
#define CONV_H 1080u
#define CONV_ILS (CONV_W * 4u) /* UYVX input linesize: 4 bytes/pixel */

/* UYVX input (shared by the three compress/convert workloads): the same
 * deterministic gradient family as the nv12_to_rgb input (U/V with +128,
 * Y plain). Pixel (x, y), byte i: U = i0, Y = i1, V = i2, X = i3 (X is
 * never read by the converters — filled for determinism). Keep the
 * formulas in sync with crates/obs-media-io/benches/p204_convert.rs. */
static uint8_t uyvx_in[CONV_W * CONV_H * 4u];

/* The compress/convert outputs — one buffer set per workload (the
 * workloads run back to back; per-workload buffers avoid any hidden
 * coupling between the measured runs). */
static uint8_t conv_i420_y[CONV_W * CONV_H];
static uint8_t conv_i420_u[(CONV_W / 2) * (CONV_H / 2)];
static uint8_t conv_i420_v[(CONV_W / 2) * (CONV_H / 2)];
static uint8_t conv_nv12_y[CONV_W * CONV_H];
static uint8_t conv_nv12_chroma[CONV_W * (CONV_H / 2)]; /* interleaved U V */
static uint8_t conv_i444_y[CONV_W * CONV_H];
static uint8_t conv_i444_u[CONV_W * CONV_H]; /* Q-3: the luma stride */
static uint8_t conv_i444_v[CONV_W * CONV_H]; /* Q-3: the luma stride */

/* decompress_420: the I420 input (the same gradient family as the NV12
 * planes above) + the packed 420 output. */
static uint8_t i420_y[CONV_W * CONV_H];
static uint8_t i420_u[(CONV_W / 2) * (CONV_H / 2)];
static uint8_t i420_v[(CONV_W / 2) * (CONV_H / 2)];
static uint8_t packed420[CONV_W * CONV_H * 4u];

/* decompress_422 (YUY2): the packed input in the Q-4 call shape — the row
 * byte stride is the pixel count (CONV_W), so row y starts at y*CONV_W and
 * reads CONV_W*2 bytes (overlapping rows, conformance vector 25); the last
 * row's read window ends one row past the payload, in the one-row slack
 * (the init fill's row windows cover it deterministically — every byte of
 * the buffer gets a formula value; the Rust bench allocates the same slack
 * so both sides stay in bounds) + the output. */
static uint8_t packed422_in[CONV_H * CONV_W + CONV_W];
static uint8_t packed422[CONV_W * CONV_H * 4u];
static volatile uint32_t conv_sink;

static float src_buf[MIX_SOURCES][MAX_AUDIO_MIXES][MIX_CHANNELS][AUDIO_OUTPUT_FRAMES];
static float mix_buf[MAX_AUDIO_MIXES][MIX_CHANNELS][AUDIO_OUTPUT_FRAMES];
static struct rb_source sources[MIX_SOURCES];
static struct audio_output_data mixes[MAX_AUDIO_MIXES];
static volatile float audio_sink;

static void init_data(void)
{
	/* matmul4: bounded affine (rotation 1.0 rad about (0.3,0.5,0.7)
	 * + small translation) — powers stay bounded (rotation block
	 * orthogonal, translation converges to a fixed point). */
	struct axisang aa = {.x = 0.3f, .y = 0.5f, .z = 0.7f, .w = 1.0f};
	matrix4_from_axisang(&mmul_a, &aa);
	mmul_a.t.x = 0.1f;
	mmul_a.t.y = 0.2f;
	mmul_a.t.z = 0.05f;

	/* nv12_to_rgb: deterministic gradient (NV12: Y plane + interleaved
	 * UV plane, both W bytes per row). */
	for (uint32_t y = 0; y < NV12_H; y++)
		for (uint32_t x = 0; x < NV12_W; x++)
			nv12_y[y * NV12_W + x] = (uint8_t)((x * 7u + y * 13u) & 0xffu);
	for (uint32_t y = 0; y < NV12_H / 2; y++)
		for (uint32_t x = 0; x < NV12_W / 2; x++) {
			nv12_uv[y * NV12_W + x * 2] = (uint8_t)((x * 5u + y * 11u + 128u) & 0xffu);
			nv12_uv[y * NV12_W + x * 2 + 1] = (uint8_t)((x * 9u + y * 3u + 128u) & 0xffu);
		}

	/* format converters (P2-04.4): the same deterministic gradient family
	 * (keep in sync with crates/obs-media-io/benches/p204_convert.rs). */
	for (uint32_t y = 0; y < CONV_H; y++)
		for (uint32_t x = 0; x < CONV_W; x++) {
			uint8_t *p = &uyvx_in[(y * CONV_W + x) * 4u];
			p[0] = (uint8_t)((x * 5u + y * 11u + 128u) & 0xffu); /* U */
			p[1] = (uint8_t)((x * 7u + y * 13u) & 0xffu);        /* Y */
			p[2] = (uint8_t)((x * 9u + y * 3u + 128u) & 0xffu);  /* V */
			p[3] = (uint8_t)((x * 3u + y * 5u) & 0xffu);         /* X — never read */
		}
	for (uint32_t y = 0; y < CONV_H; y++)
		for (uint32_t x = 0; x < CONV_W; x++)
			i420_y[y * CONV_W + x] = (uint8_t)((x * 7u + y * 13u) & 0xffu);
	for (uint32_t cy = 0; cy < CONV_H / 2; cy++)
		for (uint32_t cx = 0; cx < CONV_W / 2; cx++) {
			i420_u[cy * (CONV_W / 2) + cx] = (uint8_t)((cx * 5u + cy * 11u + 128u) & 0xffu);
			i420_v[cy * (CONV_W / 2) + cx] = (uint8_t)((cx * 9u + cy * 3u + 128u) & 0xffu);
		}
	for (uint32_t y = 0; y < CONV_H; y++)
		/* Q-4: the row reads CONV_W/2 input words (they cover CONV_W
		 * pixels = CONV_W*2 bytes) at the byte stride CONV_W — the row
		 * windows tile the whole buffer, the one-row slack included
		 * (every byte gets a deterministic formula value; no separate
		 * slack fill needed). */
		for (uint32_t w = 0; w < CONV_W / 2; w++)
			for (uint32_t j = 0; j < 4u; j++)
				packed422_in[y * CONV_W + w * 4u + j] =
					(uint8_t)((w * 7u + y * 13u + j * 31u) & 0xffu);

	/* audio_mix: bounded deterministic ramp per (source, mix, channel,
	 * frame) in [-0.5, 0.5). */
	for (uint32_t s = 0; s < MIX_SOURCES; s++)
		for (uint32_t m = 0; m < MAX_AUDIO_MIXES; m++)
			for (uint32_t c = 0; c < MIX_CHANNELS; c++)
				for (uint32_t f = 0; f < AUDIO_OUTPUT_FRAMES; f++)
					src_buf[s][m][c][f] = (((s * 131u + m * 17u + c * 7u + f) % 256u) / 255.0f) -
							       0.5f;
	for (uint32_t s = 0; s < MIX_SOURCES; s++) {
		for (uint32_t m = 0; m < MAX_AUDIO_MIXES; m++)
			for (uint32_t c = 0; c < MIX_CHANNELS; c++)
				sources[s].audio_output_buf[m][c] = &src_buf[s][m][c][0];
		sources[s].audio_ts = 0; /* aligned to the window start */
	}
	for (uint32_t m = 0; m < MAX_AUDIO_MIXES; m++)
		for (uint32_t c = 0; c < MIX_CHANNELS; c++)
			mixes[m].data[c] = &mix_buf[m][c][0];

	/* audio_kernels: the pointer matrices + the stable mask fill (mix 0 =
	 * the ramp — the read-only copy source; everything else the
	 * distinguishable -0.25; the pass overwrites mixes 1-5 planes 0-1
	 * every run, so the mask buffer needs no per-run reset). */
	for (int mix = 0; mix < MAX_AUDIO_MIXES; mix++)
		for (int ch = 0; ch < MAX_AUDIO_CHANNELS; ch++) {
			vol_src.audio_output_buf[mix][ch] = &vol_buf[mix][ch][0];
			mask_src.audio_output_buf[mix][ch] = &mask_buf[mix][ch][0];
		}
	for (int ch = 0; ch < 2; ch++)
		bal_planes[ch] = &bal_buf[ch][0];
	for (int ch = 0; ch < MAX_AUDIO_CHANNELS; ch++)
		mono_planes[ch] = &mono_buf[ch][0];
	for (int mix = 0; mix < MAX_AUDIO_MIXES; mix++)
		for (int ch = 0; ch < MAX_AUDIO_CHANNELS; ch++)
			for (uint32_t f = 0; f < AUDIO_OUTPUT_FRAMES; f++)
				mask_buf[mix][ch][f] = mix == 0 ? ak_ramp(ch, f) : -0.25f;
	/* The reset sources: the ramp values, computed once (the per-pass
	 * restore then copies them — see work_audio_kernels). */
	for (int mix = 0; mix < MAX_AUDIO_MIXES; mix++)
		for (int ch = 0; ch < 2; ch++)
			for (uint32_t f = 0; f < AUDIO_OUTPUT_FRAMES; f++)
				vol_reset_src[mix][ch][f] = ak_full_ramp(mix, ch, f);
	for (int ch = 0; ch < 2; ch++)
		for (uint32_t f = 0; f < AUDIO_OUTPUT_FRAMES; f++)
			bal_reset_src[ch][f] = ak_ramp(ch, f);
	for (int ch = 0; ch < AK_MONO_CHANNELS; ch++)
		for (uint32_t f = 0; f < AUDIO_OUTPUT_FRAMES; f++)
			mono_reset_src[ch][f] = ak_ramp(ch, f);
}

/* ------------------------------------------------------------------ */
/* the three workloads                                                 */
/* ------------------------------------------------------------------ */

static uint64_t work_matmul4(void)
{
	struct matrix4 m = mmul_a;
	for (uint32_t i = 0; i < MMUL_ITERS; i++)
		matrix4_mul(&m, &m, &mmul_a);
	sink += m.t.w; /* defeat elimination */
	return MMUL_ITERS;
}

static uint64_t work_nv12_to_rgb(void)
{
	const uint8_t *input[2] = {nv12_y, nv12_uv};
	const uint32_t in_linesize[2] = {NV12_W, NV12_W};
	decompress_nv12(input, in_linesize, 0, NV12_H, packed444, NV12_W * 4);
	sink += (float)packed444[0]; /* keep the call observable */
	return 1; /* one 1080p frame */
}

/* The five P2-04.4 workloads — one 1080p frame per run each, the
 * nv12_to_rgb pattern. The arguments are the production shapes: the
 * compressors get the byte linesize / pixel-count pair the C derives
 * `width` from (Q-5), i444 gets equal strides (Q-3), decompress_422 gets
 * the linesize-as-pixel-count shape (Q-4, vector 25). Keep in sync with
 * crates/obs-media-io/benches/p204_convert.rs. */

static uint64_t work_compress_uyvx_to_i420(void)
{
	uint8_t *output[3] = {conv_i420_y, conv_i420_u, conv_i420_v};
	const uint32_t out_linesize[3] = {CONV_W, CONV_W / 2, CONV_W / 2};
	compress_uyvx_to_i420(uyvx_in, CONV_ILS, 0, CONV_H, output, out_linesize);
	conv_sink += conv_i420_y[0] + conv_i420_u[0] + conv_i420_v[0]; /* keep the call observable */
	return 1; /* one 1080p frame */
}

static uint64_t work_compress_uyvx_to_nv12(void)
{
	uint8_t *output[2] = {conv_nv12_y, conv_nv12_chroma};
	const uint32_t out_linesize[2] = {CONV_W, CONV_W}; /* chroma: bytes per row */
	compress_uyvx_to_nv12(uyvx_in, CONV_ILS, 0, CONV_H, output, out_linesize);
	conv_sink += conv_nv12_y[0] + conv_nv12_chroma[0] + conv_nv12_chroma[1];
	return 1;
}

static uint64_t work_convert_uyvx_to_i444(void)
{
	uint8_t *output[3] = {conv_i444_y, conv_i444_u, conv_i444_v};
	const uint32_t out_linesize[3] = {CONV_W, CONV_W, CONV_W}; /* Q-3: U/V use the luma stride */
	convert_uyvx_to_i444(uyvx_in, CONV_ILS, 0, CONV_H, output, out_linesize);
	conv_sink += conv_i444_y[0] + conv_i444_u[0] + conv_i444_v[0];
	return 1;
}

static uint64_t work_decompress_420(void)
{
	const uint8_t *input[3] = {i420_y, i420_u, i420_v};
	const uint32_t in_linesize[3] = {CONV_W, CONV_W / 2, CONV_W / 2};
	decompress_420(input, in_linesize, 0, CONV_H, packed420, CONV_W * 4u);
	conv_sink += packed420[0] + packed420[CONV_W * 4u - 1u];
	return 1;
}

static uint64_t work_decompress_422(void)
{
	/* Q-4 shape: in_linesize is the pixel count (CONV_W) although it is
	 * also the row byte stride (vector 25); leading_lum = true (YUY2 —
	 * the trail branch is the same loop with a different mask). */
	decompress_422(packed422_in, CONV_W, 0, CONV_H, packed422, CONV_W * 4u, true);
	conv_sink += packed422[0] + packed422[CONV_W * 4u - 1u];
	return 1;
}

static uint64_t work_audio_mix(void)
{
	struct rb_ts_info ts = {0, (uint64_t)AUDIO_OUTPUT_FRAMES * 1000000000ULL / SAMPLE_RATE};
	memset(mix_buf, 0, sizeof(mix_buf)); /* zeroed per tick, as in production */
	for (uint32_t s = 0; s < MIX_SOURCES; s++)
		mix_audio(mixes, &sources[s], MIX_CHANNELS, SAMPLE_RATE, &ts);
	audio_sink += mix_buf[0][0][0] + mix_buf[MAX_AUDIO_MIXES - 1][MIX_CHANNELS - 1][AUDIO_OUTPUT_FRAMES - 1];
	return 1; /* one 8-track x 1024-frame mix pass */
}

/* One untimed pass with self-checks: catches wrong arguments/sizes before
 * any number is trusted (the timed runs then measure, not validate). */
static void self_check(void)
{
	const uint8_t *input[2] = {nv12_y, nv12_uv};
	const uint32_t in_linesize[2] = {NV12_W, NV12_W};
	/* decompress_nv12 pixel 0 (verified empirically against the pinned
	 * 33.0.1 code): byte 0 = Y, byte 1 = U (chroma[0]), byte 2 = V
	 * (chroma[1]), byte 3 = 0. NOTE: the 33.0.1 compress_uyvx_to_nv12
	 * reads Y from byte 1 — the pair is NOT an inverse there (recorded
	 * reference finding, ODD L91). */
	decompress_nv12(input, in_linesize, 0, NV12_H, packed444, NV12_W * 4);
	if (packed444[0] != nv12_y[0] || packed444[1] != nv12_uv[0] || packed444[2] != nv12_uv[1] || packed444[3] != 0) {
		fprintf(stderr, "ref-bench: nv12 self-check failed\n");
		exit(2);
	}

	/* format converters (P2-04.4): one pass each from the init_data state,
	 * then the outputs spot-checked against the fill formulas (the same
	 * empirical-verification precedent as the nv12 check above). */
	if (((uintptr_t)uyvx_in & 15u) != 0 || ((uintptr_t)packed422_in & 3u) != 0) {
		/* The C compressors use aligned 16-byte SSE loads (_mm_load_si128)
		 * and decompress_422 reads uint32_t words — a misaligned static
		 * buffer would fault on x86_64 instead of measuring. */
		fprintf(stderr, "ref-bench: converter input buffers are not aligned\n");
		exit(2);
	}
	{
		uint8_t *output[3] = {conv_i420_y, conv_i420_u, conv_i420_v};
		const uint32_t out_linesize[3] = {CONV_W, CONV_W / 2, CONV_W / 2};
		compress_uyvx_to_i420(uyvx_in, CONV_ILS, 0, CONV_H, output, out_linesize);
		/* Luma = the byte-1 copy; chroma = the truncating 2x2 average
		 * (R32), at block (0,0) and the mid-frame block at pixel
		 * (960, 540) -> chroma sample (270, 480). */
		uint32_t u_sum = uyvx_in[0] + uyvx_in[4] + uyvx_in[CONV_ILS] + uyvx_in[CONV_ILS + 4];
		uint32_t v_sum = uyvx_in[2] + uyvx_in[6] + uyvx_in[CONV_ILS + 2] + uyvx_in[CONV_ILS + 6];
		uint32_t base = (540u * CONV_W + 960u) * 4u;
		uint32_t u_mid =
			uyvx_in[base] + uyvx_in[base + 4] + uyvx_in[base + CONV_ILS] + uyvx_in[base + CONV_ILS + 4];
		uint32_t v_mid =
			uyvx_in[base + 2] + uyvx_in[base + 6] + uyvx_in[base + CONV_ILS + 2] + uyvx_in[base + CONV_ILS + 6];
		uint32_t cidx = 270u * (CONV_W / 2) + 480u;
		if (conv_i420_y[0] != uyvx_in[1] || conv_i420_y[1] != uyvx_in[5] ||
			conv_i420_y[540u * CONV_W + 960u] != uyvx_in[base + 1] || conv_i420_u[0] != (u_sum >> 2) ||
			conv_i420_v[0] != (v_sum >> 2) || conv_i420_u[cidx] != (u_mid >> 2) ||
			conv_i420_v[cidx] != (v_mid >> 2)) {
			fprintf(stderr, "ref-bench: compress_uyvx_to_i420 self-check failed\n");
			exit(2);
		}
	}
	{
		uint8_t *output[2] = {conv_nv12_y, conv_nv12_chroma};
		const uint32_t out_linesize[2] = {CONV_W, CONV_W};
		compress_uyvx_to_nv12(uyvx_in, CONV_ILS, 0, CONV_H, output, out_linesize);
		/* Chroma row 0: interleaved U V — bytes 0/1 (block of pixels
		 * 0,1) and bytes 2/3 (block of pixels 2,3) of the first group;
		 * luma = the byte-1 copy. */
		uint32_t u_sum = uyvx_in[0] + uyvx_in[4] + uyvx_in[CONV_ILS] + uyvx_in[CONV_ILS + 4];
		uint32_t v_sum = uyvx_in[2] + uyvx_in[6] + uyvx_in[CONV_ILS + 2] + uyvx_in[CONV_ILS + 6];
		uint32_t u_b2 = uyvx_in[8] + uyvx_in[12] + uyvx_in[CONV_ILS + 8] + uyvx_in[CONV_ILS + 12];
		uint32_t v_b2 = uyvx_in[10] + uyvx_in[14] + uyvx_in[CONV_ILS + 10] + uyvx_in[CONV_ILS + 14];
		if (conv_nv12_chroma[0] != (u_sum >> 2) || conv_nv12_chroma[1] != (v_sum >> 2) ||
			conv_nv12_chroma[2] != (u_b2 >> 2) || conv_nv12_chroma[3] != (v_b2 >> 2) ||
			conv_nv12_y[0] != uyvx_in[1]) {
			fprintf(stderr, "ref-bench: compress_uyvx_to_nv12 self-check failed\n");
			exit(2);
		}
	}
	{
		uint8_t *output[3] = {conv_i444_y, conv_i444_u, conv_i444_v};
		const uint32_t out_linesize[3] = {CONV_W, CONV_W, CONV_W};
		convert_uyvx_to_i444(uyvx_in, CONV_ILS, 0, CONV_H, output, out_linesize);
		/* No averaging: U = byte 0, V = byte 2, per pixel, written with
		 * the luma stride (Q-3) — pixels (0,0), (960,0) and (0,1). */
		if (conv_i444_u[0] != uyvx_in[0] || conv_i444_v[0] != uyvx_in[2] || conv_i444_y[0] != uyvx_in[1] ||
			conv_i444_u[960] != uyvx_in[960u * 4u] || conv_i444_v[960] != uyvx_in[960u * 4u + 2u] ||
			conv_i444_u[CONV_W] != uyvx_in[CONV_ILS] || conv_i444_v[CONV_W] != uyvx_in[CONV_ILS + 2u]) {
			fprintf(stderr, "ref-bench: convert_uyvx_to_i444 self-check failed\n");
			exit(2);
		}
	}
	{
		const uint8_t *input[3] = {i420_y, i420_u, i420_v};
		const uint32_t in_linesize[3] = {CONV_W, CONV_W / 2, CONV_W / 2};
		decompress_420(input, in_linesize, 0, CONV_H, packed420, CONV_W * 4u);
		/* Memory bytes V U Y 0 (Q-1): pixel (0,0), pixel (1,0) (same
		 * chroma) and row-1 pixel (0,1) (chroma row y/2, integer). */
		if (packed420[0] != i420_v[0] || packed420[1] != i420_u[0] || packed420[2] != i420_y[0] ||
			packed420[3] != 0 || packed420[4] != i420_v[0] || packed420[6] != i420_y[1] ||
			packed420[CONV_W * 4u] != i420_v[0] || packed420[CONV_W * 4u + 2] != i420_y[CONV_W]) {
			fprintf(stderr, "ref-bench: decompress_420 self-check failed\n");
			exit(2);
		}
	}
	{
		decompress_422(packed422_in, CONV_W, 0, CONV_H, packed422, CONV_W * 4u, true);
		/* leading_lum (YUY2): out word 0 = the input word; out word 1 =
		 * [b2 b1 b2 b3]. Row 1 starts at byte CONV_W (Q-4: the row
		 * stride is the pixel count — overlapping rows). */
		const uint8_t *w0 = &packed422_in[0];
		const uint8_t *w1 = &packed422_in[CONV_W];
		if (packed422[0] != w0[0] || packed422[1] != w0[1] || packed422[2] != w0[2] || packed422[3] != w0[3] ||
			packed422[4] != w0[2] || packed422[5] != w0[1] || packed422[6] != w0[2] || packed422[7] != w0[3] ||
			packed422[CONV_W * 4u] != w1[0] || packed422[CONV_W * 4u + 1] != w1[1] ||
			packed422[CONV_W * 4u + 2] != w1[2] || packed422[CONV_W * 4u + 3] != w1[3] ||
			packed422[CONV_W * 4u + 4] != w1[2] || packed422[CONV_W * 4u + 5] != w1[1] ||
			packed422[CONV_W * 4u + 6] != w1[2] || packed422[CONV_W * 4u + 7] != w1[3]) {
			fprintf(stderr, "ref-bench: decompress_422 self-check failed\n");
			exit(2);
		}
	}

	/* mix_audio: recompute one channel in the identical add order —
	 * bit-exact (same order, same f32). */
	struct rb_ts_info ts = {0, (uint64_t)AUDIO_OUTPUT_FRAMES * 1000000000ULL / SAMPLE_RATE};
	memset(mix_buf, 0, sizeof(mix_buf));
	for (uint32_t s = 0; s < MIX_SOURCES; s++)
		mix_audio(mixes, &sources[s], MIX_CHANNELS, SAMPLE_RATE, &ts);
	for (uint32_t f = 0; f < AUDIO_OUTPUT_FRAMES; f++) {
		float expect = 0.0f;
		for (uint32_t s = 0; s < MIX_SOURCES; s++)
			expect += src_buf[s][0][0][f];
		if (expect != mix_buf[0][0][f]) {
			fprintf(stderr, "ref-bench: audio self-check failed at frame %u\n", f);
			exit(2);
		}
	}

	/* audio_kernels: one pass from the init_data state, then the four
	 * kernels' outputs recomputed independently (identical order /
	 * identical libm calls — bit-exact within the binary). */
	work_audio_kernels();
	for (int mix = 0; mix < MAX_AUDIO_MIXES; mix++)
		for (int ch = 0; ch < 2; ch++)
			for (uint32_t f = 0; f < AUDIO_OUTPUT_FRAMES; f++)
				if (vol_buf[mix][ch][f] != ak_full_ramp(mix, ch, f) * AK_VOL) {
					fprintf(stderr, "ref-bench: audio_kernels gain self-check failed\n");
					exit(2);
				}
	{
		float gl = sinf((1.0f - AK_BALANCE) * (M_PI / 2.0f));
		float gr = sinf(AK_BALANCE * (M_PI / 2.0f));
		for (uint32_t f = 0; f < AUDIO_OUTPUT_FRAMES; f++)
			if (bal_buf[0][f] != ak_ramp(0, f) * gl || bal_buf[1][f] != ak_ramp(1, f) * gr) {
				fprintf(stderr, "ref-bench: audio_kernels balance self-check failed at frame %u\n", f);
				exit(2);
			}
	}
	{
		float ci = 1.0f / (float)AK_MONO_CHANNELS;
		for (uint32_t f = 0; f < AUDIO_OUTPUT_FRAMES; f++) {
			float expect = ak_ramp(0, f);
			for (int ch = 1; ch < AK_MONO_CHANNELS; ch++)
				expect += ak_ramp(ch, f);
			expect *= ci;
			for (int ch = 0; ch < AK_MONO_CHANNELS; ch++)
				if (mono_buf[ch][f] != expect) {
					fprintf(stderr, "ref-bench: audio_kernels downmix self-check failed at frame %u\n", f);
					exit(2);
				}
		}
	}
	for (int mix = 1; mix < MAX_AUDIO_MIXES; mix++) {
		for (int ch = 0; ch < 2; ch++)
			for (uint32_t f = 0; f < AUDIO_OUTPUT_FRAMES; f++)
				if (mask_buf[mix][ch][f] != mask_buf[0][ch][f]) {
					fprintf(stderr, "ref-bench: audio_kernels mask self-check failed\n");
					exit(2);
				}
		for (int ch = 2; ch < MAX_AUDIO_CHANNELS; ch++)
			for (uint32_t f = 0; f < AUDIO_OUTPUT_FRAMES; f++)
				if (mask_buf[mix][ch][f] != -0.25f) {
					fprintf(stderr, "ref-bench: audio_kernels mask self-check failed (stale plane)\n");
					exit(2);
				}
	}
	for (int ch = 0; ch < MAX_AUDIO_CHANNELS; ch++)
		for (uint32_t f = 0; f < AUDIO_OUTPUT_FRAMES; f++)
			if (mask_buf[0][ch][f] != ak_ramp(ch, f)) {
				fprintf(stderr, "ref-bench: audio_kernels mask self-check failed (mix 0)\n");
				exit(2);
			}
}

/* ------------------------------------------------------------------ */
/* timing + JSON                                                       */
/* ------------------------------------------------------------------ */

struct bench
{
	const char *name;
	uint64_t (*work)(void); /* returns the work units of one run */
};

static const struct bench benches[] = {
	{"matmul4", work_matmul4},
	{"nv12_to_rgb", work_nv12_to_rgb},
	{"compress_uyvx_to_i420", work_compress_uyvx_to_i420},
	{"compress_uyvx_to_nv12", work_compress_uyvx_to_nv12},
	{"convert_uyvx_to_i444", work_convert_uyvx_to_i444},
	{"decompress_420", work_decompress_420},
	{"decompress_422", work_decompress_422},
	{"audio_mix", work_audio_mix},
	{"audio_kernels", work_audio_kernels},
};
#define N_BENCHES (sizeof(benches) / sizeof(benches[0]))

static uint64_t now_ns(void)
{
	struct timespec ts;
	clock_gettime(CLOCK_MONOTONIC, &ts);
	return (uint64_t)ts.tv_sec * 1000000000ULL + (uint64_t)ts.tv_nsec;
}

static int cmp_u64(const void *a, const void *b)
{
	uint64_t x = *(const uint64_t *)a, y = *(const uint64_t *)b;
	return x < y ? -1 : x > y;
}

/* One cpuinfo line -> out. True on a recognised `model name` / `Model`
 * (incl. the macOS `Model Name:` label) / `Hardware` line. The value is
 * everything after the first ':' (strchr-based, mirroring the Rust side's
 * parser) so every separator variant parses identically on both runners
 * (WP-41 bug-fix round B3: fixed offsets broke on `Model Name:`). */
static bool cpu_line_value(const char *line, char *out, size_t n)
{
	if (strncmp(line, "model name", 10) != 0 && strncmp(line, "Model", 5) != 0 && strncmp(line, "Hardware", 8) != 0)
		return false;
	const char *colon = strchr(line, ':');
	if (!colon)
		return false;
	const char *val = colon + 1;
	while (*val == ' ' || *val == '\t')
		val++;
	size_t l = strlen(val);
	while (l && (val[l - 1] == '\n' || val[l - 1] == '\r'))
		l--;
	if (l == 0)
		return false;
	if (l >= n)
		l = n - 1;
	memcpy(out, val, l);
	out[l] = 0;
	return true;
}

static void cpu_model(char *out, size_t n)
{
	out[0] = 0;
#ifdef __linux__
	FILE *f = fopen("/proc/cpuinfo", "r");
	if (!f)
		return;
	char line[256];
	while (fgets(line, sizeof(line), f)) {
		if (cpu_line_value(line, out, n))
			break;
	}
	fclose(f);
#endif
	if (!out[0])
		strcpy(out, "unknown");
}

int main(int argc, char **argv)
{
	unsigned runs = DEFAULT_RUNS;
	const char *only = NULL;
	bool list = false;

	for (int i = 1; i < argc; i++) {
		if (strcmp(argv[i], "--list") == 0)
			list = true;
		else if (strcmp(argv[i], "--runs") == 0 && i + 1 < argc) {
			/* strtol + range check: (unsigned)atoi wrapped negatives /
			 * garbage into huge values (WP-41 bug-fix round B1:
			 * --runs -1 segfaulted). */
			char *end = NULL;
			errno = 0;
			long v = strtol(argv[++i], &end, 10);
			if (errno != 0 || end == argv[i] || *end != 0 || v < 0 || v > 100000) {
				fprintf(stderr, "ref-bench: invalid --runs '%s' (expected an integer in 0..100000)\n",
					argv[i]);
				return 2;
			}
			runs = (unsigned)v;
		}
		else if (strcmp(argv[i], "--bench") == 0 && i + 1 < argc)
			only = argv[++i];
		else {
			fprintf(stderr, "usage: ref-bench [--list] [--runs N] [--bench NAME]\n");
			return 2;
		}
	}
	if (runs < 3)
		runs = 3;

	if (list) {
		for (size_t i = 0; i < N_BENCHES; i++)
			printf("%s\n", benches[i].name);
		return 0;
	}

	init_data();
	self_check();

	char cpu[256];
	cpu_model(cpu, sizeof(cpu));

	printf("{\n");
	printf("  \"schema\": 1,\n");
	printf("  \"side\": \"c\",\n");
#ifdef _WIN32
	printf("  \"os\": \"windows\",\n");
#elif defined(__APPLE__)
	printf("  \"os\": \"darwin\",\n");
#else
	printf("  \"os\": \"linux\",\n");
#endif
#if defined(__x86_64__)
	printf("  \"arch\": \"x86_64\",\n");
#elif defined(__aarch64__)
	printf("  \"arch\": \"aarch64\",\n");
#else
	printf("  \"arch\": \"unknown\",\n");
#endif
	printf("  \"cpu\": \"%s\",\n", cpu);
	printf("  \"benches\": {\n");

	bool first = true;
	for (size_t bi = 0; bi < N_BENCHES; bi++) {
		const struct bench *b = &benches[bi];
		if (only && strcmp(b->name, only) != 0)
			continue;

		for (int w = 0; w < WARMUP_RUNS; w++)
			b->work();
		uint64_t *samples = malloc(runs * sizeof(uint64_t));
		if (!samples) {
			fprintf(stderr, "ref-bench: out of memory (%u runs)\n", runs);
			return 1;
		}
		uint64_t iters = 0;
		for (unsigned r = 0; r < runs; r++) {
			uint64_t t0 = now_ns();
			iters = b->work();
			uint64_t t1 = now_ns();
			samples[r] = (t1 - t0) / iters; /* ns per work unit */
		}
		qsort(samples, runs, sizeof(uint64_t), cmp_u64);
		double med = (double)samples[runs / 2];

		if (!first)
			printf(",\n");
		first = false;
		printf("    \"%s\": {\"iters\": %llu, \"runs\": %u, \"ns_per_op\": %.9g}", b->name,
		       (unsigned long long)iters, runs, med);
		free(samples);
	}
	printf("\n  }\n}\n");
	return 0;
}
