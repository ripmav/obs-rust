# abi_config (S-007, P1-09.5) — test matrix

Test files: `crates/obs-ffi/src/abi_config.rs`
Issue: P1-09.5 (WP-43 apply recipe, the config-file bridge)

C-ABI bridge for the full `libobs/util/config-file.c` in `crates/obs-ffi`
(S-007), over the `crates/obs-util` config port. All **32 EXPORT symbols**
of `libobs/util/config-file.h` are exported (`#[unsafe(no_mangle)]`,
cbindgen header diff 274/274). The C handle is opaque in both builds; the
bridge's `HANDLE_MAP` registry maps the box address back to a `Box<CConfig>`
holding the crate `Config` plus the C-owned string slots that implement the
pointer-stability contract (S-007 R10: a getter pointer is valid until the
value changes, is removed, or the config is closed; R06: section names
stable for the config's life). A `(is_default, section, name)` slot holds
one `bstrdup` copy while the value text is unchanged and refreshes on
change; `config_remove_value` / `config_close` free the slot. The bridge
is thin routing — no save/format/parse semantics are re-implemented in
FFI; the two C error logs the crate cannot emit (it has no logger) are
`blog`ged from the bridge: `config_save_safe` with a NULL/empty
`temp_ext` (`"config_save_safe: invalid temporary extension specified"`)
and a `CONFIG_FILENOTFOUND` (any failure of the temp open — C maps
every `os_fopen` failure there, the crate does the same:
`"config_save_safe: failed to write to <temp>"`); the `CONFIG_ERROR`
ambiguity of the same call (Q-2 empty config — C errors it too via the
glibc `fwrite(buf,0,1,f)=0` quirk and logs it — a failed temp write
after a successful open, and a failed `os_safe_replace`, which are
indistinguishable through the crate's public API) is documented in the
module docs. This surface has no function-pointer parameters (verified
against all 32 declarations), so the P1-27.6 F-2 `Option<fn>` lesson does
not apply.

| Area                                                                                                                                                                                                                                                           | Pinned by test                                       | Conformance vector                                               |
| -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ---------------------------------------------------- | ---------------------------------------------------------------- |
| **lifecycle (S-007 R01–R04, R16)**                                                                                                                                                                                                                             |                                                      |                                                                  |
| `config_create` missing parent → NULL; open/close; NULL out params → `CONFIG_ERROR`; NULL handles → the documented defensive results (the C reference would dereference); a closed (stale) handle is a registry miss, no fault                                 | `create_open_close_and_null_safety`                  | `config/01-parse-basic`, `config/09-open-file`                   |
| R02: EXISTING missing → `CONFIG_FILENOTFOUND` + `*config` = NULL; ALWAYS missing → created empty; R04: a memory config cannot be saved → `CONFIG_ERROR`                                                                                                        | `create_open_close_and_null_safety`                  | `config/09-open-file`                                            |
| **pointer stability (S-007 R06, R09, R10)**                                                                                                                                                                                                                    |                                                      |                                                                  |
| a getter pointer is the same address while the value is unchanged, refreshed after a `set_*` (the old pointer stale from the set call), NULL while missing, freed on removal and close                                                                         | `string_pointer_stability`                           | `config/04-typed-values`, `config/07-remove-and-sections`        |
| R09: `set_default_*` creates the user value when missing; user and default slots are independent (different pointers for the same section/name); R06: section-name pointers stable, adding a section does not move the others, out of range → NULL             | `default_and_section_pointer_stability`              | `config/06-defaults`, `config/07-remove-and-sections`            |
| **save_safe (S-007 R05, Q-2)**                                                                                                                                                                                                                                 |                                                      |                                                                  |
| NULL/empty `temp_ext` → `CONFIG_ERROR` + the exact C error log line (captured through the C R21 handler, the `va_list` signature cannot be defined in Rust); `CONFIG_FILENOTFOUND` → the `"failed to write to <temp>"` log with the crate-`join_ext` temp path | `save_safe_error_logs`                               | `config/08-save-safe-and-files`                                  |
| a read-only target directory (EACCES, not ENOENT) → `CONFIG_FILENOTFOUND` + the `"failed to write to <temp>"` log (bug review round 1, C parity; chmod-based, `#[cfg(unix)]`)                                                                                  | `save_safe_read_only_dir_maps_filenotfound_and_logs` | `config/08-save-safe-and-files`                                  |
| R05 through the bridge: temp written, target → backup, temp → target, temp gone afterwards (the crate's `os_safe_replace` does the renames; the bridge only routes)                                                                                            | `save_safe_routes_through_the_crate`                 | `config/08-save-safe-and-files`                                  |
| **full surface**                                                                                                                                                                                                                                               |                                                      |                                                                  |
| all 32 exports present with the C signatures (opaque `config_t` as `void *`, `enum config_open_type` as a plain int)                                                                                                                                           | — (cbindgen header diff)                             | header diff 274/274 (`test/conformance/cbindgen-header-diff.py`) |
| the whole S-007 script surface in swap mode: the 11 vectors byte-identical against the C reference, with the documented exception below                                                                                                                        | — (the swap build)                                   | `config/01` … `config/11`                                        |

**Documented swap-mode exception — `config/04-typed-values` (S-023 D-2).**
The vector records the C reference's corrupt exponent text (the reference's
`os_dtostr` exponent shortening moves one byte too few: `1e21` → `1e211`,
`0.00001` → `1.0000000000000001e-55`, `1.5e300` →
`1.5000000000000001e3000`). The Rust port writes the spec-required fixed
text (S-023 R40, D-2 fixed); S-007-R08 open question 2 (reproduce the
corrupt text for old-file compatibility, or keep the fixed text) is still
open — P1-09.4 stays open for exactly this class of decision. In swap
mode `run.sh` maps the three reference texts to the fixed texts (and the
two derived `get_double` results); everything else in the vector stays
byte-identical. The rule and its citation live in `run.sh` (the
`out_cmp` special case, alongside the `helpers` crash rule).
