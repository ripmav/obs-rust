/* P1-20.3 (fuzz half): shim for the C `calldata.c` compiled into the
 * fuzz harness (see `fuzz/build.rs`).
 *
 * Provides, for the pinned `libobs/callback/calldata.c` + `calldata.h`:
 *
 * - `blog`, the only logging dependency of `calldata.c` (the R14
 *   fixed-stack overflow line). The stub records the last call — level
 *   and message — plus a per-run count, so the harness can compare it
 *   call-for-call with the port's `log::emit` (installed as the
 *   obs-signal log sink, mirroring the swap build's `blog` forwarder).
 * - `fz_calldata_*` wrappers around the `calldata.h` `static inline`
 *   functions the target drives (the exported `calldata_get_data` /
 *   `calldata_set_data` / `calldata_get_string` are linked directly
 *   from `calldata.c`).
 *
 * The bmem allocator stubs (`bmalloc`/`brealloc`/`bfree`) live in
 * `c/dstr-shim.c` (shared with the dstr harness; the observable
 * behaviour does not depend on the allocator, and the C side must be
 * freed with the same allocator that allocated it). */

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include <string.h>

#include <callback/calldata.h>

/* --------------------------------------------------------------------- */
/* The `blog` record. The pinned reference calls it exactly once per
 * fixed-stack overflow, with a literal format string and no variadic
 * arguments — recording the format string is the full observable log. */

#define FZ_BLOG_MSG_CAP 160

static int fz_blog_n = 0;
static int fz_blog_lvl = 0;
static char fz_blog_msg_buf[FZ_BLOG_MSG_CAP];

void blog(int log_level, const char *format, ...)
{
	fz_blog_n++;
	fz_blog_lvl = log_level;
	size_t n = strnlen(format, FZ_BLOG_MSG_CAP - 1);
	memcpy(fz_blog_msg_buf, format, n);
	fz_blog_msg_buf[n] = 0;
}

void fz_blog_reset(void)
{
	fz_blog_n = 0;
	fz_blog_lvl = 0;
	memset(fz_blog_msg_buf, 0, sizeof(fz_blog_msg_buf));
}

int fz_blog_count(void)
{
	return fz_blog_n;
}

int fz_blog_level(void)
{
	return fz_blog_lvl;
}

const char *fz_blog_msg(void)
{
	return fz_blog_msg_buf;
}

/* --------------------------------------------------------------------- */
/* Wrappers for the calldata.h `static inline` functions the target
 * drives (the same surface the C header's own callers use). */

void fz_calldata_init(struct calldata *d)
{
	calldata_init(d);
}

void fz_calldata_init_fixed(struct calldata *d, uint8_t *stack, size_t size)
{
	calldata_init_fixed(d, stack, size);
}

void fz_calldata_clear(struct calldata *d)
{
	calldata_clear(d);
}

void fz_calldata_free(struct calldata *d)
{
	calldata_free(d);
}

void fz_calldata_set_int(struct calldata *d, const char *name, long long val)
{
	calldata_set_int(d, name, val);
}

void fz_calldata_set_float(struct calldata *d, const char *name, double val)
{
	calldata_set_float(d, name, val);
}

void fz_calldata_set_bool(struct calldata *d, const char *name, bool val)
{
	calldata_set_bool(d, name, val);
}

void fz_calldata_set_ptr(struct calldata *d, const char *name, void *val)
{
	calldata_set_ptr(d, name, val);
}

void fz_calldata_set_string(struct calldata *d, const char *name, const char *val)
{
	calldata_set_string(d, name, val);
}

bool fz_calldata_get_int(const struct calldata *d, const char *name, long long *val)
{
	return calldata_get_int(d, name, val);
}

bool fz_calldata_get_float(const struct calldata *d, const char *name, double *val)
{
	return calldata_get_float(d, name, val);
}

/* The bool out is a raw byte: the header inline memcpies the stored
 * payload byte into a C `_Bool` (a non-canonical value when the payload
 * is not 0/1 — C-UB the reference itself has); the consumer-visible
 * value is `calldata_bool` (non-zero -> true). The shim takes a
 * `uint8_t *` so the harness can receive the byte without the
 * non-canonical pattern (the `!= 0` interpretation is on the Rust
 * side, exactly `calldata_bool`). Same `calldata_get_data` call the
 * inline makes (`sizeof(bool)` = 1). */
bool fz_calldata_get_bool(const struct calldata *d, const char *name, uint8_t *val)
{
	return calldata_get_data(d, name, val, 1);
}

bool fz_calldata_get_ptr(const struct calldata *d, const char *name, void *p_val)
{
	return calldata_get_ptr(d, name, p_val);
}
