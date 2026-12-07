// Test support for the S-001 §4.2 scenario tests
// (tests/logging_scenarios.rs): C handler callbacks, because a `va_list`
// handler signature cannot be defined in Rust (primer §5.5). Compiled into
// the crate's static library; never called from production code.

#include "base-logging.h"

#include <stdio.h>

/* R21 capture: prints the RAW format string, then the formatted result */
void log_test_cap(int lvl, const char *fmt, va_list args, void *p)
{
	char buf[16384];
	(void)p;
	vsnprintf(buf, sizeof(buf), fmt, args);
	fprintf(stdout, "lvl=%d fmt=%s out=%s\n", lvl, fmt, buf);
	fflush(stdout);
}

void log_test_crash_a(const char *fmt, va_list args, void *p)
{
	char buf[256];
	(void)p;
	vsnprintf(buf, sizeof(buf), fmt, args);
	fprintf(stderr, "A %s", buf);
	fflush(stderr);
	bcrash("inner"); /* crash while a crash is in progress */
}

void log_test_crash_b(const char *fmt, va_list args, void *p)
{
	char buf[256];
	(void)p;
	vsnprintf(buf, sizeof(buf), fmt, args);
	fprintf(stderr, "B %s", buf);
	fflush(stderr);
	/* returning -> bcrash must exit(0) */
}

/* P1-09.5: R21 capture into C-owned storage (the `va_list` handler
   signature cannot be defined in Rust, primer s5.5). In-process
   tests read the last formatted message through log_test_cap_last.
   Not thread-safe; the caller serializes (process-global handler). */
static char cap_buf[16384];
static int cap_lvl = -1;

void log_test_cap_store(int lvl, const char *fmt, va_list args, void *p)
{
	(void)p;
	cap_lvl = lvl;
	vsnprintf(cap_buf, sizeof(cap_buf), fmt, args);
}

const char *log_test_cap_last(int *lvl)
{
	if (lvl)
		*lvl = cap_lvl;
	return cap_buf;
}
