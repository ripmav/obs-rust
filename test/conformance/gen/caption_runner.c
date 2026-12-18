/*
 * Conformance runner for the caption library (P2-21.1, D-18): the vendored
 * deps/libcaption (CEA-608/708) — caption.c, cea708.c, eia608.c,
 * eia608_charmap.c, eia608_from_utf8.c, mpeg.c, utf8.c, xds.c.
 *
 * The runner drives the REAL C sources (linked via gen/caption.sources) and
 * is the oracle for the Rust port (crates/obs-caption): the committed
 * vectors (test/conformance/vectors/caption/) are this runner's output on
 * the scripts in test/conformance/scripts/caption/, replayed byte-for-byte
 * by the Rust side.
 *
 * Every DATA argument (hex words, SEI payloads, text) is guard-copied so
 * its last byte sits directly before an inaccessible page — a read past the
 * end (a reference DEFECT) kills the run loudly. (Unlike gen/nal_runner.c
 * there is no per-command fork: the caption scripts pin error STATUS paths,
 * not crash paths — a crash here fails vector generation visibly.)
 *
 * Frames are zeroed before caption_frame_init (the C's init leaves `status`
 * uninitialized; the zeroed value LIBCAPTION_ERROR makes the session output
 * deterministic — documented in the Rust port's frame.rs).
 *
 * Commands (one per line; see test/conformance/README.md §caption runner):
 *   echo TEXT
 *   parity_table                  dump eia608_parity_table[128]
 *   parity HEX                    parity_word/varify/strip of one word
 *   eia608 HEX...                 classify + decode words (eia608_dump parity)
 *   utf8 "TEXT"                   per-char length/whitespace + the line helpers
 *   from_utf8 "T1" ["T2"]         the UTF-8 → word matcher (chan 0/1 + pair)
 *   cc TS WORD[@TS]...            a full CEA-608 session on a fresh frame
 *                                 (a word token may carry its own timestamp:
 *                                 WORD@TS — pins the READY re-arm)
 *   sei_parse HEX                 SEI payload parse (status + messages)
 *   sei_to_frame HEX TS           SEI → frame decode (status + dump)
 *   cea708_h264 HEX               ITU-T T.35 H.264 user-data parse dump
 *   cea708_h262 HEX               ITU-T T.35 H.262 user-data parse dump
 *   cea708_h264_frame HEX TS      H.264 parse → frame decode dump
 *   cea708_add TS WORD...         init + add field-1 words + render (hex)
 *   cea708_cap                    the 31-entry cap: 33 adds, per-add results
 *                                 + render
 *   caption_clear                 the clear SEI (rendered message hex)
 *   frame_to_sei "TEXT"           from_text + from_caption_frame (the OBS
 *                                 injection path) — per-message hex
 *   inject_avc ORIG PACKET...     the cc-data injection path (P2-21.2/.3):
 *                                 obs-output.c add_caption transcribed —
 *                                 drain + filter + cea708 pack +
 *                                 sei_render + the H.264 packet assembly;
 *                                 prints the cc count, the per-message
 *                                 hex, the SEI hex and the packet hex
 *   inject_hevc ORIG PACKET...    the same for the HEVC assembly (the
 *                                 3-byte start code + the swapped NAL unit
 *                                 header + the SEI payload minus the AVC
 *                                 SEI NAL byte)
 *   inject_text ORIG "TEXT"       the caption-text injection path
 *                                 (caption_text_new truncation +
 *                                 from_text + sei_from_caption_frame +
 *                                 sei_render + the H.264 packet)
 */
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <unistd.h>

#include "harness.h"
/* The libcaption headers come from the -I../../deps/libcaption/caption flag
 * in gen/caption.sources (the C sources include them the same way). */
#include "caption.h"
#include "cea708.h"
#include "eia608.h"
#include "mpeg.h"
#include "utf8.h"
#include "xds.h"

/* The re2c-generated UTF-8 → word matcher (eia608_from_utf8.c); the C
 * headers do not declare it (caption.c declares it file-locally). */
uint16_t _eia608_from_utf8(const utf8_char_t *s);

/* ---- guard-copied data buffers ---- */

static int g_trail;

/* Copies src to memory whose end is directly followed by an inaccessible
 * page (plus g_trail bytes of readable filler). */
