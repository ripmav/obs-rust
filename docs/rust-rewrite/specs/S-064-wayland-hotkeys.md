# S-064 Wayland hotkey platform (`obs-nix-wayland.c`)

|              |                                                                                                                                                                   |
| ------------ | ----------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Status       | Draft (written from the C reference; no vectors yet — no Wayland compositor in CI)                                                                                |
| Spec version | initial (E21S1, 2026-11-28)                                                                                                                                       |
| Reference    | OBS Studio 33.0.1: `libobs/obs-nix-wayland.c` (1630 lines), `libobs/obs-nix-wayland.h` (24)                                                                       |
| Target crate | `crates/obs-nix` (the nix platform half; `wayland-client` + `xkbcommon` backends)                                                                                 |
| Depends on   | S-058 Part B (the nix glue, vtable selection, `obs_get_nix_platform_display`), S-034 (hotkey core, translations §5.12, `obs_key_to_name` via S-024), S-006 (dstr) |
| Conformance  | none yet; the two key tables become `keymap-*` vectors with P4-32.7 (generated from the C build)                                                                  |

## 1. Scope

The Wayland backend of the libobs hotkey platform: the `obs_nix_hotkeys_vtable` implementation that turns
`wl_keyboard`/xkbcommon keymap state into (a) an OBS-key ⇄ xkbcommon-keysym translation pair and (b) the
human-readable key string for hotkey display.

In scope: everything in `obs-nix-wayland.c` — display/registry/seat/keyboard listeners, keymap loading and
rebuilding, `obs_nix_wayland_log_info`, `obs_nix_wayland_get_hotkeys_vtable`, the vtable functions
(`init`, `free`, `is_pressed`, `key_to_str`, `key_from_virtual_key`, `key_to_virtual_key`) and the two
keymap tables (§6).

Out of scope: portal code — there is **none** in this file (D-30; the D-Bus/portal sleep inhibition lives in
`util/platform-nix-dbus.c`/`platform-nix-portal.c`, S-055 §6). vtable *selection* and the forwarding wrappers
(`obs_hotkeys_platform_init` et al.) are S-058 R43/R44; the hotkey registration/polling/dispatch core is
S-034; the X11 backend is S-058 R43–R51.

Who calls it: only `obs-nix.c` (S-058 R43) — it selects the Wayland vtable when the platform is `WAYLAND`
and a Wayland build is active, and forwards the five vtable entries. `obs_nix_wayland_log_info` has no
in-tree caller in 33.0.1 (it is part of the header surface; the compositor log line is emitted by the
platform-init path, S-058).

## 2. Terminology and conventions

RFC 2119 words. `plat` = the per-process `obs_hotkeys_platform_t` context (`hotkeys->platform_context`).
Keysyms are xkbcommon `xkb_keysym_t`; keycodes are `xkb_keycode_t` (the platform's scancode numbering,
`XKB_KEYCODE_MIN` = 8 in practice). `obs_key_t` values are the S-024 enum. "Table A" / "Table B" = the two
translation tables of §6. All `blog` levels are normative where a level is named.

## 3. Interface

Public (header, both functions exported):

```c
void obs_nix_wayland_log_info(void);
const struct obs_nix_hotkeys_vtable *obs_nix_wayland_get_hotkeys_vtable(void);
```

- `obs_nix_wayland_log_info` — see R01. No arguments; uses the global nix display (S-058).
- `obs_nix_wayland_get_hotkeys_vtable` — returns a pointer to the file-static vtable (R16). Never NULL.

The vtable layout is S-058's `struct obs_nix_hotkeys_vtable`:

```c
struct obs_nix_hotkeys_vtable {
	bool (*init)(struct obs_core_hotkeys *hotkeys);
	void (*free)(struct obs_core_hotkeys *hotkeys);
	bool (*is_pressed)(obs_hotkeys_platform_t *context, obs_key_t key);
	void (*key_to_str)(obs_key_t key, struct dstr *dstr);
	obs_key_t (*key_from_virtual_key)(int sym);
	int (*key_to_virtual_key)(obs_key_t key);
};
```

The platform context is `struct obs_hotkeys_platform` (§4); it is allocated by `init` (R07) into
`hotkeys->platform_context` and freed by `free` (R08). The backend stores no other state.

## 4. Data structures

`obs_hotkeys_platform_t` (the Wayland backend's private context; allocated with `bzalloc`, 32-byte
alignment per S-001):

```c
#define MAX_KEYCODES 256
#define MAX_SHIFT_LEVELS 4

struct obs_hotkeys_platform {
	struct wl_display *display;      /* obs_get_nix_platform_display() at init, may be NULL (D-1) */
	struct wl_seat *seat;            /* bound from the registry, NULL until bound */
	struct wl_keyboard *keyboard;    /* NULL until the seat reports a keyboard capability */
	struct xkb_context *xkb_context; /* XKB_CONTEXT_NO_FLAGS */
	struct xkb_keymap *xkb_keymap;   /* NULL until the first keymap event (or after a failed parse, D-1b) */
	struct xkb_state *xkb_state;     /* NULL until the first keymap event (or after a failed parse, D-1b) */
	xkb_keysym_t key_to_sym[MAX_SHIFT_LEVELS][MAX_KEYCODES];
	/* per (shift level 0..3, keycode): the keysym the compositor's keymap produces there;
	0 = unassigned. Filled by rebuild_keymap_data (R12). */
	xkb_keysym_t obs_to_key[OBS_KEY_LAST_VALUE];
	/* per OBS key: the keycode that produced it (declared keysym, actually stores a keycode).
	0 = unmapped; first-assignment wins (R12, D-2). */
	uint32_t current_layout;        /* the xkb `group` (layout index) the keymaps were built for */
};
```

