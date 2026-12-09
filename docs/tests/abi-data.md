# abi_data (S-014, P1-25.6) — test matrix

Test files: `crates/obs-ffi/src/abi_data.rs`
Issue: P1-25.6 (WP-43 apply recipe, the obs-data bridge — the last full-bridge wall item)

C-ABI bridge for the full `libobs/obs-data.c` in `crates/obs-ffi` (S-014),
over the `crates/obs-data` port. All **156 EXPORT symbols** of
`libobs/obs-data.h` are exported (`#[unsafe(no_mangle)]`, cbindgen header
diff 539/539). The C handles are opaque in both builds; three box families
(`CData`/`CArr`/`CItem`, `#[repr(C)]`) carry the **refcount mirror at
offset 0** — the crate `Rc` strong count mirrored into the C-visible
refcount field the conformance runner's `refs`/`a_refs`/`item_refs` read
(S-014 §5.1: `get_obj` returns a new ref, setters take their own ref) —
with one crate `Rc` clone per outstanding C handle. Six registries resolve
a C handle back to its box (box-address keyed plus `Rc`-identity keyed for
handle dedup), and `sync_mirrors()` refreshes every registered box after
each exported call. C-owned (`bstrdup`) string/json/name slots implement
the per-attribute pointer-stability law (a getter pointer is stable until
the value changes). The bridge is thin routing — every semantic stays in
`crates/obs-data` (S-014 §4–§6, incl. the D1/D3/D4/D6 defect fixes); the C
logs the crate cannot emit (it has no logger) are `blog`ged from the bridge
(the `create_from_json` parse error, the `create_from_json_file_safe`
backup warning, the `os_quick_write_utf8_file_safe` stage errors). The one
function-pointer parameter (`obs_data_array_enum`) is
`Option<unsafe extern "C" fn(..)>` (`DataEnumFn`, the P1-27.6 **F-2**
release rule). The 108 family functions are written out explicitly, not
macro-generated (cbindgen does not expand macros — the header-diff gate
catches macro-emitted exports as missing).

