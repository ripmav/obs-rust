//! obs-cplatform: the C ABI forwarders of the `libobs/util/platform.c`
//! surface the `obs-ffi` bridges import (P1-07.4) — the link-time
//! contract between the bridges and whichever build provides the symbols.
//!
//! A dedicated, dependency-free crate on purpose (CI fix round 3):
//! only `obs-ffi` depends on it, so the forwarders' objects are linked
//! into exactly the builds that resolve the C symbols — the obs-ffi
//! staticlib (`--features c-swap`), the conformance runner builds and
//! production — and into NO other crate's test binary. The MSVC backend
//! does not dead-strip unreferenced `#[no_mangle]` functions the way the
//! ELF backends do (the house documented this at
//! `crates/obs-ffi/src/abi_bpm.rs`'s test stand-ins), so with the
//! forwarders inside `obs-util` the MSVC `windows-latest` CI job failed
//! to link the obs-util/obs-math test binaries (LNK2019 on the five C
//! externs; GNU ld stripped them on Linux). The forwarders must stay
//! OUTSIDE `obs-ffi` — rustc binds an `extern` reference to a
//! `#[no_mangle]` definition of the SAME crate at codegen time, so an
//! `obs-ffi`-local forwarder would bind to `abi_platform_c`'s export and
//! bypass the conformance runner's strong models (ODD L106).
//!
//! Why forwarders: the `obs-ffi` staticlib
//! exports the `platform.c` symbols itself (`abi_platform_c` — the swap
//! set), and **rustc binds an `extern` reference whose symbol matches a
//! `#[no_mangle]`/`#[export_name]` definition of the crate being compiled
//! to that definition at codegen time** (verified against the generated
//! objects: the bound call never reaches the final link — it does not
//! matter where the extern was declared). A direct import of e.g.
//! `os_nstime_to_timespec` from an obs-ffi bridge would therefore always
//! run the staticlib's Rust implementation, bypassing the conformance
//! runner's strong models (the helpers area's wall-clock / VFS fakes, the
//! obsdata stubs' file reader/writer, `gen/stubs.c`'s `fopen`) —
//! `helpers/bpm-av1` and the file-updater traces caught it (ODD L106).
//!
//! The `#[no_mangle]` forwarders below break the match: their symbol
//! names (`obs_ffi_platc_*`) are not in the obs-ffi crate's no_mangle
//! set, so the bridges' calls to them stay unresolved in the obs-ffi
//! objects; the forwarders' own calls to the C symbols stay unresolved in
//! THIS crate's objects (obs-util defines no such `no_mangle` symbol);
//! the final link resolves both — the runner's model where one is linked,
//! the staticlib's `abi_platform_c` exports in the `platform/` swap build
//! and production. (The `bmalloc_c`/`obs_data_*_c` local imports keep
//! their form on purpose: those implementations are authoritative
//! everywhere — no runner model.)
//!
//! The FFI-primitive signatures (no crate types) keep every importer's
//! call sites cast-free beyond the pointer casts it already does.
//!
//! No tests of its own: the crate holds no logic — the forwarders are
//! link-time contracts (the `docs/tests/abi-platform-c.md` linkage
//! contract; the conformance runs pin them end-to-end).

use std::os::raw::{c_char, c_int, c_void};

// SAFETY-level note: declarations only — the `unsafe` contract of each
// symbol is the C reference's (`platform.h` / `platform.c`). The `_c`
// suffix keeps them apart from the forwarder names (and this crate defines
// no `no_mangle` symbol of a C name here — nothing binds).
unsafe extern "C" {
    /// `platform.c` — nstime -> wall-clock timespec (NULL storage -> NULL).
    fn os_nstime_to_timespec(timestamp: u64, storage: *mut c_void) -> *mut c_void;
    /// `platform.c` — `fopen` with the platform contract.
    fn os_fopen(path: *const c_char, mode: *const c_char) -> *mut c_void;
    /// `platform.c` — read the whole file (BOM-stripped); the C reference
    /// always returns 0 (D-3), the callers ignore the return.
    fn os_fread_utf8(file: *mut c_void, pstr: *mut *mut c_char) -> usize;
    /// `platform.c` — quick read (bmalloc'd NUL-terminated string, NULL on
    /// failure).
    fn os_quick_read_utf8_file(path: *const c_char) -> *mut c_char;
    /// `platform.c` — quick write (`marker` prepends the BOM).
    fn os_quick_write_utf8_file(
        path: *const c_char,
        data: *const c_char,
        len: usize,
        marker: bool,
    ) -> bool;
    // P1-06.2/.3: the platform-nix.c file-API names the `abi_file_updater`
    // bridge imports (the helpers area links strong VFS fakes for them —
    // the same forwarder contract as the platform.c names above; ODD
    // L106/L107).
    /// `platform-nix.c` — mkdir (MKDIR_* codes).
    fn os_mkdir(path: *const c_char) -> c_int;
    /// `platform-nix.c` — rmdir.
    fn os_rmdir(path: *const c_char) -> c_int;
    /// `platform-nix.c` — copy file.
    fn os_copyfile(input: *const c_char, output: *const c_char) -> c_int;
    /// `platform-nix.c` — unlink.
    fn os_unlink(path: *const c_char) -> c_int;
    /// `platform-nix.c` — rename.
    fn os_rename(from: *const c_char, to: *const c_char) -> c_int;
}

