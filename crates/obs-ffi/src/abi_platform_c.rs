//! P1-07.4 (WP-43): the C ABI for `libobs/util/platform.c` — the last
//! WP-43 full-bridge wall item after P1-25.6 (ODD L103). The file enters
//! the swap set (both `OBS_ENABLE_RUST` patches, `run.sh apply_swap`);
//! these exports provide its 30 symbol surface to the rest of libobs.
//!
//! One file per C module (the house pattern) — [`crate::abi_platform`]
//! holds the platform *family*'s other half (the `platform-nix-dbus.c` /
//! `platform-nix-portal.c` sleep-inhibition exports, P1-07.3); `platform.c`
//! is its own C module and gets its own bridge.
//!
//! The ports live in `crates/obs-util` (`os_fs` — the FILE* tier + the
//! quick read/write family, `utf8` — the wide/multibyte conversions,
//! `os_str` — dtostr/strtod + the path-extension scan, `os_time` — nstime
//! (unix; the Windows capture of `os_nstime_to_timespec` lives in this
//! file until the P1-06.3 Windows time port)); the bridge adapts to the C
//! ABI (the `bmalloc` tier for the
//! returned strings, the NULL contracts, the documented defects):
//!
//! - **D-3 (kept):** `os_fread_utf8` always returns 0 (the C reference
//!   never assigns the length — S-023 D-3; the C ABI function MUST return
//!   0, the crate port reports the bytes only).
//! - **D-2 (fixed, the house branch):** `os_dtostr` returns the
//!   spec-required consistent text (S-023 R40 — the reference's exponent
//!   shortening leaves stale tail bytes; the vectors compare the first
//!   `rc` bytes, which are identical — the stale tail is on the
//!   informational `info_dtostr_raw` lines).
//! - **Q-13 (kept):** the quick writers ignore the flush/close results.
//!
//! `os_generate_formatted_filename` is the one export the crate does not
//! own: it reads the C `obs_get_video_info` service (the conformance
//! runner's stub / production libobs — the `abi_bpm` C-service precedent)
//! and the `video-io.h` format-name table; the algorithm itself is the C
//! reference over the crate's `dstr` port. The format-name mapping mirrors
//! the `get_video_format_name` static inline (26 arms; `V210`/`R10l` keep
//! their C spellings, `NONE`/unknown -> `"None"`).
//!
//! `os_stat` is the C reference's Windows-only export (on unix the header
//! `#define`s it to `stat`); the bridge provides it under `cfg(windows)`
//! with the C's `_wstat` + field-by-field copy. The header-diff scope
//! leaves it out (no reference declaration in the Linux scope — the
//! `#ifdef _WIN32` branch), like the other platform-conditional pieces
//! whose Windows half lands with the Windows platform phase.
//!
//! Linkage note (P1-07.4 review finding): the bridges that *call*
//! these names (`abi_bpm`, `abi_cf_lexer`, `abi_data`,
//! `abi_file_updater`) go through the `obs_cplatform::obs_ffi_platc_*`
//! forwarders — NOT local externs: rustc binds an extern reference whose
//! symbol matches a same-crate `#[no_mangle]` definition at codegen time
//! (verified against the generated objects, from any declaration crate),
//! so a direct import would run this crate's Rust implementation and
//! bypass the conformance runner's strong models (the helpers area's
//! wall-clock / VFS fakes, the obsdata stubs' file reader/writer,
//! `gen/stubs.c`'s `fopen`) at the final link — `helpers/bpm-av1` and the
//! file-updater traces caught it. The forwarder symbols
//! (`obs_ffi_platc_*`) are not in this crate's no_mangle set, so the
//! bridges' calls stay unresolved here, and the forwarders' own calls to
//! the C symbols stay unresolved in obs-cplatform (a dependency-free
//! crate only obs-ffi depends on — CI fix round 3: the MSVC backend does
//! not dead-strip unreferenced `#[no_mangle]` functions, so the forwarders
//! must not sit in a crate whose test binaries link them) — the final link
//! resolves
//! both per build: the runner's model where one is linked, these
//! `abi_platform_c` exports in the `platform/` swap build and production.
//! (`bmalloc_c`/`obs_data_*_c` keep their local-import form on purpose:
//! those implementations are authoritative everywhere — no runner model.)

use std::ffi::CStr;
use std::os::raw::{c_char, c_int, c_long, c_void};

use obs_util::dstr::{
    Dstr, dstr_cat, dstr_cat_ch, dstr_cat_dstr, dstr_copy, dstr_copy_dstr, dstr_free,
    dstr_init_copy, dstr_left, dstr_mid_inplace, dstr_replace, dstr_right,
};
use obs_util::os_fs;
use obs_util::os_str;
use obs_util::utf8;
// `os_time` is `cfg(unix)` — the Windows half of `os_nstime_to_timespec`
// is the bridge-local `win_nstime` below (P1-07.4 CI fix round 4).
#[cfg(unix)]
use obs_util::os_time;

use crate::abi_common::bstrdup_bytes;
use crate::{LOG_ERROR, blog};

// The C library / libc surface the bridge needs that the house
// `std::os::raw`-only bridges declare themselves (the obs-ffi crate has
// no `libc` dependency — the `bcrash`/`blog` extern precedent).
unsafe extern "C" {
    /// `time(0)` — the conformance runner overrides it (the executable's
    /// strong symbol wins over libc, as for the C reference).
    fn time(t: *mut i64) -> i64;
    /// `localtime` — the C static-buffer form (the C reference's own call;
    /// glibc/ucrt succeed — a NULL return is unrepresentable there).
    fn localtime(t: *const i64) -> *mut c_void;
    /// `strftime` — the tm argument stays opaque (`*const c_void`: the C
    /// `struct tm *` the runner's libc filled; the bridge never reads it).
    fn strftime(s: *mut c_char, max: usize, format: *const c_char, tm: *const c_void) -> usize;
    /// The video-info service (obs.c / the conformance runner's stub).
    fn obs_get_video_info(ovi: *mut CobsVideoInfo) -> bool;
}

/// `struct timespec` (platform.h) — the bridge mirror (the C `time_t` /
/// `long` pair; the cbindgen alias normalises the C `struct timespec`).
#[repr(C)]
#[derive(Default)]
pub struct Ctimespec {
    tv_sec: i64,
    tv_nsec: c_long,
}

/// The full C `struct obs_video_info` (obs.h) — mirrored in full (the
/// runner's stub writes the whole struct through the pointer).
#[repr(C)]
struct CobsVideoInfo {
    graphics_module: *const c_char,
    fps_num: u32,
    fps_den: u32,
    base_width: u32,
    base_height: u32,
    output_width: u32,
    output_height: u32,
    output_format: c_int,
    adapter: u32,
    gpu_conversion: bool,
    colorspace: c_int,
    range: c_int,
    scale_type: c_int,
}

/// The live C string at `p` (None for NULL — the C callers guard, the
/// bridge stays total like the house pattern).
fn c_cstr(p: *const c_char) -> Option<&'static CStr> {
    if p.is_null() {
        return None;
    }
    // SAFETY: non-NULL (guarded above); a live NUL-terminated C string.
    Some(unsafe { CStr::from_ptr(p) })
}

/// The NUL-terminated view of a C wide string (the u32 code points
/// INCLUDING the terminator — the crate conversion ports scan to the `0`
/// code point, the C contract is a NUL-terminated string).
fn c_wstr(p: *const u32) -> Option<&'static [u32]> {
    if p.is_null() {
        return None;
    }
    // SAFETY: non-NULL (guarded above); the scan stops at the first 0
    // (the C terminator) within the string's storage.
    let len = unsafe { (0..).position(|i| *p.add(i) == 0) }.unwrap_or(0);
    // SAFETY: the scan proved the terminator; the slice includes it.
    Some(unsafe { std::slice::from_raw_parts(p, len + 1) })
}

/// The byte input of a len-based conversion: `len > 0` → exactly `len`
/// raw bytes (an embedded NUL is an ordinary character — C converts by
/// length, P1-07.4 swap gate, vector 08); `len == 0` → the NUL-terminated
/// scan form.
///
/// # Safety
/// `p` is NULL or a live buffer of at least `len` bytes (len == 0: a
/// NUL-terminated C string).
unsafe fn c_input(p: *const c_char, len: usize) -> Option<&'static [u8]> {
    if len > 0 {
        if p.is_null() {
            return None;
        }
        // SAFETY: forwarded contract.
        Some(unsafe { std::slice::from_raw_parts(p.cast::<u8>(), len) })
    } else {
        c_cstr(p).map(CStr::to_bytes_with_nul)
    }
}

/// The wide input of a len-based conversion (same rule as [`c_input`]).
///
/// # Safety
/// `p` is NULL or a live buffer of at least `len` units (len == 0: a
/// NUL-terminated wide string).
unsafe fn c_winput(p: *const u32, len: usize) -> Option<&'static [u32]> {
    if len > 0 {
        if p.is_null() {
            return None;
        }
        // SAFETY: forwarded contract.
        Some(unsafe { std::slice::from_raw_parts(p, len) })
    } else {
        c_wstr(p)
    }
}

/// The byte payload of a `(ptr, len)` C buffer argument (empty for
/// NULL/0 — the C writers guard `len`).
///
/// # Safety
/// `p` is NULL or a live buffer of `len` bytes.
unsafe fn c_data(p: *const c_char, len: usize) -> &'static [u8] {
    if p.is_null() || len == 0 {
        return &[];
    }
    // SAFETY: forwarded contract.
    unsafe { std::slice::from_raw_parts(p.cast::<u8>(), len) }
}

/// The zeroed `Dstr` (the C `{0}` init — the dstr port's fields).
fn dstr_zero() -> Dstr {
    Dstr {
        array: std::ptr::null_mut(),
        len: 0,
        capacity: 0,
    }
}

// ---------------------------------------------------------------------------
// the FILE* tier (platform.c lines 32-213)
// ---------------------------------------------------------------------------

/// C `FILE *os_wfopen(const wchar_t *path, const char *mode)` — the wide
/// path is the C string of `u32` code points (the Linux `wchar_t` shape;
/// the header-diff alias normalises it). NULL -> NULL (the C guard).
///
/// # Safety
/// `path` is NULL or a NUL-terminated wide string; `mode` a valid C string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn os_wfopen(path: *const u32, mode: *const c_char) -> *mut c_void {
    let Some(wide) = c_wstr(path) else {
        return std::ptr::null_mut();
    };
    let Some(mode) = c_cstr(mode) else {
        return std::ptr::null_mut();
    };
    os_fs::os_wfopen(wide, mode)
}

/// C `FILE *os_fopen(const char *path, const char *mode)`. NULL -> NULL.
///
/// # Safety
/// `path`/`mode` are NULL or valid NUL-terminated C strings.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn os_fopen(path: *const c_char, mode: *const c_char) -> *mut c_void {
    let (Some(path), Some(mode)) = (c_cstr(path), c_cstr(mode)) else {
        return std::ptr::null_mut();
    };
    os_fs::os_fopen(path, mode)
}

/// C `int64_t os_fgetsize(FILE *file)`.
///
/// # Safety
/// `file` is a live `FILE *` (the platform API's contract).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn os_fgetsize(file: *mut c_void) -> i64 {
    os_fs::os_fgetsize(file)
}

/// C `int os_fseeki64(FILE *file, int64_t offset, int origin)`.
///
/// # Safety
/// `file` is a live `FILE *`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn os_fseeki64(file: *mut c_void, offset: i64, origin: c_int) -> c_int {
    os_fs::os_fseeki64(file, offset, origin)
}

