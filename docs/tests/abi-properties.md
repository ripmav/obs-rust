# abi_properties (S-015, P1-27.6) — test matrix

Test files: `crates/obs-ffi/src/abi_properties.rs`
Issue: P1-27.6 (WP-43 apply-recipe tail, the properties bridge)

C-ABI bridge for the full `libobs/obs-properties.c` in `crates/obs-ffi`
(S-015), over the `crates/obs-properties` port. All **109 EXPORT
symbols** of `libobs/obs-properties.h` are exported
(`#[unsafe(no_mangle)]` + `#[export_name]`-free, cbindgen header diff
351/351). The C handle value is the crate `Rc` identity
(`ObsProperties::as_ptr` / `ObsProperty::as_ptr`); two global
`Mutex<Option<HashMap<…>>>` registries map identity → bridge boxes
(`CContainer` / `CProp`) that hold the crate `Rc`/`RcRef` keep-alive,
the C-owned description/long-description/suffix/URL string copies, the
item arrays, and the C callback slots. C strings are bridge-owned
`bstrdup_bytes` duplicates refreshed by the setters. Callbacks: the
C fn pointers are stored in the `CProp` slots; the crate side gets
Rust trampolines that resolve the stored C callback by property
identity (`obs_property_modified` passes the top-most container,
`obs_properties_apply_settings` the applied container, the button
click the context `data`). **Toolchain finding (rustc 1.99.1):** a
NULL passed into an exported `extern "C" fn` fn-pointer parameter is an
invalid value — the null check gets miscompiled away in the release
staticlib (the v1→clear→v2 sequence suppressed v2); the four callback
parameter aliases are `Option<unsafe extern "C" fn(…)>` (the house
`ConfirmCallback` pattern of `abi_file_updater`), which cbindgen
renders as plain C function-pointer typedefs (header gate unchanged).

