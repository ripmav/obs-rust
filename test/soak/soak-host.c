/* P2-26/P2-27 soak + latency record host (obs-rust).
 *
 * The headless record host behind test/soak/run-soak.sh: a long-running
 * OBS recording (default 1080p60, x264, 6 audio tracks) with per-minute
 * process metrics to CSV, plus the short sync-pair scene the P2-27 latency
 * measurement records. Structurally a sibling of test/headless/main.c —
 * same startup, same plugin loading, same teardown order (the hard-won
 * notes there apply verbatim: canvas scene ref, the two-level destroy
 * chain and the double drain before obs_shutdown).
 *
 * Usage:
 *   obs-soak-host OUT.MKV SECONDS METRICS.CSV
 *                 [--scene clock|sync] [--test-input PATH]
 *                 [--interval SECONDS]
 *
 *   OUT.MKV       the recording (ffmpeg_muxer -> MKV)
 *   SECONDS       wall-clock duration of the record (integer seconds)
 *   METRICS.CSV   the per-interval metrics CSV (P2-26.2; header + one row
 *                 per interval, flushed every row — a killed run keeps the
 *                 rows written so far; the first row's cpu_pct is -1, no
 *                 baseline exists yet)
 *   --scene       clock (default): colour background + a text clock updated
 *                 every second (changing pixels keep x264 working and churn
 *                 the swapped obs-data/text path); sync: the test-input
 *                 sync-pair sources (P2-27.1) for the A/V-offset recording
 *   --test-input  path to test-input.so (required for --scene sync; the
 *                 run-soak.sh build places it in the rundir obs-modules)
 *   --interval    metrics interval in seconds (default 60 — P2-26.2's
 *                 "every minute")
 *
 * Signals: SIGINT/SIGTERM set a flag; the loop exits and the muxer is
 * stopped synchronously (obs_output_stop flushes the container) — a 24 h
 * run interrupted by hand still leaves a playable file.
 *
 * Audio: 48 kHz stereo output, SIX audio encoders — one per audio mixer
 * (obs_audio_encoder_create's mixer index 0..5) — attached to the muxer's
 * tracks 0..5. That is exactly the frontend's 6-track recording wiring
 * (frontend/utility/SimpleOutput.cpp: one encoder per selected track,
 * obs_output_set_audio_encoder(fileOutput, audioTrack[i], idx)). The mixes
 * are SILENT: a headless build has no audio device and no audio sources,
 * and the smoke host (test/headless/main.c) already proved the zero-source
 * audio thread feeds the muxer. Every per-mix output path still runs: the
 * audio-io thread mixes all six mixer buffers every block and each of the
 * six encoders encodes + the interleaver/muxer carry all six tracks.
 * test-input's sinewave source was considered for content and rejected:
 * its thread timestamps its batches from 0 (test/test-input/test-sinewave.c
 * `ts = 0` + 10 ms increments), which the source-timing machinery
 * (libobs/obs-source.c source_output_audio_data) would have to smooth or
 * drop — an unverified behaviour in a 24 h unattended run is not worth the
 * risk; the gates (RSS growth, dropped frames) do not need audio content.
 *
 * API notes (pinned 33.0.1, verified against the tree, not memory):
 * - ffmpeg_muxer carries OBS_OUTPUT_MULTI_TRACK (obs-ffmpeg-mux.c:866), so
 *   obs_output_set_audio_encoder accepts track indices 0..5; the mux
 *   helper takes the encoder count as its argument (obs-ffmpeg-mux.c
 *   build_command_line).
 * - obs_scene_add returns obs_sceneitem_t (33.0.1 naming); scaling the
 *   32x32 sync-pair video source to the full canvas is
 *   obs_sceneitem_set_scale (obs.h:1805, takes a struct vec2).
 * - obs_data_set_obj does NOT take ownership (obs-data.c: only
 *   obs_take_obj releases) — the font object is released by the caller,
 *   exactly like the smoke host does.
 * - stats: obs_get_total_frames / obs_get_lagged_frames (obs.h:942-943),
 *   obs_output_get_total_frames / obs_output_get_frames_dropped
 *   (obs.h:2106-2107), obs_encoder_get_encoded_frames (obs.h:2377).
 */

