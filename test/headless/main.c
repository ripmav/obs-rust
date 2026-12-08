/* E19S1 (WP-51, P0-16.1-.3): headless OBS smoke host.
 *
 * First end-to-end proof that a (possibly Rust-swapped) libobs build actually
 * captures: null-display startup (GL under xvfb/llvmpipe), a colour +
 * freetype-text scene as the video output, ~5 s of MKV through the
 * ffmpeg_muxer (x264 CRF + AAC), then a clean shutdown and exit 0.
 * validate.py checks the MKV afterwards (ffprobe + non-black frame).
 *
 * Runtime layout (build.sh places this binary there): it must live in
 * <rundir>/<CONFIG>/bin/ of an OBS CMake build tree, because libobs resolves
 * its .effect data files exe-relative (<exe dir>/../share/obs/libobs/,
 * libobs/obs-nix.c) and the plugins are dlopen'd from
 * <exe dir>/../lib/obs-modules/core/ (the rundir layout of
 * cmake/linux/helpers.cmake POST_BUILD copies).
 *
 * Usage:  obs-headless-smoke [out.mkv [seconds]]
 * Env:    SMOKE_OUT, SMOKE_SECONDS (argv wins)
 *
 * API notes (pinned 33.0.1, verified against the tree, not memory):
 * - the scene is bound to the main canvas channel 0 with
 *   obs_set_output_source (the frontend's TestMode does exactly this);
 * - the graphics module is a plain path: gs_create() os_dlopen()s
 *   ovi.graphics_module (libobs/graphics/graphics.c);
 * - modules: obs_open_module/obs_init_module; obs_shutdown unloads them;
 * - encoders: obs_video_encoder_create / obs_audio_encoder_create; encoder
 *   media is wired explicitly with obs_encoder_set_video / obs_encoder_set_audio.
 */

#include <obs.h>
#include <obs-scene.h>

#include <util/base.h>
#include <util/platform.h>

#include <dirent.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <time.h>
#include <unistd.h>

#define SMOKE_COLOR 0xFF00C853u /* AARRGGBB: greenish — the non-black hue */

static int fail(const char *msg)
{
	fprintf(stderr, "smoke FAIL: %s\n", msg);
	return 1;
}

/* every exit after exe_dir is allocated frees it first (valgrind-clean) */
static int fail_free(const char *msg, char *exe_dir)
{
	bfree(exe_dir);
	return fail(msg);
}

static void sleep_ns(int64_t ns)
{
	struct timespec ts = {(time_t)(ns / 1000000000L), (long)(ns % 1000000000L)};
	nanosleep(&ts, NULL);
}

/* recursive delete — the per-run scratch dir is ours: created above and
 * filled by module inits (text-freetype2 drops a subdir into it) */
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