static uint8_t *guard_copy(const uint8_t *src, size_t len)
{
	size_t page = (size_t)sysconf(_SC_PAGESIZE);
	size_t total = len + (size_t)g_trail;
	size_t pages = (total + page - 1) / page;
	if (!pages)
		pages = 1;
	uint8_t *m = mmap(NULL, (pages + 1) * page, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
	if (m == MAP_FAILED) {
		perror("mmap");
		exit(2);
	}
	mprotect(m + pages * page, page, PROT_NONE);
	uint8_t *p = m + pages * page - total;
	if (len)
		memcpy(p, src, len);
	memset(p + len, 0xA5, (size_t)g_trail);
	return p;
}

/* ---- output helpers ---- */

static void print_hex(const uint8_t *d, size_t n)
{
	if (!n) {
		fputs("-", stdout);
		return;
	}
	for (size_t i = 0; i < n; i++)
		printf("%02x", d[i]);
}

static const char *status_name(libcaption_stauts_t s)
{
	switch (s) {
	case LIBCAPTION_OK:
		return "ok";
	case LIBCAPTION_READY:
		return "ready";
	default:
		return "error";
	}
}

/* A fresh, deterministic frame: zeroed (status = LIBCAPTION_ERROR = 0) then
 * caption_frame_init. */
static void frame_new(caption_frame_t *f)
{
	memset(f, 0, sizeof(*f));
	caption_frame_init(f);
}

static const char *write_name(const caption_frame_t *f)
{
	if (!f->write)
		return "none";
	return f->write == &f->front ? "front" : "back";
}

static void dump_state(caption_frame_t *f)
{
	printf("state row=%d col=%d sty=%u uln=%u rup=%u write=%s status=%s ts=%.6f cc=%04x\n", (int)f->state.row,
	       (int)f->state.col, (unsigned)f->state.sty, (unsigned)f->state.uln, (unsigned)f->state.rup, write_name(f),
	       status_name(f->status), f->timestamp, f->state.cc_data);
}

static void dump_xds(caption_frame_t *f)
{
	printf("xds state=%d class=%u type=%u size=%u checksum=%u content=", f->xds.state, (unsigned)f->xds.class_code,
	       (unsigned)f->xds.type, (unsigned)f->xds.size, (unsigned)f->xds.checksum);
	print_hex(f->xds.content, f->xds.size);
	printf("\n");
}

static void dump_text(caption_frame_t *f)
{
	static utf8_char_t text[CAPTION_FRAME_TEXT_BYTES];
	size_t n = caption_frame_to_text(f, text);
	printf("text ");
	print_hex((const uint8_t *)text, n);
	printf("\n");
}

/* The C's caption_frame_read_char only reads the FRONT buffer; the dump
 * indexes both buffers' cells directly (the struct is public). */
static void dump_cells(caption_frame_t *f)
{
	for (int which = 0; which < 2; which++) {
		const caption_frame_buffer_t *b = which ? &f->back : &f->front;
		const char *tag = which ? "back" : "front";
		for (int r = 0; r < SCREEN_ROWS; r++)
			for (int c = 0; c < SCREEN_COLS; c++) {
				const caption_frame_cell_t *cell = &b->cell[r][c];
				if (cell->data[0]) {
					printf("cell %s %d %d %u %u ", tag, r, c, (unsigned)cell->sty, (unsigned)cell->uln);
					print_hex((const uint8_t *)cell->data, strlen(cell->data));
					putchar('\n');
				}
			}
	}
}

/* ---- commands ---- */

static void cmd_parity_table(void)
{
	for (int i = 0; i < 128; i++)
		printf("pt %03d %02x\n", i, eia608_parity_table[i]);
}

static void cmd_parity(const char *hex)
{
	size_t len;
	uint8_t *d = script_parse_hex(hex, &len);
	if (len < 2) {
		fprintf(stderr, "parity: need 2 bytes\n");
		exit(2);
	}
	uint16_t w = (uint16_t)(d[0] << 8 | d[1]);
	printf("par %04x %04x %u %04x\n", w, eia608_parity_word(w), eia608_parity_varify(w), eia608_parity_strip(w));
	free(d);
}

static const char *control_name(eia608_control_t cmd)
{
	switch (cmd) {
	case eia608_tab_offset_0:
		return "tab0";
	case eia608_tab_offset_1:
		return "tab1";
	case eia608_tab_offset_2:
		return "tab2";
	case eia608_tab_offset_3:
		return "tab3";
	case eia608_control_resume_caption_loading:
		return "resume_caption_loading";
	case eia608_control_backspace:
		return "backspace";
	case eia608_control_alarm_off:
		return "alarm_off";
	case eia608_control_alarm_on:
		return "alarm_on";
	case eia608_control_delete_to_end_of_row:
		return "delete_to_end_of_row";
	case eia608_control_roll_up_2:
		return "roll_up_2";
	case eia608_control_roll_up_3:
		return "roll_up_3";
	case eia608_control_roll_up_4:
		return "roll_up_4";
	case eia608_control_resume_direct_captioning:
		return "resume_direct_captioning";
	case eia608_control_text_restart:
		return "text_restart";
	case eia608_control_text_resume_text_display:
		return "text_resume_text_display";
	case eia608_control_erase_display_memory:
		return "erase_display_memory";
	case eia608_control_carriage_return:
		return "carriage_return";
	case eia608_control_erase_non_displayed_memory:
		return "erase_non_displayed_memory";
	case eia608_control_end_of_caption:
		return "end_of_caption";
	default:
		return NULL;
	}
}

/* The eia608_dump classification order, one line per word. */
static void cmd_eia608(int argc, char **argv)
{
	for (int i = 1; i < argc; i++) {
		size_t len;
		uint8_t *d = script_parse_hex(argv[i], &len);
		if (len < 2) {
			fprintf(stderr, "eia608: need 2 bytes at %s\n", argv[i]);
			exit(2);
		}
		uint16_t w = (uint16_t)(d[0] << 8 | d[1]);
		free(d);
		char char1[5] = {0}, char2[5] = {0};
		int row = 0, col = 0, chan = 0, uln = 0;
		eia608_style_t style = eia608_style_white;
		const char *cls;
		char extra[128];
		extra[0] = 0;

		if (!eia608_parity_varify(w)) {
			cls = "parity";
		} else if (0 == eia608_parity_strip(w)) {
			cls = "pad";
		} else if (eia608_is_basicna(w)) {
			cls = "basicna";
			eia608_to_utf8(w, &chan, &char1[0], &char2[0]);
		} else if (eia608_is_specialna(w)) {
			cls = "specialna";
			eia608_to_utf8(w, &chan, &char1[0], &char2[0]);
		} else if (eia608_is_westeu(w)) {
			cls = "westeu";
			eia608_to_utf8(w, &chan, &char1[0], &char2[0]);
		} else if (eia608_is_xds(w)) {
			cls = "xds";
		} else if (eia608_is_midrowchange(w)) {
			cls = "midrowchange";
			eia608_parse_midrowchange(w, &chan, &style, &uln);
			snprintf(extra, sizeof(extra), "chan=%d style=%u uln=%u", chan, (unsigned)style, (unsigned)uln);
		} else if (eia608_is_norpak(w)) {
			cls = "norpak";
		} else if (eia608_is_preamble(w)) {
			cls = "preamble";
			eia608_parse_preamble(w, &row, &col, &style, &chan, &uln);
			snprintf(extra, sizeof(extra), "row=%d col=%d style=%u chan=%d uln=%u", row, col, (unsigned)style, chan,
				 (unsigned)uln);
		} else if (eia608_is_control(w)) {
			cls = "control";
			eia608_control_t cmd = eia608_parse_control(w, &chan);
			const char *name = control_name(cmd);
			if (name)
				snprintf(extra, sizeof(extra), "cmd=%s cc=%d", name, chan);
			else
				snprintf(extra, sizeof(extra), "cmd=0x%04x cc=%d", (unsigned)cmd, chan);
		} else {
			cls = "unhandled";
		}
		printf("cc %04x %04x %s ", w, eia608_parity_strip(w), cls);
		print_hex((const uint8_t *)char1, char1[0] ? strlen(char1) : 0);
		putchar(' ');
		print_hex((const uint8_t *)char2, char2[0] ? strlen(char2) : 0);
		if (extra[0])
			printf(" %s", extra);
		putchar('\n');
	}
}

static void cmd_utf8(int argc, char **argv)
{
	const char *data = argv[1];
	size_t len = strlen(data);
	/* per-character lines */
	size_t pos = 0;
	while (pos < len) {
		size_t l = utf8_char_length((const utf8_char_t *)(data + pos));
		if (!l)
			break;
		printf("ch ");
		print_hex((const uint8_t *)data + pos, l);
		printf(" %zu %u\n", l, (unsigned)utf8_char_whitespace((const utf8_char_t *)(data + pos)));
		pos += l;
	}
	printf("wrap32 %zu\n", utf8_wrap_length((const utf8_char_t *)data, SCREEN_COLS));
	printf("line %zu\n", utf8_line_length((const utf8_char_t *)data));
	printf("trimmed %zu\n", utf8_trimmed_length((const utf8_char_t *)data, len));
	printf("count %zu\n", utf8_char_count(data, 0));
	printf("strlen %zu\n", utf8_string_length((const utf8_char_t *)data, 0));
	printf("linecount %d\n", utf8_line_count((const utf8_char_t *)data));
}

static void cmd_from_utf8(int argc, char **argv)
{
	const char *t1 = argv[1];
	const char *t2 = argc > 2 ? argv[2] : NULL;
	uint16_t w = _eia608_from_utf8((const utf8_char_t *)t1);
	uint16_t w1 = eia608_from_utf8_1((const utf8_char_t *)t1, 0);
	uint16_t w1c = eia608_from_utf8_1((const utf8_char_t *)t1, 1);
	printf("fu %04x\n", w);
	printf("fu1 %04x\n", w1);
	printf("fu1c %04x\n", w1c);
	if (t2) {
		uint16_t w2 = eia608_from_utf8_2((const utf8_char_t *)t1, (const utf8_char_t *)t2);
		printf("fu2 %04x\n", w2);
	} else {
		fputs("fu2 -\n", stdout);
	}
}

static void cmd_cc(int argc, char **argv)
{
	double ts = strtod(argv[1], NULL);
	caption_frame_t f;
	frame_new(&f);
	for (int i = 2; i < argc; i++) {
		/* a token may carry its own timestamp: WORD@TS (the session ts
		 * applies to plain WORDs) — pins the READY re-arm timestamp logic */
		double wts = ts;
		const char *at = strchr(argv[i], '@');
		const char *hex = argv[i];
		if (at) {
			wts = strtod(at + 1, NULL);
			/* parse the word prefix in place (a copy: argv is const-ish) */
			static char buf[8];
			size_t n = (size_t)(at - argv[i]);
			if (n >= sizeof(buf)) {
				fprintf(stderr, "cc: word too long at %s\n", argv[i]);
				exit(2);
			}
			memcpy(buf, argv[i], n);
			buf[n] = 0;
			hex = buf;
		}
		size_t len;
		uint8_t *d = script_parse_hex(hex, &len);
		if (len < 2) {
			fprintf(stderr, "cc: need 2 bytes at %s\n", argv[i]);
			exit(2);
		}
		uint16_t w = (uint16_t)(d[0] << 8 | d[1]);
		free(d);
		libcaption_stauts_t s = caption_frame_decode(&f, w, wts);
		printf("w %d %04x %s\n", i - 2, w, status_name(s));
	}
	dump_state(&f);
	dump_xds(&f);
	dump_text(&f);
	dump_cells(&f);
}

static void cmd_sei_parse(int argc, char **argv)
{
	size_t len;
	uint8_t *d = guard_copy(script_parse_hex(argv[1], &len), len);
	sei_t sei;
	libcaption_stauts_t s = sei_parse(&sei, d, len, 0.0);
	/* the message count is not exposed by the C API — walk the list */
	size_t n = 0;
	for (sei_message_t *m = sei_message_head(&sei); m; m = sei_message_next(m))
		n++;
	printf("sp %s %zu\n", status_name(s), n);
	for (sei_message_t *m = sei_message_head(&sei); m; m = sei_message_next(m)) {
		printf("msg %u %zu ", (unsigned)sei_message_type(m), sei_message_size(m));
		print_hex(sei_message_data(m), sei_message_size(m));
		putchar('\n');
	}
	sei_free(&sei);
}

static void cmd_sei_to_frame(int argc, char **argv)
{
	size_t len;
	uint8_t *d = guard_copy(script_parse_hex(argv[1], &len), len);
	double ts = strtod(argv[2], NULL);
	sei_t sei;
	sei_parse(&sei, d, len, ts);
	caption_frame_t f;
	frame_new(&f);
	libcaption_stauts_t s = sei_to_caption_frame(&sei, &f);
	printf("sf %s\n", status_name(s));
	dump_text(&f);
	dump_state(&f);
	dump_cells(&f);
	sei_free(&sei);
}

static void dump_cea708(cea708_t *c)
{
	printf("country=%u provider=%u ident=%08x type=%u dtvlen=%u flags=%02x em=%02x cc=%u\n", (unsigned)c->country,
	       (unsigned)c->provider, c->user_identifier, (unsigned)c->user_data_type_code,
	       (unsigned)c->directv_user_data_length,
	       (unsigned)(c->user_data.process_em_data_flag << 7 | c->user_data.process_cc_data_flag << 6
			  | c->user_data.additional_data_flag << 5 | c->user_data.cc_count),
	       (unsigned)c->user_data.em_data, (unsigned)c->user_data.cc_count);
	for (unsigned i = 0; i < c->user_data.cc_count; i++) {
		int valid;
		cea708_cc_type_t type;
		uint16_t w = cea708_cc_data(&c->user_data, (int)i, &valid, &type);
		printf("cc %u %d %u %04x\n", i, valid, (unsigned)type, w);
	}
}

static void cmd_cea708_h264(int argc, char **argv)
{
	size_t len;
	uint8_t *d = guard_copy(script_parse_hex(argv[1], &len), len);
	cea708_t c;
	cea708_init(&c, 0.0);
	libcaption_stauts_t s = cea708_parse_h264(d, len, &c);
	printf("h264 %s\n", status_name(s));
	dump_cea708(&c);
}

static void cmd_cea708_h262(int argc, char **argv)
{
	size_t len;
	uint8_t *d = guard_copy(script_parse_hex(argv[1], &len), len);
	cea708_t c;
	cea708_init(&c, 0.0);
	libcaption_stauts_t s = cea708_parse_h262(d, len, &c);
	printf("h262 %s\n", status_name(s));
	dump_cea708(&c);
}

static void cmd_cea708_h264_frame(int argc, char **argv)
{
	size_t len;
	uint8_t *d = guard_copy(script_parse_hex(argv[1], &len), len);
	double ts = strtod(argv[2], NULL);
	cea708_t c;
	cea708_init(&c, ts);
	cea708_parse_h264(d, len, &c);
	caption_frame_t f;
	frame_new(&f);
	libcaption_stauts_t s = cea708_to_caption_frame(&f, &c);
	printf("h264f %s\n", status_name(s));
	dump_text(&f);
	dump_state(&f);
	dump_cells(&f);
}

static void cmd_cea708_add(int argc, char **argv)
{
	double ts = strtod(argv[1], NULL);
	cea708_t c;
	cea708_init(&c, ts);
	for (int i = 2; i < argc; i++) {
		size_t len;
		uint8_t *d = script_parse_hex(argv[i], &len);
		if (len < 2) {
			fprintf(stderr, "cea708_add: need 2 bytes at %s\n", argv[i]);
			exit(2);
		}
		uint16_t w = (uint16_t)(d[0] << 8 | d[1]);
		free(d);
		cea708_add_cc_data(&c, 1, cc_type_ntsc_cc_field_1, w);
	}
	uint8_t buf[CEA608_MAX_SIZE];
	int n = cea708_render(&c, buf, sizeof(buf));
	printf("c7add cc=%d ", (int)c.user_data.cc_count);
	print_hex(buf, (size_t)n);
	putchar('\n');
}

/* The 31-entry cap: add 33 words (the C's add_cc_data drops the last two),
 * print the per-add results and the render. */
static void cmd_cea708_cap(void)
{
	cea708_t c;
	cea708_init(&c, 0.0);
	printf("cap");
	for (int i = 0; i < 33; i++)
		printf(" %d", cea708_add_cc_data(&c, 1, cc_type_ntsc_cc_field_1, eia608_parity_word(0x4100 + i)));
	putchar('\n');
	uint8_t buf[CEA608_MAX_SIZE];
	int n = cea708_render(&c, buf, sizeof(buf));
	printf("c7add cc=%d ", (int)c.user_data.cc_count);
	print_hex(buf, (size_t)n);
	putchar('\n');
}

static void cmd_caption_clear(void)
{
	sei_t sei;
	sei_init(&sei, 0.0);
	sei_from_caption_clear(&sei);
	size_t n = 0;
	for (sei_message_t *m = sei_message_head(&sei); m; m = sei_message_next(m))
		n++;
	printf("clr n=%zu\n", n);
	for (sei_message_t *m = sei_message_head(&sei); m; m = sei_message_next(m)) {
		printf("clr msg %u ", (unsigned)sei_message_type(m));
		print_hex(sei_message_data(m), sei_message_size(m));
		putchar('\n');
	}
	sei_free(&sei);
}

static void cmd_frame_to_sei(int argc, char **argv)
{
	const char *text = argv[1];
	caption_frame_t f;
	frame_new(&f);
	caption_frame_from_text(&f, (const utf8_char_t *)text);
	sei_t sei;
	sei_init(&sei, 0.0);
	sei_from_caption_frame(&sei, &f);
	printf("f2s ts=%.6f\n", sei.timestamp);
	size_t n = 0;
	for (sei_message_t *m = sei_message_head(&sei); m; m = sei_message_next(m))
		n++;
	printf("f2s n=%zu\n", n);
	for (sei_message_t *m = sei_message_head(&sei); m; m = sei_message_next(m)) {
		printf("f2s msg %u ", (unsigned)sei_message_type(m));
		print_hex(sei_message_data(m), sei_message_size(m));
		putchar('\n');
	}
	sei_free(&sei);
}

/* ---- P2-21.2/.3: the OBS output caption-injection path ----
 *
 * The composition below is transcribed line-by-line from
 * libobs/obs-output.c: the cc-data drain + filter + cea708 pack
 * (add_caption, 1565-1602), the caption-text path (1604-1613) with the
 * caption_text_new truncation (3131-3145), the sei_render step
 * (1616-1619) and the per-codec packet assembly (1621-1670). obs-output.c
 * itself cannot link standalone (it is the whole output object — P4-23),
 * so the runner transcribes the composition and calls the REAL libcaption
 * primitives for every protocol byte (eia608_parity_varify, cea708_init /
 * add_cc_data / render, caption_frame_from_text, sei_from_caption_frame,
 * sei_message_new / append, sei_render). The Rust port
 * (crates/obs-output-caption) replays these scripts byte-for-byte.
 *
 * The early-return paths of add_caption (priority > 1, an uninitialized
 * track, the HEVC start-code miss) produce no bytes — they are pinned by
 * the port's unit tests, not here. The runner guards the C's unchecked
 * reads (memcmp lengths, the header offsets): a short packet aborts the
 * run (a script defect — the C would read out of bounds).
 */

#define INJ_CAPTION_LINE_CHARS (32)                          /* obs-internal.h:1177 */
#define INJ_CAPTION_LINE_BYTES (4 * INJ_CAPTION_LINE_CHARS)  /* obs-internal.h:1178 */
#define INJ_SEI_BUF_SIZE (8192) /* one T.35 message renders ≤ ~150 bytes;
                                 * the text path a few hundred */

/* sei_render into the caller's buffer (the C's
 * `data = bmalloc(sei_render_size(&sei)); size = sei_render(&sei, data)`);
 * aborts if the render would overflow the buffer. Returns the size. */
static size_t inj_sei_render(sei_t *sei, uint8_t *buf, size_t buf_size)
{
	size_t need = sei_render_size(sei);
	if (need > buf_size) {
		fprintf(stderr, "inject: sei_render needs %zu bytes (buffer %zu)\n", need, buf_size);
		exit(2);
	}
	return sei_render(sei, buf);
}

/* The cc-data drain loop (obs-output.c:1571-1597), verbatim: each argv
 * token from `first` on is one 3-byte CC packet (the deque item); the
 * filter skips non-field-1 packets, the 0x8080 padding, the zero word and
 * the parity-invalid words, then packs field-1 into the cea708. */
static void inj_drain_cc_data(cea708_t *cea708, int argc, char **argv, int first)
{
	for (int i = first; i < argc; i++) {
		size_t len;
		uint8_t *d = script_parse_hex(argv[i], &len);
		if (len != 3) {
			fprintf(stderr, "inject: need 3 bytes at %s\n", argv[i]);
			exit(2);
		}
		if ((d[0] & 0x3) != 0) {
			/* only send cea 608 */
			free(d);
			continue;
		}
		uint16_t captionData = d[1];
		captionData = captionData << 8;
		captionData += d[2];
		/* padding */
		if (captionData == 0x8080) {
			free(d);
			continue;
		}
		if (captionData == 0) {
			free(d);
			continue;
		}
		if (!eia608_parity_varify(captionData)) {
			free(d);
			continue;
		}
		cea708_add_cc_data(cea708, 1, d[0] & 0x3, captionData);
		free(d);
	}
}

/* The SEI message list dump: one `<tag> msg <type> <hex>` line per
 * message (obs-output.c builds exactly one message on the cc-data path;
 * the text path can build several — sei_from_caption_frame). */
static void inj_dump_messages(const char *tag, sei_t *sei)
{
	for (sei_message_t *m = sei_message_head(sei); m; m = sei_message_next(m)) {
		printf("%s msg %u ", tag, (unsigned)sei_message_type(m));
		print_hex(sei_message_data(m), sei_message_size(m));
		putchar('\n');
	}
}

/* The cc-data SEI build shared by inject_avc / inject_hevc: drain the
 * packets into a fresh cea708 (cea708_init 0 — "set up a new popon
 * frame"), pack the rendered T.35 packet into one user-data-registered-
 * itu-t-t35 SEI message (obs-output.c:1565-1603). */
static void inj_build_cc_sei(sei_t *sei, cea708_t *cea708, int argc, char **argv, int first)
{
	cea708_init(cea708, 0);
	inj_drain_cc_data(cea708, argc, argv, first);

	sei_message_t *msg = sei_message_new(sei_type_user_data_registered_itu_t_t35, 0, CEA608_MAX_SIZE);
	msg->size = (size_t)cea708_render(cea708, sei_message_data(msg), sei_message_size(msg));
	sei_message_append(sei, msg);
}

static void cmd_inject_avc(int argc, char **argv)
{
	size_t orig_len;
	uint8_t *orig = script_parse_hex(argv[1], &orig_len);

	sei_t sei;
	sei_init(&sei, 0.0);
	cea708_t cea708;
	inj_build_cc_sei(&sei, &cea708, argc, argv, 2);

	printf("avc cc=%u\n", (unsigned)cea708.user_data.cc_count);
	inj_dump_messages("avc", &sei);

	uint8_t data[INJ_SEI_BUF_SIZE];
	size_t size = inj_sei_render(&sei, data, sizeof(data));
	printf("avc sei ");
	print_hex(data, size);
	putchar('\n');

	/* The H.264 assembly (obs-output.c:1640-1644): the 4-byte start code
	 * + the SEI, appended after the original packet bytes (out_data keeps
	 * out->data in front; the bmalloc refcount prefix is not observable
	 * in the final out->data). */
	static const uint8_t nal_start[4] = {0, 0, 0, 1};
	uint8_t inj[4 + INJ_SEI_BUF_SIZE];
	memcpy(inj, nal_start, 4);
	memcpy(inj + 4, data, size);
	printf("avc pkt n=%zu ", orig_len + 4 + size);
	print_hex(orig, orig_len);
	print_hex(inj, 4 + size);
	putchar('\n');

	sei_free(&sei);
	free(orig);
}

static void cmd_inject_hevc(int argc, char **argv)
{
	size_t orig_len;
	uint8_t *orig = script_parse_hex(argv[1], &orig_len);

	static const uint8_t nal_start[4] = {0, 0, 0, 1};
	/* The start-code detection (obs-output.c:1538-1552) — the runner
	 * guards the memcmp lengths (the C reads out of bounds on a short
	 * buffer). A miss is add_caption's early return (no bytes) — a script
	 * defect here, so abort. */
	size_t start;
	if (orig_len >= 3 && memcmp(orig, nal_start + 1, 3) == 0) {
		start = 3;
	} else if (orig_len >= 4 && memcmp(orig, nal_start, 4) == 0) {
		start = 4;
	} else {
		fprintf(stderr, "inject: no annex-b start code\n");
		exit(2);
	}
	if (orig_len < start + 2) {
		fprintf(stderr, "inject: short packet (no NAL unit header)\n");
		exit(2);
	}
	uint8_t hevc_nal_header[2];
	hevc_nal_header[0] = orig[start];
	hevc_nal_header[1] = orig[start + 1];

	sei_t sei;
	sei_init(&sei, 0.0);
	cea708_t cea708;
	inj_build_cc_sei(&sei, &cea708, argc, argv, 2);

	printf("hevc cc=%u\n", (unsigned)cea708.user_data.cc_count);
	inj_dump_messages("hevc", &sei);

	uint8_t data[INJ_SEI_BUF_SIZE];
	size_t size = inj_sei_render(&sei, data, sizeof(data));
	printf("hevc sei ");
	print_hex(data, size);
	putchar('\n');

	/* The HEVC assembly (obs-output.c:1638-1655): only the SEIs use the
	 * 3-byte start code; the 2-byte NAL unit header keeps the original's
	 * last bit + the SEI NAL type (40 — suffix SEI) swapped in; the
	 * payload skips the AVC SEI NAL byte (data[0] == 6). The C's
	 * `size - 1` underflows on an empty render (unreachable: the cc-data
	 * path always carries one message); the guard aborts instead. */
	if (size < 2) {
		fprintf(stderr, "inject: empty SEI render\n");
		exit(2);
	}
	uint8_t inj[3 + 2 + INJ_SEI_BUF_SIZE];
	size_t n = 0;
	inj[n++] = nal_start[1];
	inj[n++] = nal_start[2];
	inj[n++] = nal_start[3];
	uint8_t first_byte = (uint8_t)((40 << 1) | (0x01 & hevc_nal_header[0]));
	inj[n++] = first_byte;
	inj[n++] = hevc_nal_header[1];
	memcpy(inj + n, data + 1, size - 1);
	n += size - 1;
	printf("hevc pkt n=%zu ", orig_len + n);
	print_hex(orig, orig_len);
	print_hex(inj, n);
	putchar('\n');

	sei_free(&sei);
	free(orig);
}

static void cmd_inject_text(int argc, char **argv)
{
	size_t orig_len;
	uint8_t *orig = script_parse_hex(argv[1], &orig_len);
	const char *text = argv[2];

	/* caption_text_new (obs-output.c:3131): bzalloc + the snprintf
	 * truncation into the CAPTION_LINE_BYTES + 1 buffer. */
	struct {
		char text[INJ_CAPTION_LINE_BYTES + 1];
	} node;
	memset(&node, 0, sizeof(node)); /* bzalloc */
	snprintf(node.text, INJ_CAPTION_LINE_BYTES + 1, "%.*s", (int)strlen(text), text);

	caption_frame_t f;
	frame_new(&f);
	caption_frame_from_text(&f, (const utf8_char_t *)node.text);

	sei_t sei;
	sei_init(&sei, 0.0);
	sei_from_caption_frame(&sei, &f);

	size_t nmsg = 0;
	for (sei_message_t *m = sei_message_head(&sei); m; m = sei_message_next(m))
		nmsg++;
	/* The frame timestamp (sei.timestamp after from_caption_frame — the
	 * C's -1.0) is pinned by 10-frame-text's f2s lines; not repeated. */
	printf("txt nmsg=%zu\n", nmsg);
	inj_dump_messages("txt", &sei);

	uint8_t data[INJ_SEI_BUF_SIZE];
	size_t size = inj_sei_render(&sei, data, sizeof(data));
	printf("txt sei ");
	print_hex(data, size);
	putchar('\n');

	/* The H.264 packet form (obs-output.c:1640-1644) — the text path
	 * feeds the same sei_render. */
	static const uint8_t nal_start[4] = {0, 0, 0, 1};
	uint8_t inj[4 + INJ_SEI_BUF_SIZE];
	memcpy(inj, nal_start, 4);
	memcpy(inj + 4, data, size);
	printf("txt pkt n=%zu ", orig_len + 4 + size);
	print_hex(orig, orig_len);
	print_hex(inj, 4 + size);
	putchar('\n');

	sei_free(&sei);
	free(orig);
}

int main(int argc, char **argv)
{
	FILE *f = harness_open(argc, argv);
	struct script_line sl;
	int lineno = 0;
	while (script_next(f, &sl, &lineno)) {
		const char *c = sl.argv[0];
		if (!strcmp(c, "echo")) {
			script_need(&sl, 2);
			printf("echo %s\n", sl.argv[1]);
		} else if (!strcmp(c, "parity_table")) {
			cmd_parity_table();
		} else if (!strcmp(c, "parity")) {
			script_need(&sl, 2);
			cmd_parity(sl.argv[1]);
		} else if (!strcmp(c, "eia608")) {
			script_need(&sl, 2);
			cmd_eia608(sl.argc, sl.argv);
		} else if (!strcmp(c, "utf8")) {
			script_need(&sl, 2);
			cmd_utf8(sl.argc, sl.argv);
		} else if (!strcmp(c, "from_utf8")) {
			script_need(&sl, 2);
			cmd_from_utf8(sl.argc, sl.argv);
		} else if (!strcmp(c, "cc")) {
			script_need(&sl, 3);
			cmd_cc(sl.argc, sl.argv);
		} else if (!strcmp(c, "sei_parse")) {
			script_need(&sl, 2);
			cmd_sei_parse(sl.argc, sl.argv);
		} else if (!strcmp(c, "sei_to_frame")) {
			script_need(&sl, 3);
			cmd_sei_to_frame(sl.argc, sl.argv);
		} else if (!strcmp(c, "cea708_h264")) {
			script_need(&sl, 2);
			cmd_cea708_h264(sl.argc, sl.argv);
		} else if (!strcmp(c, "cea708_h262")) {
			script_need(&sl, 2);
			cmd_cea708_h262(sl.argc, sl.argv);
		} else if (!strcmp(c, "cea708_h264_frame")) {
			script_need(&sl, 3);
			cmd_cea708_h264_frame(sl.argc, sl.argv);
		} else if (!strcmp(c, "cea708_add")) {
			script_need(&sl, 2);
			cmd_cea708_add(sl.argc, sl.argv);
		} else if (!strcmp(c, "cea708_cap")) {
			cmd_cea708_cap();
		} else if (!strcmp(c, "caption_clear")) {
			cmd_caption_clear();
		} else if (!strcmp(c, "frame_to_sei")) {
			script_need(&sl, 2);
			cmd_frame_to_sei(sl.argc, sl.argv);
		} else if (!strcmp(c, "inject_avc")) {
			script_need(&sl, 3);
			cmd_inject_avc(sl.argc, sl.argv);
		} else if (!strcmp(c, "inject_hevc")) {
			script_need(&sl, 3);
			cmd_inject_hevc(sl.argc, sl.argv);
		} else if (!strcmp(c, "inject_text")) {
			script_need(&sl, 3);
			cmd_inject_text(sl.argc, sl.argv);
		} else {
			fprintf(stderr, "script: line %d: unknown command '%s'\n", sl.lineno, c);
			return 2;
		}
	}
	fclose(f);
	return 0;
}