#include <obs.h>
#include <obs-scene.h>

#include <util/base.h>
#include <util/platform.h>

#include <dirent.h>
#include <signal.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <time.h>
#include <unistd.h>

#define SOAK_COLOR 0xFF00C853u /* AARRGGBB: greenish — the non-black hue */
#define SOAK_WIDTH 1920
#define SOAK_HEIGHT 1080
#define SOAK_FPS_NUM 60
#define SOAK_FPS_DEN 1
#define SOAK_AUDIO_TRACKS 6
#define CLOCK_FONT_SIZE 96

static volatile sig_atomic_t g_stop = 0;

static void on_signal(int sig)
{
	(void)sig;
	g_stop = 1;
}

static int fail(const char *msg)
{
	fprintf(stderr, "soak FAIL: %s\n", msg);
	return 1;
}

/* every exit after exe_dir is allocated frees it first (smoke pattern) */
static int fail_free(const char *msg, char *exe_dir)
{
	bfree(exe_dir);
	return fail(msg);
}

static void shutdown_and_fail(const char *msg, char *exe_dir)
{
	fprintf(stderr, "soak FAIL: %s\n", msg);
	obs_shutdown();
	bfree(exe_dir);
	return;
}

static void sleep_ns(int64_t ns)
{
	struct timespec ts = {(time_t)(ns / 1000000000L), (long)(ns % 1000000000L)};
	nanosleep(&ts, NULL);
}

/* recursive delete — the per-run scratch dir is ours (smoke pattern) */
static void rm_rf(const char *dir)
{
	DIR *d = opendir(dir);
	if (!d)
		return;
	struct dirent *e;
	while ((e = readdir(d)) != NULL) {
		if (!strcmp(e->d_name, ".") || !strcmp(e->d_name, ".."))
			continue;
		char path[4300];
		snprintf(path, sizeof(path), "%s/%s", dir, e->d_name);
		struct stat st;
		if (stat(path, &st) == 0 && S_ISDIR(st.st_mode))
			rm_rf(path);
		else
			unlink(path);
	}
	closedir(d);
	rmdir(dir);
}

/* ------------------------------------------------------------------------- */
/* metrics (P2-26.2): CPU %, RSS, dropped frames — every interval, to CSV   */

struct metrics {
	FILE *f;
	int64_t start_ns;
	int64_t interval_ns;
	int64_t last_cpu_ns; /* utime+stime of the previous sample, in ns */
	int64_t last_ts_ns;  /* wall ns of the previous sample */
	bool first;
};

/* /proc/self/stat: utime (field 14) + stime (field 15), in clock ticks.
 * The comm field can contain spaces/parens — parse after the LAST ')'. */
static bool read_proc_cpu(int64_t *out_ns)
{
	FILE *f = fopen("/proc/self/stat", "r");
	if (!f)
		return false;
	char line[4096];
	if (!fgets(line, sizeof(line), f)) {
		fclose(f);
		return false;
	}
	fclose(f);
	char *p = strrchr(line, ')');
	if (!p)
		return false;
	/* fields after comm: state ppid pgrp session tty_nr tpgid flags
	 * minflt cminflt majflt cmajflt utime stime ... */
	long long ut = 0, st = 0;
	if (sscanf(p + 2, " %*s %*d %*d %*d %*d %*d %*d %*d %*d %*d %*d %lld %lld", &ut, &st) != 2)
		return false;
	long hz = sysconf(_SC_CLK_TCK);
	if (hz <= 0)
		hz = 100;
	*out_ns = (int64_t)((ut + st) * 1000000000L / hz);
	return true;
}