| Area                                                                                                                                                                                                                                                                                                                                                                                                         | Pinned by test                                          | Conformance vector                                               |
| ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ | ------------------------------------------------------- | ---------------------------------------------------------------- |
| **lifecycle + identity**                                                                                                                                                                                                                                                                                                                                                                                     |                                                         |                                                                  |
| container/property C handle = crate `Rc` identity; `obs_properties_get`/`first`/`next` return the identity C stores; `obs_property_next` writes the next property's identity (regression: the box address once leaked into the out slot)                                                                                                                                                                     | `lifecycle_identity_and_strings`                        | `props/01-container-basics`, `props/03-lookup-duplicates-remove` |
| C-owned name/description strings are stable bridge duplicates (same pointer across calls until refreshed by the setter)                                                                                                                                                                                                                                                                                      | `lifecycle_identity_and_strings`                        | `props/19-string-ownership`                                      |
| **duplicate handling (S-015 Q-1)**                                                                                                                                                                                                                                                                                                                                                                           |                                                         |                                                                  |
| duplicate `add_*` of a direct child refused + `blog` warning (C `check_property_duplicate`); a same-named property in a nested group is allowed                                                                                                                                                                                                                                                              | `duplicate_add_refused_with_log`                        | `props/03-lookup-duplicates-remove`                              |
| **group pointers + cycles (S-015 Q-2)**                                                                                                                                                                                                                                                                                                                                                                      |                                                         |                                                                  |
| `obs_property_group_content` / `obs_properties_get_parent` return the adopted child / the parent container; top container's parent NULL; a cycle-forming `add_group` returns NULL (silent)                                                                                                                                                                                                                   | `group_parent_and_content_pointers`                     | `props/14-groups`, `props/15-group-rejections`                   |
| **destruction + param callbacks**                                                                                                                                                                                                                                                                                                                                                                            |                                                         |                                                                  |
| `obs_properties_destroy` runs the param destroy callback once, in container-destruction order (groups destroyed with their parent, children with their content)                                                                                                                                                                                                                                              | `destroy_order_param_callbacks`                         | `props/02-param-and-destroy-order`                               |
| removing a group property destroys its content container (the child's param callback runs)                                                                                                                                                                                                                                                                                                                   | `remove_group_destroys_content`                         | `props/16-group-remove`                                          |
| **modified callbacks v1/v2 (S-015 Q-5)**                                                                                                                                                                                                                                                                                                                                                                     |                                                         |                                                                  |
| v1 beats v2 when both are set; `obs_property_modified` passes the top-most container + the settings; `obs_properties_apply_settings` passes the applied container and runs the collected callbacks in reverse collection order; the button click passes the context `data` (NULL context → NULL data)                                                                                                        | `modified_callbacks_v1_v2_and_apply`                    | `props/17-modified-callbacks`, `props/18-apply-settings`         |
| **NULL-clear regression (toolchain finding)**                                                                                                                                                                                                                                                                                                                                                                |                                                         |                                                                  |
| `set_modified_callback(prop, NULL)` clears v1 so a later v2 runs — the sequence that the rustc 1.99.1 null-fn-pointer miscompilation broke in the release staticlib (release-profile run + the `props/17` swap script)                                                                                                                                                                                       | `v2_runs_after_v1_cleared_with_null`                    | `props/17-modified-callbacks` (swap mode)                        |
| **pointer stability across mutations (S-015 §3.3, bug review round 1)**                                                                                                                                                                                                                                                                                                                                      |                                                         |                                                                  |
| the `const char *` of an untouched list item / frame-rate option keeps its allocation across add/insert of other items and is freed only by its own remove/clear (address equality asserted — the sharp form; regression: a mutation used to drain + re-store every stored string, dangling the untouched items' pointers)                                                                                   | `mutation_keeps_untouched_string_allocations`           | `props/08-list-string`, `props/13-frame-rate` (swap mode)        |
| **all S-015 §5 property kinds through the ABI**                                                                                                                                                                                                                                                                                                                                                              |                                                         |                                                                  |
| bool/int/float(+slider)/text(+types, suffixes, word wrap)/path(+type, filters)/list (string/int/float/bool, disabled items, ranges)/editable list/font/color/frame rate(+ranges, options)/button(+url, types)/group — reachable via the ABI in **rust mode** (the trace plugin's `get_properties` runs them through the Rust bridge; the trace is byte-identical to the C build and to the committed golden) | the `test/abi-host` trace pair (P1-27.5 harness, P0-15) | `traces/trace.golden` (88 property trace lines)                  |
| **full C-parity surface**                                                                                                                                                                                                                                                                                                                                                                                    |                                                         |                                                                  |
| every export byte-identical to the C reference (swap mode links the staticlib in place of `obs-properties.c`; obs-data.c joined the swap set with P1-25.6)                                                                                                                                                                                                                                                   | conformance swap run                                    | `props/` 25/25                                                   |

## Verification (2026-12-07, aarch64, rustc 1.99.1)

- `cargo test -p obs-ffi --features c-swap --lib` 60/60 (8 bridge tests
  above + the 52 pre-existing c-swap unit tests); the pointer-stability
  regression test also passes `--release` (the miscompilation profile).
- `test/conformance/run.sh check props` 25/25; `run.sh swap props`
  25/25 (the 3 swap-mode bugs found by the vectors — `obs_property_next`
  identity, `obs_property_path_type` default 2/DIRECTORY,
  `obs_property_list_item_bool` BOOL format check — fixed in the
  bridge).
- Every `ci-areas.txt` area run locally in both modes: green apart from
  the documented local-only failures (aarch64: `helpers/u128-defect-div0`
  host-dependent SIGFPE UB, `lexer/03-strref-cmp`, `platform/06-utf8-encode`,
  `obsdata/01-scalars` jansson spelling; `helpers/` + `utilrest/`
  additionally need system headers absent on this host).
- `test/abi-host` c + rust builds: traces byte-identical to each other
  and to `traces/trace.golden`.
- cbindgen header diff 351/351 (the gate grew with the 109
  obs-properties.h declarations; the enum-as-uint32 + fn-pointer
  typedef normalisation is in `cbindgen-header-diff.py`).
- `cargo fmt --all --check` / `cargo clippy --workspace --all-targets -- -D warnings` / `cargo nextest run --workspace` (691) /
  `mdformat --check . --exclude '.okf/**'` clean.
- Both OBS_ENABLE_RUST patches regenerated (`regen-rust-patch.sh obs-properties`), md5-identical, `obs-properties.c` genex-excluded.
