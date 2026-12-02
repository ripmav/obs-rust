/*
 * Conformance runner for dstr and the string helpers (spec S-006).
 * Two dstrs: a (default) and b (prefix "b:"). A command that takes a second
 * dstr uses the other one. Printf-style commands take the format then one int
 * and one string argument ("%d" and "%s" conversions only).
 */
#include <inttypes.h>
#include "util/dstr.h"
#include "harness.h"

static void dump(const char *name, const struct dstr *d)
{
	printf("%s len=%zu cap=%zu str=", name, d->len, d->capacity);
	if (d->array)
		script_print_quoted(d->array);
	else
		printf("@null");
	printf("\n");
}
static const char *arg(const struct script_line *sl, int i)
{
	return (i < sl->argc && strcmp(sl->argv[i], "@null")) ? sl->argv[i] : NULL;
}

/* Wide tokens: groups of 8 hex digits, one per 32-bit code unit
 * (00000061 = 0x0061, ffffffff = -1 as a signed wchar_t); "-" = empty;
 * @null = NULL. */
static wchar_t *parse_wide(const char *s, size_t *n)
{
	if (!strcmp(s, "@null"))
		return NULL;
	size_t len = strlen(s);
	if (!strcmp(s, "-")) {
		wchar_t *w = malloc(sizeof(wchar_t));
		w[0] = 0;
		*n = 0;
		return w;
	}
	if (len % 8) {
		fprintf(stderr, "script: bad wide token '%s' (want 8-hex-digit groups)\n", s);
		exit(2);
	}
	*n = len / 8;
	wchar_t *w = malloc((*n + 1) * sizeof(wchar_t));
	for (size_t i = 0; i < *n; i++) {
		char tmp[9];
		char *end;
		unsigned long v;
		memcpy(tmp, s + 8 * i, 8);
		tmp[8] = 0;
		v = strtoul(tmp, &end, 16);
		if (end != tmp + 8) {
			fprintf(stderr, "script: bad wide token '%s'\n", s);
			exit(2);
		}
		w[i] = (wchar_t)v;
	}
	w[*n] = 0;
	return w;
}

/* Prints a wide buffer as 8-hex-digit groups ("-" = empty, "@null" = NULL). */
static void print_wide(const wchar_t *w)
{
	if (!w) {
		printf("@null");
		return;
	}
	for (size_t i = 0; w[i]; i++)
		printf("%08x", (unsigned)w[i]);
	if (!w[0])
		printf("-");
}
static size_t num(const struct script_line *sl, int i)
{
	return (size_t)strtoull(sl->argv[i], NULL, 10);
}
static int sign(int v)
{
	return v < 0 ? -1 : v > 0 ? 1 : 0;
}

