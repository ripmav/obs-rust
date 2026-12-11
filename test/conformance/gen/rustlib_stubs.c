/*
 * Conformance harness: weak abort stubs for the C services the obs-ffi
 * staticlib references (the monolithic staticlib objects pull in every
 * bridge, so all of their C externs must resolve in every runner that
 * links it — the deque area in check mode, every swapped area in swap
 * mode). Weak so the strong providers win where they exist (the real
 * obs-data.c / platform-nix.c / libcurl, the helpers runner's swap-mode
 * fakes, the rtmp area's stubs); where no provider exists, the stubs
 * satisfy the link and any call that reaches one means a script strayed
 * outside the area the harness covers.
 */
#include <stdarg.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
#include "util/base.h"

/* platform-nix.c dl family (P1-06.2/.3): weak REAL implementations for the
 * swapped areas that link the staticlib but do not model the family
 * themselves — the modservice area's obs-module.c dlopen()s the fake
 * modules at run time. The graphics area models the family strongly
 * (graphics_backend.c) and the platform/ swap build gets the Rust exports
 * through crates/obs-ffi/c/platform-nix-swap-shim.c — strong definitions
 * win over these. The Rust staticlib carries the family under
 * `obs_ffi_platnix_dlopen/dlsym/dlclose` (the codegen-unit collision
 * contract — abi_platform_nix.rs module docs). The `.so` append rule and
 * the dlerror line mirror platform-nix.c; the dl* externs are weak
 * undefined references so runners without -ldl still link (glibc >= 2.34
 * resolves them from libc; older systems resolve them when -ldl is
 * present — every area that actually calls os_dlopen links -ldl). */
extern void *dlopen(const char *, int) __attribute__((weak));
extern void *dlsym(void *, const char *) __attribute__((weak));
extern int dlclose(void *) __attribute__((weak));
extern char *dlerror(void) __attribute__((weak));
#ifndef RTLD_NOW
#define RTLD_NOW 2
#endif

void *__attribute__((weak)) os_dlopen(const char *path)
{
	if (!path || !dlopen)
		return NULL;
	/* shortcut: fixed 4096-byte name buffer (the C reference's dstr is
	 * unbounded); conformance module paths are short — upgrade if a
	 * longer path ever appears. */
	char name[4096];
	if (strstr(path, ".so"))
		snprintf(name, sizeof(name), "%s", path);
	else
		snprintf(name, sizeof(name), "%s.so", path);
	void *res = dlopen(name, RTLD_NOW);
	if (!res)
		blog(LOG_ERROR, "os_dlopen(%s->%s): %s\n", path, name,
		     dlerror ? dlerror() : "");
	return res;
}

void *__attribute__((weak)) os_dlsym(void *module, const char *func)
{
	return dlsym ? dlsym(module, func) : NULL;
}

void __attribute__((weak)) os_dlclose(void *module)
{
	if (module && dlclose)
		dlclose(module);
}

/* obs-data.c */
void * __attribute__((weak)) obs_data_create(void)
{
	abort();
}
void * __attribute__((weak)) obs_data_create_from_json(const char *json)
{
	(void)json;
	abort();
}
void * __attribute__((weak)) obs_data_create_from_json_file(const char *path)
{
	(void)path;
	abort();
}
void __attribute__((weak)) obs_data_release(void *data)
{
	(void)data;
	abort();
}
void __attribute__((weak)) obs_data_addref(void *data)
{
	(void)data;
	abort();
}
const char * __attribute__((weak)) obs_data_get_string(void *data, const char *name)
{
	(void)data;
	(void)name;
	abort();
}
int64_t __attribute__((weak)) obs_data_get_int(void *data, const char *name)
{
	(void)data;
	(void)name;
	abort();
}
void * __attribute__((weak)) obs_data_get_array(void *data, const char *name)
{
	(void)data;
	(void)name;
	abort();
}
size_t __attribute__((weak)) obs_data_array_count(void *array)
{
	(void)array;
	abort();
}
void * __attribute__((weak)) obs_data_array_item(void *array, size_t index)
{
	(void)array;
	(void)index;
	abort();
}
void __attribute__((weak)) obs_data_set_string(void *data, const char *name, const char *value)
{
	(void)data;
	(void)name;
	(void)value;
	abort();
}
bool __attribute__((weak)) obs_data_save_json(void *data, const char *file)
{
	(void)data;
	(void)file;
	abort();
}

/* libcurl */
void * __attribute__((weak)) curl_easy_init(void)
{
	abort();
}
void __attribute__((weak)) curl_easy_cleanup(void *handle)
{
	(void)handle;
	abort();
}
int __attribute__((weak)) curl_easy_setopt(void *handle, long option, ...)
{
	(void)handle;
	(void)option;
	abort();
}
int __attribute__((weak)) curl_easy_perform(void *handle)
{
	(void)handle;
	abort();
}
int __attribute__((weak)) curl_easy_getinfo(void *handle, long info, ...)
{
	(void)handle;
	(void)info;
	abort();
}
void * __attribute__((weak)) curl_slist_append(void *list, const char *s)
{
	(void)list;
	(void)s;
	abort();
}
void __attribute__((weak)) curl_slist_free_all(void *list)
{
	(void)list;
	abort();
}