/// C `int64_t os_ftelli64(FILE *file)`.
///
/// # Safety
/// `file` is a live `FILE *`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn os_ftelli64(file: *mut c_void) -> i64 {
    os_fs::os_ftelli64(file)
}

/// C `size_t os_fread_mbs(FILE *file, char **pstr)` — the whole file
/// converted multibyte -> UTF-8; `*pstr` the `bmalloc`'d result (NULL
/// when the file is empty / the read is short); the return is the
/// converted length (the C `os_mbs_to_utf8_ptr` length).
///
/// # Safety
/// `file` is a live `FILE *`; `pstr` valid out storage.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn os_fread_mbs(file: *mut c_void, pstr: *mut *mut c_char) -> usize {
    // SAFETY: `pstr` is valid out storage (the C contract).
    unsafe { *pstr = std::ptr::null_mut() };
    match os_fs::os_fread_mbs(file) {
        None => 0,
        Some(bytes) => {
            // SAFETY: a fresh bmalloc allocation; the caller frees it with bfree.
            let p = unsafe { bstrdup_bytes(&bytes) };
            // SAFETY: `pstr` is valid out storage.
            unsafe { *pstr = p };
            bytes.len() - 1 // the crate Vec carries the terminator (the C len does not)
        }
    }
}

/// C `size_t os_fread_utf8(FILE *file, char **pstr)` — the whole file,
/// one leading BOM stripped. **D-3: the return is always 0** (the C
/// reference never assigns the length — S-023 D-3; kept on purpose).
///
/// # Safety
/// `file` is a live `FILE *`; `pstr` valid out storage.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn os_fread_utf8(file: *mut c_void, pstr: *mut *mut c_char) -> usize {
    // SAFETY: `pstr` is valid out storage (the C contract).
    unsafe { *pstr = std::ptr::null_mut() };
    if let Some(bytes) = os_fs::os_fread_utf8(file) {
        // SAFETY: a fresh bmalloc allocation; the caller frees it with bfree.
        let p = unsafe { bstrdup_bytes(&bytes) };
        // SAFETY: `pstr` is valid out storage.
        unsafe { *pstr = p };
    }
    0 // D-3
}

/// C `int64_t os_get_file_size(const char *path)` (-1 when unopenable).
///
/// # Safety
/// `path` is NULL or a valid NUL-terminated C string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn os_get_file_size(path: *const c_char) -> i64 {
    let Some(path) = c_cstr(path) else {
        return -1; // C: os_fopen(NULL) -> NULL -> -1
    };
    os_fs::os_get_file_size(path)
}

// ---------------------------------------------------------------------------
// the quick read/write family (platform.c lines 215-327)
// ---------------------------------------------------------------------------

/// C `char *os_quick_read_utf8_file(const char *path)` — the `bmalloc`'d
/// file contents (NULL when unopenable / empty / BOM-only; the caller
/// `bfree`s).
///
/// # Safety
/// `path` is NULL or a valid NUL-terminated C string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn os_quick_read_utf8_file(path: *const c_char) -> *mut c_char {
    let Some(path) = c_cstr(path) else {
        return std::ptr::null_mut();
    };
    // SAFETY: a fresh bmalloc allocation; the caller frees it with bfree.
    match os_fs::os_quick_read_utf8_file(path) {
        None => std::ptr::null_mut(),
        Some(bytes) => {
            // SAFETY: a fresh bmalloc allocation; the caller frees it with bfree.
            unsafe { bstrdup_bytes(&bytes) }
        }
    }
}

/// C `char *os_quick_read_mbs_file(const char *path)` — the multibyte
/// mirror of [`os_quick_read_utf8_file`].
///
/// # Safety
/// `path` is NULL or a valid NUL-terminated C string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn os_quick_read_mbs_file(path: *const c_char) -> *mut c_char {
    let Some(path) = c_cstr(path) else {
        return std::ptr::null_mut();
    };
    // SAFETY: a fresh bmalloc allocation; the caller frees it with bfree.
    match os_fs::os_quick_read_mbs_file(path) {
        None => std::ptr::null_mut(),
        Some(bytes) => {
            // SAFETY: a fresh bmalloc allocation; the caller frees it with bfree.
            unsafe { bstrdup_bytes(&bytes) }
        }
    }
}

/// C `bool os_quick_write_utf8_file(path, str, len, marker)` (S-023 R58;
/// Q-13: the flush/close results are not checked).
///
/// # Safety
/// `path` is NULL or a valid NUL-terminated C string; `str`/`len` a live
/// buffer (`str` for `len` bytes).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn os_quick_write_utf8_file(
    path: *const c_char,
    str_: *const c_char,
    len: usize,
    marker: bool,
) -> bool {
    let Some(path) = c_cstr(path) else {
        return false; // C: os_fopen(NULL) -> NULL -> false
    };
    // SAFETY: `str_`/`len` a live buffer (the platform API's contract).
    let data = unsafe { c_data(str_, len) };
    os_fs::os_quick_write_utf8_file(path, data, marker)
}

/// C `bool os_quick_write_mbs_file(path, str, len)` — the UTF-8 input
/// converted multibyte-first (Q-13: `true` when the open succeeded).
///
/// # Safety
/// `path` is NULL or a valid NUL-terminated C string; `str`/`len` a live
/// buffer (`str` for `len` bytes).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn os_quick_write_mbs_file(
    path: *const c_char,
    str_: *const c_char,
    len: usize,
) -> bool {
    let Some(path) = c_cstr(path) else {
        return false;
    };
    // C: `len == 0` reaches the conversion's scan mode (the whole
    // NUL-terminated string); `len > 0` converts exactly len bytes (the
    // crate's chain truncates at an embedded NUL in the wide step either
    // way — the C `os_wcs_to_mbs_ptr` scans — P1-07.4 swap gate, vector 15).
    let data = if len == 0 {
        c_cstr(str_).map_or(&[][..], CStr::to_bytes_with_nul)
    } else {
        // SAFETY: `str_`/`len` a live buffer (the platform API's contract).
        unsafe { c_data(str_, len) }
    };
    os_fs::os_quick_write_mbs_file(path, data)
}

/// C `bool os_quick_write_utf8_file_safe(path, str, len, marker,
/// temp_ext, backup_ext)` — the temp write + `os_safe_replace` chain
/// (S-023 R60), with the C's two LOG_ERROR lines (the bridge emits the
/// logs the crate cannot — the `abi_config` precedent).
///
/// # Safety
/// `path`/`str` are NULL or valid buffers/C strings (`str` for `len`
/// bytes); `temp_ext`/`backup_ext` NULL or valid NUL-terminated C strings.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn os_quick_write_utf8_file_safe(
    path: *const c_char,
    str_: *const c_char,
    len: usize,
    marker: bool,
    temp_ext: *const c_char,
    backup_ext: *const c_char,
) -> bool {
    // C: `if (!temp_ext || !*temp_ext)` — the invalid-extension log.
    let Some(temp_ext) = c_cstr(temp_ext).filter(|s| !s.is_empty()) else {
        blog(
            LOG_ERROR,
            "os_quick_write_utf8_file_safe: invalid temporary extension specified",
        );
        return false;
    };
    let Some(path) = c_cstr(path) else {
        return false;
    };
    // SAFETY: `str_`/`len` a live buffer (the platform API's contract).
    let data = unsafe { c_data(str_, len) };
    // C: the temp path is `path` + `temp_ext` (a leading `.` when the ext
    // lacks one); the write goes through the C platform API contract (the
    // f3dcaa6 lesson — the runners' providers trace/serve it).
    let Ok(temp) = std::ffi::CString::new(ext_path_bytes(path, temp_ext.to_bytes())) else {
        return false;
    };
    if !os_fs::os_quick_write_utf8_file(&temp, data, marker) {
        blog(
            LOG_ERROR,
            &format!(
                "os_quick_write_utf8_file_safe: failed to write to {}",
                temp.to_string_lossy()
            ),
        );
        return false;
    }
    // C: the backup path only when `backup_ext` is non-empty (the zeroed
    // dstr array reaches `os_safe_replace` as "no backup").
    let backup = c_cstr(backup_ext)
        .filter(|s| !s.is_empty())
        .and_then(|b| std::ffi::CString::new(ext_path_bytes(path, b.to_bytes())).ok());
    let target = path_bytes_to_path(path.to_bytes());
    let temp_path = path_bytes_to_path(temp.to_bytes());
    match backup.as_ref() {
        Some(b) => {
            os_fs::os_safe_replace(&target, &temp_path, Some(&path_bytes_to_path(b.to_bytes())))
                == 0
        }
        None => os_fs::os_safe_replace(&target, &temp_path, None) == 0,
    }
}

/// The `Path` of a NUL-free byte string (the platform encoding; the C
/// byte-string contract — `OsStr::from_encoded_bytes_unchecked`).
fn path_bytes_to_path(bytes: &[u8]) -> std::path::PathBuf {
    // SAFETY: the bytes are a valid NUL-free platform path string (the C
    // byte-string contract); `from_encoded_bytes_unchecked` takes them as
    // the platform's encoding.
    std::path::PathBuf::from(unsafe { std::ffi::OsStr::from_encoded_bytes_unchecked(bytes) })
}

// ---------------------------------------------------------------------------
// the conversion family (platform.c lines 340-517)
// ---------------------------------------------------------------------------

/// C `size_t os_mbs_to_wcs(const char *str, size_t len, wchar_t *dst,
/// size_t dst_size)` — `len` ignored (Q-14); `dst` NULL = sizing. The
/// buffer form fixes D-1 (a too-small buffer is the empty string, never
/// the reference's one-unit overflow — the utf8.rs family's decision).
///
/// # Safety
/// `str` is NULL or a valid NUL-terminated C string; `dst` NULL or valid
/// storage for `dst_size` units.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn os_mbs_to_wcs(
    str_: *const c_char,
    _len: usize,
    dst: *mut u32,
    dst_size: usize,
) -> usize {
    let Some(bytes) = c_cstr(str_).map(CStr::to_bytes_with_nul) else {
        return 0;
    };
    let buf = if dst.is_null() {
        None
    } else {
        // SAFETY: `dst` is `dst_size` units of storage (the C contract).
        Some(unsafe { std::slice::from_raw_parts_mut(dst, dst_size) })
    };
    utf8::os_mbs_to_wcs(bytes, buf)
}

/// C `size_t os_utf8_to_wcs(const char *str, size_t len, wchar_t *dst,
/// size_t dst_size)` — the utf8 mirror (S-023 R18; D-1 fixed).
///
/// # Safety
/// `str` is NULL or a valid C string (`len` bytes when non-zero); `dst`
/// NULL or valid storage for `dst_size` units.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn os_utf8_to_wcs(
    str_: *const c_char,
    len: usize,
    dst: *mut u32,
    dst_size: usize,
) -> usize {
    // SAFETY: the C ABI contract — `str_` is NULL or a valid `len`-byte
    // input (c_input checks both; NULL -> None).
    let Some(bytes) = (unsafe { c_input(str_, len) }) else {
        return 0;
    };
    let buf = if dst.is_null() {
        None
    } else {
        // SAFETY: `dst` is `dst_size` units of storage (the C contract).
        Some(unsafe { std::slice::from_raw_parts_mut(dst, dst_size) })
    };
    utf8::os_utf8_to_wcs(bytes, Some(len), buf)
}