/// Forwarder: `os_nstime_to_timespec` (the bridges pass their `repr(C)`
/// timespec mirror as `void*`).
///
/// # Safety
///
/// The C symbol's contract: `storage` is live storage or NULL; the
/// forwarded call carries it through unchanged.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_ffi_platc_nstime_to_timespec(
    timestamp: u64,
    storage: *mut c_void,
) -> *mut c_void {
    // SAFETY: the C symbol's contract — live storage or NULL.
    unsafe { os_nstime_to_timespec(timestamp, storage) }
}

/// Forwarder: `os_fopen` (the `cf_lexer` include path).
///
/// # Safety
///
/// The C symbol's contract: `path`/`mode` are live NUL-terminated C
/// strings.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_ffi_platc_fopen(
    path: *const c_char,
    mode: *const c_char,
) -> *mut c_void {
    // SAFETY: the C symbol's contract — live NUL-terminated strings.
    unsafe { os_fopen(path, mode) }
}

/// Forwarder: `os_fread_utf8` (the `cf_lexer` include path).
///
/// # Safety
///
/// The C symbol's contract: `file` is a live FILE handle, `pstr` valid
/// out storage.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_ffi_platc_fread_utf8(
    file: *mut c_void,
    pstr: *mut *mut c_char,
) -> usize {
    // SAFETY: the C symbol's contract — live FILE handle + out storage.
    unsafe { os_fread_utf8(file, pstr) }
}

/// Forwarder: `os_quick_read_utf8_file`.
///
/// # Safety
///
/// The C symbol's contract: `path` is a live NUL-terminated C string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_ffi_platc_quick_read_utf8_file(path: *const c_char) -> *mut c_char {
    // SAFETY: the C symbol's contract — live NUL-terminated path.
    unsafe { os_quick_read_utf8_file(path) }
}

/// Forwarder: `os_quick_write_utf8_file`.
///
/// # Safety
///
/// The C symbol's contract: `path`/`data` are live NUL-terminated C
/// strings; `len` bytes of `data` are readable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_ffi_platc_quick_write_utf8_file(
    path: *const c_char,
    data: *const c_char,
    len: usize,
    marker: bool,
) -> bool {
    // SAFETY: the C symbol's contract — live NUL-terminated path/data,
    // `len` bytes of data.
    unsafe { os_quick_write_utf8_file(path, data, len, marker) }
}

/// Forwarder: `os_mkdir` (platform-nix.c; P1-06.2/.3 — the helpers
/// area's file-updater bridge imports it through here so its strong VFS
/// fake wins in the helpers swap build; ODD L106).
///
/// # Safety
///
/// The C symbol's contract: `path` is a live NUL-terminated C string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_ffi_platn_mkdir(path: *const c_char) -> c_int {
    // SAFETY: the C symbol's contract — live NUL-terminated path.
    unsafe { os_mkdir(path) }
}

/// Forwarder: `os_rmdir` (platform-nix.c; P1-06.2/.3).
///
/// # Safety
///
/// The C symbol's contract: `path` is a live NUL-terminated C string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_ffi_platn_rmdir(path: *const c_char) -> c_int {
    // SAFETY: the C symbol's contract — live NUL-terminated path.
    unsafe { os_rmdir(path) }
}

/// Forwarder: `os_copyfile` (platform-nix.c; P1-06.2/.3).
///
/// # Safety
///
/// The C symbol's contract: both paths are live NUL-terminated C strings.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_ffi_platn_copyfile(
    input: *const c_char,
    output: *const c_char,
) -> c_int {
    // SAFETY: the C symbol's contract — live NUL-terminated paths.
    unsafe { os_copyfile(input, output) }
}

/// Forwarder: `os_unlink` (platform-nix.c; P1-06.2/.3).
///
/// # Safety
///
/// The C symbol's contract: `path` is a live NUL-terminated C string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_ffi_platn_unlink(path: *const c_char) -> c_int {
    // SAFETY: the C symbol's contract — live NUL-terminated path.
    unsafe { os_unlink(path) }
}

/// Forwarder: `os_rename` (platform-nix.c; P1-06.2/.3).
///
/// # Safety
///
/// The C symbol's contract: both paths are live NUL-terminated C strings.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_ffi_platn_rename(from: *const c_char, to: *const c_char) -> c_int {
    // SAFETY: the C symbol's contract — live NUL-terminated paths.
    unsafe { os_rename(from, to) }
}
