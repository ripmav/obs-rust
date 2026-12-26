/* P2-06.3 follow-up — the general stereo<->5.1<->7.1 up/down-mix
 * coefficient golden generator.
 *
 * Scope (docs/rust-rewrite/subtasks/phase-2-subtasks.md, the P2-06.3
 * note): the up/down-mix coefficients libswresample computes for the six
 * directed layout pairs among {stereo, 5.1_BACK, 7.1} — stereo->5.1,
 * 5.1->stereo, stereo->7.1, 7.1->stereo, 5.1->7.1, 7.1->5.1. These are
 * NOT in the pinned OBS C source (`audio-resampler-ffmpeg.c` carries
 * only the fixed mono-upmix matrix — goldened by P2-06.3); the general
 * conversions go through libswresample's internal default rematrix, which
 * is exactly what this harness tabulates. The mono<->X pairs are out of
 * scope (the fixed MONO_UPMIX_MATRIX covers mono upmix; delivered).
 *
 * Method (behavioral truth — coefficients observed from the library,
 * never transcribed from memory or blogs):
 *
 *   (a) per pair, derive the EFFECTIVE matrix E by impulse probing a
 *       swr context configured exactly like the delivered resampler
 *       configures it (crates/obs-media-io/src/resampler_swresample.rs,
 *       the pinned audio-resampler-ffmpeg.c new-API path):
 *       `av_channel_layout_default` for both ends (the layouts the
 *       delivered resampler builds for SPEAKERS_STEREO /
 *       SPEAKERS_5POINT1 / SPEAKERS_7POINT1 — the new-API path has no
 *       layout override for these layouts; the 4.1 override cannot
 *       apply), then `swr_alloc_set_opts2`, `swr_init`; one-hot f32
 *       impulses through `swr_convert` read the weights;
 *
 *   (b) per pair, build the matrix with the public `swr_build_matrix2`
 *       — "the one used internally by libswresample for building the
 *       default mixing matrix" (swresample.h) — over a small parameter
 *       grid (center/surround/lfe mix levels x maxval x
 *       rematrix_volume x matrix_encoding);
 *
 *   (c) require (a) == (b) within the documented tolerance for ALL six
 *       pairs under ONE parameter set — that agreement pins the
 *       swr_build_matrix2 parameter values corresponding to the swr
 *       context's effective defaults. The grid search determines them
 *       empirically (compiled probes); the winning set + the
 *       identifiability report go into the golden's provenance header.
 *       No winner -> hard failure (never emit a golden that was not
 *       verified).
 *
 * Probing details (verified at generation time; asserted here):
 *   - f32 -> f32 at the SAME rate (48000): the remix matrix is
 *     rate-independent, and equal rates engage no resampling filter, so
 *     an impulse's response is confined to frame 0 (`swr_get_delay` == 0
 *     at equal rates — asserted) and that frame holds the remix weights
 *     (f32-rounded — the golden stores the swr_build_matrix2 doubles,
 *     which is why the Rust replay compares with a tolerance);
 *   - swr_build_matrix2 convention (swresample.h): matrix[i + stride*o]
 *     is the weight of input channel i in output channel o; stride =
 *     nb_in (packed per output row); the Rust replay uses the same
 *     convention and indexing;
 *   - channel order = the layout's native order (the mask bit order):
 *     stereo FL FR; 5.1 FL FR FC LFE BL BR (5POINT1_BACK, mask 0x3f);
 *     7.1 FL FR FC LFE BL BR SL SR (7POINT1, mask 0x63f — the enum
 *     order puts BACK_LEFT/RIGHT (4/5) before SIDE_LEFT/RIGHT (9/10)).
 *
 * The layouts are cross-checked against the pinned C's old-API table
 * symbols (`convert_speaker_layout`: Point51 -> AV_CH_LAYOUT_5POINT1_BACK,
 * Point71 -> AV_CH_LAYOUT_7POINT1 — the C's quirks, as-is): the
 * av_channel_layout_default masks must equal those header constants.
 *
 * Output: the golden on stdout (deterministic — re-running against the
 * same host libraries reproduces it byte-for-byte); diagnostics on
 * stderr. Regen: test/swr-mix-ref/run-compare.sh --regen; diff check:
 * run-compare.sh --check.
 *
 * Build (see run-compare.sh):
 *   cc -std=gnu11 -O2 -ffp-contract=off -Wall -Wextra -o swr_mix_ref \
 *      swr_mix_ref.c $(pkg-config --cflags --libs libswresample libavutil)
 */