/* platform file API (platform-nix.c) */
int __attribute__((weak)) os_mkdir(const char *path)
{
	(void)path;
	abort();
}
int __attribute__((weak)) os_rmdir(const char *path)
{
	(void)path;
	abort();
}
int __attribute__((weak)) os_copyfile(const char *input, const char *output)
{
	(void)input;
	(void)output;
	abort();
}
int __attribute__((weak)) os_unlink(const char *path)
{
	(void)path;
	abort();
}
int __attribute__((weak)) os_rename(const char *from, const char *to)
{
	(void)from;
	(void)to;
	abort();
}
char * __attribute__((weak)) os_quick_read_utf8_file(const char *path)
{
	(void)path;
	abort();
}
bool __attribute__((weak)) os_quick_write_utf8_file(const char *path, const char *data, size_t len, bool marker)
{
	(void)path;
	(void)data;
	(void)len;
	(void)marker;
	abort();
}

/* obscore output / encoder / video counter surface */
struct encoder_packet;
int __attribute__((weak)) obs_output_get_total_frames(void *output)
{
	(void)output;
	abort();
}
int __attribute__((weak)) obs_output_get_frames_dropped(void *output)
{
	(void)output;
	abort();
}
uint32_t __attribute__((weak)) obs_get_total_frames(void)
{
	abort();
}
uint32_t __attribute__((weak)) obs_get_lagged_frames(void)
{
	abort();
}
void * __attribute__((weak)) obs_encoder_video(void *encoder)
{
	(void)encoder;
	abort();
}
uint32_t __attribute__((weak)) video_output_get_total_frames(void *video)
{
	(void)video;
	abort();
}
uint32_t __attribute__((weak)) video_output_get_skipped_frames(void *video)
{
	(void)video;
	abort();
}
uint32_t __attribute__((weak)) obs_encoder_get_encoded_frames(void *encoder)
{
	(void)encoder;
	abort();
}
const char * __attribute__((weak)) obs_encoder_get_name(void *encoder)
{
	(void)encoder;
	abort();
}
const char * __attribute__((weak)) obs_encoder_get_codec(void *encoder)
{
	(void)encoder;
	abort();
}
void __attribute__((weak)) obs_encoder_packet_release(struct encoder_packet *packet)
{
	(void)packet;
	abort();
}

/* threading-posix.c (excluded from the rustlib-area common sources —
 * the staticlib's shim does not provide it). os_gettime_ns is NOT a
 * staticlib export on purpose: eleven areas define their own strong fake
 * clock (a strong export would collide with them at the link — the
 * bmem.c duplicate-symbol precedent), so the weak stub carries the real
 * clock_gettime(CLOCK_MONOTONIC) read — the platform-nix.c body — for the
 * areas without a fake (P1-06.2/.3: platform-nix.c joined the swap set;
 * the strong fakes still win where they exist). */
uint64_t __attribute__((weak)) os_gettime_ns(void)
{
	struct timespec ts;
	clock_gettime(CLOCK_MONOTONIC, &ts);
	return (uint64_t)ts.tv_sec * 1000000000ULL + (uint64_t)ts.tv_nsec;
}
struct timespec * __attribute__((weak)) os_nstime_to_timespec(uint64_t timestamp, struct timespec *storage)
{
	(void)timestamp;
	(void)storage;
	abort();
}

/* source-profiler bridge (P1-12.3, WP-37): the C services the
 * abi_source_profiler bridge calls (the graphics timers, the task queue,
 * the source async accessors) and the srcprof context shim. In the
 * utilrest swap runner the strong providers win (utilrest_stubs.c's
 * fake timers / accessors, the real c/srcprof-bridge.c shim); elsewhere
 * they satisfy the link and any call that reaches one means a script
 * strayed outside the area the harness covers. */
void *__attribute__((weak)) gs_timer_create(void)
{
	abort();
}
void __attribute__((weak)) gs_timer_destroy(void *timer)
{
	(void)timer;
	abort();
}
void __attribute__((weak)) gs_timer_begin(void *timer)
{
	(void)timer;
	abort();
}
void __attribute__((weak)) gs_timer_end(void *timer)
{
	(void)timer;
	abort();
}
bool __attribute__((weak)) gs_timer_get_data(void *timer, uint64_t *ticks)
{
	(void)timer;
	(void)ticks;
	abort();
}
void *__attribute__((weak)) gs_timer_range_create(void)
{
	abort();
}
void __attribute__((weak)) gs_timer_range_destroy(void *range)
{
	(void)range;
	abort();
}
void __attribute__((weak)) gs_timer_range_begin(void *range)
{
	(void)range;
	abort();
}
void __attribute__((weak)) gs_timer_range_end(void *range)
{
	(void)range;
	abort();
}
bool __attribute__((weak)) gs_timer_range_get_data(void *range, bool *disjoint, uint64_t *freq)
{
	(void)range;
	(void)disjoint;
	(void)freq;
	abort();
}
void __attribute__((weak)) obs_queue_task(int type, void *task, void *param, int wait)
{
	(void)type;
	(void)task;
	(void)param;
	(void)wait;
	abort();
}
uint32_t __attribute__((weak)) obs_source_get_output_flags(const void *source)
{
	(void)source;
	abort();
}
uint64_t __attribute__((weak)) obs_source_get_last_async_ts(const void *source)
{
	(void)source;
	abort();
}
void __attribute__((weak)) obs_ffi_srcprof_enter_context(void)
{
	abort();
}
void __attribute__((weak)) obs_ffi_srcprof_leave_context(void)
{
	abort();
}
