/*
 * P2-16.1 golden generator — the obs-source audio kernels.
 *
 * The four `libobs/obs-source.c` kernels (33.0.1 pin) plus the two helper
 * multiplies and the `process_audio_source_tick` mask block, copied
 * VERBATIM with minimal stand-in types (the `test/ref-bench/ref-bench.c`
 * mix_audio precedent): the pinned checkout needs the full OBS build, so
 * the function bodies are copied exactly and only the surrounding struct
 * (`struct gk_source` — the `audio_output_buf` pointer matrix) and the
 * argument plumbing (`downmix_to_mono_planar`'s channel count, normally
 * `audio_output_get_channels(obs->audio.audio)`, is a parameter here) are
 * stood in. Deviations from the C text are marked `STAND-IN:`.
 *
 * Prints the golden text on stdout: `#` comment header, `# @<section>
 * <params>` section lines, one f32 per line (`%.9g` — 9 significant
 * digits round-trip f32 exactly). The deterministic input formulas are
 * documented in the golden header (test/golden/p216-kernels.golden) and
 * mirrored by crates/obs-audio-mix/tests/kernels.rs.
 *
 * Regenerate (the committed golden is generated on Linux/glibc; the
 * sine-law section is libm-dependent and compares with a few-ULP
 * tolerance — see the golden header):
 *
 *   cc -std=gnu11 -O2 -Wall -o /tmp/p216_kernels test/golden/gen/p216_kernels.c -lm
 *   /tmp/p216_kernels > test/golden/p216-kernels.golden
 */
#include <math.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>

/* media-io/audio-io.h (pinned). */
#define MAX_AUDIO_MIXES 6
#define MAX_AUDIO_CHANNELS 8
#define AUDIO_OUTPUT_FRAMES 1024

/* obs-source.h (pinned). */
enum obs_balance_type
{
	OBS_BALANCE_TYPE_SINE_LAW,
	OBS_BALANCE_TYPE_SQUARE_LAW,
	OBS_BALANCE_TYPE_LINEAR,
};

/* STAND-IN: the obs_source_t fields the kernels touch. */
struct gk_source
{
	float *audio_output_buf[MAX_AUDIO_MIXES][MAX_AUDIO_CHANNELS];
};

/* ------------------------------------------------------------------ */
/* the kernels — verbatim bodies (deviations marked STAND-IN)          */
/* ------------------------------------------------------------------ */

/* obs-source.c:5252 (`static inline`). */
static inline void multiply_output_audio(struct gk_source *source, size_t mix, size_t channels, float vol)
{
	register float *out = source->audio_output_buf[mix][0];
	register float *end = out + AUDIO_OUTPUT_FRAMES * channels;

	while (out < end)
		*(out++) *= vol;
}

/* obs-source.c:5261 (`static inline`). */
static inline void multiply_vol_data(struct gk_source *source, size_t mix, size_t channels, float *vol_data)
{
	for (size_t ch = 0; ch < channels; ch++) {
		register float *out = source->audio_output_buf[mix][ch];
		register float *end = out + AUDIO_OUTPUT_FRAMES;
		register float *vol = vol_data;

		while (out < end)
			*(out++) *= *(vol++);
	}
}

/* obs-source.c:5335 — the buffer-arithmetic half of `apply_audio_volume`
 * (the action-queue dispatch + `get_source_volume` are the stateful half,
 * out of scope for a pure kernel). The three branches are verbatim:
 * `vol == 1.0f` early return, the whole-buffer memset on `0`/no mixers,
 * the doubly-masked mix multiply. STAND-IN: `source->audio_mixers` is a
 * parameter; the buffer is `source->audio_output_buf[0][0]`. */
static void apply_audio_volume(struct gk_source *source, uint32_t audio_mixers, uint32_t mixers,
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
			multiply_output_audio(source, mix, channels, vol);
	}
}

/* obs-source.c:5442 — the mask block of `process_audio_source_tick`
 * (the FIFO peek + the pending flag are the stateful rest, out of scope).
 * Verbatim, including the submix bit-0 forcing and the `size`-in-bytes
 * memset/memcpy lengths. STAND-IN: `source->audio_mixers` is a parameter;
 * the buffers are `source->audio_output_buf[mix][ch]`. */