#include <stdarg.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include <libavutil/avutil.h>
#include <libavutil/channel_layout.h>
#include <libavutil/samplefmt.h>
#include <libswresample/swresample.h>
#include <libswresample/version.h>

/* The probe geometry — also mirrored by the Rust replay test
 * (crates/obs-media-io/tests/resampler_mix_coefficients.rs): f32->f32 at
 * one equal rate, one-hot impulses, response read from frame 0. */
#define PROBE_RATE 48000
#define PROBE_FRAMES 64

/* The agreement tolerance between the impulse-probed effective matrix
 * (f32-rounded by swr_convert's f32 output) and the swr_build_matrix2
 * doubles: f32 rounding of a coefficient |w| <= ~1.5 is at most
 * 2^-24 * 1.5 ~= 9e-8; 1e-6 is >10x headroom (the report records the
 * measured deviation). The Rust replay compares its own f32 impulse
 * observations against the golden at the same tolerance. */
#define AGREE_TOL 1e-6

/* The swr_build_matrix2 output-buffer sizing (verified against the
 * FFmpeg 7.1 source + ASAN on this host): the normalization and
 * rematrix_volume loops iterate `for (i = 0; i < SWR_CH_MAX; i++) for
 * (j = 0; j < SWR_CH_MAX; j++) matrix_param[stride*i + j] ...` with
 * SWR_CH_MAX = 64 (libswresample/swresample_internal.h — internal, not a
 * public header), so the caller's buffer must hold at least
 * stride*63 + 63 + 1 doubles — NOT in_ch * out_ch. The swr context
 * itself passes its own 64x64 matrix (stride SWR_CH_MAX), which is why
 * the library never trips on this. With stride = nb_in <= 8, the
 * worst-case index is 8*63 + 63 = 567; 64*64 + 64 = 4160 covers any
 * stride <= 64 with headroom (an under-sized buffer overflows the heap
 * on every normalized pair — found by ASAN during development). */
#define MATRIX_BUF_ELEMS (64 * 64 + 64)

static void die(const char *fmt, ...)
{
	va_list ap;

	fputs("swr_mix_ref: ", stderr);
	va_start(ap, fmt);
	vfprintf(stderr, fmt, ap);
	va_end(ap);
	fputc('\n', stderr);
	exit(1);
}

/* ------------------------------------------------------------- layouts */

struct layout3 {
	const char *name;      /* the golden's pair-name token */
	int ch;
	AVChannelLayout layout; /* built by av_channel_layout_default — the delivered construction */
	uint64_t mask;         /* the NATIVE-order mask (read at generation) */
	char desc[64];         /* av_channel_layout_describe */
	const char *order;     /* native channel names (tied to the symbol assert below) */
	const char *symbol;    /* the pinned C's old-API table symbol (convert_speaker_layout) */
};

/* Build one layout exactly the way the delivered resampler does
 * (av_channel_layout_default(get_audio_channels(speakers))), and assert:
 *   - NATIVE order (the delivered path never installs a map);
 *   - describe() is the expected name;
 *   - the mask equals the pinned C's convert_speaker_layout symbol for
 *     that layout (Point51 -> 5POINT1_BACK, Point71 -> 7POINT1, Stereo
 *     -> STEREO — the C's quirks as-is; the header constants are the
 *     authority). */