The two lookup tables are the spec's normative data (§6): Table A is `key_from_virtual_key`, Table B is
`key_to_virtual_key`. `MAX_KEYCODES`/`MAX_SHIFT_LEVELS` are the array bounds; keycodes ≥ 256 are skipped
(R12) and shift levels ≥ 4 are not queried (the reference comment notes X11 keymaps have only 4 shift
levels; xkbcommon may expose more — the extra levels are simply never read).

## 5. Behaviour (numbered rules)

### 5.1 Log info

- **S-064-R01** `obs_nix_wayland_log_info()`: `display = obs_get_nix_platform_display()`. If NULL: log
  INFO `"Unable to connect to Wayland server"` and return. Else: log INFO `"Connected to Wayland server"`.
  (No further server query is made; the reference has a TODO where one would go.)

### 5.2 Registry, seat, keyboard

- **S-064-R02** Registry listener (`global`): on a `wl_seat` global: if `version < 4` — log WARNING
  `"[wayland] hotkeys disabled, compositor is too old"` and do **not** bind. Else bind the seat with
  `min(version, 7)` (the reference pins 7 as "the current wl_seat at time of writing") and add the seat
  listener. Other globals are ignored. `global_remove` is a no-op (a removed seat is never unbound — Q-4).
- **S-064-R03** Seat listener `capabilities`: `kb_present = (capabilities & WL_SEAT_CAPABILITY_KEYBOARD)`.
  If `kb_present && keyboard == NULL`: `keyboard = wl_seat_get_keyboard(seat)` and add the keyboard
  listener. If `!kb_present && keyboard != NULL`: `wl_keyboard_release(keyboard)`, `keyboard = NULL`.
  (A capability that disappears and returns re-creates the keyboard.) `seat.name` is a no-op.
- **S-064-R04** Keyboard listener `keymap` event `(format, fd, size)`: `mmap(NULL, size, PROT_READ, MAP_PRIVATE, fd, 0)`. On `MAP_FAILED`: close `fd` and return (the old keymap and state are kept).
  Else parse with `xkb_keymap_new_from_string(context, shm, XKB_KEYMAP_FORMAT_TEXT_V1, XKB_KEYMAP_COMPILE_NO_FLAGS)`; unmap the mapping and close `fd` (in all parse outcomes); **then**
  unref the old keymap and state, install the (possibly NULL) new keymap and `xkb_state_new(keymap)`,
  and run `rebuild_keymap_data` (R12). See D-1b for the failed-parse outcome.
- **S-064-R05** Keyboard listener `modifiers` event `(serial, mods_depressed, mods_latched, mods_locked, group)`: `xkb_state_update_mask(state, mods_depressed, mods_latched, mods_locked, /*mods_effective=*/0, /*group=*/0, /*group_lock=*/group)`. If `group != current_layout`: set `current_layout = group` and run
  `rebuild_keymap_data` (R12) — the per-level keymaps are rebuilt for the new layout on every layout
  switch.
- **S-064-R06** Keyboard listeners `key`, `enter`, `leave`, `repeat_info`: **all no-ops.** The reference
  comment: the backend sees raw input here but deliberately lets the frontend (Qt) deliver key events to
  the hotkey core through the normal platform callbacks; out-of-focus capture is not possible on Wayland
  (R10, Q-3).
- **S-064-R07** `init(hotkeys)`: `display = obs_get_nix_platform_display()` (stored; **not** NULL-checked,
  D-1a); `platform_context = bzalloc(sizeof(struct obs_hotkeys_platform))`;
  `xkb_context = xkb_context_new(XKB_CONTEXT_NO_FLAGS)`; `registry = wl_display_get_registry(display)`;
  add the registry listener; `wl_display_roundtrip(display)` (so the registry `global` events — and hence
  any seat bind — complete before init returns). Returns `true` unconditionally (the reference has no
  failure path).
- **S-064-R08** `free(hotkeys)`: unref `xkb_context`, `xkb_keymap`, `xkb_state`; `bfree(platform_context)`.
  Does **not** release the `wl_keyboard`/`wl_seat` objects or remove the listeners (Q-4). `xkb_*_unref(NULL)`
  is a no-op, so a never-keymapped context frees cleanly.

### 5.3 is_pressed

- **S-064-R09** `is_pressed(context, key)`: **always returns `false`**, ignoring both arguments. This is
  the polling hook S-034 §3.5 uses for out-of-focus hotkey capture; Wayland never delivers key events to
  an unfocused client, so the reference intentionally leaves it blank (Q-3). The Rust port MUST return
  false without consulting any platform state.

### 5.4 key_to_str (OBS key → display string)

`key_to_str(key, dstr)` — the result replaces/fills `dstr`. `trans(key)` = S-034-R35
(`obs_get_hotkey_translation(key, default)`: stored user translation, else `default`).

- **S-064-R10** Mouse keys `OBS_KEY_MOUSE1..MOUSE29`: `dstr = trans(key)`, else `"Mouse %d"` with
  `%d = (int)(key - OBS_KEY_MOUSE1) + 1`. (So `MOUSE1` → "Mouse 1", `MOUSE29` → "Mouse 29".)
- **S-064-R11** Numpad digits `OBS_KEY_NUM0..NUM9`: `dstr = trans(key)`, else `"Numpad %d"` with
  `%d = (int)(key - OBS_KEY_NUM0)` (so `NUM0` → "Numpad 0").