int main(int argc, char *argv[])
{
	const char *out = (argc > 1) ? argv[1] : getenv("SMOKE_OUT");
	if (!out)
		out = "smoke.mkv";

	int seconds = 5;
	if (argc > 2)
		seconds = atoi(argv[2]);
	else {
		const char *env_s = getenv("SMOKE_SECONDS");
		if (env_s)
			seconds = atoi(env_s);
	}
	if (seconds < 1)
		seconds = 5;

	/* exe dir (rundir layout, see file header; os_get_executable_path_ptr
	 * returns the dirname of /proc/self/exe when name is NULL) */
	char *exe_dir = os_get_executable_path_ptr(NULL);
	if (!exe_dir)
		return fail("cannot resolve the executable directory");

	/* 1. start libobs (module config in a /tmp scratch dir, like abi-host) */
	char config_dir[4096];
	if (snprintf(config_dir, sizeof(config_dir), "/tmp/obs-headless-smoke-%d", (int)getpid()) >=
	    (int)sizeof(config_dir))
		return fail_free("scratch dir path too long", exe_dir);
	mkdir(config_dir, 0700);
	if (!obs_startup("en-US", config_dir, NULL))
		return fail_free("obs_startup", exe_dir);

	/* 2. load exactly the plugins this smoke needs (explicit paths — the
	 *    auto core-module loader would abort on the first plugin of the
	 *    full build that we did not build). Modules belong to libobs from
	 *    here; obs_shutdown unloads them. */
	static const char *const plugin_names[] = {"obs-ffmpeg", "obs-x264", "image-source", "text-freetype2"};
	for (size_t i = 0; i < sizeof(plugin_names) / sizeof(plugin_names[0]); i++) {
		char path[4300];
		snprintf(path, sizeof(path), "%s/../lib/obs-modules/core/%s.so", exe_dir, plugin_names[i]);
		obs_module_t *module = NULL;
		int open_rc = obs_open_module(&module, path, NULL);
		if (open_rc != MODULE_SUCCESS || !module) {
			fprintf(stderr, "smoke FAIL: obs_open_module (%d): %s\n", open_rc, path);
			obs_shutdown();
			bfree(exe_dir);
			return 1;
		}
		if (!obs_init_module(module)) {
			fprintf(stderr, "smoke FAIL: obs_init_module: %s\n", plugin_names[i]);
			obs_shutdown();
			bfree(exe_dir);
			return 1;
		}
	}

	/* 3. video: 1280x720@30, OpenGL graphics module (llvmpipe under xvfb).
	 *    A GL failure here is the honest "no display" answer, not a retry. */
	struct obs_video_info ovi;
	memset(&ovi, 0, sizeof(ovi));
	ovi.base_width = 1280;
	ovi.base_height = 720;
	ovi.output_width = 1280;
	ovi.output_height = 720;
	ovi.fps_num = 30;
	ovi.fps_den = 1;
	ovi.output_format = VIDEO_FORMAT_RGBA;
	ovi.colorspace = VIDEO_CS_DEFAULT;
	ovi.range = VIDEO_RANGE_DEFAULT;
	/* ovi.graphics_module is a const char * (not an array) — gs_create()
	 * os_dlopen()s the path. The rundir copy carries the pinned SONAME
	 * (OBS_SOVERSION 30 in the 33.0.1 tree), not the unversioned name —
	 * try both; a failed reset leaves no state, so retrying is safe. */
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
		fprintf(stderr, "smoke FAIL: obs_reset_video error %d (needs a display/EGL, e.g. xvfb-run)\n",
			video_rc);
		obs_shutdown();
		bfree(exe_dir);
		return 1;
	}

	/* 4. audio: 48 kHz stereo, output-only (no device; the audio thread
	 *    mixes zero sources into the muxer's track). */
	struct obs_audio_info oai;
	oai.samples_per_sec = 48000;
	oai.speakers = SPEAKERS_STEREO;
	if (!obs_reset_audio(&oai))
		return fail_free("obs_reset_audio", exe_dir);

	/* 5. scene: colour source + freetype text source, set as the output */
	obs_data_t *color_settings = obs_data_create();
	obs_data_set_int(color_settings, "color", SMOKE_COLOR);
	obs_data_set_int(color_settings, "width", 1280);
	obs_data_set_int(color_settings, "height", 720);
	obs_source_t *color = obs_source_create("color_source", "smoke_color", color_settings, NULL);
	obs_data_release(color_settings);
	if (!color)
		return fail_free("color_source", exe_dir);

	obs_data_t *font = obs_data_create();
	obs_data_set_string(font, "face", "Sans Serif");
	obs_data_set_int(font, "size", 72);
	obs_data_set_string(font, "style", "");
	obs_data_set_int(font, "flags", 0);
	obs_data_t *text_settings = obs_data_create();
	obs_data_set_string(text_settings, "text", "obs-rust headless smoke");
	obs_data_set_obj(text_settings, "font", font);
	obs_data_set_int(text_settings, "color1", 0xFFFFFFFF);
	obs_source_t *text = obs_source_create("text_ft2_source", "smoke_text", text_settings, NULL);
	obs_data_release(font);
	obs_data_release(text_settings);
	if (!text)
		return fail_free("text_ft2_source", exe_dir);

	obs_scene_t *scene = obs_scene_create("smoke_scene");
	obs_scene_add(scene, color);
	obs_scene_add(scene, text);
	obs_set_output_source(0, obs_scene_get_source(scene));

	/* 6. record: ffmpeg_muxer -> MKV, obs_x264 (speed over quality),
	 *    native FFmpeg AAC (id "ffmpeg_aac") — fdk_aac only as fallback
	 *    (it is licensed, and lives in obs-libfdk, not built here). */
	obs_data_t *muxer_settings = obs_data_create();
	obs_data_set_string(muxer_settings, "path", out);
	obs_output_t *muxer = obs_output_create("ffmpeg_muxer", "smoke_muxer", muxer_settings, NULL);
	obs_data_release(muxer_settings);
	if (!muxer)
		return fail_free("ffmpeg_muxer", exe_dir);

	obs_data_t *venc_settings = obs_data_create();
	obs_data_set_string(venc_settings, "preset", "ultrafast");
	obs_data_set_string(venc_settings, "rate_control", "CRF");
	obs_data_set_int(venc_settings, "crf", 28);
	obs_data_set_int(venc_settings, "keyint_sec", 2);
	obs_encoder_t *venc = obs_video_encoder_create("obs_x264", "smoke_x264", venc_settings, NULL);
	obs_data_release(venc_settings);
	if (!venc)
		return fail_free("obs_x264 encoder", exe_dir);

	obs_data_t *aenc_settings = obs_data_create();
	obs_data_set_int(aenc_settings, "bitrate", 128);
	/* create() validates the id — probe by trying, native first */
	obs_encoder_t *aenc = obs_audio_encoder_create("ffmpeg_aac", "smoke_aac", aenc_settings, 0, NULL);
	if (!aenc)
		aenc = obs_audio_encoder_create("fdk_aac", "smoke_aac", aenc_settings, 0, NULL);
	obs_data_release(aenc_settings);
	if (!aenc)
		return fail_free("no AAC encoder registered (ffmpeg_aac / fdk_aac)", exe_dir);

	/* wire the encoders to the media (the frontend does this too,
	 * SimpleOutput.cpp — nothing in libobs does it implicitly) */
	obs_encoder_set_video(venc, obs_get_video());
	obs_encoder_set_audio(aenc, obs_get_audio());

	obs_output_set_video_encoder(muxer, venc);
	obs_output_set_audio_encoder(muxer, aenc, 0);
	if (!obs_output_start(muxer))
		return fail_free("obs_output_start", exe_dir);

	/* 7. run exactly ~N seconds (wall clock) */
	const int64_t target_ns = (int64_t)seconds * 1000000000L;
	int64_t start = os_gettime_ns();
	while (os_gettime_ns() - start < target_ns)
		sleep_ns(50000000L);

	/* stop is synchronous: the muxer flushes the container before return */
	obs_output_stop(muxer);

	/* 8. teardown. The main canvas (PROGRAM flags) holds a strong ref to every
	 * scene on it (SCENE_REF) — obs_canvas_scene_remove drops it, or the
	 * scene's refcount never reaches 0 and nothing is destroyed.
	 *
	 * Source destroys are deferred onto one destroy task thread, and a
	 * drain (obs_wait_for_destroy_queue) only empties that queue up to
	 * its FIFO wait sentinel: destroys spawned by a running destroy
	 * (the scene's children, released inside the scene's own destroy)
	 * enqueue behind the sentinel and survive the drain. The destroy
	 * chain is two levels deep (scene -> children), and obs_shutdown
	 * performs exactly one drain (its first statement) — then free_module
	 * runs the plugins' obs_module_unload (for text-freetype2:
	 * FT_Done_FreeType). A child destroy left pending would run on the
	 * destroy task thread after the plugin is unloaded, and the text
	 * source would die in FT_Done_Face on the freed library. Hence the
	 * double drain below: drain 1 runs the scene's destroy (and enqueues
	 * the children behind its sentinel), drain 2 runs the children; only
	 * then release the encoders and let obs_shutdown run its own drain on
	 * the now-empty queue. (Releasing the last video encoder does not
	 * stop the video thread in 33.0.1 — only obs_shutdown/
	 * obs_reset_video call stop_video — so both drains run while the
	 * video thread is still active.) */
	obs_set_output_source(0, NULL);
	obs_canvas_scene_remove(scene);
	obs_source_release(color);
	obs_source_release(text);
	obs_scene_release(scene);
	obs_wait_for_destroy_queue();
	obs_wait_for_destroy_queue();

	obs_encoder_release(venc);
	obs_encoder_release(aenc);
	obs_output_release(muxer);
	obs_shutdown();
	bfree(exe_dir);
	rm_rf(config_dir);

	printf("smoke OK: %s (%d s)\n", out, seconds);
	return 0;
}