int main(int argc, char **argv)
{
	FILE *f = harness_open(argc, argv);
	struct script_line sl;
	int lineno = 0;
	struct dstr A, B;
	dstr_init(&A);
	dstr_init(&B);

	while (script_next(f, &sl, &lineno)) {
		const char *c = sl.argv[0];
		struct dstr *d = &A, *o = &B;
		const char *nm = "a";
		if (!strncmp(c, "b:", 2)) {
			d = &B;
			o = &A;
			nm = "b";
			c += 2;
		}
		if (!strcmp(c, "init"))
			dstr_init(d);
		else if (!strcmp(c, "free"))
			dstr_free(d);
		else if (!strcmp(c, "copy"))
			dstr_copy(d, arg(&sl, 1));
		else if (!strcmp(c, "copy_other"))
			dstr_copy_dstr(d, o);
		else if (!strcmp(c, "ncopy"))
			dstr_ncopy(d, arg(&sl, 1), num(&sl, 2));
		else if (!strcmp(c, "ncopy_other"))
			dstr_ncopy_dstr(d, o, num(&sl, 1));
		else if (!strcmp(c, "cat"))
			dstr_cat(d, arg(&sl, 1));
		else if (!strcmp(c, "cat_other"))
			dstr_cat_dstr(d, o);
		else if (!strcmp(c, "ncat"))
			dstr_ncat(d, arg(&sl, 1), num(&sl, 2));
		else if (!strcmp(c, "ncat_other"))
			dstr_ncat_dstr(d, o, num(&sl, 1));
		else if (!strcmp(c, "cat_ch"))
			dstr_cat_ch(d, sl.argv[1][0]);
		else if (!strcmp(c, "insert"))
			dstr_insert(d, num(&sl, 1), arg(&sl, 2));
		else if (!strcmp(c, "insert_other"))
			dstr_insert_dstr(d, num(&sl, 1), o);
		else if (!strcmp(c, "insert_ch"))
			dstr_insert_ch(d, num(&sl, 1), sl.argv[2][0]);
		else if (!strcmp(c, "remove"))
			dstr_remove(d, num(&sl, 1), num(&sl, 2));
		else if (!strcmp(c, "replace"))
			dstr_replace(d, sl.argv[1], arg(&sl, 2));
		else if (!strcmp(c, "depad"))
			dstr_depad(d);
		else if (!strcmp(c, "resize"))
			dstr_resize(d, num(&sl, 1));
		else if (!strcmp(c, "reserve"))
			dstr_reserve(d, num(&sl, 1));
		else if (!strcmp(c, "ensure"))
			dstr_ensure_capacity(d, num(&sl, 1));
		else if (!strcmp(c, "left"))
			dstr_left(d, o, num(&sl, 1));
		else if (!strcmp(c, "mid"))
			dstr_mid(d, o, num(&sl, 1), num(&sl, 2));
		else if (!strcmp(c, "right"))
			dstr_right(d, o, num(&sl, 1));
		else if (!strcmp(c, "upper"))
			dstr_to_upper(d);
		else if (!strcmp(c, "lower"))
			dstr_to_lower(d);
		else if (!strcmp(c, "printf"))
			dstr_printf(d, sl.argv[1], (int)strtol(sl.argv[2], NULL, 10), sl.argv[3]);
		else if (!strcmp(c, "catf"))
			dstr_catf(d, sl.argv[1], (int)strtol(sl.argv[2], NULL, 10), sl.argv[3]);
		else if (!strcmp(c, "safe_printf"))
			dstr_safe_printf(d, sl.argv[1], arg(&sl, 2), arg(&sl, 3), arg(&sl, 4), arg(&sl, 5));
		else if (!strcmp(c, "find") || !strcmp(c, "find_i")) {
			const char *r = c[4] == '_' ? dstr_find_i(d, sl.argv[1]) : dstr_find(d, sl.argv[1]);
			if (r)
				printf("%s %s offset=%td\n", c, nm, r - d->array);
			else
				printf("%s %s none\n", c, nm);
		} else if (!strcmp(c, "cmp"))
			printf("cmp %s %d\n", nm, sign(dstr_cmp(d, arg(&sl, 1))));
		else if (!strcmp(c, "cmpi"))
			printf("cmpi %s %d\n", nm, sign(dstr_cmpi(d, arg(&sl, 1))));
		else if (!strcmp(c, "ncmp"))
			printf("ncmp %s %d\n", nm, sign(dstr_ncmp(d, arg(&sl, 1), num(&sl, 2))));
		else if (!strcmp(c, "ncmpi"))
			printf("ncmpi %s %d\n", nm, sign(dstr_ncmpi(d, arg(&sl, 1), num(&sl, 2))));
		else if (!strcmp(c, "is_empty"))
			printf("is_empty %s %d\n", nm, dstr_is_empty(d) ? 1 : 0);
		else if (!strcmp(c, "end"))
			printf("end %s %d\n", nm, (int)dstr_end(d));
		else if (!strcmp(c, "astrcmpi"))
			printf("astrcmpi %d\n", sign(astrcmpi(arg(&sl, 1), arg(&sl, 2))));
		else if (!strcmp(c, "astrcmp_n"))
			printf("astrcmp_n %d\n", sign(astrcmp_n(arg(&sl, 1), arg(&sl, 2), num(&sl, 3))));
		else if (!strcmp(c, "astrcmpi_n"))
			printf("astrcmpi_n %d\n", sign(astrcmpi_n(arg(&sl, 1), arg(&sl, 2), num(&sl, 3))));
		else if (!strcmp(c, "astrstri")) {
			const char *r = astrstri(arg(&sl, 1), arg(&sl, 2));
			if (r)
				printf("astrstri offset=%td\n", r - sl.argv[1]);
			else
				printf("astrstri none\n");
		} else if (!strcmp(c, "strdepad")) {
			char buf[256];
			snprintf(buf, sizeof buf, "%s", sl.argv[1]);
			strdepad(buf);
			printf("strdepad ");
			script_print_quoted(buf);
			printf("\n");
		} else if (!strcmp(c, "strlist_split")) {
			char **l = strlist_split(arg(&sl, 1), sl.argv[2][0], strtol(sl.argv[3], NULL, 10) != 0);
			if (!l)
				printf("strlist @null\n");
			else {
				printf("strlist");
				for (char **p = l; *p; p++) {
					printf(" ");
					script_print_quoted(*p);
				}
				printf("\n");
				strlist_free(l);
			}
		} else if (!strcmp(c, "wstrcmpi")) {
			size_t n1, n2;
			wchar_t *a = parse_wide(sl.argv[1], &n1);
			wchar_t *b = parse_wide(sl.argv[2], &n2);
			printf("wstrcmpi %d\n", sign(wstrcmpi(a, b)));
			free(a);
			free(b);
		} else if (!strcmp(c, "wstrcmp_n") || !strcmp(c, "wstrcmpi_n")) {
			size_t n1, n2;
			wchar_t *a = parse_wide(sl.argv[1], &n1);
			wchar_t *b = parse_wide(sl.argv[2], &n2);
			const char *r = c[7] == 'i' ? "wstrcmpi_n" : "wstrcmp_n";
			printf("%s %d\n", r, sign(c[7] == 'i' ? wstrcmpi_n(a, b, num(&sl, 3)) : wstrcmp_n(a, b, num(&sl, 3))));
			free(a);
			free(b);
		} else if (!strcmp(c, "wstrstri")) {
			size_t n1, n2;
			wchar_t *a = parse_wide(sl.argv[1], &n1);
			wchar_t *b = parse_wide(sl.argv[2], &n2);
			wchar_t *r = wstrstri(a, b);
			if (r)
				printf("wstrstri offset=%td\n", r - a);
			else
				printf("wstrstri none\n");
			free(a);
			free(b);
		} else if (!strcmp(c, "wcsdepad")) {
			size_t n;
			wchar_t *w = parse_wide(sl.argv[1], &n);
			wcsdepad(w);
			printf("wcsdepad ");
			print_wide(w);
			printf("\n");
			free(w);
		} else if (!strcmp(c, "from_wcs")) {
			size_t n;
			wchar_t *w = parse_wide(sl.argv[1], &n);
			dstr_from_wcs(d, w);
			free(w);
		} else if (!strcmp(c, "to_wcs")) {
			/* Not vectorized on an EMPTY dstr: the harness stub of
			 * os_utf8_to_wcs_ptr lacks the reference's NULL-source →
			 * NULL (it prints "-" where platform.c yields NULL); the
			 * NULL case is pinned by the unit tests + the /tmp
			 * differential instead. */
			wchar_t *w = dstr_to_wcs(d);
			printf("to_wcs ");
			print_wide(w);
			printf("\n");
			bfree(w);
		} else if (!strcmp(c, "from_mbs")) {
			/* ASCII vectors only: the harness stub of os_mbs_to_utf8_ptr
			 * is a byte copy, while the reference platform.c does a
			 * locale-dependent mbs→wcs→utf8 round trip; ASCII is where
			 * both agree. Not vectorized: @null (the stub's
			 * strlen(NULL) crashes). */
			dstr_from_mbs(d, arg(&sl, 1));
		} else if (!strcmp(c, "to_mbs")) {
			/* Not vectorized on an EMPTY dstr: the stub's os_mbs_to_utf8_ptr
			 * crashes on the NULL source (the reference yields NULL —
			 * pinned by the unit tests + the /tmp differential). */
			char *s = dstr_to_mbs(d);
			printf("to_mbs ");
			if (s) {
				script_print_quoted(s);
				bfree(s);
			} else {
				printf("@null");
			}
			printf("\n");
		} else if (!strcmp(c, "mid_self")) {
			/* C-legal self-aliasing (dst == src): the reference copies
			 * through a temp first, so the result is deterministic
			 * (platform.c:789 does exactly this); the Rust bridge
			 * dispatches to the inplace variant. */
			dstr_mid(d, d, num(&sl, 1), num(&sl, 2));
		} else if (!strcmp(c, "dump"))
			dump(nm, d);
		else if (!strcmp(c, "info"))
			printf("%s len=%zu cap=%zu\n", nm, d->len, d->capacity);
		else if (!strcmp(c, "terminated"))
			printf("%s terminated=%d\n", nm, d->array ? d->array[d->len] == 0 : -1);
		else {
			fprintf(stderr, "script: line %d: unknown command '%s'\n", sl.lineno, c);
			return 2;
		}
	}
	dstr_free(&A);
	dstr_free(&B);
	fclose(f);
	return 0;
}