/* /proc/self/status: VmRSS (kB) + Threads */
static bool read_proc_mem(long *out_rss_kb, long *out_threads)
{
	FILE *f = fopen("/proc/self/status", "r");
	if (!f)
		return false;
	char line[256];
	bool have_rss = false, have_threads = false;
	while (fgets(line, sizeof(line), f)) {
		if (!strncmp(line, "VmRSS:", 6)) {
			*out_rss_kb = strtol(line + 6, NULL, 10);
			have_rss = true;
		} else if (!strncmp(line, "Threads:", 8)) {
			*out_threads = strtol(line + 8, NULL, 10);
			have_threads = true;
		}
		if (have_rss && have_threads)
			break;
	}
	fclose(f);
	return have_rss && have_threads;
}

static void metrics_write_header(struct metrics *m)
{
	fprintf(m->f,
		"elapsed_s,unix_ts,cpu_pct,rss_kb,threads,"
		"vid_rendered,vid_lagged,out_total,out_dropped,venc_encoded,"
		"aud0_encoded,aud1_encoded,aud2_encoded,aud3_encoded,aud4_encoded,aud5_encoded\n");
	fflush(m->f);
}

static void metrics_row(struct metrics *m, obs_output_t *muxer, obs_encoder_t *venc, obs_encoder_t *const *aenc,
			uint64_t elapsed_ns)
{
	int64_t cpu_ns = 0;
	bool have_cpu = read_proc_cpu(&cpu_ns);
	long rss_kb = 0, threads = 0;
	bool have_mem = read_proc_mem(&rss_kb, &threads);

	double cpu_pct = -1.0;
	if (have_cpu && !m->first) {
		int64_t d_cpu = cpu_ns - m->last_cpu_ns;
		int64_t d_wall = elapsed_ns - (int64_t)m->last_ts_ns;
		if (d_wall > 0)
			cpu_pct = (double)d_cpu / (double)d_wall * 100.0;
	}
	if (have_cpu)
		m->last_cpu_ns = cpu_ns;
	m->last_ts_ns = (int64_t)elapsed_ns;
	m->first = false;

	long long now_ts = (long long)time(NULL);
	fprintf(m->f,
		"%.3f,%lld,%.2f,%ld,%ld,"
		"%llu,%llu,%d,%d,%u,"
		"%u,%u,%u,%u,%u,%u\n",
		(double)elapsed_ns / 1e9, now_ts, cpu_pct, have_mem ? rss_kb : -1L, have_mem ? threads : -1L,
		(unsigned long long)obs_get_total_frames(), (unsigned long long)obs_get_lagged_frames(),
		obs_output_get_total_frames(muxer), obs_output_get_frames_dropped(muxer),
		obs_encoder_get_encoded_frames(venc), obs_encoder_get_encoded_frames(aenc[0]),
		obs_encoder_get_encoded_frames(aenc[1]), obs_encoder_get_encoded_frames(aenc[2]),
		obs_encoder_get_encoded_frames(aenc[3]), obs_encoder_get_encoded_frames(aenc[4]),
		obs_encoder_get_encoded_frames(aenc[5]));
	fflush(m->f);
}

/* ------------------------------------------------------------------------- */

static void update_clock(obs_source_t *text, uint64_t elapsed_s)
{
	char buf[32];
	snprintf(buf, sizeof(buf), "%02llu:%02llu:%02llu", (unsigned long long)(elapsed_s / 3600),
		 (unsigned long long)(elapsed_s / 60 % 60), (unsigned long long)(elapsed_s % 60));

	obs_data_t *settings = obs_data_create();
	obs_data_set_string(settings, "text", buf);
	obs_data_t *font = obs_data_create();
	obs_data_set_string(font, "face", "Sans Serif");
	obs_data_set_int(font, "size", CLOCK_FONT_SIZE);
	obs_data_set_string(font, "style", "");
	obs_data_set_int(font, "flags", 0);
	obs_data_set_obj(settings, "font", font);
	obs_data_set_int(settings, "color1", 0xFFFFFFFF);
	obs_source_update(text, settings);
	/* set_obj does not take ownership (see the header notes) — the smoke
	 * host's release pattern: the font's own reference, then the settings */
	obs_data_release(font);
	obs_data_release(settings);
}

/* returns false on failure — the caller owns the obs_shutdown/bfree tail
 * (an exit() here would run while the libobs threads are live) */