/// C `size_t os_wcs_to_mbs(const wchar_t *str, size_t len, char *dst,
/// size_t dst_size)` — the multibyte mirror (S-023 R22; `len` ignored).
///
/// # Safety
/// `str` is NULL or a valid NUL-terminated wide string; `dst` NULL or
/// valid storage for `dst_size` bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn os_wcs_to_mbs(
    str_: *const u32,
    _len: usize,
    dst: *mut c_char,
    dst_size: usize,
) -> usize {
    let Some(wide) = c_wstr(str_) else {
        return 0;
    };
    let buf = if dst.is_null() {
        None
    } else {
        // SAFETY: `dst` is `dst_size` bytes of storage (the C contract).
        Some(unsafe { std::slice::from_raw_parts_mut(dst.cast::<u8>(), dst_size) })
    };
    utf8::os_wcs_to_mbs(wide, buf)
}

/// C `size_t os_wcs_to_utf8(const wchar_t *str, size_t len, char *dst,
/// size_t dst_size)` — the utf8 mirror (S-023 R19). R15c: the bridge is
/// the C shim for this surface, so the crate's `os_wcs_to_utf8` carries
/// the sign check (a negative `wchar_t` unit -> 0 + empty string, the C
/// x86_64 result the vectors pin).
///
/// # Safety
/// `str` is NULL or a valid NUL-terminated wide string; `dst` NULL or
/// valid storage for `dst_size` bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn os_wcs_to_utf8(
    str_: *const u32,
    len: usize,
    dst: *mut c_char,
    dst_size: usize,
) -> usize {
    // SAFETY: the C ABI contract — `str_` is NULL or a valid `len`-byte
    // input (c_winput checks both; NULL -> None).
    let Some(wide) = (unsafe { c_winput(str_, len) }) else {
        return 0;
    };
    let buf = if dst.is_null() {
        None
    } else {
        // SAFETY: `dst` is `dst_size` bytes of storage (the C contract).
        Some(unsafe { std::slice::from_raw_parts_mut(dst.cast::<u8>(), dst_size) })
    };
    utf8::os_wcs_to_utf8(wide, Some(len), buf)
}

/// C `size_t os_mbs_to_wcs_ptr(const char *str, size_t len, wchar_t
/// **pstr)` — the `bmalloc`'d NUL-terminated wide string (NULL input:
/// `*pstr = NULL`, 0).
///
/// # Safety
/// `str` is NULL or a valid NUL-terminated C string; `pstr` valid out.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn os_mbs_to_wcs_ptr(
    str_: *const c_char,
    _len: usize,
    pstr: *mut *mut u32,
) -> usize {
    let Some(bytes) = c_cstr(str_).map(CStr::to_bytes_with_nul) else {
        // SAFETY: `pstr` is valid out storage (the C contract).
        unsafe { *pstr = std::ptr::null_mut() };
        return 0;
    };
    wide_ptr(utf8::os_mbs_to_wcs_ptr(bytes), pstr)
}

/// C `size_t os_utf8_to_wcs_ptr(const char *str, size_t len, wchar_t
/// **pstr)`.
///
/// # Safety
/// `str` is NULL or a valid NUL-terminated C string (`len` bytes when
/// non-zero); `pstr` valid out.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn os_utf8_to_wcs_ptr(
    str_: *const c_char,
    len: usize,
    pstr: *mut *mut u32,
) -> usize {
    // SAFETY: the C ABI contract — `str_` is NULL or a valid `len`-byte
    // input (c_input checks both; NULL -> None).
    let Some(bytes) = (unsafe { c_input(str_, len) }) else {
        // SAFETY: `pstr` is valid out storage (the C contract).
        unsafe { *pstr = std::ptr::null_mut() };
        return 0;
    };
    wide_ptr(utf8::os_utf8_to_wcs_ptr(bytes, Some(len)), pstr)
}

/// C `size_t os_wcs_to_mbs_ptr(const wchar_t *str, size_t len, char
/// **pstr)`.
///
/// # Safety
/// `str` is NULL or a valid NUL-terminated wide string; `pstr` valid out.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn os_wcs_to_mbs_ptr(
    str_: *const u32,
    _len: usize,
    pstr: *mut *mut c_char,
) -> usize {
    let Some(wide) = c_wstr(str_) else {
        // SAFETY: `pstr` is valid out storage (the C contract).
        unsafe { *pstr = std::ptr::null_mut() };
        return 0;
    };
    byte_ptr(utf8::os_wcs_to_mbs_ptr(wide), pstr)
}

/// C `size_t os_wcs_to_utf8_ptr(const wchar_t *str, size_t len, char
/// **pstr)`. R15c: see `os_wcs_to_utf8` — the crate's
/// `os_wcs_to_utf8_ptr` carries the sign check (a negative `wchar_t`
/// unit -> 0 + the 1-unit empty string, the C x86_64 result).
///
/// # Safety
/// `str` is NULL or a valid NUL-terminated wide string; `pstr` valid out.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn os_wcs_to_utf8_ptr(
    str_: *const u32,
    len: usize,
    pstr: *mut *mut c_char,
) -> usize {
    // SAFETY: the C ABI contract — `str_` is NULL or a valid `len`-byte
    // input (c_winput checks both; NULL -> None).
    let Some(wide) = (unsafe { c_winput(str_, len) }) else {
        // SAFETY: `pstr` is valid out storage (the C contract).
        unsafe { *pstr = std::ptr::null_mut() };
        return 0;
    };
    byte_ptr(utf8::os_wcs_to_utf8_ptr(wide, Some(len)), pstr)
}

/// C `size_t os_utf8_to_mbs_ptr(const char *str, size_t len, char
/// **pstr)` (S-023 R21 — utf8 -> wide -> mbs).
///
/// # Safety
/// `str` is NULL or a valid NUL-terminated C string; `pstr` valid out.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn os_utf8_to_mbs_ptr(
    str_: *const c_char,
    len: usize,
    pstr: *mut *mut c_char,
) -> usize {
    // SAFETY: the C ABI contract — `str_` is NULL or a valid `len`-byte
    // input (c_input checks both; NULL -> None).
    let Some(bytes) = (unsafe { c_input(str_, len) }) else {
        // SAFETY: `pstr` is valid out storage (the C contract).
        unsafe { *pstr = std::ptr::null_mut() };
        return 0;
    };
    byte_ptr(utf8::os_utf8_to_mbs_ptr(bytes, Some(len)), pstr)
}

/// C `size_t os_mbs_to_utf8_ptr(const char *str, size_t len, char
/// **pstr)` (S-023 R21 mirror — mbs -> wide -> utf8; `len` ignored
/// end-to-end, Q-14).
///
/// # Safety
/// `str` is NULL or a valid NUL-terminated C string; `pstr` valid out.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn os_mbs_to_utf8_ptr(
    str_: *const c_char,
    _len: usize,
    pstr: *mut *mut c_char,
) -> usize {
    let Some(bytes) = c_cstr(str_).map(CStr::to_bytes_with_nul) else {
        // SAFETY: `pstr` is valid out storage (the C contract).
        unsafe { *pstr = std::ptr::null_mut() };
        return 0;
    };
    byte_ptr(utf8::os_mbs_to_utf8_ptr(bytes, None), pstr)
}

// ---------------------------------------------------------------------------
// the number helpers (platform.c lines 554-613)
// ---------------------------------------------------------------------------

/// C `double os_strtod(const char *str)` — the 63-character truncation +
/// C-locale `strtod` semantics (S-023 R41). NULL -> 0.0 (the C reference
/// dereferences it — untested territory, the bridge stays total).
///
/// # Safety
/// `str` is NULL or a valid NUL-terminated C string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn os_strtod(str_: *const c_char) -> f64 {
    match c_cstr(str_) {
        None => 0.0,
        Some(text) => {
            // The C `strtod` reads raw bytes; the port takes `&str` — the
            // lossy conversion only differs on invalid UTF-8, where both
            // stop parsing at the same place (garbage ends the number).
            os_str::os_strtod(&text.to_string_lossy())
        }
    }
}

/// C `int os_dtostr(double value, char *dst, size_t size)` — the D-2-fixed
/// text with the C's fit rule (S-023 R40; `-1` when it does not fit).
///
/// # Safety
/// `dst` is NULL or `size` bytes of storage.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn os_dtostr(value: f64, dst: *mut c_char, size: usize) -> c_int {
    let Some(text) = os_str::os_dtostr_c(value, size) else {
        return -1;
    };
    if dst.is_null() {
        return -1; // the C would write through NULL; untested territory
    }
    // SAFETY: `text.len() < size` (the fit rule) — the bytes + terminator
    // fit; `dst` is `size` bytes of storage.
    unsafe {
        std::ptr::copy_nonoverlapping(text.as_ptr().cast::<c_char>(), dst, text.len());
        *dst.add(text.len()) = 0;
    }
    text.len() as c_int
}

// ---------------------------------------------------------------------------
// the directory / path helpers (platform.c lines 638-664)
// ---------------------------------------------------------------------------

/// C `int os_mkdirs(const char *dir)` (S-023 R71; D-4: the C reference
/// dereferences a NULL/empty path — the port returns `MKDIR_ERROR`).
///
/// # Safety
/// `dir` is NULL or a valid NUL-terminated C string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn os_mkdirs(dir: *const c_char) -> c_int {
    let Some(dir) = c_cstr(dir) else {
        return os_fs::MKDIR_ERROR;
    };
    os_fs::os_mkdirs(dir)
}

/// C `const char *os_get_path_extension(const char *path)` — the pointer
/// into the input at the extension dot (NULL when none: a separator stops
/// the scan first, both separators count).
///
/// # Safety
/// `path` is a valid NUL-terminated C string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn os_get_path_extension(path: *const c_char) -> *const c_char {
    let Some(bytes) = c_cstr(path).map(CStr::to_bytes) else {
        return std::ptr::null();
    };
    match os_str::os_get_path_extension(bytes) {
        Some(off) => {
            // SAFETY: `off` is within the input string (the scan proved it);
            // the result points into the caller's buffer (the C contract).
            unsafe { path.add(off) }
        }
        None => std::ptr::null(),
    }
}

// ---------------------------------------------------------------------------
// the formatted file name (platform.c lines 665-799)
// ---------------------------------------------------------------------------

/// The C `valid_string` (a string with at least one non-space character).
fn valid_string(s: &[u8]) -> bool {
    s.iter().any(|&b| b != b' ')
}

/// The C `replace_text(str, pos, len, new_text)`: splice `new_text` over
/// `str[pos..pos+len]`.
fn replace_text(str_: &mut Dstr, pos: usize, len: usize, new_text: &[u8]) {
    let mut front = dstr_zero();
    let mut back = dstr_zero();
    dstr_left(&mut front, str_, pos);
    dstr_right(&mut back, str_, pos + len);
    dstr_copy_dstr(str_, &front);
    dstr_cat(str_, new_text);
    dstr_cat_dstr(str_, &back);
    dstr_free(&mut front);
    dstr_free(&mut back);
}

/// The C `erase_ch(str, pos)`: remove the character at `pos`.
fn erase_ch(str_: &mut Dstr, pos: usize) {
    let mut new_str = dstr_zero();
    dstr_left(&mut new_str, str_, pos);
    // SAFETY: `str_.array` is the NUL-terminated dstr buffer; the slice
    // runs from `pos + 1` to the terminator (the C `str->array + pos + 1`
    // strlen form).
    let tail = unsafe {
        let start = str_.array.add(pos + 1);
        let mut end = start;
        while *end != 0 {
            end = end.add(1);
        }
        std::slice::from_raw_parts(start, end.offset_from(start) as usize)
    };
    dstr_cat(&mut new_str, tail);
    dstr_free(str_);
    *str_ = new_str;
}