static void build_layout(struct layout3 *l, const char *name, int ch, const char *desc,
			 const char *order, const char *symbol, uint64_t symbol_mask)
{
	l->name = name;
	l->ch = ch;
	l->symbol = symbol;
	l->order = order;
	memset(&l->layout, 0, sizeof(l->layout));
	av_channel_layout_default(&l->layout, ch);
	if (l->layout.order != AV_CHANNEL_ORDER_NATIVE)
		die("layout %s: order %d is not NATIVE", name, l->layout.order);
	if (l->layout.nb_channels != ch)
		die("layout %s: nb_channels %d != %d", name, l->layout.nb_channels, ch);
	/* NATIVE order — the mask arm of the union is the live one. */
	l->mask = l->layout.u.mask;
	if (l->mask != symbol_mask)
		die("layout %s: default mask 0x%llx != %s 0x%llx", name,
		    (unsigned long long)l->mask, symbol, (unsigned long long)symbol_mask);
	if (av_channel_layout_describe(&l->layout, l->desc, sizeof(l->desc)) < 0)
		die("layout %s: describe failed", name);
	if (strcmp(l->desc, desc) != 0)
		die("layout %s: describe \"%s\" != \"%s\"", name, l->desc, desc);
}

/* ----------------------------------------------------------- the pairs */

struct pair {
	const char *in_name;
	const char *out_name;
	const struct layout3 *in;
	const struct layout3 *out;
	/* E[o][i] — the impulse-probed weight of input channel i in output
	 * channel o (swr_convert's channel order = the layout's native
	 * order). */
	double E[8][8];
};

/* Impulse-probe one pair: for each input channel, a fresh swr context
 * (configured exactly like the delivered resampler's — see the file
 * docs) fed 64 zero frames with a single 1.0f impulse at frame 0 of that
 * channel; the response frame's output values are the weights. */
static void probe_pair(struct pair *p)
{
	for (int i = 0; i < p->in->ch; i++) {
		struct SwrContext *s = NULL;
		int r;

		/* The delivered setup, verbatim (new-API path; no 4.1
		 * override applies to these layouts; no mono-upmix
		 * swr_set_matrix — the input is never mono). */
		r = swr_alloc_set_opts2(&s, &p->out->layout, AV_SAMPLE_FMT_FLT, PROBE_RATE,
					&p->in->layout, AV_SAMPLE_FMT_FLT, PROBE_RATE, 0, NULL);
		if (r < 0 || !s)
			die("swr_alloc_set_opts2 %s->%s failed (%d)", p->in_name, p->out_name, r);
		r = swr_init(s);
		if (r < 0)
			die("swr_init %s->%s failed (%d)", p->in_name, p->out_name, r);

		/* Equal rates engage no resampling filter: the delay must be
		 * 0 and the impulse response must be confined to frame 0. */
		int64_t delay = swr_get_delay(s, PROBE_RATE);
		if (delay != 0)
			die("%s->%s: swr_get_delay(%d) = %lld at equal rate (expected 0)",
			    p->in_name, p->out_name, PROBE_RATE, (long long)delay);

		uint8_t *in_buf = NULL;
		uint8_t *out_buf = NULL;
		/* av_samples_alloc returns the TOTAL allocated size (verified
		 * by compiled probe on this host: (2ch, 64, f32) -> 512 =
		 * 2*4*64, packed interleaved); its *linesize out-param is the
		 * same total for interleaved formats — so size the memset by
		 * the return value, never by linesize * frames. */
		int in_size = av_samples_alloc(&in_buf, NULL, p->in->ch, PROBE_FRAMES,
					      AV_SAMPLE_FMT_FLT, 0);
		if (in_size < 0)
			die("%s->%s: av_samples_alloc(in) failed (%d)", p->in_name,
			    p->out_name, in_size);
		int out_size = av_samples_alloc(&out_buf, NULL, p->out->ch, PROBE_FRAMES,
					       AV_SAMPLE_FMT_FLT, 0);
		if (out_size < 0)
			die("%s->%s: av_samples_alloc(out) failed (%d)", p->in_name,
			    p->out_name, out_size);
		memset(in_buf, 0, (size_t)in_size);
		float *impulse = (float *)in_buf;
		impulse[i] = 1.0f; /* frame 0, channel i — interleaved f32 */

		const uint8_t *in_ptrs[1] = { in_buf };
		uint8_t *out_ptrs[1] = { out_buf };
		int got = swr_convert(s, out_ptrs, PROBE_FRAMES, in_ptrs, PROBE_FRAMES);
		if (got < 0)
			die("%s->%s: swr_convert failed (%d)", p->in_name, p->out_name, got);
		if (got != PROBE_FRAMES)
			die("%s->%s: swr_convert returned %d != %d at equal rate", p->in_name,
			    p->out_name, got, PROBE_FRAMES);

		/* Confinement: frame 0 must hold the whole response and
		 * every other frame must be exactly zero (f32->f32, no
		 * dither, no filter) — otherwise this probe does not read a
		 * pure remix matrix and the method is invalid. */
		const float *out = (const float *)out_buf;
		for (int f = 1; f < got; f++) {
			for (int o = 0; o < p->out->ch; o++) {
				if (out[f * p->out->ch + o] != 0.0f)
					die("%s->%s: impulse response leaks to frame %d "
					    "channel %d (%f) — not a pure remix read",
					    p->in_name, p->out_name, f, o,
					    (double)out[f * p->out->ch + o]);
			}
		}
		for (int o = 0; o < p->out->ch; o++)
			p->E[o][i] = (double)out[o];

		av_freep(&in_buf);
		av_freep(&out_buf);
		swr_free(&s);
	}
}