| Area                                                                                                                                                                                                                     | Pinned by test                                                                | Conformance vector                                                             |
| ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ | ----------------------------------------------------------------------------- | ------------------------------------------------------------------------------ |
| **lifecycle + refcount mirror (S-014 §5.1)**                                                                                                                                                                             |                                                                               |                                                                                |
| create/release/addref/newref; the offset-0 refcount mirror equals the crate `Rc` count; handle identity (`same`) and dedup; a released handle is a registry miss, no fault                                               | `handle_identity_and_refcount_mirror`                                         | `obsdata/04-refcounts`                                                         |
| **pointer stability (S-014 string law)**                                                                                                                                                                                 |                                                                               |                                                                                |
| a string getter returns the same C-owned address while the value is unchanged, refreshed (old freed) after a `set_*`; per-layer slots independent; NULL/missing → the empty string                                       | `string_slot_stability`                                                       | `obsdata/02-layers`, `obsdata/08-item-api`                                     |
| **JSON byte-identity (P1-24.3 contract)**                                                                                                                                                                                |                                                                               |                                                                                |
| `get_json`/`get_json_pretty`/`save_json*` byte-identical to C through the C surface, incl. the invalid-UTF-8 `bad` object (Q5 omission) and the shortest-real double spelling                                            | `json_byte_identity_via_c_surface`                                            | `obsdata/12-json-write`, `obsdata/13-json-pretty`, `obsdata/19-roundtrip`      |
| parse + file round trip: invalid JSON/UTF-8 rejected as C rejects (jansson parity), BOM file stripped, the safe loader's backup-consume + log sequence                                                                   | `json_parse_and_file_roundtrip`                                               | `obsdata/15-json-read`, `obsdata/16-json-read-errors`, `obsdata/17-json-files` |
| R70: the parse-failure log carries jansson's line + text — `Failed reading json string (1): string or '}' expected near 'this'`, the NULL text's `(-1): wrong arguments`, and the same line from `create_from_json_file` | `json_parse_error_logs_jansson_line_and_text`                                 | `modservice/13-module-metadata`, `obsdata/16-json-read-errors`                 |
| **enum callback (F-2)**                                                                                                                                                                                                  |                                                                               |                                                                                |
| `obs_data_apply`'s callback fires per item, identity preserved, no net refcount change; the `Option<fn>` param survives release                                                                                          | `enum_callback_identity_and_no_net_refs`                                      | `obsdata/06-apply-clear-erase`, `obsdata/07-iteration`                         |
| **NULL / missing defense**                                                                                                                                                                                               |                                                                               |                                                                                |
| NULL handles/names/array → the documented defensive results (the C reference would deref/crash); the `18-null-name-crash` crash class normalized                                                                         | `null_and_missing_defense`                                                    | `obsdata/16-json-read-errors`, `obsdata/18-null-name-crash`                    |
| **item lifecycle + growth (S-014 Q1, D4)**                                                                                                                                                                               |                                                                               |                                                                                |
| item handles survive growth (D4); Q1 — growth moves an item to the end; item has/unset across the three layers                                                                                                           | `item_lifecycle_and_growth`                                                   | `obsdata/03-order-growth`, `obsdata/08-item-api`                               |
| the item getters read the **effective** value (user→default→autoselect), not the user layer only — the real port bug the swap gate caught (crate regression)                                                             | `item_getters_read_the_effective_value` (crate, `crates/obs-data/src/api.rs`) | `obsdata/08-item-api`                                                          |
| **frames-per-second (S-014 R65–R66)**                                                                                                                                                                                    |                                                                               |                                                                                |
| fps round trip + the option string (the `option` out-pointer's Unset survival)                                                                                                                                           | `fps_roundtrip_and_option`                                                    | `obsdata/11-frames-per-second`                                                 |
| the caller's fps preset survives the missing-member cases (C parity — the bridge seeds the out from the C struct and writes it back, so a missing member never zeroes it)                                                | `fps_missing_member_keeps_caller_preset`                                      | `obsdata/11-frames-per-second`                                                 |
| **bug review round 1 (byte-exact names, vec3 w-lane)**                                                                                                                                                                   |                                                                               |                                                                                |
| the three vec3 getters write only x/y/z on success (the caller's `w` lane survives) and nothing on a missing member (the whole out-param survives — the fps pattern)                                                     | `vec3_w_lane_parity`                                                          | `obsdata/10-vec-quat`                                                          |
| names are byte strings end to end (S-014 §4.1/§9): an item stored under an invalid-UTF-8 name is gettable, present, findable by `item_byname` and erasable (the old lossy lookups made it unreachable/unerasable)        | `non_utf8_name_roundtrip`                                                     | `obsdata/12-json-write` (the byte-exact `k\xff` dump name)                     |
| **full surface**                                                                                                                                                                                                         |                                                                               |                                                                                |
| all 156 exports present with the C signatures (opaque handles as `void *`, the two enums as plain ints, `DataEnumFn` as a C fn-pointer typedef)                                                                          | — (cbindgen header diff)                                                      | header diff 539/539 (`test/conformance/cbindgen-header-diff.py`)               |
| the whole S-014 script surface in swap mode: the 20 vectors byte-identical against the C reference                                                                                                                       | — (the swap build)                                                            | `obsdata/01` … `obsdata/20`                                                    |

**Documented local-only diffs — `obsdata/01`, `12`, `15`, `19` (check mode).**
The host jansson (2.14) prints doubles in the older longest-round-trip
spelling (`-2.9` → `-2.8999999999999999`, `0.1` →
`0.10000000000000001`, `5e-324` → `4.9406564584124654e-324`); the vectors
were generated from CI C (jansson 2.15.1, shortest-real). The **C side**
diverges from the vectors locally — the bridge matches the authoritative CI
vectors (the swap vectors pass byte-identically; the direct C-vs-bridge
probe differs only on those double lines). The pinned x86_64 CI is
authoritative; this is the documented aarch64 host-jansson artifact
(`test/conformance/ci-areas.txt`).