- **S-064-R12a** Special keys — `dstr = trans(key)` with this default (the switch, in the reference's
  order; the default string is part of the contract because it appears when no translation is set):
  `INSERT` "Insert", `DELETE` "Delete", `HOME` "Home", `END` "End", `PAGEUP` "Page Up", `PAGEDOWN`
  "Page Down", `NUMLOCK` "Num Lock", `SCROLLLOCK` "Scroll Lock", `CAPSLOCK` "Caps Lock", `BACKSPACE`
  "Backspace", `TAB` "Tab", `PRINT` "Print", `PAUSE` "Pause", `LEFT` "Left", `RIGHT` "Right", `UP` "Up",
  `DOWN` "Down", `SHIFT` "Shift", `ALT` "Alt", `CONTROL` "Control", `META` "Super", `MENU` "Menu",
  `NUMASTERISK` "Numpad \*", `NUMPLUS` "Numpad +", `NUMMINUS` "Numpad -", `NUMCOMMA` "Numpad ,",
  `NUMPERIOD` "Numpad .", `NUMSLASH` "Numpad /", `SPACE` "Space", `ESCAPE` "Escape".
- **S-064-R13** Function keys `OBS_KEY_F1..F35` (checked after the R12a switch, which has no F-key case):
  `dstr = "F%d"` with `%d = (int)(key - OBS_KEY_F1) + 1` — **directly**, with **no** translation lookup
  (Q-2).
- **S-064-R14** Every other key (letters, symbols, dead keys, `NUMEQUAL`, media keys, …): look the key back up through the *live keymap*: `keycode = plat->obs_to_key[key]`
  (0 if the key is unmapped by the current keymap); `base_sym = plat->key_to_sym[0][keycode]` (shift level
  0; `key_to_sym[0][0]` is always 0, so an unmapped key lands on 0). If `base_sym != 0`:
  `xkb_keysym_to_utf8(base_sym, buf /*16 bytes*/, 15)`; if it writes anything, `dstr = buf`. Because level
  0 is the unshifted level, letters are displayed **lower-case** — unlike the other platforms (Q-1).
  If the keysym is not representable as text (dead keys: `xkb_keysym_to_utf8` returns 0) the `dstr` stays
  empty and R15 applies.
- **S-064-R15** Fallback: if the key is not `OBS_KEY_NONE` and `dstr` is still empty after R14,
  `dstr = obs_key_to_name(key)` (S-024 — the enum name, e.g. "OBS_KEY_A"). `OBS_KEY_NONE` leaves `dstr`
  empty.
- **S-064-R16** `key_from_virtual_key` is Table A (§6.1), default `OBS_KEY_NONE`. `key_to_virtual_key` is
  Table B (§6.2), default `0`. `obs_nix_wayland_get_hotkeys_vtable` returns the vtable wiring R07–R09,
  R10–R15 and these two tables.

## 6. Key tables (normative data)

Both tables are pure static lookups (no state, no I/O). The port (P4-32.7) implements them as static data
and asserts every row with conformance vectors generated from the C build.

### 6.1 Table A — `key_from_virtual_key(int sym) -> obs_key_t`

332 rows, in the reference's order (which is the xkbcommon keysym-name order: digits, upper/lower
letters and accented forms in pairs, symbols, then the `dead_*` block, then navigation/editing, `F1..F35`,
CJK/Hangul keys, the numpad `KP_*` block, and the `XF86Audio*` media block last). Unmatched keysyms
return `OBS_KEY_NONE`.