/* --------------------------------------------------- the grid search */

/* The parameter grid (the empirical search space — the report records
 * what it found; the values are candidates, NOT recalled defaults). */
static const double center_vals[] = { 0.0, 0.5, 0.7071067811865476, 1.0 };
static const double surround_vals[] = { 0.0, 0.5, 0.7071067811865476, 1.0 };
static const double lfe_vals[] = { 0.0, 0.5, 0.7071067811865476, 1.0 };
/* maxval: 1.0 (normalize) vs INT_MAX (no normalization) — the header's
 * two documented modes. */
static const double maxval_vals[] = { 1.0, 2147483647.0 };
static const double volume_vals[] = { 1.0 };
static const int encodings[] = { AV_MATRIX_ENCODING_NONE };

struct params {
	double center;
	double surround;
	double lfe;
	double maxval;
	double volume;
	int encoding;
};

/* Build the swr_build_matrix2 matrix for one pair under `pm`; returns
 * the max |M - E| over all in_ch x out_ch entries (M indexed
 * matrix[i + stride*o], stride = in_ch — the header convention). */
static double pair_deviation(const struct pair *p, const struct params *pm, double *M)
{
	int stride = p->in->ch;
	int r = swr_build_matrix2(&p->in->layout, &p->out->layout, pm->center, pm->surround,
				  pm->lfe, pm->maxval, pm->volume, M, stride, pm->encoding, NULL);
	if (r != 0)
		return -1.0; /* build failure — not a winner */
	double max_dev = 0.0;
	for (int o = 0; o < p->out->ch; o++) {
		for (int i = 0; i < p->in->ch; i++) {
			double dev = M[i + stride * o] - p->E[o][i];
			if (dev < 0)
				dev = -dev;
			if (dev > max_dev)
				max_dev = dev;
		}
	}
	return max_dev;
}

/* Is `pm` a winner (agrees with E on all six pairs)? Fills `max_dev`
 * with the worst per-pair deviation (for diagnostics). */
static int is_winner(const struct pair *pairs, int n_pairs, const struct params *pm,
		     double *max_dev_out)
{
	double worst = 0.0;
	double M[MATRIX_BUF_ELEMS] = { 0 }; /* see MATRIX_BUF_ELEMS — the library
					    * writes up to stride*63+63 entries when it
					    * normalizes; in_ch*out_ch is NOT enough */
	for (int k = 0; k < n_pairs; k++) {
		double dev = pair_deviation(&pairs[k], pm, M);
		if (dev < 0.0)
			return 0; /* swr_build_matrix2 failed for this combo */
		if (dev > worst)
			worst = dev;
		if (dev > AGREE_TOL)
			return 0;
	}
	*max_dev_out = worst;
	return 1;
}