/// The `get_video_format_name` static inline (video-io.h): the C spelling
/// per format value (the `video_format` enumerator values, P2-01.1);
/// `NONE`/unknown -> `"None"` (the C switch's fall-through).
fn video_format_name(format: c_int) -> &'static str {
    match format {
        1 => "I420",
        2 => "NV12",
        12 => "I422",
        19 => "I210",
        3 => "YVYU",
        4 => "YUY2",
        5 => "UYVY",
        6 => "RGBA",
        7 => "BGRA",
        8 => "BGRX",
        10 => "I444",
        20 => "I412",
        9 => "Y800",
        11 => "BGR3",
        13 => "I40A",
        14 => "I42A",
        15 => "YUVA",
        21 => "YA2L",
        16 => "AYUV",
        17 => "I010",
        18 => "P010",
        22 => "P216",
        23 => "P416",
        24 => "v210",
        25 => "R10l",
        _ => "None",
    }
}

/// C `char *os_generate_formatted_filename(const char *extension, bool
/// space, const char *format)` — the token expansion (`%CCYY` & co via
/// `strftime`, `%FPS`/`%CRES`/`%ORES`/`%VF` from the video info, `%s` the
/// epoch seconds), the space->`_` rule, the extension append and the 255
/// truncation (S-023; the C reference verbatim over the crate's `dstr`).
/// The result is the dstr's own (S-001 allocator — `bfree`able) buffer.
///
/// # Safety
/// `extension`/`format` are NULL or valid NUL-terminated C strings.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn os_generate_formatted_filename(
    extension: *const c_char,
    space: bool,
    format: *const c_char,
) -> *mut c_char {
    // The C reads the clock + the video info unguarded (the conformance
    // runner overrides `time()` — the ELF interposition reaches the Rust
    // FFI call exactly like the C call — and stubs `obs_get_video_info`).
    // SAFETY: NULL is valid `time_t` storage (the C reference's own call).
    let now: i64 = unsafe { time(std::ptr::null_mut()) };
    // SAFETY: `now` is valid `time_t` storage for the call; glibc/ucrt
    // `localtime` succeeds (the C reference dereferences the result
    // unguarded either way). The zeroed fallback keeps the call total;
    // its bytes are never a real tm (unreachable — documented).
    let zero_tm = [0u8; 96];
    let cur_time = {
        // SAFETY: forwarded contract; the returned pointer is the C static
        // buffer (opaque to the bridge — `strftime` reads it).
        let p = unsafe { localtime(&now) };
        if p.is_null() {
            zero_tm.as_ptr().cast::<c_void>()
        } else {
            p
        }
    };

    let mut ovi = CobsVideoInfo {
        graphics_module: std::ptr::null(),
        fps_num: 0,
        fps_den: 0,
        base_width: 0,
        base_height: 0,
        output_width: 0,
        output_height: 0,
        output_format: 0,
        adapter: 0,
        gpu_conversion: false,
        colorspace: 0,
        range: 0,
        scale_type: 0,
    };
    // SAFETY: `ovi` is full `struct obs_video_info` storage; the service
    // (the runner stub / libobs) fills it.
    unsafe { obs_get_video_info(&mut ovi) };

    // The C's 23-entry spec table (strftime form -> expansion form; an
    // empty expansion means "strftime the token itself"). The entries are
    // NUL-terminated byte strings — `strftime` reads its format to the
    // NUL, and a Rust `&str` carries no terminator (the C table's string
    // literals do).
    const SPEC: &[(&[u8], &[u8])] = &[
        (b"%CCYY\0", b"%Y\0"),
        (b"%YY\0", b"%y\0"),
        (b"%MM\0", b"%m\0"),
        (b"%DD\0", b"%d\0"),
        (b"%hh\0", b"%H\0"),
        (b"%mm\0", b"%M\0"),
        (b"%ss\0", b"%S\0"),
        (b"%%\0", b"%%\0"),
        (b"%a\0", b""),
        (b"%A\0", b""),
        (b"%b\0", b""),
        (b"%B\0", b""),
        (b"%d\0", b""),
        (b"%H\0", b""),
        (b"%I\0", b""),
        (b"%m\0", b""),
        (b"%M\0", b""),
        (b"%p\0", b""),
        (b"%S\0", b""),
        (b"%y\0", b""),
        (b"%Y\0", b""),
        (b"%z\0", b""),
        (b"%Z\0", b""),
    ];

    let mut sf = dstr_zero();
    let fmt_bytes = c_cstr(format).map_or(&[][..], CStr::to_bytes);
    dstr_init_copy(&mut sf, fmt_bytes);
    let mut convert = [0u8; 128];
    let mut c = dstr_zero();
    let mut pos = 0usize;

    // The C's `convert` flag helpers: `convert[0]` is the "filled" flag,
    // `strlen(convert)` the payload length.
    macro_rules! fill_convert {
        ($text:expr) => {{
            let t: &[u8] = $text;
            let n = t.len().min(127);
            convert[..n].copy_from_slice(&t[..n]);
            convert[n] = 0;
        }};
    }

    while pos < sf.len {
        // SAFETY: `sf.array` is the NUL-terminated dstr buffer; the slice
        // runs from `pos` to the terminator (the C `sf.array + pos` form).
        let cmp = unsafe {
            let start = sf.array.add(pos);
            let mut end = start;
            while *end != 0 {
                end = end.add(1);
            }
            std::slice::from_raw_parts(start, end.offset_from(start) as usize)
        };
        for (token, expansion) in SPEC {
            if convert[0] != 0 {
                break;
            }
            let token_with_nul = token;
            let token = &token[..token.len() - 1]; // strip the terminator
            if cmp.starts_with(token) {
                let len = token.len();
                // SAFETY: `convert` is 128 bytes of storage; `strftime`
                // writes at most 127 + the terminator (the C's own buffer
                // and size); `cur_time` is the C tm the libc filled; the
                // format is the NUL-terminated table entry.
                let n = unsafe {
                    strftime(
                        convert.as_mut_ptr().cast(),
                        128,
                        if expansion.is_empty() {
                            token_with_nul.as_ptr().cast()
                        } else {
                            expansion.as_ptr().cast()
                        },
                        cur_time,
                    )
                };
                let n = n.min(127);
                // SAFETY: the bytes `strftime` wrote are NUL-terminated.
                let out = unsafe { std::slice::from_raw_parts(convert.as_ptr(), n) };
                dstr_copy(&mut c, out);
                if c.len != 0 && valid_string(out) {
                    replace_text(&mut sf, pos, len, out);
                }
            }
        }

        if convert[0] == 0 {
            if cmp.starts_with(b"%FPS") {
                let text = if ovi.fps_den <= 1 {
                    format!("{}", ovi.fps_num)
                } else {
                    let fps = ovi.fps_num as f64 / ovi.fps_den as f64;
                    format!("{fps:.2}")
                };
                replace_text(&mut sf, pos, 4, text.as_bytes());
                fill_convert!(text.as_bytes());
            } else if cmp.starts_with(b"%CRES") {
                let text = format!("{}x{}", ovi.base_width, ovi.base_height);
                replace_text(&mut sf, pos, 5, text.as_bytes());
                fill_convert!(text.as_bytes());
            } else if cmp.starts_with(b"%ORES") {
                let text = format!("{}x{}", ovi.output_width, ovi.output_height);
                replace_text(&mut sf, pos, 5, text.as_bytes());
                fill_convert!(text.as_bytes());
            } else if cmp.starts_with(b"%VF") {
                let text = video_format_name(ovi.output_format);
                replace_text(&mut sf, pos, 3, text.as_bytes());
                fill_convert!(text.as_bytes());
            } else if cmp.starts_with(b"%s") {
                let text = format!("{now}");
                replace_text(&mut sf, pos, 2, text.as_bytes());
                fill_convert!(text.as_bytes());
            }
        }

        if convert[0] != 0 {
            pos += convert.iter().position(|&b| b == 0).unwrap_or(128);
            convert[0] = 0;
        } else {
            // SAFETY: `pos < sf.len` (the loop condition); the dstr buffer is
            // NUL-terminated within it.
            if unsafe { *sf.array.add(pos) } == b'%' {
                erase_ch(&mut sf, pos);
            } else {
                pos += 1;
            }
        }
    }

    if !space {
        dstr_replace(&mut sf, b" ", b"_");
    }

    if let Some(ext) = c_cstr(extension).filter(|s| !s.is_empty()) {
        dstr_cat_ch(&mut sf, b'.');
        dstr_cat(&mut sf, ext.to_bytes());
    }

    dstr_free(&mut c);

    if sf.len > 255 {
        dstr_mid_inplace(&mut sf, 0, 255);
    }

    // The C returns `sf.array` and the caller owns it (it `bfree`s the
    // buffer like any S-001 allocation) — the Dstr Drop must not free it
    // (the C dstr is not freed here either).
    let array = sf.array;
    std::mem::forget(sf);
    array as *mut c_char
}

// ---------------------------------------------------------------------------
// the timespec helper (platform.c lines 800-846)
// ---------------------------------------------------------------------------

/// The Windows half of `os_nstime_to_timespec` (P1-07.4 CI fix round 4):
/// the crate's `os_time` port is `cfg(unix)` — the Windows clock/sleep
/// family is P1-06.3 (deferred to the Windows phase, ODD L106). This is
/// the minimal Windows capture for THIS export only: the same
/// once-captured base pair as `os_time.rs` — the wall clock via
/// `GetSystemTimePreciseAsFileTime` (what MSVC's `timespec_get(TIME_UTC)`,
/// the C reference's capture, uses on Windows) paired with the monotonic
/// base in the C's Windows `os_gettime_ns` domain (`QueryPerformanceCounter`
/// * 1e9 / frequency, platform-windows.c) — and the same offset arithmetic
/// as `os_time::os_nstime_to_timespec` (kept verbatim, including the
/// strict `> 1e9` normalisation — D-7). When P1-06.3 lands, this
/// collapses back into `os_time`.
#[cfg(windows)]
mod win_nstime {
    /// FILETIME — 100 ns units since 1601-01-01 UTC (the WinAPI shape).
    #[repr(C)]
    #[derive(Default)]
    struct FILETIME {
        dw_low_date_time: u32,
        dw_high_date_time: u32,
    }

    /// 1601-01-01 -> 1970-01-01 in 100 ns units (134774 days).
    const FILETIME_1601_TO_UNIX_100NS: u64 = 116_444_736_000_000_000;

    // kernel32 (in the default MSVC link set — the house direct-declaration
    // class, like the bridge's `_wstat64` block).
    unsafe extern "system" {
        /// The wall clock of the C reference's `timespec_get(TIME_UTC)`.
        fn GetSystemTimePreciseAsFileTime(lp_file_time: *mut FILETIME);
        fn QueryPerformanceFrequency(lp_performance_frequency: *mut i64) -> i32;
        fn QueryPerformanceCounter(lp_performance_counter: *mut i64) -> i32;
    }

    /// The once-captured `(wall_sec, wall_nsec, mono_base_ns)` — the C's
    /// `pthread_once` state is the `OnceLock` (the os_time.rs pattern).
    static CAPTURED: std::sync::OnceLock<Option<(i64, i64, u64)>> = std::sync::OnceLock::new();