```
XKB_KEY_0 OBS_KEY_0
XKB_KEY_1 OBS_KEY_1
XKB_KEY_2 OBS_KEY_2
XKB_KEY_3 OBS_KEY_3
XKB_KEY_4 OBS_KEY_4
XKB_KEY_5 OBS_KEY_5
XKB_KEY_6 OBS_KEY_6
XKB_KEY_7 OBS_KEY_7
XKB_KEY_8 OBS_KEY_8
XKB_KEY_9 OBS_KEY_9
XKB_KEY_A OBS_KEY_A
XKB_KEY_a OBS_KEY_A
XKB_KEY_Aacute OBS_KEY_AACUTE
XKB_KEY_aacute OBS_KEY_AACUTE
XKB_KEY_Acircumflex OBS_KEY_ACIRCUMFLEX
XKB_KEY_acircumflex OBS_KEY_ACIRCUMFLEX
XKB_KEY_acute OBS_KEY_ACUTE
XKB_KEY_Adiaeresis OBS_KEY_ADIAERESIS
XKB_KEY_adiaeresis OBS_KEY_ADIAERESIS
XKB_KEY_AE OBS_KEY_AE
XKB_KEY_ae OBS_KEY_AE
XKB_KEY_Agrave OBS_KEY_AGRAVE
XKB_KEY_agrave OBS_KEY_AGRAVE
XKB_KEY_ampersand OBS_KEY_AMPERSAND
XKB_KEY_apostrophe OBS_KEY_APOSTROPHE
XKB_KEY_Aring OBS_KEY_ARING
XKB_KEY_aring OBS_KEY_ARING
XKB_KEY_asciicircum OBS_KEY_ASCIICIRCUM
XKB_KEY_asciitilde OBS_KEY_ASCIITILDE
XKB_KEY_asterisk OBS_KEY_ASTERISK
XKB_KEY_at OBS_KEY_AT
XKB_KEY_Atilde OBS_KEY_ATILDE
XKB_KEY_atilde OBS_KEY_ATILDE
XKB_KEY_B OBS_KEY_B
XKB_KEY_b OBS_KEY_B
XKB_KEY_backslash OBS_KEY_BACKSLASH
XKB_KEY_BackSpace OBS_KEY_BACKSPACE
XKB_KEY_BackTab OBS_KEY_BACKTAB
XKB_KEY_bar OBS_KEY_BAR
XKB_KEY_braceleft OBS_KEY_BRACELEFT
XKB_KEY_braceright OBS_KEY_BRACERIGHT
XKB_KEY_bracketleft OBS_KEY_BRACKETLEFT
XKB_KEY_bracketright OBS_KEY_BRACKETRIGHT
XKB_KEY_brokenbar OBS_KEY_BROKENBAR
XKB_KEY_C OBS_KEY_C
XKB_KEY_c OBS_KEY_C
XKB_KEY_Cancel OBS_KEY_CANCEL
XKB_KEY_Ccedilla OBS_KEY_CCEDILLA
XKB_KEY_ccedilla OBS_KEY_CCEDILLA
XKB_KEY_cedilla OBS_KEY_CEDILLA
XKB_KEY_cent OBS_KEY_CENT
XKB_KEY_Clear OBS_KEY_CLEAR
XKB_KEY_Codeinput OBS_KEY_CODEINPUT
XKB_KEY_colon OBS_KEY_COLON
XKB_KEY_comma OBS_KEY_COMMA
XKB_KEY_copyright OBS_KEY_COPYRIGHT
XKB_KEY_currency OBS_KEY_CURRENCY
XKB_KEY_D OBS_KEY_D
XKB_KEY_d OBS_KEY_D
XKB_KEY_dead_abovedot OBS_KEY_DEAD_ABOVEDOT
XKB_KEY_dead_abovering OBS_KEY_DEAD_ABOVERING
XKB_KEY_dead_acute OBS_KEY_DEAD_ACUTE
XKB_KEY_dead_belowdot OBS_KEY_DEAD_BELOWDOT
XKB_KEY_dead_breve OBS_KEY_DEAD_BREVE
XKB_KEY_dead_caron OBS_KEY_DEAD_CARON
XKB_KEY_dead_cedilla OBS_KEY_DEAD_CEDILLA
XKB_KEY_dead_circumflex OBS_KEY_DEAD_CIRCUMFLEX
XKB_KEY_dead_diaeresis OBS_KEY_DEAD_DIAERESIS
XKB_KEY_dead_doubleacute OBS_KEY_DEAD_DOUBLEACUTE
XKB_KEY_dead_grave OBS_KEY_DEAD_GRAVE
XKB_KEY_dead_hook OBS_KEY_DEAD_HOOK
XKB_KEY_dead_horn OBS_KEY_DEAD_HORN
XKB_KEY_dead_iota OBS_KEY_DEAD_IOTA
XKB_KEY_dead_macron OBS_KEY_DEAD_MACRON
XKB_KEY_dead_ogonek OBS_KEY_DEAD_OGONEK
XKB_KEY_dead_semivoiced_sound OBS_KEY_DEAD_SEMIVOICED_SOUND
XKB_KEY_dead_tilde OBS_KEY_DEAD_TILDE
XKB_KEY_dead_voiced_sound OBS_KEY_DEAD_VOICED_SOUND
XKB_KEY_degree OBS_KEY_DEGREE
XKB_KEY_Delete OBS_KEY_DELETE
XKB_KEY_diaeresis OBS_KEY_DIAERESIS
XKB_KEY_division OBS_KEY_DIVISION
XKB_KEY_dollar OBS_KEY_DOLLAR
XKB_KEY_Down OBS_KEY_DOWN
XKB_KEY_E OBS_KEY_E
XKB_KEY_e OBS_KEY_E
XKB_KEY_Eacute OBS_KEY_EACUTE
XKB_KEY_eacute OBS_KEY_EACUTE
XKB_KEY_Ecircumflex OBS_KEY_ECIRCUMFLEX
XKB_KEY_ecircumflex OBS_KEY_ECIRCUMFLEX
XKB_KEY_Ediaeresis OBS_KEY_EDIAERESIS
XKB_KEY_ediaeresis OBS_KEY_EDIAERESIS
XKB_KEY_Egrave OBS_KEY_EGRAVE
XKB_KEY_egrave OBS_KEY_EGRAVE
XKB_KEY_Eisu_Shift OBS_KEY_EISU_SHIFT
XKB_KEY_Eisu_toggle OBS_KEY_EISU_TOGGLE
XKB_KEY_End OBS_KEY_END
XKB_KEY_equal OBS_KEY_EQUAL
XKB_KEY_Escape OBS_KEY_ESCAPE
XKB_KEY_Eth OBS_KEY_ETH
XKB_KEY_eth OBS_KEY_ETH
XKB_KEY_exclam OBS_KEY_EXCLAM
XKB_KEY_exclamdown OBS_KEY_EXCLAMDOWN
XKB_KEY_Execute OBS_KEY_EXECUTE
XKB_KEY_F OBS_KEY_F
XKB_KEY_f OBS_KEY_F
XKB_KEY_F1 OBS_KEY_F1
XKB_KEY_F10 OBS_KEY_F10
XKB_KEY_F11 OBS_KEY_F11
XKB_KEY_F12 OBS_KEY_F12
XKB_KEY_F13 OBS_KEY_F13
XKB_KEY_F14 OBS_KEY_F14
XKB_KEY_F15 OBS_KEY_F15
XKB_KEY_F16 OBS_KEY_F16
XKB_KEY_F17 OBS_KEY_F17
XKB_KEY_F18 OBS_KEY_F18
XKB_KEY_F19 OBS_KEY_F19
XKB_KEY_F2 OBS_KEY_F2
XKB_KEY_F20 OBS_KEY_F20
XKB_KEY_F21 OBS_KEY_F21
XKB_KEY_F22 OBS_KEY_F22
XKB_KEY_F23 OBS_KEY_F23
XKB_KEY_F24 OBS_KEY_F24
XKB_KEY_F25 OBS_KEY_F25
XKB_KEY_F26 OBS_KEY_F26
XKB_KEY_F27 OBS_KEY_F27
XKB_KEY_F28 OBS_KEY_F28
XKB_KEY_F29 OBS_KEY_F29
XKB_KEY_F3 OBS_KEY_F3
XKB_KEY_F30 OBS_KEY_F30
XKB_KEY_F31 OBS_KEY_F31
XKB_KEY_F32 OBS_KEY_F32
XKB_KEY_F33 OBS_KEY_F33
XKB_KEY_F34 OBS_KEY_F34
XKB_KEY_F35 OBS_KEY_F35
XKB_KEY_F4 OBS_KEY_F4
XKB_KEY_F5 OBS_KEY_F5
XKB_KEY_F6 OBS_KEY_F6
XKB_KEY_F7 OBS_KEY_F7
XKB_KEY_F8 OBS_KEY_F8
XKB_KEY_F9 OBS_KEY_F9
XKB_KEY_Find OBS_KEY_FIND
XKB_KEY_G OBS_KEY_G
XKB_KEY_g OBS_KEY_G
XKB_KEY_greater OBS_KEY_GREATER
XKB_KEY_guillemotleft OBS_KEY_GUILLEMOTLEFT
XKB_KEY_guillemotright OBS_KEY_GUILLEMOTRIGHT
XKB_KEY_H OBS_KEY_H
XKB_KEY_h OBS_KEY_H
XKB_KEY_Hangul OBS_KEY_HANGUL
XKB_KEY_Hangul_Banja OBS_KEY_HANGUL_BANJA
XKB_KEY_Hangul_End OBS_KEY_HANGUL_END
XKB_KEY_Hangul_Hanja OBS_KEY_HANGUL_HANJA
XKB_KEY_Hangul_Jamo OBS_KEY_HANGUL_JAMO
XKB_KEY_Hangul_Jeonja OBS_KEY_HANGUL_JEONJA
XKB_KEY_Hangul_PostHanja OBS_KEY_HANGUL_POSTHANJA
XKB_KEY_Hangul_PreHanja OBS_KEY_HANGUL_PREHANJA
XKB_KEY_Hangul_Romaja OBS_KEY_HANGUL_ROMAJA
XKB_KEY_Hangul_Special OBS_KEY_HANGUL_SPECIAL
XKB_KEY_Hangul_Start OBS_KEY_HANGUL_START
XKB_KEY_Hankaku OBS_KEY_HANKAKU
XKB_KEY_Help OBS_KEY_HELP
XKB_KEY_Henkan OBS_KEY_HENKAN
XKB_KEY_Hiragana OBS_KEY_HIRAGANA
XKB_KEY_Hiragana_Katakana OBS_KEY_HIRAGANA_KATAKANA
XKB_KEY_Home OBS_KEY_HOME
XKB_KEY_Hyper_L OBS_KEY_HYPER_L
XKB_KEY_Hyper_R OBS_KEY_HYPER_R
XKB_KEY_hyphen OBS_KEY_HYPHEN
XKB_KEY_I OBS_KEY_I
XKB_KEY_i OBS_KEY_I
XKB_KEY_Iacute OBS_KEY_IACUTE
XKB_KEY_iacute OBS_KEY_IACUTE
XKB_KEY_Icircumflex OBS_KEY_ICIRCUMFLEX
XKB_KEY_icircumflex OBS_KEY_ICIRCUMFLEX
XKB_KEY_Idiaeresis OBS_KEY_IDIAERESIS
XKB_KEY_idiaeresis OBS_KEY_IDIAERESIS
XKB_KEY_Igrave OBS_KEY_IGRAVE
XKB_KEY_igrave OBS_KEY_IGRAVE
XKB_KEY_Insert OBS_KEY_INSERT
XKB_KEY_J OBS_KEY_J
XKB_KEY_j OBS_KEY_J
XKB_KEY_K OBS_KEY_K
XKB_KEY_k OBS_KEY_K
XKB_KEY_Kana_Lock OBS_KEY_KANA_LOCK
XKB_KEY_Kana_Shift OBS_KEY_KANA_SHIFT
XKB_KEY_Kanji OBS_KEY_KANJI
XKB_KEY_Katakana OBS_KEY_KATAKANA
XKB_KEY_L OBS_KEY_L
XKB_KEY_l OBS_KEY_L
XKB_KEY_Left OBS_KEY_LEFT
XKB_KEY_less OBS_KEY_LESS
XKB_KEY_M OBS_KEY_M
XKB_KEY_m OBS_KEY_M
XKB_KEY_macron OBS_KEY_MACRON
XKB_KEY_masculine OBS_KEY_MASCULINE
XKB_KEY_Massyo OBS_KEY_MASSYO
XKB_KEY_Menu OBS_KEY_MENU
XKB_KEY_minus OBS_KEY_MINUS
XKB_KEY_Mode_switch OBS_KEY_MODE_SWITCH
XKB_KEY_mu OBS_KEY_MU
XKB_KEY_Muhenkan OBS_KEY_MUHENKAN
XKB_KEY_MultipleCandidate OBS_KEY_MULTIPLECANDIDATE
XKB_KEY_multiply OBS_KEY_MULTIPLY
XKB_KEY_Multi_key OBS_KEY_MULTI_KEY
XKB_KEY_N OBS_KEY_N
XKB_KEY_n OBS_KEY_N
XKB_KEY_nobreakspace OBS_KEY_NOBREAKSPACE
XKB_KEY_notsign OBS_KEY_NOTSIGN
XKB_KEY_Ntilde OBS_KEY_NTILDE
XKB_KEY_ntilde OBS_KEY_NTILDE
XKB_KEY_numbersign OBS_KEY_NUMBERSIGN
XKB_KEY_O OBS_KEY_O
XKB_KEY_o OBS_KEY_O
XKB_KEY_Oacute OBS_KEY_OACUTE
XKB_KEY_oacute OBS_KEY_OACUTE
XKB_KEY_Ocircumflex OBS_KEY_OCIRCUMFLEX
XKB_KEY_ocircumflex OBS_KEY_OCIRCUMFLEX
XKB_KEY_Odiaeresis OBS_KEY_ODIAERESIS
XKB_KEY_odiaeresis OBS_KEY_ODIAERESIS
XKB_KEY_Ograve OBS_KEY_OGRAVE
XKB_KEY_ograve OBS_KEY_OGRAVE
XKB_KEY_onehalf OBS_KEY_ONEHALF
XKB_KEY_onequarter OBS_KEY_ONEQUARTER
XKB_KEY_onesuperior OBS_KEY_ONESUPERIOR
XKB_KEY_Ooblique OBS_KEY_OOBLIQUE
XKB_KEY_ooblique OBS_KEY_OOBLIQUE
XKB_KEY_ordfeminine OBS_KEY_ORDFEMININE
XKB_KEY_Otilde OBS_KEY_OTILDE
XKB_KEY_otilde OBS_KEY_OTILDE
XKB_KEY_P OBS_KEY_P
XKB_KEY_p OBS_KEY_P
XKB_KEY_paragraph OBS_KEY_PARAGRAPH
XKB_KEY_parenleft OBS_KEY_PARENLEFT
XKB_KEY_parenright OBS_KEY_PARENRIGHT
XKB_KEY_Pause OBS_KEY_PAUSE
XKB_KEY_percent OBS_KEY_PERCENT
XKB_KEY_period OBS_KEY_PERIOD
XKB_KEY_periodcentered OBS_KEY_PERIODCENTERED
XKB_KEY_plus OBS_KEY_PLUS
XKB_KEY_plusminus OBS_KEY_PLUSMINUS
XKB_KEY_PreviousCandidate OBS_KEY_PREVIOUSCANDIDATE
XKB_KEY_Print OBS_KEY_PRINT
XKB_KEY_Q OBS_KEY_Q
XKB_KEY_q OBS_KEY_Q
XKB_KEY_question OBS_KEY_QUESTION
XKB_KEY_questiondown OBS_KEY_QUESTIONDOWN
XKB_KEY_quotedbl OBS_KEY_QUOTEDBL
XKB_KEY_quoteleft OBS_KEY_QUOTELEFT
XKB_KEY_R OBS_KEY_R
XKB_KEY_r OBS_KEY_R
XKB_KEY_Redo OBS_KEY_REDO
XKB_KEY_registered OBS_KEY_REGISTERED
XKB_KEY_Return OBS_KEY_RETURN
XKB_KEY_Right OBS_KEY_RIGHT
XKB_KEY_Romaji OBS_KEY_ROMAJI
XKB_KEY_S OBS_KEY_S
XKB_KEY_s OBS_KEY_S
XKB_KEY_section OBS_KEY_SECTION
XKB_KEY_Select OBS_KEY_SELECT
XKB_KEY_semicolon OBS_KEY_SEMICOLON
XKB_KEY_SingleCandidate OBS_KEY_SINGLECANDIDATE
XKB_KEY_slash OBS_KEY_SLASH
XKB_KEY_space OBS_KEY_SPACE
XKB_KEY_ssharp OBS_KEY_SSHARP
XKB_KEY_sterling OBS_KEY_STERLING
XKB_KEY_T OBS_KEY_T
XKB_KEY_t OBS_KEY_T
XKB_KEY_Tab OBS_KEY_TAB
XKB_KEY_Thorn OBS_KEY_THORN
XKB_KEY_thorn OBS_KEY_THORN
XKB_KEY_threequarters OBS_KEY_THREEQUARTERS
XKB_KEY_threesuperior OBS_KEY_THREESUPERIOR
XKB_KEY_Touroku OBS_KEY_TOUROKU
XKB_KEY_twosuperior OBS_KEY_TWOSUPERIOR
XKB_KEY_U OBS_KEY_U
XKB_KEY_u OBS_KEY_U
XKB_KEY_Uacute OBS_KEY_UACUTE
XKB_KEY_uacute OBS_KEY_UACUTE
XKB_KEY_Ucircumflex OBS_KEY_UCIRCUMFLEX
XKB_KEY_ucircumflex OBS_KEY_UCIRCUMFLEX
XKB_KEY_Udiaeresis OBS_KEY_UDIAERESIS
XKB_KEY_udiaeresis OBS_KEY_UDIAERESIS
XKB_KEY_Ugrave OBS_KEY_UGRAVE
XKB_KEY_ugrave OBS_KEY_UGRAVE
XKB_KEY_underscore OBS_KEY_UNDERSCORE
XKB_KEY_Undo OBS_KEY_UNDO
XKB_KEY_Up OBS_KEY_UP
XKB_KEY_V OBS_KEY_V
XKB_KEY_v OBS_KEY_V
XKB_KEY_W OBS_KEY_W
XKB_KEY_w OBS_KEY_W
XKB_KEY_X OBS_KEY_X
XKB_KEY_x OBS_KEY_X
XKB_KEY_Y OBS_KEY_Y
XKB_KEY_y OBS_KEY_Y
XKB_KEY_Yacute OBS_KEY_YACUTE
XKB_KEY_yacute OBS_KEY_YACUTE
XKB_KEY_Ydiaeresis OBS_KEY_YDIAERESIS
XKB_KEY_ydiaeresis OBS_KEY_YDIAERESIS
XKB_KEY_yen OBS_KEY_YEN
XKB_KEY_Z OBS_KEY_Z
XKB_KEY_z OBS_KEY_Z
XKB_KEY_Zenkaku OBS_KEY_ZENKAKU
XKB_KEY_Zenkaku_Hankaku OBS_KEY_ZENKAKU_HANKAKU
XKB_KEY_Page_Up OBS_KEY_PAGEUP
XKB_KEY_Page_Down OBS_KEY_PAGEDOWN
XKB_KEY_KP_Equal OBS_KEY_NUMEQUAL
XKB_KEY_KP_Multiply OBS_KEY_NUMASTERISK
XKB_KEY_KP_Add OBS_KEY_NUMPLUS
XKB_KEY_KP_Separator OBS_KEY_NUMCOMMA
XKB_KEY_KP_Subtract OBS_KEY_NUMMINUS
XKB_KEY_KP_Decimal OBS_KEY_NUMPERIOD
XKB_KEY_KP_Divide OBS_KEY_NUMSLASH
XKB_KEY_KP_Enter OBS_KEY_ENTER
XKB_KEY_KP_0 OBS_KEY_NUM0
XKB_KEY_KP_1 OBS_KEY_NUM1
XKB_KEY_KP_2 OBS_KEY_NUM2
XKB_KEY_KP_3 OBS_KEY_NUM3
XKB_KEY_KP_4 OBS_KEY_NUM4
XKB_KEY_KP_5 OBS_KEY_NUM5
XKB_KEY_KP_6 OBS_KEY_NUM6
XKB_KEY_KP_7 OBS_KEY_NUM7
XKB_KEY_KP_8 OBS_KEY_NUM8
XKB_KEY_KP_9 OBS_KEY_NUM9
XKB_KEY_XF86AudioPlay OBS_KEY_VK_MEDIA_PLAY_PAUSE
XKB_KEY_XF86AudioStop OBS_KEY_VK_MEDIA_STOP
XKB_KEY_XF86AudioPrev OBS_KEY_VK_MEDIA_PREV_TRACK
XKB_KEY_XF86AudioNext OBS_KEY_VK_MEDIA_NEXT_TRACK
XKB_KEY_XF86AudioMute OBS_KEY_VK_VOLUME_MUTE
XKB_KEY_XF86AudioRaiseVolume OBS_KEY_VK_VOLUME_DOWN
XKB_KEY_XF86AudioLowerVolume OBS_KEY_VK_VOLUME_UP
```