int main(void)
{
	/* ---------------------------------------------------- layouts */
	struct layout3 stereo, five_one, seven_one;
	build_layout(&stereo, "stereo", 2, "stereo", "FL FR", "AV_CH_LAYOUT_STEREO",
		     AV_CH_LAYOUT_STEREO);
	build_layout(&five_one, "5point1", 6, "5.1", "FL FR FC LFE BL BR",
		     "AV_CH_LAYOUT_5POINT1_BACK", AV_CH_LAYOUT_5POINT1_BACK);
	build_layout(&seven_one, "7point1", 8, "7.1", "FL FR FC LFE BL BR SL SR",
		     "AV_CH_LAYOUT_7POINT1", AV_CH_LAYOUT_7POINT1);

	/* -------------------------------------------- the six pairs */
	struct pair pairs[] = {
		{ "stereo", "5point1", &stereo, &five_one, {{0}} },
		{ "5point1", "stereo", &five_one, &stereo, {{0}} },
		{ "stereo", "7point1", &stereo, &seven_one, {{0}} },
		{ "7point1", "stereo", &seven_one, &stereo, {{0}} },
		{ "5point1", "7point1", &five_one, &seven_one, {{0}} },
		{ "7point1", "5point1", &seven_one, &five_one, {{0}} },
	};
	const int n_pairs = (int)(sizeof(pairs) / sizeof(pairs[0]));
	for (int k = 0; k < n_pairs; k++)
		probe_pair(&pairs[k]);

	/* ---------------------------------------- the grid search */
	struct params winner = { 0 };
	int have_winner = 0;
	int n_winners = 0;
	/* Identifiability: the distinct values each parameter takes among
	 * the winners (a parameter whose grid values all give identical
	 * matrices for these six pairs is NOT identifiable — reported). */
	struct {
		int n_distinct;
		double vals[4];
	} ident[5]; /* center, surround, lfe, maxval, volume */
	memset(ident, 0, sizeof(ident));
	int enc_min = 0, enc_max = 0;

	for (size_t ci = 0; ci < sizeof(center_vals) / sizeof(center_vals[0]); ci++) {
		for (size_t si = 0; si < sizeof(surround_vals) / sizeof(surround_vals[0]); si++) {
			for (size_t li = 0; li < sizeof(lfe_vals) / sizeof(lfe_vals[0]); li++) {
				for (size_t mi = 0; mi < sizeof(maxval_vals) / sizeof(maxval_vals[0]);
				     mi++) {
					for (size_t vi = 0;
					     vi < sizeof(volume_vals) / sizeof(volume_vals[0]);
					     vi++) {
						for (size_t ei = 0;
						     ei < sizeof(encodings) / sizeof(encodings[0]);
						     ei++) {
							struct params pm = {
								.center = center_vals[ci],
								.surround = surround_vals[si],
								.lfe = lfe_vals[li],
								.maxval = maxval_vals[mi],
								.volume = volume_vals[vi],
								.encoding = encodings[ei],
							};
							double worst = 0.0;
							if (!is_winner(pairs, n_pairs, &pm, &worst))
								continue;
							n_winners++;
							if (!have_winner) {
								winner = pm;
								have_winner = 1;
							}
							if (ei == 0) {
								if (n_winners == 1) {
									enc_min = pm.encoding;
									enc_max = pm.encoding;
								} else {
									if (pm.encoding < enc_min)
										enc_min = pm.encoding;
									if (pm.encoding > enc_max)
										enc_max = pm.encoding;
								}
							}
							/* collect distinct values */
							const double *pv[5] = {
								&pm.center, &pm.surround, &pm.lfe,
								&pm.maxval, &pm.volume,
							};
							for (int j = 0; j < 5; j++) {
								double v = *pv[j];
								int found = 0;
								for (int d = 0; d < ident[j].n_distinct;
								     d++) {
									if (ident[j].vals[d] == v) {
										found = 1;
										break;
									}
								}
								if (!found &&
								    ident[j].n_distinct < 4) {
									ident[j].vals[ident[j]
													     .n_distinct++] =
									    v;
								}
							}
						}
					}
				}
			}
		}
	}

	int n_combos = (int)(sizeof(center_vals) / sizeof(center_vals[0])) *
		       (int)(sizeof(surround_vals) / sizeof(surround_vals[0])) *
		       (int)(sizeof(lfe_vals) / sizeof(lfe_vals[0])) *
		       (int)(sizeof(maxval_vals) / sizeof(maxval_vals[0])) *
		       (int)(sizeof(volume_vals) / sizeof(volume_vals[0])) *
		       (int)(sizeof(encodings) / sizeof(encodings[0]));

	if (!have_winner) {
		/* Diagnostics: the closest combo per pair (the reference
		 * candidate set). */
		for (int k = 0; k < n_pairs; k++) {
			struct params pm = { 0.7071067811865476, 0.7071067811865476, 1.0,
					      1.0, 1.0, AV_MATRIX_ENCODING_NONE };
			double M[MATRIX_BUF_ELEMS] = { 0 };
			double dev = pair_deviation(&pairs[k], &pm, M);
			fprintf(stderr,
				"swr_mix_ref: no grid winner; %s->%s deviation under "
				"(0.707,0.707,1,1,1,NONE): %.3e\n",
				pairs[k].in_name, pairs[k].out_name, dev);
		}
		die("the grid found no parameter set reproducing the impulse-probed "
		    "effective matrices — the swr context's effective defaults are "
		    "outside the grid; widen it (see the file docs)");
	}

	/* The winning params' agreement deviation (for the golden header +
	 * the report's tolerance basis). The winner was validated by
	 * is_winner, so every pair_deviation call succeeds here. */
	double final_worst = 0.0;
	{
		double M[MATRIX_BUF_ELEMS] = { 0 };
		for (int k = 0; k < n_pairs; k++) {
			double dev = pair_deviation(&pairs[k], &winner, M);
			if (dev > final_worst)
				final_worst = dev;
		}
	}

	/* ------------------------------------------- version facts */
	unsigned swr_ver = swresample_version();
	unsigned avu_ver = avutil_version();
	if (swr_ver != LIBSWRESAMPLE_VERSION_INT)
		die("linked libswresample 0x%x != the header's LIBSWRESAMPLE_VERSION_INT 0x%x "
		    "(headers and library disagree — the provenance would be a lie)",
		    swr_ver, (unsigned)LIBSWRESAMPLE_VERSION_INT);
	const char *ffmpeg_ver = av_version_info();

	/* ------------------------------------------------- golden out */
	printf("# general up/down-mix coefficients libswresample computes — "
	       "P2-06.3 follow-up (the stereo<->5.1<->7.1 pairs)\n");
	printf("# generated by test/swr-mix-ref/swr_mix_ref.c — DO NOT HAND-EDIT; "
	       "regen: test/swr-mix-ref/run-compare.sh --regen (diff check: --check)\n");
	printf("# ffmpeg %s\n", ffmpeg_ver);
	printf("# libswresample 0x%06x / libavutil 0x%06x\n", swr_ver, avu_ver);
	printf("# layouts (the delivered resampler's construction — "
	       "av_channel_layout_default, the new-API path; no 4.1 override "
	       "applies to these layouts):\n");
	const struct layout3 *layouts[3] = { &stereo, &five_one, &seven_one };
	for (int j = 0; j < 3; j++) {
		const struct layout3 *l = layouts[j];
		printf("#   %s: native %dch mask 0x%016llx describe \"%s\" (%s) == %s\n", l->name,
		       l->ch, (unsigned long long)l->mask, l->desc, l->order, l->symbol);
	}
	printf("# params (swr_build_matrix2 — resolved empirically by the grid "
	       "search: the winner reproduces the impulse-probed effective "
	       "matrix on all six pairs; stride = nb_in):\n");
	printf("#   center_mix_level=%.17g surround_mix_level=%.17g lfe_mix_level=%.17g "
	       "maxval=%.17g rematrix_volume=%.17g matrix_encoding=%d\n",
	       winner.center, winner.surround, winner.lfe, winner.maxval, winner.volume,
	       winner.encoding);
	{
		static const char *pnames[5] = { "center_mix_level", "surround_mix_level",
						 "lfe_mix_level", "maxval", "rematrix_volume" };
		for (int j = 0; j < 5; j++) {
			if (ident[j].n_distinct == 1)
				continue;
			printf("#   NOTE: %s is NOT identifiable within the grid "
			       "(all of {", pnames[j]);
			for (int d = 0; d < ident[j].n_distinct; d++)
				printf("%s%.17g", d ? ", " : "", ident[j].vals[d]);
			printf("} give identical matrices for these six pairs); "
			       "the recorded value is the grid's first\n");
		}
		if (enc_min != enc_max)
			printf("#   NOTE: matrix_encoding is NOT identifiable "
			       "within the grid ({%d..%d} all agree)\n",
			       enc_min, enc_max);
	}
	printf("# grid: %d combos (center/surround/lfe {0, 0.5, 0.7071067811865476, 1} "
	       "x maxval {1, INT_MAX} x volume {1} x encoding {NONE}); %d winners\n",
	       n_combos, n_winners);
	printf("# agreement: max |impulse-probed effective matrix - "
	       "swr_build_matrix2| = %.3e over all coefficients (the golden stores "
	       "the swr_build_matrix2 doubles; the probe is f32-rounded — the Rust "
	       "replay compares at the tolerance below)\n",
	       final_worst);
	printf("# probe: f32->f32 at %d->%d (equal rates — no resampling filter; "
	       "the remix matrix is rate-independent), one-hot impulses, %d frames, "
	       "response confined to frame 0 (swr_get_delay == 0 — asserted at "
	       "generation)\n",
	       PROBE_RATE, PROBE_RATE, PROBE_FRAMES);
	printf("# tolerance %g\n", (double)AGREE_TOL);
	printf("# coefficient lines: \"coef <in_idx> <out_idx> <value>\" — value = "
	       "%%.17g of the double weight of input channel <in_idx> in output "
	       "channel <out_idx> (swr_build_matrix2 convention matrix[i + "
	       "stride*o], stride = nb_in; channel order = the layout's native "
	       "order; all in_ch x out_ch entries, zeros included)\n");

	for (int k = 0; k < n_pairs; k++) {
		const struct pair *p = &pairs[k];
		printf("pair %s->%s in_ch=%d out_ch=%d\n", p->in_name, p->out_name, p->in->ch,
		       p->out->ch);
		double M[MATRIX_BUF_ELEMS] = { 0 };
		int stride = p->in->ch;
		int r = swr_build_matrix2(&p->in->layout, &p->out->layout, winner.center,
					  winner.surround, winner.lfe, winner.maxval,
					  winner.volume, M, stride, winner.encoding, NULL);
		if (r != 0)
			die("swr_build_matrix2 %s->%s failed at golden emission (%d)",
			    p->in_name, p->out_name, r);
		for (int o = 0; o < p->out->ch; o++) {
			for (int i = 0; i < p->in->ch; i++)
				printf("coef %d %d %.17g\n", i, o, M[i + stride * o]);
		}
	}

	fprintf(stderr,
		"swr_mix_ref: %d pairs probed + tabulated; winner (center=%.17g "
		"surround=%.17g lfe=%.17g maxval=%.17g volume=%.17g encoding=%d); "
		"%d/%d grid winners; max deviation %.3e (tol %g)\n",
		n_pairs, winner.center, winner.surround, winner.lfe, winner.maxval,
		winner.volume, winner.encoding, n_winners, n_combos, final_worst,
		(double)AGREE_TOL);
	return 0;
}