static bool load_plugin(const char *exe_dir, const char *name)
{
	char path[4300];
	snprintf(path, sizeof(path), "%s/../lib/obs-modules/core/%s.so", exe_dir, name);
	obs_module_t *module = NULL;
	int open_rc = obs_open_module(&module, path, NULL);
	if (open_rc != MODULE_SUCCESS || !module) {
		fprintf(stderr, "soak FAIL: obs_open_module (%d): %s\n", open_rc, path);
		return false;
	}
	if (!obs_init_module(module)) {
		fprintf(stderr, "soak FAIL: obs_init_module: %s\n", name);
		return false;
	}
	return true;
}

int main(int argc, char *argv[])
{
	const char *out = NULL;
	const char *csv_path = NULL;
	long seconds = -1;
	const char *scene = "clock";
	const char *test_input = NULL;
	long interval_s = 60;

	/* one pass — flags and the three positionals (OUT.MKV SECONDS
	 * METRICS.CSV) in any order */
	for (int i = 1; i < argc; i++) {
		if (!strcmp(argv[i], "--scene") && i + 1 < argc) {
			scene = argv[++i];
		} else if (!strcmp(argv[i], "--test-input") && i + 1 < argc) {
			test_input = argv[++i];
		} else if (!strcmp(argv[i], "--interval") && i + 1 < argc) {
			interval_s = atol(argv[++i]);
		} else if (argv[i][0] == '-') {
			fprintf(stderr, "soak FAIL: unknown flag: %s\n", argv[i]);
			return 2;
		} else if (!out) {
			out = argv[i];
		} else if (seconds < 0) {
			seconds = atol(argv[i]);
		} else if (!csv_path) {
			csv_path = argv[i];
		} else {
			fprintf(stderr, "soak FAIL: unexpected argument: %s\n", argv[i]);
			return 2;
		}
	}
	if (!out || seconds < 1 || !csv_path) {
		fprintf(stderr,
			"usage: %s OUT.MKV SECONDS METRICS.CSV [--scene clock|sync] "
			"[--test-input PATH] [--interval SECONDS]\n",
			argv[0]);
		return 2;
	}
	if (interval_s < 1)
		interval_s = 60;
	if (strcmp(scene, "clock") && strcmp(scene, "sync")) {
		fprintf(stderr, "soak FAIL: --scene must be clock or sync (got %s)\n", scene);
		return 2;
	}
	if (!strcmp(scene, "sync") && !test_input) {
		fprintf(stderr, "soak FAIL: --scene sync requires --test-input PATH\n");
		return 2;
	}

	struct sigaction sa;
	memset(&sa, 0, sizeof(sa));
	sa.sa_handler = on_signal;
	sigaction(SIGINT, &sa, NULL);
	sigaction(SIGTERM, &sa, NULL);

	char *exe_dir = os_get_executable_path_ptr(NULL);
	if (!exe_dir)
		return fail("cannot resolve the executable directory");

	/* 1. start libobs (module config in a /tmp scratch dir, smoke pattern) */
	char config_dir[4096];
	if (snprintf(config_dir, sizeof(config_dir), "/tmp/obs-soak-%d", (int)getpid()) >= (int)sizeof(config_dir))
		return fail_free("scratch dir path too long", exe_dir);
	mkdir(config_dir, 0700);
	if (!obs_startup("en-US", config_dir, NULL))
		return fail_free("obs_startup", exe_dir);

	/* 2. plugins — the same four the smoke needs; the sync scene adds the
	 *    test-input module by explicit path (its rundir placement varies
	 *    between build layouts — run-soak.sh passes what it found) */
	static const char *const plugin_names[] = {"obs-ffmpeg", "obs-x264", "image-source", "text-freetype2"};
	for (size_t i = 0; i < sizeof(plugin_names) / sizeof(plugin_names[0]); i++) {
		if (!load_plugin(exe_dir, plugin_names[i])) {
			obs_shutdown();
			bfree(exe_dir);
			return 1;
		}
	}
	if (!strcmp(scene, "sync")) {
		obs_module_t *module = NULL;
		int open_rc = obs_open_module(&module, test_input, NULL);
		if (open_rc != MODULE_SUCCESS || !module) {
			shutdown_and_fail("obs_open_module on --test-input", exe_dir);
			return 1;
		}
		if (!obs_init_module(module)) {
			shutdown_and_fail("obs_init_module on --test-input", exe_dir);
			return 1;
		}
	}

	/* 3. video: 1080p60 (the P2-26 spec), OpenGL under xvfb/llvmpipe */
	struct obs_video_info ovi;
	memset(&ovi, 0, sizeof(ovi));
	ovi.base_width = SOAK_WIDTH;
	ovi.base_height = SOAK_HEIGHT;
	ovi.output_width = SOAK_WIDTH;
	ovi.output_height = SOAK_HEIGHT;
	ovi.fps_num = SOAK_FPS_NUM;
	ovi.fps_den = SOAK_FPS_DEN;
	ovi.output_format = VIDEO_FORMAT_RGBA;
	ovi.colorspace = VIDEO_CS_DEFAULT;
	ovi.range = VIDEO_RANGE_DEFAULT;
	char gl_path[4300];
	static const char *const gl_names[] = {"libobs-opengl.so", "libobs-opengl.so.30"};
	int video_rc = OBS_VIDEO_FAIL;
	for (size_t i = 0; i < sizeof(gl_names) / sizeof(gl_names[0]); i++) {
		snprintf(gl_path, sizeof(gl_path), "%s/../lib/%s", exe_dir, gl_names[i]);
		ovi.graphics_module = gl_path;
		video_rc = obs_reset_video(&ovi);
		if (video_rc == OBS_VIDEO_SUCCESS)
			break;
	}
	if (video_rc != OBS_VIDEO_SUCCESS) {
		fprintf(stderr, "soak FAIL: obs_reset_video error %d (needs a display/EGL, e.g. xvfb-run)\n", video_rc);
		obs_shutdown();
		bfree(exe_dir);
		return 1;
	}

	/* 4. audio: 48 kHz stereo, output-only (no device — the smoke pattern) */
	struct obs_audio_info oai;
	oai.samples_per_sec = 48000;
	oai.speakers = SPEAKERS_STEREO;
	if (!obs_reset_audio(&oai))
		return fail_free("obs_reset_audio", exe_dir);

	/* 5. scene */
	obs_scene_t *scene_handle = obs_scene_create("soak_scene");
	obs_source_t *sources[2] = {NULL, NULL};
	size_t n_sources = 0;
	obs_source_t *clock_text = NULL;
	obs_source_t *vid = NULL; /* sync scene only — the add loop below
				    * scales its item (one scene item per
				    * source, vid included) */

	if (!strcmp(scene, "clock")) {
		obs_data_t *color_settings = obs_data_create();
		obs_data_set_int(color_settings, "color", SOAK_COLOR);
		obs_data_set_int(color_settings, "width", SOAK_WIDTH);
		obs_data_set_int(color_settings, "height", SOAK_HEIGHT);
		obs_source_t *color = obs_source_create("color_source", "soak_color", color_settings, NULL);
		obs_data_release(color_settings);
		if (!color)
			return fail_free("color_source", exe_dir);
		sources[n_sources++] = color;

		obs_data_t *font = obs_data_create();
		obs_data_set_string(font, "face", "Sans Serif");
		obs_data_set_int(font, "size", CLOCK_FONT_SIZE);
		obs_data_set_string(font, "style", "");
		obs_data_set_int(font, "flags", 0);
		obs_data_t *text_settings = obs_data_create();
		obs_data_set_string(text_settings, "text", "00:00:00");
		obs_data_set_obj(text_settings, "font", font);
		obs_data_set_int(text_settings, "color1", 0xFFFFFFFF);
		obs_source_t *text = obs_source_create("text_ft2_source", "soak_clock", text_settings, NULL);
		obs_data_release(font);
		obs_data_release(text_settings);
		if (!text)
			return fail_free("text_ft2_source", exe_dir);
		clock_text = text;
		sources[n_sources++] = text;
	} else {
		/* P2-27.1's sync-pair sources (test/test-input/sync-pair-{vid,aud}.c):
		 * the video source flashes the whole canvas white on odd seconds
		 * (the 32x32 source scaled 60x — 1920 wide, taller than the 1080
		 * canvas, so the visible frame is fully white), the audio source
		 * beeps 261.63 Hz on the same odd seconds. */
		vid = obs_source_create("sync_video", "sync_video", NULL, NULL);
		obs_source_t *aud = obs_source_create("sync_audio", "sync_audio", NULL, NULL);
		if (!vid || !aud) {
			if (vid)
				obs_source_release(vid);
			if (aud)
				obs_source_release(aud);
			shutdown_and_fail("sync-pair sources (is --test-input the built test-input module?)", exe_dir);
			return 1;
		}
		sources[n_sources++] = vid;
		sources[n_sources++] = aud;
	}

	/* the ONE obs_scene_add call site — every source lands in the scene
	 * exactly once (vid added here AND in the sync branch above would
	 * leave sync_video two scene items drawing the same texture); the
	 * 60x scale rides the item this loop returns. Teardown releases
	 * each creation-ref once (the sources[] loop) — the scene items
	 * hold their own refs. */
	for (size_t i = 0; i < n_sources; i++) {
		obs_sceneitem_t *item = obs_scene_add(scene_handle, sources[i]);
		if (sources[i] == vid && item) {
			struct vec2 scale;
			scale.x = 60.0f;
			scale.y = 60.0f;
			obs_sceneitem_set_scale(item, &scale);
		}
	}
	obs_set_output_source(0, obs_scene_get_source(scene_handle));

	/* 6. record: ffmpeg_muxer -> MKV, obs_x264 (the smoke's encoder
	 *    settings — ultrafast/CRF 28/keyint 2 s, unchanged for the soak so
	 *    the C-vs-Rust comparison measures the libobs swap, not an encoder
	 *    re-tune), SIX ffmpeg_aac encoders (bitrate 128, the smoke's) —
	 *    one per mixer index 0..5, attached to muxer tracks 0..5 (the
	 *    frontend's 6-track wiring; ffmpeg_muxer is MULTI_TRACK). */
	obs_data_t *muxer_settings = obs_data_create();
	obs_data_set_string(muxer_settings, "path", out);
	obs_output_t *muxer = obs_output_create("ffmpeg_muxer", "soak_muxer", muxer_settings, NULL);
	obs_data_release(muxer_settings);
	if (!muxer)
		return fail_free("ffmpeg_muxer", exe_dir);

	obs_data_t *venc_settings = obs_data_create();
	obs_data_set_string(venc_settings, "preset", "ultrafast");
	obs_data_set_string(venc_settings, "rate_control", "CRF");
	obs_data_set_int(venc_settings, "crf", 28);
	obs_data_set_int(venc_settings, "keyint_sec", 2);
	obs_encoder_t *venc = obs_video_encoder_create("obs_x264", "soak_x264", venc_settings, NULL);
	obs_data_release(venc_settings);
	if (!venc)
		return fail_free("obs_x264 encoder", exe_dir);

	obs_encoder_t *aenc[SOAK_AUDIO_TRACKS] = {NULL};
	for (int i = 0; i < SOAK_AUDIO_TRACKS; i++) {
		obs_data_t *aenc_settings = obs_data_create();
		obs_data_set_int(aenc_settings, "bitrate", 128);
		char name[32];
		snprintf(name, sizeof(name), "soak_aac%d", i);
		/* mixer index i — the encoder feeds from audio mixer i (the
		 * frontend's per-track pattern); native FFmpeg AAC first,
		 * fdk_aac as the licensed fallback (smoke pattern) */
		obs_encoder_t *a = obs_audio_encoder_create("ffmpeg_aac", name, aenc_settings, (size_t)i, NULL);
		if (!a)
			a = obs_audio_encoder_create("fdk_aac", name, aenc_settings, (size_t)i, NULL);
		obs_data_release(aenc_settings);
		if (!a) {
			shutdown_and_fail("no AAC encoder registered (ffmpeg_aac / fdk_aac)", exe_dir);
			return 1;
		}
		aenc[i] = a;
	}

	/* wire the encoders to the media (the frontend does this too —
	 * nothing in libobs does it implicitly) */
	obs_encoder_set_video(venc, obs_get_video());
	for (int i = 0; i < SOAK_AUDIO_TRACKS; i++)
		obs_encoder_set_audio(aenc[i], obs_get_audio());

	obs_output_set_video_encoder(muxer, venc);
	for (int i = 0; i < SOAK_AUDIO_TRACKS; i++)
		obs_output_set_audio_encoder(muxer, aenc[i], (size_t)i);

	if (!obs_output_start(muxer)) {
		shutdown_and_fail("obs_output_start", exe_dir);
		return 1;
	}

	/* 7. run: wall clock to SECONDS, metrics every interval, clock text
	 *    every second (clock scene). An output that stops early (encoder/
	 *    muxer error) ends the run with an error — an unattended 24 h run
	 *    must not spin on a dead muxer. */
	struct metrics m;
	memset(&m, 0, sizeof(m));
	m.f = fopen(csv_path, "w");
	if (!m.f) {
		obs_output_stop(muxer);
		return fail_free("cannot open the metrics CSV for writing", exe_dir);
	}
	metrics_write_header(&m);
	m.start_ns = os_gettime_ns();
	m.interval_ns = (int64_t)interval_s * 1000000000L;
	metrics_row(&m, muxer, venc, aenc, 0);

	const int64_t target_ns = (int64_t)seconds * 1000000000L;
	int64_t next_metrics = m.interval_ns;
	int64_t next_clock = 1000000000L;
	int64_t elapsed = 0;
	bool output_died = false;

	while (!g_stop) {
		elapsed = os_gettime_ns() - m.start_ns;
		if (elapsed >= target_ns)
			break;
		if (clock_text && elapsed >= next_clock) {
			update_clock(clock_text, (uint64_t)(elapsed / 1000000000L));
			next_clock += 1000000000L;
		}
		if (elapsed >= next_metrics) {
			metrics_row(&m, muxer, venc, aenc, (uint64_t)elapsed);
			next_metrics += m.interval_ns;
		}
		if (elapsed > 2000000000L && !obs_output_active(muxer)) {
			fprintf(stderr, "soak FAIL: the output stopped early (at %.1f s) — encoder/muxer error\n",
				(double)elapsed / 1e9);
			output_died = true;
			break;
		}
		sleep_ns(200000000L);
	}
	const bool by_signal = g_stop;

	/* stop is synchronous: the muxer flushes the container before return */
	obs_output_stop(muxer);
	fclose(m.f);

	/* 8. teardown — the smoke host's order, verbatim (canvas scene ref;
	 *    the two-level destroy chain; the double drain before the encoder
	 *    releases and obs_shutdown; see test/headless/README.md). */
	obs_set_output_source(0, NULL);
	obs_canvas_scene_remove(scene_handle);
	for (size_t i = 0; i < n_sources; i++)
		obs_source_release(sources[i]);
	obs_scene_release(scene_handle);
	obs_wait_for_destroy_queue();
	obs_wait_for_destroy_queue();

	obs_encoder_release(venc);
	for (int i = 0; i < SOAK_AUDIO_TRACKS; i++)
		obs_encoder_release(aenc[i]);
	obs_output_release(muxer);
	obs_shutdown();
	bfree(exe_dir);
	rm_rf(config_dir);

	if (by_signal) {
		printf("soak stopped by signal (graceful flush): %s\n", out);
		return 0;
	}
	if (output_died || elapsed < target_ns - 1000000000L) {
		printf("soak INCOMPLETE: %s (%.1f s of %ld s)\n", out, (double)elapsed / 1e9, seconds);
		return 1;
	}
	printf("soak OK: %s (%ld s, metrics %s)\n", out, seconds, csv_path);
	return 0;
}