### 6.2 Table B — `key_to_virtual_key(obs_key_t key) -> int`

Table B is the **functional inverse of Table A with a deterministic tie-break**: for an OBS key `k`
let `cands = { s : Table A maps s to k }`.

- `|cands| == 1` → return that keysym.
- `|cands| == 2` (always a pair where one candidate's name — the part after the `XKB_KEY_` prefix — is
  the all-lowercase form of the other's) → return the candidate whose name is **not** all-lowercase
  (e.g. `XKB_KEY_A`, `XKB_KEY_Aacute`, `XKB_KEY_Ooblique`), **except** the two all-caps aliases:
  `OBS_KEY_ETH -> XKB_KEY_ETH` (Table A candidates `XKB_KEY_Eth`, `XKB_KEY_eth`) and
  `OBS_KEY_THORN -> XKB_KEY_THORN` (candidates `XKB_KEY_Thorn`, `XKB_KEY_thorn`).
- `|cands| == 0` → return `0`.

Consequences: `OBS_KEY_NONE` returns `0` (no Table A row maps to it); the 26 letter pairs (A–Z) and 29
accented pairs each return the capitalized form (e.g. `OBS_KEY_A -> XKB_KEY_A`, `OBS_KEY_AACUTE -> XKB_KEY_Aacute`, `OBS_KEY_OOBLIQUE -> XKB_KEY_Ooblique`); the two all-caps aliases are handled by the
exception above (`OBS_KEY_ETH -> XKB_KEY_ETH`, `OBS_KEY_THORN -> XKB_KEY_THORN` — the tie-break alone
would return `XKB_KEY_Eth`/`XKB_KEY_Thorn`). 57 two-candidate keys in total; Table B has 275 rows
(332 − 57 lowercase drops = 275).

Worked examples (both directions): `XF86AudioMute -> OBS_KEY_VK_VOLUME_MUTE -> XF86AudioMute`;
`XF86AudioRaiseVolume -> OBS_KEY_VK_VOLUME_DOWN -> XF86AudioRaiseVolume` (the volume swap, Q-5);
`KP_Enter -> OBS_KEY_ENTER -> KP_Enter`; `BackTab -> OBS_KEY_BACKTAB -> BackTab`;
`OBS_KEY_A -> XKB_KEY_A` (and `XKB_KEY_a` also maps to `OBS_KEY_A` in Table A, but Table B returns the
uppercase form).

## 7. Concurrency

All listeners run on the Wayland event-loop thread (the same thread the compositor dispatches on; the
frontend owns it). `rebuild_keymap_data` mutates both tables under no lock of its own — it only ever runs
from the `keymap`/`modifiers` listener events, i.e. serialized on that thread. The hotkey core's polling
thread reads **none** of this state (`is_pressed` is a constant, R09); `key_to_str`/`key_to_virtual_key`
are called from the frontend (UI thread) — a benign race on the tables is possible in the reference (a
layout switch mid-string); the port MAY add a lock, the observable behaviour must not change.

## 8. Reference defects and quirks

- **Q-1 (QUIRK)** `key_to_str` for letter/symbol keys renders the **shift-level-0** symbol, so the display
  is lower-case ("a") where the other platforms show capitals. The reference comment acknowledges it.
  Required: keep the lower-case rendering (it is what Wayland users see and what saved hotkey strings
  carry).
- **Q-2 (QUIRK)** F keys bypass the translation mechanism (R13) — a user translation for F1 set via
  S-034-R33 is ignored on Wayland, while every R12a key honours it. Required: keep.
- **Q-3 (QUIRK/limitation)** `is_pressed` is a constant `false`: hotkey *capture* works (the frontend
  forwards focused key events), but out-of-focus polling never matches on Wayland — the platform cannot
  deliver unfocused input by design. Required: keep (do not try to fix with a global-shortcut mechanism).
- **Q-4 (QUIRK)** `free` leaks the bound `wl_seat`/`wl_keyboard` references (no `wl_keyboard_release`, no
  `wl_seat_release`, no listener removal) and `global_remove` never unbinds a removed seat. With one
  hotkey platform per process the leak is bounded; required: keep the object lifetime as-is (the port MAY
  release them without changing observable behaviour).
- **Q-5 (QUIRK)** The XF86 volume keys are **swapped** in *both* tables: `XF86AudioRaiseVolume -> OBS_KEY_VK_VOLUME_DOWN` and `XF86AudioLowerVolume -> OBS_KEY_VK_VOLUME_UP` (Table A); Table B is the
  exact inverse of that swap (`VK_VOLUME_DOWN -> XF86AudioRaiseVolume`, `VK_VOLUME_UP -> XF86AudioLowerVolume`). The pair is self-consistent (round-trips hold) but inverted relative to the key
  semantics; a physical volume-up key produces `VK_VOLUME_DOWN`. Required: reproduce the swap exactly —
  saved hotkey names and re-binding must match the reference.
- **D-1 (DEFECT)** (a) `init` does not check `display` for NULL: with the nix display unset,
  `wl_display_get_registry(NULL)` is undefined (crash in the reference). Required: the port MUST fail
  init (or log + no-op) instead of crashing. (b) On a `keymap` event whose text fails to parse, the old
  keymap/state are already unref'd before the NULL new keymap is installed; the subsequent
  `rebuild_keymap_data` then iterates a NULL keymap and the subsequent `modifiers` events update a NULL
  state. Whether the reference then stays inert or crashes depends on whether xkbcommon's entry
  points (`xkb_keymap_key_for_each` on a NULL keymap, `xkb_state_new`/`xkb_state_update_mask` on a
  NULL keymap/state) NULL-guard: they are **assumed** to do so — a documented assumption, not verified
  against the xkbcommon source (not available on this machine; §11.2). If the assumption holds the
  reference outcome is **zeroed tables, inert platform, no crash, until the next successful keymap
  event**; if it does not, the reference crashes on an unparseable keymap. Required (unchanged either
  way): the port MUST guard the rebuild and the mask update on a live keymap/state, so the port
  delivers the inert outcome without relying on the binding's NULL tolerance.
- **D-2 (DEFECT, latent)** The first-wins guard in R12 (`if (!plat->obs_to_key[obs_key])`) treats
  keycode `0` as "unmapped"; xkbcommon keycodes start at 8 (`XKB_KEYCODE_MIN`), so a real keycode never
  collides. Required: keep the guard; the port MAY use an explicit option instead.
- **Q-6 (QUIRK)** `obs_to_key` is declared `xkb_keysym_t [OBS_KEY_LAST_VALUE]` but stores **keycodes**
  (`xkb_keycode_t`); the types are both `uint32_t` in the reference. The port SHOULD type it honestly.

## 9. Implementation notes (non-normative)

- Rust: one struct behind the S-058 vtable (`Box<dyn`-less — a concrete `WaylandHotkeys` implementing the
  vtable trait), `wayland-client` for the protocol, `xkbcommon` crate for keymaps. The two tables are
  `static [OBS_KEY; N]` / generated `const` arrays (P4-32.7 generates them from the C build, so a typo in
  §6 is caught by the vectors).
- `xkb_keymap_new_from_string` on the mmap'd buffer: pass the buffer by value; unmap before parsing in the
  reference? No — the reference parses **while mapped** and unmaps afterwards; keep the order (the keymap
  is fully copied into xkbcommon's own storage during the call).
- `xkb_state_update_mask` (signature `(state, mods_depressed, mods_latched, mods_locked, mods_effective, group, group_lock)`) is called with `0, 0, group` for its last three parameters
  (`mods_effective` = 0, `group` = 0, `group_lock` = the event's `group`); the layout used for the
  keymap tables is the event's `group`, which `current_layout` tracks.
- Do not add a `wl_compositor`/surface binding: the reference never creates a surface; key events are
  simply not consumed (R06).

## 10. Conformance coverage

| Rule(s)               | Script                                                                                                                                                                                                                     |
| --------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| R01–R08, R09, R14–R15 | none yet (needs a Wayland compositor; CI has none)                                                                                                                                                                         |
| R16, Table A, Table B | `keymap-wayland-*` vectors — **scheduled, P4-32.7** (generated from the C build: every Table A row, the Table B tie-breaks incl. ETH/THORN and the Q-5 volume swap, `key_to_str` representatives for the R10–R13 branches) |

The vectors run against the static tables only (pure lookup, no compositor needed); the listener
machinery (R02–R08) is verified by the P4-32.2 smoke ("connect and log compositor") on a real Wayland
session.

## 11. Open questions

1. `wl_seat` version negotiation caps at 7 "at time of writing" (33.0.1). If the port targets newer
   libwayland, keeping the cap is behaviour-safe (the protocol is additive); confirm at port time.
1. The D-1b port contract (inert, zeroed tables, no crash after a failed parse) does **not** depend
   on whether xkbcommon's entry points NULL-guard — the port guards the rebuild/mask update itself
   and keeps the same outcome either way. The reference-side inert outcome rests on the D-1b
   assumption (xkbcommon source not available on this machine; if the guards are absent the reference
   crashes on an unparseable keymap).
1. Whether a real compositor ever sends a `keymap` event with `size == 0` (the reference mmaps a 0-byte
   region, which succeeds on Linux, and then parses an empty string — parse failure, D-1b). Unverified
   against a live compositor; the D-1b contract covers it either way.