    fn capture() -> Option<(i64, i64, u64)> {
        let mut ft = FILETIME::default();
        // SAFETY: `ft` is plain C storage; the call overwrites it.
        unsafe { GetSystemTimePreciseAsFileTime(&mut ft) };
        let filetime_100ns =
            (u64::from(ft.dw_high_date_time) << 32) | u64::from(ft.dw_low_date_time);
        let unix_100ns = filetime_100ns.checked_sub(FILETIME_1601_TO_UNIX_100NS)?;
        let sec = (unix_100ns / 10_000_000) as i64;
        let nsec = ((unix_100ns % 10_000_000) * 100) as i64;
        let mut freq: i64 = 0;
        let mut counter: i64 = 0;
        // SAFETY: `freq` is live out storage.
        if unsafe { QueryPerformanceFrequency(&mut freq) } == 0 || freq <= 0 {
            return None;
        }
        // SAFETY: `counter` is live out storage.
        if unsafe { QueryPerformanceCounter(&mut counter) } == 0 {
            return None;
        }
        // u128 intermediate — the C `util_mul_div64` 128-bit-safe form.
        let base_ns = ((counter as u64) as u128 * 1_000_000_000 / (freq as u64) as u128) as u64;
        Some((sec, nsec, base_ns))
    }

    /// The `os_time.rs` conversion — the same arithmetic, verbatim (keep
    /// in sync until P1-06.3 moves this into `os_time`).
    pub fn os_nstime_to_timespec(timestamp: u64) -> Option<(i64, i64)> {
        let captured = *CAPTURED.get_or_init(capture);
        let (mut sec, mut nsec, base_ns) = captured?;
        const NANOS_PER_SEC: i64 = 1_000_000_000;
        if timestamp >= base_ns {
            let offset = timestamp - base_ns;
            nsec += (offset % NANOS_PER_SEC as u64) as i64;
            sec += (offset / NANOS_PER_SEC as u64) as i64;
        } else {
            let offset = base_ns - timestamp;
            let nsec_offset = (offset % NANOS_PER_SEC as u64) as i64;
            let sec_offset = (offset / NANOS_PER_SEC as u64) as i64;
            if nsec_offset > nsec {
                sec -= 1;
                nsec += NANOS_PER_SEC;
            }
            nsec -= nsec_offset;
            sec -= sec_offset;
        }
        if nsec > NANOS_PER_SEC {
            nsec -= NANOS_PER_SEC;
            sec += 1;
        }
        Some((sec, nsec))
    }
}

/// C `struct timespec *os_nstime_to_timespec(uint64_t timestamp, struct
/// timespec *storage)` — the monotonic->wall-clock conversion (S-023
/// R102; the once-captured base + the C's normalisation, kept verbatim
/// including the strict `> 1e9` check). NULL storage -> NULL (the C
/// captures the base first — no observable side effect, the bridge
/// short-circuits; documented). The capture is `os_time` on unix, the
/// bridge-local `win_nstime` on Windows (P1-06.3 deferral — see the
/// module).
///
/// # Safety
/// `storage` is NULL or valid `struct timespec` out storage.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn os_nstime_to_timespec(
    timestamp: u64,
    storage: *mut Ctimespec,
) -> *mut Ctimespec {
    if storage.is_null() {
        return std::ptr::null_mut();
    }
    #[cfg(unix)]
    let converted = os_time::os_nstime_to_timespec(timestamp);
    #[cfg(windows)]
    let converted = win_nstime::os_nstime_to_timespec(timestamp);
    let Some((sec, nsec)) = converted else {
        return std::ptr::null_mut(); // C: `!ts_valid` -> NULL
    };
    // SAFETY: `storage` is valid out storage (checked above).
    unsafe {
        (*storage).tv_sec = sec;
        (*storage).tv_nsec = nsec as c_long;
    }
    storage
}

// ---------------------------------------------------------------------------
// os_stat (Windows-only in the C reference; the unix header #defines it to
// `stat` — the header-diff scope leaves it out, see the module doc)
// ---------------------------------------------------------------------------

/// MSVC `struct __stat64` (what `struct _stat` / `struct stat` map to on
/// Win64 — the C reference's `_wstat` result and the caller's `struct stat`
/// share the layout; the copy is field-by-field like the C).
#[cfg(windows)]
#[repr(C)]
#[derive(Default)]
struct Stat64 {
    st_dev: i32,
    st_ino: u16,
    st_mode: u16,
    st_nlink: i16,
    st_uid: i16,
    st_gid: i16,
    st_rdev: i32,
    st_size: i64,
    st_atime: i64,
    st_mtime: i64,
    st_ctime: i64,
}

/// C `int os_stat(const char *file, struct stat *st)` (Windows-only: the
/// UTF-8 path converts to wide, `_wstat`, then the 11-field copy. The
/// conversion is the C reference's `MultiByteToWideChar(CP_UTF8)` result
/// — proper UTF-16 surrogate pairs for astral code points, not the C
/// reference's latent `dst_size` overflow — capped at 512 UTF-16 *units*
/// with -1 on overflow; on Win64 the C `_wstat` resolves to the
/// `_wstat64` symbol).
///
/// # Safety
/// `file` is NULL or a valid NUL-terminated C string; `st` NULL or valid
/// `struct stat` storage.
#[cfg(windows)]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn os_stat(file: *const c_char, st: *mut Stat64) -> c_int {
    let Some(bytes) = c_cstr(file).map(CStr::to_bytes) else {
        return -1;
    };
    let mut wbuf = [0u32; 512];
    // SAFETY: `wbuf` is 512 units of storage (the C `wchar_t w_file[512]`).
    let size = utf8::os_utf8_to_wcs(bytes, None, Some(&mut wbuf));
    if size == 0 {
        return -1;
    }
    // The C `wchar_t` is 16-bit on Windows: the u32 code points encode to
    // UTF-16 units with proper surrogate pairs (`to_wide`, os_fs.rs), and
    // the result must stay within 512 UTF-16 units (the C reference's own
    // `dst_size` handling overflows `w_file` for 512..1024 units — a
    // latent stack defect this bridge does not replicate; >511-unit paths
    // get -1 like any failed conversion).
    let wide = os_fs::to_wide(&wbuf[..size]);
    if wide.len() > 511 {
        return -1;
    }
    let mut wide = wide;
    wide.push(0);
    let mut st_w32 = Stat64::default();
    // SAFETY: `wide` is a NUL-terminated UTF-16 string; `st_w32` is valid
    // storage (the C contract).
    let ret = unsafe { _wstat64(wide.as_ptr(), &mut st_w32) };
    if ret == 0 && !st.is_null() {
        // SAFETY: `st` is valid `struct stat` storage (the C contract);
        // the copy is field-by-field like the C reference.
        unsafe {
            (*st).st_dev = st_w32.st_dev;
            (*st).st_ino = st_w32.st_ino;
            (*st).st_mode = st_w32.st_mode;
            (*st).st_nlink = st_w32.st_nlink;
            (*st).st_uid = st_w32.st_uid;
            (*st).st_gid = st_w32.st_gid;
            (*st).st_rdev = st_w32.st_rdev;
            (*st).st_size = st_w32.st_size;
            (*st).st_atime = st_w32.st_atime;
            (*st).st_mtime = st_w32.st_mtime;
            (*st).st_ctime = st_w32.st_ctime;
        }
    }
    ret
}

#[cfg(windows)]
unsafe extern "system" {
    /// The Win64 `_wstat` (the CRT symbol `_wstat64`; the libc crate does
    /// not declare it — the house WinAPI declaration class).
    fn _wstat64(path: *const u16, buffer: *mut Stat64) -> c_int;
}

// ---------------------------------------------------------------------------
// shared helpers
// ---------------------------------------------------------------------------

/// The `path` + `ext` join (a leading `.` when the ext lacks one — the C
/// `dstr_copy`/`dstr_cat` chain), as owned bytes (the callers make the
/// CString/Path forms — the C byte-string contract).
fn ext_path_bytes(path: &CStr, ext: &[u8]) -> Vec<u8> {
    let mut joined = path.to_bytes().to_vec();
    if ext.first() != Some(&b'.') {
        joined.push(b'.');
    }
    joined.extend_from_slice(ext);
    joined
}

/// The wide-ptr form: `bmalloc` the converted units (the C
/// `os_*_to_wcs_ptr` shape — the crate Vec's NUL-terminated buffer is
/// copied byte-exactly; the native-endian `u32` storage is the C
/// `wchar_t` storage on the supported hosts).
fn wide_ptr(vec: Vec<u32>, pstr: *mut *mut u32) -> usize {
    let n = vec.len();
    // SAFETY: the Vec's buffer is `n * 4` bytes of native-endian u32.
    let bytes = unsafe { std::slice::from_raw_parts(vec.as_ptr().cast::<u8>(), n * 4) };
    // SAFETY: a fresh bmalloc allocation; the caller frees it with bfree.
    let p = unsafe { bstrdup_bytes(bytes) };
    // SAFETY: `pstr` is valid out storage (the C contract).
    unsafe { *pstr = p.cast::<u32>() };
    n - 1 // the crate Vec carries the terminator (the C len does not)
}