static void clear_or_replicate_mixes(struct gk_source *source, uint32_t audio_mixers, uint32_t mixers,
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

/* obs-source.c:4000. STAND-IN: `data` is a parameter (C reads
 * `source->audio_data.data`). Body verbatim — note the C recomputes the
 * `sinf` per frame (same value; the port hoists it, bit-identical). */
static void process_audio_balancing(float **data, uint32_t frames, float balance,
				    enum obs_balance_type type)
{
	switch (type) {
	case OBS_BALANCE_TYPE_SINE_LAW:
		for (uint32_t frame = 0; frame < frames; frame++) {
			data[0][frame] = data[0][frame] * sinf((1.0f - balance) * (M_PI / 2.0f));
			data[1][frame] = data[1][frame] * sinf(balance * (M_PI / 2.0f));
		}
		break;
	case OBS_BALANCE_TYPE_SQUARE_LAW:
		for (uint32_t frame = 0; frame < frames; frame++) {
			data[0][frame] = data[0][frame] * sqrtf(1.0f - balance);
			data[1][frame] = data[1][frame] * sqrtf(balance);
		}
		break;
	case OBS_BALANCE_TYPE_LINEAR:
		for (uint32_t frame = 0; frame < frames; frame++) {
			data[0][frame] = data[0][frame] * (1.0f - balance);
			data[1][frame] = data[1][frame] * balance;
		}
		break;
	default:
		break;
	}
}

/* obs-source.c:3980 ("TODO: SSE optimization"). STAND-IN: `channels` is a
 * parameter (C: `audio_output_get_channels(obs->audio.audio)`), `data` a
 * parameter (C: `source->audio_data.data`). Body verbatim. */
static void downmix_to_mono_planar(float **data, size_t channels, uint32_t frames)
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

/* ------------------------------------------------------------------ */
/* deterministic inputs (mirrored by tests/kernels.rs — keep in sync)  */
/* ------------------------------------------------------------------ */

/* The plane ramp used by the gain / ramp / balance / downmix sections:
 * plane `ch`, frame `f` -> ((ch*131 + f) % 256)/255 - 0.5  in [-0.5, 0.5). */
static float ramp(int ch, uint32_t f)
{
	return (float)((ch * 131 + f) % 256) / 255.0f - 0.5f;
}

/* The full output-buffer fill used by the scalar-volume sections:
 * (mix, ch, f) -> ((mix*17 + ch*53 + f) % 256)/255 - 0.5. */
static float full_ramp(int mix, int ch, uint32_t f)
{
	return (float)((mix * 17 + ch * 53 + f) % 256) / 255.0f - 0.5f;
}

/* The mask-section fill: mix 0 holds the ramp, every other element the
 * distinguishable fill -0.25 (clear / copy / untouched all visible). */
#define MASK_FILL -0.25f

static void print_values(const float *v, size_t n)
{
	for (size_t i = 0; i < n; i++)
		printf("%.9g\n", v[i]);
}

int main(void)
{
	static float buf[MAX_AUDIO_MIXES][MAX_AUDIO_CHANNELS][AUDIO_OUTPUT_FRAMES];
	struct gk_source src = {0};
	for (int mix = 0; mix < MAX_AUDIO_MIXES; mix++)
		for (int ch = 0; ch < MAX_AUDIO_CHANNELS; ch++)
			src.audio_output_buf[mix][ch] = &buf[mix][ch][0];

	printf("# p216 kernels golden (P2-16.1) — obs-audio-mix::kernels\n");
	printf("# The obs-source.c audio kernels (33.0.1 pin): multiply_output_audio\n");
	printf("# (5252), multiply_vol_data (5261), apply_audio_volume (5335, buffer\n");
	printf("# half), the process_audio_source_tick mask block (5442),\n");
	printf("# process_audio_balancing (4000), downmix_to_mono_planar (3980).\n");
	printf("# Generated by test/golden/gen/p216_kernels.c (verbatim kernel copies,\n");
	printf("# ref-bench precedent) on Linux/glibc; one f32 per line, %%.9g.\n");
	printf("#\n");
	printf("# Input formulas (mirrored by tests/kernels.rs):\n");
	printf("#   ramp(ch, f)      = ((ch*131 + f) %% 256)/255.0 - 0.5\n");
	printf("#   full_ramp(m, c, f) = ((m*17 + c*53 + f) %% 256)/255.0 - 0.5\n");
	printf("#   mask sections: mix-0 plane ch = ramp(ch, f), all other elements -0.25\n");
	printf("#\n");
	printf("# Comparison: every section compares f32-exact EXCEPT the sine-law\n");
	printf("# balance section (sinf is libm-dependent, ~1 ULP — the P2-14 lesson;\n");
	printf("# 1e-6 relative tolerance, ~8 ULP). The square-law section also\n");
	printf("# compares with the tolerance (sqrtf is IEEE-exactly-rounded, but the\n");
	printf("# golden is glibc-generated and the tolerance costs nothing).\n");

	/* -- gain_stereo: multiply_output_audio, stereo, vol 0.25. Planes 0-2
	 * dumped: 0/1 scaled, 2 = the untouched plane past the C `end` bound. */
	for (int ch = 0; ch < MAX_AUDIO_CHANNELS; ch++)
		for (uint32_t f = 0; f < AUDIO_OUTPUT_FRAMES; f++)
			buf[0][ch][f] = ramp(ch, f);
	multiply_output_audio(&src, 0, 2, 0.25f);
	printf("# @gain_stereo vol=0.25 planes=0,1,2 (plane 2 untouched past the C end bound)\n");
	print_values(&buf[0][0][0], 3 * AUDIO_OUTPUT_FRAMES);

	/* -- vol_data_stereo: multiply_vol_data, stereo, per-frame ramp. */
	{
		float vol_data[AUDIO_OUTPUT_FRAMES];
		for (uint32_t f = 0; f < AUDIO_OUTPUT_FRAMES; f++)
			vol_data[f] = 0.25f + (float)(f % 64) / 128.0f;
		for (int ch = 0; ch < MAX_AUDIO_CHANNELS; ch++)
			for (uint32_t f = 0; f < AUDIO_OUTPUT_FRAMES; f++)
				buf[0][ch][f] = ramp(ch, f);
		multiply_vol_data(&src, 0, 2, vol_data);
		printf("# @vol_data_stereo vol_data[f]=0.25+(f%%64)/128 planes=0,1\n");
		print_values(&buf[0][0][0], 2 * AUDIO_OUTPUT_FRAMES);
	}

	/* -- balance sections: stereo, balance 0.25, all three types. */
	{
		static float data[2][AUDIO_OUTPUT_FRAMES];
		float *dptr[2] = {data[0], data[1]};

		for (int ch = 0; ch < 2; ch++)
			for (uint32_t f = 0; f < AUDIO_OUTPUT_FRAMES; f++)
				data[ch][f] = ramp(ch, f);
		process_audio_balancing(dptr, AUDIO_OUTPUT_FRAMES, 0.25f, OBS_BALANCE_TYPE_SINE_LAW);
		printf("# @balance_sine_stereo balance=0.25 planes=0,1 (few-ULP tolerance)\n");
		print_values(&data[0][0], 2 * AUDIO_OUTPUT_FRAMES);

		for (int ch = 0; ch < 2; ch++)
			for (uint32_t f = 0; f < AUDIO_OUTPUT_FRAMES; f++)
				data[ch][f] = ramp(ch, f);
		process_audio_balancing(dptr, AUDIO_OUTPUT_FRAMES, 0.25f, OBS_BALANCE_TYPE_SQUARE_LAW);
		printf("# @balance_square_stereo balance=0.25 planes=0,1 (few-ULP tolerance)\n");
		print_values(&data[0][0], 2 * AUDIO_OUTPUT_FRAMES);

		for (int ch = 0; ch < 2; ch++)
			for (uint32_t f = 0; f < AUDIO_OUTPUT_FRAMES; f++)
				data[ch][f] = ramp(ch, f);
		process_audio_balancing(dptr, AUDIO_OUTPUT_FRAMES, 0.25f, OBS_BALANCE_TYPE_LINEAR);
		printf("# @balance_linear_stereo balance=0.25 planes=0,1 (exact)\n");
		print_values(&data[0][0], 2 * AUDIO_OUTPUT_FRAMES);
	}

	/* -- downmix stereo + 5.1 (the P2-16.1 done-when geometries). */
	{
		static float data[6][AUDIO_OUTPUT_FRAMES];
		float *dptr[6];
		for (int ch = 0; ch < 6; ch++)
			dptr[ch] = data[ch];

		for (int ch = 0; ch < 2; ch++)
			for (uint32_t f = 0; f < AUDIO_OUTPUT_FRAMES; f++)
				data[ch][f] = ramp(ch, f);
		downmix_to_mono_planar(dptr, 2, AUDIO_OUTPUT_FRAMES);
		printf("# @downmix_stereo planes=0,1 (exact)\n");
		print_values(&data[0][0], 2 * AUDIO_OUTPUT_FRAMES);

		for (int ch = 0; ch < 6; ch++)
			for (uint32_t f = 0; f < AUDIO_OUTPUT_FRAMES; f++)
				data[ch][f] = ramp(ch, f);
		downmix_to_mono_planar(dptr, 6, AUDIO_OUTPUT_FRAMES);
		printf("# @downmix_51 planes=0..5 (exact)\n");
		print_values(&data[0][0], 6 * AUDIO_OUTPUT_FRAMES);
	}

	/* -- scalar-volume sections: sampled dump (frames 0,1,63,64,511,512,
	 * 1022,1023 of every mix/channel — the sampled planes pin the mask
	 * select, the plane bounds and the edge frames; the kernel is a
	 * uniform per-plane multiply). */
	{
		static const uint32_t SAMPLES[] = {0, 1, 63, 64, 511, 512, 1022, 1023};

		/* vol 0.5: mixes 0 and 2 scale (both masks), the rest untouched. */
		for (int mix = 0; mix < MAX_AUDIO_MIXES; mix++)
			for (int ch = 0; ch < MAX_AUDIO_CHANNELS; ch++)
				for (uint32_t f = 0; f < AUDIO_OUTPUT_FRAMES; f++)
					buf[mix][ch][f] = full_ramp(mix, ch, f);
		apply_audio_volume(&src, 0xFF, 0b000101, 2, 0.5f);
		printf("# @volume_scalar vol=0.5 audio_mixers=0xFF mixers=0x5 channels=2 "
		       "samples=0,1,63,64,511,512,1022,1023 all_mixes=0..5 all_channels=0..7 (exact)\n");
		for (int mix = 0; mix < MAX_AUDIO_MIXES; mix++)
			for (int ch = 0; ch < MAX_AUDIO_CHANNELS; ch++)
				for (size_t i = 0; i < sizeof(SAMPLES) / sizeof(SAMPLES[0]); i++)
					printf("%.9g\n", buf[mix][ch][SAMPLES[i]]);

		/* vol 0: the ENTIRE buffer zeroes (all mixes — the C memset
		 * size), even though only mixes 0-1 are masked. */
		for (int mix = 0; mix < MAX_AUDIO_MIXES; mix++)
			for (int ch = 0; ch < MAX_AUDIO_CHANNELS; ch++)
				for (uint32_t f = 0; f < AUDIO_OUTPUT_FRAMES; f++)
					buf[mix][ch][f] = full_ramp(mix, ch, f);
		apply_audio_volume(&src, 0b111111, 0b11, 2, 0.0f);
		printf("# @volume_zero vol=0 audio_mixers=0x3F mixers=0x3 channels=2 "
		       "samples=0,1,63,64,511,512,1022,1023 all_mixes=0..5 all_channels=0..7 (exact)\n");
		for (int mix = 0; mix < MAX_AUDIO_MIXES; mix++)
			for (int ch = 0; ch < MAX_AUDIO_CHANNELS; ch++)
				for (size_t i = 0; i < sizeof(SAMPLES) / sizeof(SAMPLES[0]); i++)
					printf("%.9g\n", buf[mix][ch][SAMPLES[i]]);

		/* vol 1: the early return — everything untouched. */
		for (int mix = 0; mix < MAX_AUDIO_MIXES; mix++)
			for (int ch = 0; ch < MAX_AUDIO_CHANNELS; ch++)
				for (uint32_t f = 0; f < AUDIO_OUTPUT_FRAMES; f++)
					buf[mix][ch][f] = full_ramp(mix, ch, f);
		apply_audio_volume(&src, 0xFF, 0xFF, 2, 1.0f);
		printf("# @volume_unity vol=1 audio_mixers=0xFF mixers=0xFF channels=2 "
		       "samples=0,1,63,64,511,512,1022,1023 all_mixes=0..5 all_channels=0..7 (exact)\n");
		for (int mix = 0; mix < MAX_AUDIO_MIXES; mix++)
			for (int ch = 0; ch < MAX_AUDIO_CHANNELS; ch++)
				for (size_t i = 0; i < sizeof(SAMPLES) / sizeof(SAMPLES[0]); i++)
					printf("%.9g\n", buf[mix][ch][SAMPLES[i]]);
	}

	/* -- mask sections: frames=64 (size=256 bytes), stereo; dump frames
	 * 0..63 + the 64/65 boundary (the clear/copy window is exactly
	 * frames*channels floats). */
	{
		static const uint32_t MFRAMES = 64;

		/* Non-submix: audio_mixers=0x2A (mixes 1,3,5), mixers=0x33
		 * (mixes 0,1,4,5) — mix 1 both-hit (copied from mix 0),
		 * mix 2 source-miss, mix 3 render-miss, mix 4 source-miss
		 * (all cleared), mix 5 both-hit (copied from mix 0), and
		 * mix 0 itself cleared (audio_mixers bit 0 clear) — the
		 * only golden coverage of the mix-0 clear path. */
		for (int mix = 0; mix < MAX_AUDIO_MIXES; mix++)
			for (int ch = 0; ch < MAX_AUDIO_CHANNELS; ch++)
				for (uint32_t f = 0; f < AUDIO_OUTPUT_FRAMES; f++)
					buf[mix][ch][f] =
					    mix == 0 ? ramp(ch, f) : MASK_FILL;
		clear_or_replicate_mixes(&src, 0x2A, 0x33, 2, MFRAMES * sizeof(float), false);
		printf("# @mask_stereo frames=64 channels=2 audio_mixers=0x2A mixers=0x33 "
		       "submix=0 dump=0..65 all_mixes=0..5 all_channels=0..7 (exact)\n");
		for (int mix = 0; mix < MAX_AUDIO_MIXES; mix++)
			for (int ch = 0; ch < MAX_AUDIO_CHANNELS; ch++)
				for (uint32_t f = 0; f < MFRAMES + 2; f++)
					printf("%.9g\n", buf[mix][ch][f]);

		/* Submix, source in mix 0: the forced bit-0 mask hits — mix 1
		 * copies mix 0, mixes >= 2 untouched, mix 0 kept. */
		for (int mix = 0; mix < MAX_AUDIO_MIXES; mix++)
			for (int ch = 0; ch < MAX_AUDIO_CHANNELS; ch++)
				for (uint32_t f = 0; f < AUDIO_OUTPUT_FRAMES; f++)
					buf[mix][ch][f] =
					    mix == 0 ? ramp(ch, f) : MASK_FILL;
		clear_or_replicate_mixes(&src, 0b01, 0xFF, 2, MFRAMES * sizeof(float), true);
		printf("# @mask_submix_copy frames=64 channels=2 audio_mixers=0x1 mixers=0xFF "
		       "submix=1 dump=0..65 all_mixes=0..5 all_channels=0..7 (exact)\n");
		for (int mix = 0; mix < MAX_AUDIO_MIXES; mix++)
			for (int ch = 0; ch < MAX_AUDIO_CHANNELS; ch++)
				for (uint32_t f = 0; f < MFRAMES + 2; f++)
					printf("%.9g\n", buf[mix][ch][f]);

		/* Submix, source out of mix 0 (audio_mixers=0x2 — the real
		 * mix-1 bit is set but the submix path forces bit 0): mix 1
		 * cleared. */
		for (int mix = 0; mix < MAX_AUDIO_MIXES; mix++)
			for (int ch = 0; ch < MAX_AUDIO_CHANNELS; ch++)
				for (uint32_t f = 0; f < AUDIO_OUTPUT_FRAMES; f++)
					buf[mix][ch][f] =
					    mix == 0 ? ramp(ch, f) : MASK_FILL;
		clear_or_replicate_mixes(&src, 0b10, 0xFF, 2, MFRAMES * sizeof(float), true);
		printf("# @mask_submix_clear frames=64 channels=2 audio_mixers=0x2 mixers=0xFF "
		       "submix=1 dump=0..65 all_mixes=0..5 all_channels=0..7 (exact)\n");
		for (int mix = 0; mix < MAX_AUDIO_MIXES; mix++)
			for (int ch = 0; ch < MAX_AUDIO_CHANNELS; ch++)
				for (uint32_t f = 0; f < MFRAMES + 2; f++)
					printf("%.9g\n", buf[mix][ch][f]);
	}

	return 0;
}