/// The byte-ptr form: `bstrdup` the converted bytes into a `bmalloc`
/// allocation the caller `bfree`s (the crate Vec dies here).
fn byte_ptr(vec: Vec<u8>, pstr: *mut *mut c_char) -> usize {
    let n = vec.len();
    // SAFETY: a fresh bmalloc allocation; the caller frees it with bfree.
    let p = unsafe { bstrdup_bytes(&vec) };
    // SAFETY: `pstr` is valid out storage (the C contract).
    unsafe { *pstr = p };
    n - 1 // the crate Vec carries the terminator (the C len does not)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::abi_common::bfree;

    unsafe extern "C" {
        fn fclose(file: *mut c_void) -> c_int;
    }

    fn c(s: &str) -> std::ffi::CString {
        std::ffi::CString::new(s).unwrap()
    }

    /// The temp-dir label helper (the house test pattern).
    fn dir(label: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("obs_ffi_p1074_{label}"));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn dtostr_fit_rule() {
        // The vector 09-dtostr edge cases (S-023 R40/Q-8): the fit check
        // runs on the UNshortened text.
        let mut buf = [0u8; 32];
        // SAFETY: `buf` is 32 bytes of storage; the bridge writes at most
        // `size` bytes + the terminator (the fit rule).
        assert_eq!(unsafe { os_dtostr(1e21, buf.as_mut_ptr().cast(), 32) }, 4);
        assert_eq!(&buf[..4], b"1e21");
        assert_eq!(buf[4], 0); // D-2 fixed: terminated at rc
        // size 5: the raw "1e+21" (5) does not fit -> -1 even though the
        // shortened "1e21" would.
        // SAFETY: `buf` is 32 bytes; size 5 does not fit (the -1 path).
        assert_eq!(unsafe { os_dtostr(1e21, buf.as_mut_ptr().cast(), 5) }, -1);
        // size 6: fits.
        // SAFETY: `buf` is 32 bytes; size 6 fits the shortened text.
        assert_eq!(unsafe { os_dtostr(1e21, buf.as_mut_ptr().cast(), 6) }, 4);
        // the ".0" rule (Q-7/Q-8): "5" needs length+3 < size.
        // SAFETY: `buf` is 32 bytes; size 5 fits "5.0" (length+3 = 5 < 5?
        // no — 1+3=4 < 5 -> the ".0" rule passes).
        assert_eq!(unsafe { os_dtostr(5.0, buf.as_mut_ptr().cast(), 5) }, 3);
        assert_eq!(&buf[..3], b"5.0");
        // SAFETY: `buf` is 32 bytes; size 4 does not fit "5.0" (4 >= 4).
        assert_eq!(unsafe { os_dtostr(5.0, buf.as_mut_ptr().cast(), 4) }, -1);
        // size 0 -> -1 (the C snprintf length >= 0 == size).
        // SAFETY: size 0 never fits (the -1 path writes nothing).
        assert_eq!(unsafe { os_dtostr(0.5, buf.as_mut_ptr().cast(), 0) }, -1);
        // inf/nan get ".0" (Q-7).
        // SAFETY: `buf` is 32 bytes; "inf.0" fits.
        let n = unsafe { os_dtostr(f64::INFINITY, buf.as_mut_ptr().cast(), 32) };
        assert_eq!(n, 5);
        assert_eq!(&buf[..5], b"inf.0");
    }

    #[test]
    fn strtod_via_abi() {
        // SAFETY: the arguments are live NUL-terminated C strings (NULL is
        // the bridge's total-contract case).
        assert_eq!(unsafe { os_strtod(c("12abc").as_ptr()) }, 12.0);
        // SAFETY: the argument is a live NUL-terminated C string.
        assert_eq!(unsafe { os_strtod(c("0x10").as_ptr()) }, 16.0);
        // SAFETY: NULL follows the bridge's total contract (the C reference
        // dereferences it — untested territory).
        assert_eq!(unsafe { os_strtod(std::ptr::null()) }, 0.0);
    }

    #[test]
    fn quick_roundtrip_utf8() {
        let d = dir("quick");
        let path = c(d.join("f.json").to_str().unwrap());
        let payload = c("{\"a\":1}");
        // SAFETY: `path`/`payload` are live NUL-terminated C strings; the
        // buffer is 7 bytes (the platform API's contract).
        assert!(unsafe { os_quick_write_utf8_file(path.as_ptr(), payload.as_ptr(), 7, false) });
        // SAFETY: `path` is a live NUL-terminated C string.
        let got = unsafe { os_quick_read_utf8_file(path.as_ptr()) };
        assert!(!got.is_null());
        // SAFETY: the returned pointer is a bmalloc'd NUL-terminated string.
        assert_eq!(unsafe { CStr::from_ptr(got) }.to_bytes(), b"{\"a\":1}");
        // SAFETY: the bridge allocation goes back to the C allocator.
        unsafe { bfree(got) };
        // the marker prepends the BOM (the reader strips it — R57).
        // SAFETY: `path`/`payload` are live C strings; the marker flag is bool.
        assert!(unsafe { os_quick_write_utf8_file(path.as_ptr(), payload.as_ptr(), 7, true) });
        // SAFETY: `path` is a live NUL-terminated C string.
        let got = unsafe { os_quick_read_utf8_file(path.as_ptr()) };
        // SAFETY: the returned pointer is a bmalloc'd NUL-terminated string.
        assert_eq!(unsafe { CStr::from_ptr(got) }.to_bytes(), b"{\"a\":1}");
        // SAFETY: the bridge allocation goes back to the C allocator.
        unsafe { bfree(got) };
        // NULL path -> NULL / false (vector 36-null-arguments).
        // SAFETY: NULL follows the bridge's total contract.
        assert!(unsafe { os_quick_read_utf8_file(std::ptr::null()) }.is_null());
        // SAFETY: NULL path follows the total contract.
        assert!(!unsafe { os_quick_write_utf8_file(std::ptr::null(), payload.as_ptr(), 7, false) });
        // the file size (R59): BOM + 7 payload bytes.
        // SAFETY: `path` is a live NUL-terminated C string.
        assert_eq!(unsafe { os_get_file_size(path.as_ptr()) }, 10);
        std::fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn fread_bom_and_defect_d3() {
        let d = dir("fread");
        let path = c(d.join("b.txt").to_str().unwrap());
        std::fs::write(d.join("b.txt"), [0xEF, 0xBB, 0xBF, b'h', b'i']).unwrap();
        // SAFETY: `path`/the mode are live NUL-terminated C strings.
        let f = unsafe { os_fopen(path.as_ptr(), c("rb").as_ptr()) };
        assert!(!f.is_null());
        let mut pstr: *mut c_char = std::ptr::null_mut();
        // D-3: the return is 0 even on success.
        // SAFETY: `f` is a live FILE handle; `pstr` valid out storage.
        assert_eq!(unsafe { os_fread_utf8(f, &mut pstr) }, 0);
        assert!(!pstr.is_null());
        // SAFETY: the bmalloc'd result.
        assert_eq!(unsafe { CStr::from_ptr(pstr) }.to_bytes(), b"hi");
        // SAFETY: the bridge allocation goes back to the C allocator.
        unsafe { bfree(pstr) };
        // SAFETY: the FILE handle.
        unsafe { fclose(f) };
        // empty file -> NULL, 0.
        let path = c(d.join("e.txt").to_str().unwrap());
        std::fs::write(d.join("e.txt"), "").unwrap();
        // SAFETY: `path`/the mode are live NUL-terminated C strings.
        let f = unsafe { os_fopen(path.as_ptr(), c("rb").as_ptr()) };
        let mut pstr: *mut c_char = std::ptr::null_mut();
        // SAFETY: `f` is a live FILE handle; `pstr` valid out storage.
        assert_eq!(unsafe { os_fread_utf8(f, &mut pstr) }, 0);
        assert!(pstr.is_null());
        // SAFETY: the FILE handle.
        unsafe { fclose(f) };
        std::fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn conversions_via_abi() {
        // the utf8 family (vector 08's defined cases).
        let mut dst = [0u32; 16];
        // SAFETY: the input is a live NUL-terminated C string; `dst` is 16
        // units of storage.
        let n = unsafe { os_utf8_to_wcs(c("héllo").as_ptr(), 0, dst.as_mut_ptr(), 16) };
        assert_eq!(n, 5);
        assert_eq!(
            &dst[..5],
            &[b'h' as u32, 0xE9, b'l' as u32, b'l' as u32, b'o' as u32]
        );
        assert_eq!(dst[5], 0);
        // sizing mode (dst NULL).
        // SAFETY: the input is a live C string; NULL dst is the sizing mode.
        let n = unsafe { os_utf8_to_wcs(c("héllo").as_ptr(), 0, std::ptr::null_mut(), 0) };
        assert_eq!(n, 5);
        // NULL str -> 0 (vector 36).
        // SAFETY: NULL follows the bridge's total contract.
        let n = unsafe { os_utf8_to_wcs(std::ptr::null(), 0, dst.as_mut_ptr(), 16) };
        assert_eq!(n, 0);
        // the mbs family (C locale, ASCII — vector 38).
        // SAFETY: the input is a live C string; `dst` is 16 units.
        let n = unsafe { os_mbs_to_wcs(c("abc").as_ptr(), 0, dst.as_mut_ptr(), 16) };
        assert_eq!(n, 3);
        assert_eq!(&dst[..3], &[b'a' as u32, b'b' as u32, b'c' as u32]);
        let mut mbs = [0u8; 16];
        // SAFETY: `dst` is a live NUL-terminated wide string (the scan
        // proved it); `mbs` is 16 bytes.
        let n = unsafe { os_wcs_to_mbs(dst.as_ptr(), 0, mbs.as_mut_ptr().cast::<c_char>(), 16) };
        assert_eq!(n, 3);
        assert_eq!(&mbs[..3], b"abc");
        // the ptr forms: bmalloc'd, NUL-terminated, len excludes the terminator.
        let mut p: *mut u32 = std::ptr::null_mut();
        // SAFETY: the input is a live C string; `p` valid out storage.
        let n = unsafe { os_utf8_to_wcs_ptr(c("ab").as_ptr(), 0, &mut p) };
        assert_eq!(n, 2);
        assert!(!p.is_null());
        // SAFETY: the bmalloc'd wide string.
        let v = unsafe { std::slice::from_raw_parts(p, 3) };
        assert_eq!(v, &[b'a' as u32, b'b' as u32, 0]);
        // SAFETY: the bridge allocation goes back to the C allocator.
        unsafe { bfree(p) };
        let mut pb: *mut c_char = std::ptr::null_mut();
        // SAFETY: the input is a live C string; `pb` valid out storage.
        let v = unsafe { os_mbs_to_utf8_ptr(c("hi").as_ptr(), 0, &mut pb) };
        assert_eq!(v, 2);
        // SAFETY: the bmalloc'd string.
        assert_eq!(unsafe { CStr::from_ptr(pb) }.to_bytes(), b"hi");
        // SAFETY: the bridge allocation goes back to the C allocator.
        unsafe { bfree(pb) };
        // NULL -> *pstr NULL, 0 (vector 36).
        let mut p: *mut u32 = std::ptr::null_mut();
        // SAFETY: NULL follows the total contract; `p` valid out storage.
        let v = unsafe { os_utf8_to_wcs_ptr(std::ptr::null(), 0, &mut p) };
        assert_eq!(v, 0);
        assert!(p.is_null());
    }

    /// P1-07.4 bug-fix round (Bug 2, R15c): a negative `wchar_t` unit
    /// (`>= 0x8000_0000` — the x86_64 C shape, the CI host) is rejected
    /// before the UCS-4 encoder: buffer form -> 0 + empty string, ptr form
    /// -> 0 + the 1-unit empty string (the C x86_64 result the
    /// `06-utf8-encode` vectors pin for `ffffffff`/`80000000`). The check
    /// fires on the u32 bits — host-independent.
    #[test]
    fn wcs_to_utf8_rejects_negative_wchar() {
        let mut dst = [0xABu8; 16];
        // buffer form: 0 + dst[0] = 0.
        // SAFETY: the wide inputs are live NUL-terminated arrays (the
        // temporaries outlive the calls); `dst` is 16 bytes of storage.
        let neg1 = 0x8000_0000u32;
        let neg2 = 0xFFFF_FFFFu32;
        // SAFETY: the wide inputs are live storage; `dst` is 16 bytes.
        let rc =
            unsafe { os_wcs_to_utf8(&raw const neg1, 1, dst.as_mut_ptr().cast::<c_char>(), 16) };
        assert_eq!(rc, 0);
        assert_eq!(dst[0], 0);
        // SAFETY: the wide input is live storage; `dst` is 16 bytes.
        let rc =
            unsafe { os_wcs_to_utf8(&raw const neg2, 1, dst.as_mut_ptr().cast::<c_char>(), 16) };
        assert_eq!(rc, 0);
        assert_eq!(dst[0], 0);
        // the negative unit mixed with valid ones: still 0 (C checks per
        // element in order — the first negative is the error).
        let mixed = [b'a' as u32, neg2];
        // SAFETY: the wide input is live storage; `dst` is 16 bytes.
        let rc =
            unsafe { os_wcs_to_utf8(mixed.as_ptr(), 2, dst.as_mut_ptr().cast::<c_char>(), 16) };
        assert_eq!(rc, 0);
        assert_eq!(dst[0], 0);
        // ptr form: 0 + the 1-unit empty string (a bmalloc'd NUL).
        let mut p: *mut c_char = std::ptr::null_mut();
        // SAFETY: the wide input is a live array; `p` valid out storage.
        let rc = unsafe { os_wcs_to_utf8_ptr(&raw const neg2, 1, &mut p) };
        assert_eq!(rc, 0);
        assert!(!p.is_null());
        // SAFETY: the bmalloc'd result is a 1-unit empty string.
        assert_eq!(unsafe { CStr::from_ptr(p) }.to_bytes(), b"");
        // SAFETY: the bridge allocation goes back to the C allocator.
        unsafe { bfree(p) };
        // the valid side of the boundary is untouched (0x7FFFFFFF stays
        // the encoder's 6-byte extended form — R07/Q-6, vector 06: the
        // 0xFC lead encodes all 32 bits, FD for 0x7FFFFFFF).
        let mut dst = [0u8; 16];
        let max = 0x7FFF_FFFFu32;
        // SAFETY: the wide input is a live array; `dst` is 16 bytes.
        let rc =
            unsafe { os_wcs_to_utf8(&raw const max, 1, dst.as_mut_ptr().cast::<c_char>(), 16) };
        assert_eq!(rc, 6);
        assert_eq!(&dst[..7], &[0xFD, 0xBF, 0xBF, 0xBF, 0xBF, 0xBF, 0][..]);
    }

    // -- the os_stat Windows half (Bug 1, P1-07.4 bug-fix round): the
    // astral code point must reach `_wstat64` as a UTF-16 surrogate pair
    // (the C `MultiByteToWideChar(CP_UTF8)` shape), not a narrowed
    // low-16-bit unit. Runs on the `windows-latest` CI job (house
    // pattern — no MSVC host locally; the local proxy is
    // `cargo clippy --target x86_64-pc-windows-msvc`).
    #[cfg(windows)]
    mod p1074_stat_windows {
        use super::*;

        #[test]
        fn stat_astral_surrogate_pair() {
            // The encoding chain `os_stat` runs (u32 converter ->
            // `to_wide`): U+1F600 must come out as the surrogate pair
            // D83D DE00. The pre-fix `cp as u16` narrowing produced the
            // lone surrogate F600 (and U+20000 -> 0x0000, terminating the
            // path — the prefix stat).
            let path = "C:\\p1074\\\u{1F600}.txt";
            let path_c = c(path);
            let mut wbuf = [0u32; 512];
            // SAFETY: the input is a live C string; `wbuf` is 512 units.
            // (the bridge's own 4-arg `#[no_mangle]` export — NOT the
            // 3-slice-arg `obs_util::utf8::os_utf8_to_wcs`; R2 bug 2.)
            let size = unsafe { os_utf8_to_wcs(path_c.as_ptr(), 0, wbuf.as_mut_ptr(), 512) };
            assert!(size > 0);
            let wide = os_fs::to_wide(&wbuf[..size]);
            assert!(
                wide.ends_with(&[
                    0xD83D, 0xDE00, '.' as u16, 't' as u16, 'x' as u16, 't' as u16
                ]),
                "astral code point encodes to a surrogate pair, not a narrowed unit"
            );
            // the bridge end to end: the file does not exist, so the
            // result is -1 either way — but the call must not panic and
            // the >511-unit path must fail clean (-1), never the C
            // reference's latent stack overflow.
            // SAFETY: `path_c` is a live NUL-terminated C string; `st` is
            // valid `struct stat` storage (the bridge contract).
            let mut st = Stat64::default();
            let rc = unsafe { os_stat(path_c.as_ptr(), &mut st) };
            assert_eq!(rc, -1);
            // the real end-to-end leg (R2 finding 2c): a REAL file with an
            // astral name (Rust's `File::create` uses the UTF-16 WinAPI),
            // so `os_stat` must convert to the surrogate pair and `_wstat64`
            // must find it (0). A regression to `cp as u16` narrowing
            // produces the lone surrogate F600 -> `_wstat64` fails -> -1.
            let d = dir("astral");
            let file = d.join("\u{1F600}.txt");
            std::fs::write(&file, b"x").unwrap();
            let real = c(file.to_str().unwrap());
            let mut st = Stat64::default();
            // SAFETY: `real` is a live NUL-terminated C string; `st` is
            // valid `struct stat` storage (the bridge contract).
            let rc = unsafe { os_stat(real.as_ptr(), &mut st) };
            assert_eq!(rc, 0, "astral-named file must stat via surrogate pairs");
            std::fs::remove_dir_all(&d).ok();
            let long = "C:\\".to_string() + &"x".repeat(600);
            let long_c = c(&long);
            // SAFETY: `long_c` is a live NUL-terminated C string; NULL `st`
            // follows the total contract.
            let rc = unsafe { os_stat(long_c.as_ptr(), std::ptr::null_mut()) };
            assert_eq!(rc, -1);
        }
    }

    // -- the Windows nstime capture (CI fix round 4): `os_time` is
    // `cfg(unix)`, so the Windows half is the bridge-local `win_nstime`
    // (the P1-06.3 deferral). Runs on the `windows-latest` CI job (house
    // pattern — no MSVC host locally).
    #[cfg(windows)]
    mod p1074_nstime_windows {
        use super::*;

        #[test]
        fn nstime_windows_wall_clock() {
            // ts=0 converts to (now - boot) — a plausible wall-clock time
            // on any machine with a sane uptime (the backward branch keeps
            // `tv_nsec` in [0, 1e9); the D-7 `>` check cannot fire there).
            let mut ts = Ctimespec::default();
            // SAFETY: `ts` is live out storage.
            let ret = unsafe { os_nstime_to_timespec(0, &mut ts) };
            assert!(std::ptr::eq(ret, &ts));
            assert!(
                ts.tv_sec > 1_000_000_000,
                "tv_sec {} is not a wall-clock time",
                ts.tv_sec
            );
            assert!((0..1_000_000_000).contains(&ts.tv_nsec));
        }
    }

    // -- P1-07.4 CI fix round 6: bisect the Windows safe-write bridge
    // failures (abi_platform_c::quick_write_safe_logs_and_replaces +
    // abi_data::json_parse_and_file_roundtrip still failing on
    // windows-latest after round 5's ReplaceFileW port). The round-5 os_fs
    // diagnostics proved the C API write, `os_safe_replace` and
    // `fs::rename` ALL work with C-API-written files in both failure
    // shapes at the obs-util crate level — so the bug lives in the
    // bridge-only layer these tests bypass: the `c_cstr`/`ext_path_bytes`
    // byte-string path handling (`path_bytes_to_path` via
    // `from_encoded_bytes_unchecked`) or the bridge export chain itself.
    // Each stage reproduces the bridge's exact steps at increasing
    // fidelity and asserts immediately after, so the FIRST failing assert
    // names the stage; every panic carries the actual values (paths,
    // exists-flags, file contents, blog lines). Runs on the
    // `windows-latest` CI job (house pattern — no MSVC host locally).
    #[cfg(windows)]
    mod p1074_bridge_safe_write_windows {
        use super::*;
        use std::ffi::CString;

        // -- stage (a): path fidelity. `path_bytes_to_path(cp.to_bytes())`
        // must equal `Path::new(p.to_str().unwrap())`, and the temp path
        // built the bridge's way (`CString::new(ext_path_bytes(cp, b"tmp"))`
        // -> `path_bytes_to_path`) must equal `d.join("t.ini.tmp")`. If
        // these differ, the bug is the bridge path handling.
        #[test]
        fn bisect_a_path_fidelity() {
            let d = dir("bisect_a");
            let p = d.join("t.ini");
            let cp = c(p.to_str().unwrap());
            let via_bridge = path_bytes_to_path(cp.to_bytes());
            let via_path = std::path::Path::new(p.to_str().unwrap());
            assert_eq!(
                via_bridge.as_os_str(),
                via_path.as_os_str(),
                "stage a: path_bytes_to_path differs from Path::new — bridge={via_bridge:?} std={via_path:?}"
            );
            let temp = CString::new(ext_path_bytes(&cp, b"tmp")).unwrap();
            let temp_via_bridge = path_bytes_to_path(temp.to_bytes());
            let temp_via_path = d.join("t.ini.tmp");
            assert_eq!(
                temp_via_bridge.as_os_str(),
                temp_via_path.as_os_str(),
                "stage a: the bridge temp path differs — bridge={temp_via_bridge:?} std={temp_via_path:?} bytes={:?}",
                temp.to_bytes()
            );
            std::fs::remove_dir_all(&d).ok();
        }

        // -- stage (b): the temp write through the bridge's bytes — the
        // exact `CString::new(ext_path_bytes(path, temp_ext))` +
        // `os_fs::os_quick_write_utf8_file(&temp, ...)` chain of the
        // bridge export, asserted on the result AND the file on disk.
        #[test]
        fn bisect_b_temp_write_via_bridge_bytes() {
            let d = dir("bisect_b");
            let p = d.join("t.ini");
            let cp = c(p.to_str().unwrap());
            let temp = CString::new(ext_path_bytes(&cp, b"tmp")).unwrap();
            assert!(
                os_fs::os_quick_write_utf8_file(&temp, b"hello", false),
                "stage b: the C API temp write failed — temp={:?} ({} bytes)",
                temp.to_string_lossy(),
                temp.to_bytes().len()
            );
            assert!(
                d.join("t.ini.tmp").exists(),
                "stage b: the write returned true but the file is missing at {}",
                d.join("t.ini.tmp").display()
            );
            std::fs::remove_dir_all(&d).ok();
        }

        // -- stage (c): the replace through the bridge's paths —
        // `os_safe_replace` with both args from `path_bytes_to_path`, in
        // BOTH failure shapes: (c1) failure-2's (target absent, C API
        // temp source) and (c2) failure-1's (target present,
        // C-API-written; std::fs-written source).
        #[test]
        fn bisect_c_replace_via_bridge_paths() {
            let d = dir("bisect_c");
            // (c1) failure-2's shape: target absent, C API temp source.
            let p = d.join("t.ini");
            let cp = c(p.to_str().unwrap());
            let temp = CString::new(ext_path_bytes(&cp, b"tmp")).unwrap();
            assert!(os_fs::os_quick_write_utf8_file(&temp, b"hello", false));
            let target = path_bytes_to_path(cp.to_bytes());
            let temp_path = path_bytes_to_path(temp.to_bytes());
            let rc = os_fs::os_safe_replace(&target, &temp_path, None);
            assert_eq!(
                rc,
                0,
                "stage c1 (failure-2 shape): os_safe_replace failed — rc={rc} target={target:?} target.exists={} temp={temp_path:?} temp.exists={} temp_read={:?} target_read={:?}",
                target.exists(),
                temp_path.exists(),
                std::fs::read(&temp_path),
                std::fs::read(&target)
            );
            assert_eq!(std::fs::read(&target).unwrap(), b"hello");
            // (c2) failure-1's shape: target PRESENT (C-API-written),
            // source std::fs-written, both paths via path_bytes_to_path.
            let p2 = d.join("u.ini");
            let cp2 = c(p2.to_str().unwrap());
            assert!(os_fs::os_quick_write_utf8_file(&cp2, b"old", false));
            let src = d.join("u.ini.tmp");
            std::fs::write(&src, b"new").unwrap();
            let target2 = path_bytes_to_path(cp2.to_bytes());
            let src2 = path_bytes_to_path(c(src.to_str().unwrap()).to_bytes());
            let rc = os_fs::os_safe_replace(&target2, &src2, None);
            assert_eq!(
                rc,
                0,
                "stage c2 (failure-1 shape): os_safe_replace failed — rc={rc} target={target2:?} target.exists={} source={src2:?} source.exists={} source_read={:?} target_read={:?}",
                target2.exists(),
                src2.exists(),
                std::fs::read(&src2),
                std::fs::read(&target2)
            );
            assert_eq!(std::fs::read(&target2).unwrap(), b"new");
            std::fs::remove_dir_all(&d).ok();
        }

        // -- stage (d): the bridge export itself, called the way the
        // failing test does — on false the panic dumps the blog LINES, so
        // a temp-write death (a "failed to write to <temp>" line) is told
        // apart from a replace death (no line).
        #[test]
        fn bisect_d_bridge_export() {
            let _lock = crate::LOG_HANDLER_LOCK.lock().unwrap();
            static LINES: std::sync::Mutex<Vec<(i32, String)>> = std::sync::Mutex::new(Vec::new());

            unsafe extern "C" fn handler(
                level: i32,
                format: *const c_char,
                _args: crate::VaList,
                _p: *mut c_void,
            ) {
                // SAFETY: `format` is a live NUL-terminated C string.
                let s = unsafe { CStr::from_ptr(format) }
                    .to_string_lossy()
                    .into_owned();
                LINES.lock().unwrap().push((level, s));
            }

            // SAFETY: the C shim stores the handler.
            unsafe { crate::base_set_log_handler(Some(handler), std::ptr::null_mut()) };
            let d = dir("bisect_d");
            let p = d.join("t.ini");
            let path = c(p.to_str().unwrap());
            // SAFETY: the arguments are live C strings / a 5-byte buffer.
            let ok = unsafe {
                os_quick_write_utf8_file_safe(
                    path.as_ptr(),
                    c("hello").as_ptr(),
                    5,
                    false,
                    c("tmp").as_ptr(),
                    std::ptr::null(),
                )
            };
            let lines = LINES.lock().unwrap().clone();
            // SAFETY: restore the default handler before any panic.
            unsafe { crate::base_set_log_handler(None, std::ptr::null_mut()) };
            assert!(
                ok,
                "stage d: the bridge export returned false — path={} blog lines={lines:?} target.exists={} temp.exists={}",
                p.display(),
                p.exists(),
                d.join("t.ini.tmp").exists()
            );
            assert_eq!(std::fs::read(p).unwrap(), b"hello");
            std::fs::remove_dir_all(&d).ok();
        }
    }

    #[test]
    fn path_extension_via_abi() {
        let p = c("/a/b/c.txt");
        // SAFETY: the input is a live C string.
        let ext = unsafe { os_get_path_extension(p.as_ptr()) };
        // SAFETY: the returned pointer points into the input buffer.
        assert_eq!(unsafe { CStr::from_ptr(ext) }.to_bytes(), b".txt");
        let p = c("/a/b/c");
        // SAFETY: the input is a live C string (no extension -> NULL).
        assert!(unsafe { os_get_path_extension(p.as_ptr()) }.is_null());
        let p = c("/a/b/c.d/e");
        // SAFETY: the separator stops the scan before any dot (NULL).
        assert!(unsafe { os_get_path_extension(p.as_ptr()) }.is_null());
        // the backslash separator stops the scan (the C reference) — but
        // only when it comes first backwards: the dot of ".txt" wins.
        let p = c("/a\\b\\c.txt");
        // SAFETY: the input is a live C string.
        let ext = unsafe { os_get_path_extension(p.as_ptr()) };
        // SAFETY: the returned pointer points into the input buffer.
        assert_eq!(unsafe { CStr::from_ptr(ext) }.to_bytes(), b".txt");
        let p = c("/a\\b\\c");
        // SAFETY: the backslash stops the scan before any dot (NULL).
        assert!(unsafe { os_get_path_extension(p.as_ptr()) }.is_null());
    }

    #[test]
    fn mkdirs_via_abi() {
        let d = dir("mkdirs");
        let nested = d.join("a/b/c");
        // SAFETY: the path is a live NUL-terminated C string.
        let v = unsafe { os_mkdirs(c(nested.to_str().unwrap()).as_ptr()) };
        assert_eq!(v, os_fs::MKDIR_SUCCESS);
        assert!(nested.is_dir());
        // D-4: the C reference crashes on ""; the port returns MKDIR_ERROR.
        // SAFETY: the empty string follows the D-4-fixed contract.
        assert_eq!(unsafe { os_mkdirs(c("").as_ptr()) }, os_fs::MKDIR_ERROR);
        // existing -> MKDIR_EXISTS.
        // SAFETY: the path is a live NUL-terminated C string.
        let v = unsafe { os_mkdirs(c(nested.to_str().unwrap()).as_ptr()) };
        assert_eq!(v, os_fs::MKDIR_EXISTS);
        std::fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn nstime_relative_conversion() {
        // The vector 34/40 contract: the relative difference is exact.
        // SAFETY: NULL storage follows the bridge's total contract.
        assert!(unsafe { os_nstime_to_timespec(0, std::ptr::null_mut()) }.is_null());
        let mut a = Ctimespec::default();
        let mut b = Ctimespec::default();
        // SAFETY: `a`/`b` are live out storage.
        let ra = unsafe { os_nstime_to_timespec(1_000_000_000, &mut a) };
        // SAFETY: `b` is live out storage.
        let rb = unsafe { os_nstime_to_timespec(3_500_000_000, &mut b) };
        assert!(std::ptr::eq(ra, &a) && std::ptr::eq(rb, &b));
        // the `as i64` cast keeps the c_long width portable (i32 on Windows).
        #[allow(clippy::unnecessary_cast)]
        let d = (b.tv_sec - a.tv_sec) * 1_000_000_000 + b.tv_nsec as i64 - a.tv_nsec as i64;
        assert_eq!(d, 2_500_000_000);
        assert!((0..1_000_000_000).contains(&a.tv_nsec));
    }

    #[test]
    fn formatted_filename_deterministic_tokens() {
        // The time tokens depend on the host clock under `cargo test` (the
        // conformance vectors pin them with the runner's `time()` override
        // + TZ=UTC0); the structural tokens are deterministic.
        // SAFETY: the stand-in below sets the video info the bridge reads.
        unsafe { set_test_video_info(30, 1, 1920, 1080, 1280, 720, 17) };
        // SAFETY: the extension/format are live NUL-terminated C strings.
        let r = unsafe {
            os_generate_formatted_filename(c("txt").as_ptr(), false, c("%CRES-%ORES-%VF").as_ptr())
        };
        assert!(!r.is_null());
        // SAFETY: the bmalloc'd (S-001 allocator) result.
        let s = unsafe { CStr::from_ptr(r) };
        assert_eq!(s.to_bytes(), b"1920x1080-1280x720-I010.txt");
        // SAFETY: the bridge allocation goes back to the C allocator.
        unsafe { bfree(r) };
        // the space rule + the unknown-token erase: "a % b  %q c" -> the
        // two '%' erased, the spaces -> '_' (C trace by hand).
        // SAFETY: the format is a live NUL-terminated C string.
        let r = unsafe {
            os_generate_formatted_filename(std::ptr::null(), false, c("a % b  %q c").as_ptr())
        };
        // SAFETY: the bmalloc'd result.
        assert_eq!(unsafe { CStr::from_ptr(r) }.to_bytes(), b"a__b__q_c");
        // SAFETY: the bridge allocation goes back to the C allocator.
        unsafe { bfree(r) };
        // the 255 truncation.
        let long = "x".repeat(300);
        let fmt = c(&format!("%s-{long}"));
        // SAFETY: the format is a live NUL-terminated C string.
        let r = unsafe { os_generate_formatted_filename(std::ptr::null(), true, fmt.as_ptr()) };
        // SAFETY: the bmalloc'd result.
        assert_eq!(unsafe { CStr::from_ptr(r) }.to_bytes().len(), 255);
        // SAFETY: the bridge allocation goes back to the C allocator.
        unsafe { bfree(r) };
        // SAFETY: test-only stand-in state.
        unsafe { clear_test_video_info() };
    }

    #[test]
    fn quick_write_safe_logs_and_replaces() {
        // The two C LOG_ERROR lines (vector 16's log assertions) + the
        // replace chain. The handler window is fenced on the crate lock
        // (W9).
        let _lock = crate::LOG_HANDLER_LOCK.lock().unwrap();
        static LINES: std::sync::Mutex<Vec<(i32, String)>> = std::sync::Mutex::new(Vec::new());

        unsafe extern "C" fn handler(
            level: i32,
            format: *const c_char,
            _args: crate::VaList,
            _p: *mut c_void,
        ) {
            // SAFETY: `format` is a live NUL-terminated C string.
            let s = unsafe { CStr::from_ptr(format) }
                .to_string_lossy()
                .into_owned();
            LINES.lock().unwrap().push((level, s));
        }

        // SAFETY: the C shim stores the handler.
        unsafe { crate::base_set_log_handler(Some(handler), std::ptr::null_mut()) };
        let d = dir("safe");
        let path = c(d.join("t.ini").to_str().unwrap());
        // the invalid temp extension: the log + false.
        // SAFETY: the arguments are live C strings / a 1-byte buffer.
        assert!(!unsafe {
            os_quick_write_utf8_file_safe(
                path.as_ptr(),
                c("x").as_ptr(),
                1,
                false,
                c("").as_ptr(),
                std::ptr::null(),
            )
        });
        assert!(
            LINES
                .lock()
                .unwrap()
                .iter()
                .any(|(l, m)| *l == LOG_ERROR && m == "%s")
        );
        // the happy chain: write + replace (no target yet -> no backup).
        // SAFETY: the arguments are live C strings / a 5-byte buffer.
        assert!(unsafe {
            os_quick_write_utf8_file_safe(
                path.as_ptr(),
                c("hello").as_ptr(),
                5,
                false,
                c("tmp").as_ptr(),
                std::ptr::null(),
            )
        });
        assert_eq!(std::fs::read(d.join("t.ini")).unwrap(), b"hello");
        assert!(!d.join("t.ini.tmp").exists());
        // SAFETY: restore the default handler.
        unsafe { crate::base_set_log_handler(None, std::ptr::null_mut()) };
        std::fs::remove_dir_all(&d).ok();
    }

    // -- the test stand-in for the video-info service (the abi_bpm C-service
    // precedent: the cargo test build links these instead of libobs) -------

    static mut TEST_OVI: Option<(u32, u32, u32, u32, u32, u32, c_int)> = None;

    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn set_test_video_info(
        fps_num: u32,
        fps_den: u32,
        bw: u32,
        bh: u32,
        ow: u32,
        oh: u32,
        format: c_int,
    ) {
        // SAFETY: test-only single-threaded stand-in state.
        unsafe { TEST_OVI = Some((fps_num, fps_den, bw, bh, ow, oh, format)) };
    }

    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn clear_test_video_info() {
        // SAFETY: test-only single-threaded stand-in state.
        unsafe { TEST_OVI = None };
    }

    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn obs_get_video_info(ovi: *mut CobsVideoInfo) -> bool {
        // SAFETY: test-only single-threaded stand-in state.
        let state = unsafe { TEST_OVI };
        let Some((fps_num, fps_den, bw, bh, ow, oh, format)) = state else {
            return false;
        };
        // SAFETY: `ovi` is full struct storage (the bridge's local).
        unsafe {
            (*ovi).fps_num = fps_num;
            (*ovi).fps_den = fps_den;
            (*ovi).base_width = bw;
            (*ovi).base_height = bh;
            (*ovi).output_width = ow;
            (*ovi).output_height = oh;
            (*ovi).output_format = format;
        }
        true
    }
}
