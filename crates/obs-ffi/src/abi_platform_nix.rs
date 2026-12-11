//! P1-06.2/.3 (the last Phase-1 wall item): the C ABI for
//! `libobs/util/platform-nix.c` — the sleep family (P1-06.2's Rust
//! ports, [`obs_util::os_time`]) plus the machine-query / file / dir /
//! path surface the conformance scripts exercise, over the
//! `obs_util` ports (`os_sys` for the machine queries, `os_fs`/`os_dir`/
//! `os_paths`/`os_proc`/`dl` for the rest).
//!
//! With `platform-nix.c` in the conformance swap set (`run.sh
//! apply_swap`), these exports provide the file's symbol surface to the
//! runners; the functions the scripts never reach are covered by the
//! weak abort stubs in `gen/rustlib_stubs.c` where they exist. The
//! sleep-inhibition family (`os_inhibit_sleep_*`) is NOT bridged here —
//! the `utilrest` area links strong stubs for it (P1-07.3); bridging it
//! belongs to the OBS-build exclusion (the `OBS_ENABLE_RUST` recipe).
//!
//! `os_gettime_ns` is deliberately NOT exported: eleven conformance
//! areas define their own strong fake clock, and a strong staticlib
//! export would collide with them at the link (the `bmem.c` duplicate-
//! symbol precedent). The weak `os_gettime_ns` stub in `rustlib_stubs.c`
//! carries the real `clock_gettime(CLOCK_MONOTONIC)` read (the C
//! `platform-nix.c` body) for the areas without a fake.
//!
//! Link-time contract (P1-06.2/.3): eleven exports carry an
//! `obs_ffi_platnix_*` symbol name instead of the C name — `os_mkdir`,
//! `os_rmdir`, `os_unlink`, `os_rename`, `os_copyfile`,
//! `os_sleepto_ns_fast`, `os_breakpoint`, `os_oom`, `os_dlopen`,
//! `os_dlsym`, `os_dlclose`. Reason: this module
//! shares a codegen unit with `abi_bmem` (`bmalloc`), so the staticlib
//! member is pulled into EVERY swapped build — a C-named export there
//! would collide with the strong definitions the conformance areas link
//! (the helpers area's file-updater VFS fakes, the avio area's
//! `os_sleepto_ns_fast` model, the utilrest/stubs `os_breakpoint`/
//! `os_oom` stand-ins, the serial/obsdata/props `os_rename`/`os_unlink`
//! stand-ins — all confirmed multiple-definition link failures). The
//! `platform/` swap build supplies the C names through the small shim
//! `crates/obs-ffi/c/platform-nix-swap-shim.c` (the `dstr-variadic-bridge.c`
//! / `srcprof-bridge.c` per-area shim precedent), which forwards to the
//! `obs_ffi_platnix_*` exports; the other areas keep their own models.
//! `os_file_exists`/`os_safe_replace` stay C-named: the only competing
//! definitions are `gen/stubs.c`'s, made weak for exactly this.
//! (`os_ffi_platn_*` — without the `ix` — is the `obs-cplatform`
//! forwarder family the `abi_file_updater` bridge calls through; the two
//! families must not be confused.)
//!
//! OBS rust-swap build exclusion (P1-06 CI fix): the headless smoke
//! build (test/headless/build.sh rust) links this staticlib next to the
//! still-compiled `platform-nix.c` (Stage 2 deferred) — the codegen unit
//! shared with `abi_bmem` is pulled into the libobs link for `bmalloc`
//! & co, so the C-named exports here collide with `platform-nix.c.o`
//! (confirmed multiple-definition link failure, run 48790911976). The
//! build passes `--features c-swap,obs-rust-swap`; this module is gated
//! `not(feature = "obs-rust-swap")`. The OBS build loses nothing: it
//! never referenced this module's symbols (`platform-nix.c` provides
//! every C name; nothing in libobs knows the `obs_ffi_platnix_*` names,
//! and the shim is conformance-only). The conformance builds (run.sh /
//! abi-host / nightly) keep plain `c-swap` and the bridge unchanged.
//! The #128 `platform.c` bridge does not collide because its codegen
//! unit holds only symbols the compiled `platform.c` already provides
//! (never pulled in) — that CGU placement is not controllable here.
//! Stage 2 (excluding `platform-nix.c` via `OBS_ENABLE_RUST`) remains
//! the end state; it needs the `os_gettime_ns` (13 libobs callers, the
//! conformance fake-clock collision) + `os_inhibit_sleep_*` bridging
//! first.
//!
//! Opaque handles (`os_cpu_usage_info_t`, `os_dir_t`, `os_performance_
//! token_t`) are Rust `Box`es typed as `void *` in the C ABI (the
//! `abi_platform` precedent); `os_dirent`/`os_glob_info`/
//! `os_proc_memory_usage` are `repr(C)` mirrors owned by `obs-util`
//! (layouts pinned by the conformance vectors — the runner reads the
//! fields directly).
//!
//! Log routing: `os_dlopen`'s failure line goes through `dl.rs`'s sink,
//! wired once to this crate's `blog` (the C handler) — the `abi_platform`
//! wiring precedent.

use std::ffi::CStr;
use std::os::raw::{c_char, c_int, c_void};
use std::sync::Once;

use obs_util::dl::{
    OsLibrary, os_dlclose as port_dlclose, os_dlopen as port_dlopen, os_dlsym as port_dlsym,
};
use obs_util::os_dir::{
    OsDir, OsGlob, os_closedir as port_closedir, os_glob as port_glob,
    os_globfree as port_globfree, os_opendir as port_opendir, os_readdir as port_readdir,
};
use obs_util::os_fs;
use obs_util::os_paths;
use obs_util::os_proc::os_get_executable_path_ptr as port_executable_path;
use obs_util::os_sys::{
    CpuUsageInfo, OsProcMemoryUsage, os_chdir as port_chdir,
    os_cpu_usage_info_start as port_cpu_usage_info_start, os_generate_uuid as port_generate_uuid,
    os_get_emulation_status as port_get_emulation_status, os_get_free_space as port_get_free_space,
    os_get_logical_cores as port_get_logical_cores,
    os_get_physical_cores as port_get_physical_cores,
    os_get_proc_memory_usage as port_get_proc_memory_usage,
    os_get_proc_resident_size as port_get_proc_resident_size,
    os_get_proc_virtual_size as port_get_proc_virtual_size,
    os_get_sys_free_size as port_get_sys_free_size,
    os_get_sys_total_size as port_get_sys_total_size, os_getcwd as port_getcwd,
};
use obs_util::os_time::{
    os_sleep_ms as port_sleep_ms, os_sleepto_ns as port_sleepto_ns,
    os_sleepto_ns_fast as port_sleepto_ns_fast,
};

use crate::abi_common::bstrdup_bytes;

/// Route the `dl.rs` failure line through the C `blog` and the `os_fs`
/// platform log sink (the `abi_platform` log/fatal wiring precedent — the
/// C handler is installed by `base_set_log_handler` before the first
/// platform call). The `is_dir` debug lines of `os_dir` reach the runner's
/// log capture through the sink (vector 22/23).
static WIRED: Once = Once::new();

fn ensure_wired() {
    WIRED.call_once(|| {
        obs_util::dl::set_dlopen_error_sink(|line| {
            let msg = format!("{line}\0");
            crate::blog(crate::LOG_ERROR, &msg);
        });
        obs_util::os_fs::set_platform_log_sink(|level, line| {
            // The C `blog` treats its message as a C string (primer §5.5)
            // — append the NUL the Rust line does not carry.
            let msg = format!("{line}\0");
            crate::blog(level, &msg);
        });
    });
}

/// A `const char *` argument: NULL or a valid NUL-terminated string.
/// The contract (NULL or a live NUL-terminated C string) is the caller's;
/// a safe wrapper keeps the bridge bodies block-free (edition 2024).
fn arg_cstr<'a>(s: *const c_char) -> Option<&'a CStr> {
    if s.is_null() {
        None
    } else {
        // SAFETY: non-NULL (guarded above); the caller's contract
        // guarantees a valid NUL-terminated C string.
        Some(unsafe { CStr::from_ptr(s) })
    }
}

/// NULL-safe `&CStr` for the path arguments the C reference passes
/// straight to a POSIX call (NULL -> empty string: the syscall fails with
/// ENOENT/EFAULT either way — the C's NULL-path results are errors, and
/// the scripts never exercise the NULL-path preconditions). The contract
/// is the caller's (as [`arg_cstr`]).
fn path_arg<'a>(s: *const c_char) -> &'a CStr {
    match arg_cstr(s) {
        Some(c) => c,
        None => c"",
    }
}

// ---------------------------------------------------------------- sleep

/// C `os_sleepto_ns` (platform.h, S-023 R101).
///
/// # Safety
/// C-ABI — no arguments beyond the deadline.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn os_sleepto_ns(time_target: u64) -> bool {
    port_sleepto_ns(time_target)
}

/// C `os_sleepto_ns_fast` (platform.h, S-023 R101).
///
/// # Safety
/// C-ABI.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_ffi_platnix_sleepto_ns_fast(time_target: u64) -> bool {
    port_sleepto_ns_fast(time_target)
}

/// C `os_sleep_ms` (platform.h, S-023 R100; the Q-16 64-bit product
/// deviation lives in the port).
///
/// # Safety
/// C-ABI.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn os_sleep_ms(duration: u32) {
    port_sleep_ms(duration)
}

// ------------------------------------------------------------------ dl

/// C `os_dlopen` (S-023 R107). NULL path -> NULL (the C guard).
///
/// # Safety
/// `path` is NULL or a valid NUL-terminated C string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_ffi_platnix_dlopen(path: *const c_char) -> *mut c_void {
    let Some(path) = arg_cstr(path) else {
        return std::ptr::null_mut();
    };
    ensure_wired();
    // The port takes `&str` (the name is a path; a non-UTF-8 path is
    // lossy — the C dstr carries the bytes, the conformance names are
    // ASCII).
    let path = String::from_utf8_lossy(path.to_bytes());
    match port_dlopen(&path) {
        Some(lib) => {
            // SAFETY: fresh Box — the raw handle is C-owned until the
            // matching `os_dlclose`.
            Box::into_raw(Box::new(lib)) as *mut c_void
        }
        None => std::ptr::null_mut(),
    }
}

/// C `os_dlsym`. A NULL module is the global-scope lookup (`dlsym(NULL,
/// ...)`, as in C — the port's `&OsLibrary` cannot represent it).
///
/// # Safety
/// `module` is NULL or a handle from this bridge's `os_dlopen`; `func`
/// is a valid NUL-terminated C string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_ffi_platnix_dlsym(
    module: *mut c_void,
    func: *const c_char,
) -> *mut c_void {
    let Some(func) = arg_cstr(func) else {
        return std::ptr::null_mut();
    };
    if module.is_null() {
        // SAFETY: `func` is a valid NUL-terminated symbol name; NULL is
        // the documented global-scope handle.
        let addr = unsafe { libc::dlsym(std::ptr::null_mut(), func.as_ptr()) };
        return if addr.is_null() {
            std::ptr::null_mut()
        } else {
            addr
        };
    }
    // SAFETY: `module` came from this bridge's `os_dlopen` (Box'd
    // `OsLibrary`) and is alive; reborrowed, not consumed.
    let lib = unsafe { &*(module as *const OsLibrary) };
    let name = String::from_utf8_lossy(func.to_bytes());
    match port_dlsym(lib, &name) {
        Some(addr) => addr,
        None => std::ptr::null_mut(),
    }
}

/// C `os_dlclose` (NULL is a no-op).
///
/// # Safety
/// `module` is NULL or a handle from this bridge's `os_dlopen`, not
/// closed twice.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_ffi_platnix_dlclose(module: *mut c_void) {
    if module.is_null() {
        return;
    }
    // SAFETY: `module` is the Box'd `OsLibrary` from `os_dlopen`; one
    // close, then the Box is dropped (the port's `dlclose` runs inside).
    let lib = unsafe { Box::from_raw(module as *mut OsLibrary) };
    port_dlclose(&lib);
}

// ------------------------------------------------------- plugin status

/// C `os_is_obs_plugin` — always true on this platform (the path is
/// ignored, as in C; NULL-safe).
///
/// # Safety
/// `path` is NULL or a valid NUL-terminated C string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn os_is_obs_plugin(path: *const c_char) -> bool {
    let _ = arg_cstr(path);
    obs_util::os_sys::os_is_obs_plugin(None)
}

/// C `get_plugin_info` — internal to the C build (declared in no
/// header; `obs-module.c` calls it): sets `*is_obs_plugin = true`.
///
/// # Safety
/// `path` is NULL or a valid NUL-terminated C string; `is_obs_plugin`
/// is valid out storage (the C dereferences it unconditionally — the
/// NULL guard keeps the bridge total).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn get_plugin_info(path: *const c_char, is_obs_plugin: *mut bool) {
    let _ = arg_cstr(path);
    if !is_obs_plugin.is_null() {
        // SAFETY: non-NULL (guarded above); valid bool storage.
        unsafe { *is_obs_plugin = true };
    }
}

// ----------------------------------------------------------- cpu usage

/// C `os_cpu_usage_info_start` (the handle is an opaque `Box<CpuUsageInfo>`).
///
/// # Safety
/// C-ABI — no arguments.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn os_cpu_usage_info_start() -> *mut c_void {
    match port_cpu_usage_info_start() {
        Some(info) => {
            // SAFETY: fresh Box — the raw handle is C-owned until the
            // matching destroy.
            Box::into_raw(Box::new(info)) as *mut c_void
        }
        None => std::ptr::null_mut(),
    }
}

/// C `os_cpu_usage_info_query` (NULL info -> 0.0, the C guard).
///
/// # Safety
/// `info` is NULL or a handle from this bridge's `os_cpu_usage_info_start`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn os_cpu_usage_info_query(info: *mut c_void) -> f64 {
    if info.is_null() {
        return 0.0;
    }
    // SAFETY: `info` came from `os_cpu_usage_info_start` (Box'd) and is
    // alive; reborrowed, not consumed.
    let info = unsafe { &mut *(info as *mut CpuUsageInfo) };
    info.query()
}

/// C `os_cpu_usage_info_destroy` (NULL is a no-op).
///
/// # Safety
/// `info` is NULL or a handle from `os_cpu_usage_info_start`, not
/// destroyed twice.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn os_cpu_usage_info_destroy(info: *mut c_void) {
    if info.is_null() {
        return;
    }
    // SAFETY: `info` is the Box'd `CpuUsageInfo` from start; one destroy.
    drop(unsafe { Box::from_raw(info as *mut CpuUsageInfo) });
}

// ------------------------------------------------------ high performance

/// C `os_request_high_performance` — NULL on this platform (the C
/// reference's `#if !__APPLE__` body; the reason is unused).
///
/// # Safety
/// `reason` is NULL or a valid NUL-terminated C string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn os_request_high_performance(reason: *const c_char) -> *mut c_void {
    let _ = arg_cstr(reason);
    std::ptr::null_mut()
}

/// C `os_end_high_performance` — a no-op on this platform.
///
/// # Safety
/// `token` is NULL or a token from this bridge's request function.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn os_end_high_performance(token: *mut c_void) {
    let _ = token;
}

// ---------------------------------------------------------- system queries

/// C `os_get_free_space` (int64; the port's statvfs result).
///
/// # Safety
/// `path` is NULL or a valid NUL-terminated C string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn os_get_free_space(path: *const c_char) -> i64 {
    port_get_free_space(arg_cstr(path))
}

/// C `os_get_free_disk_space` (the `os_paths` port).
///
/// # Safety
/// `dir` is NULL or a valid NUL-terminated C string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn os_get_free_disk_space(dir: *const c_char) -> u64 {
    os_paths::os_get_free_disk_space(arg_cstr(dir))
}

/// C `os_get_sys_free_size`.
///
/// # Safety
/// C-ABI — no arguments.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn os_get_sys_free_size() -> u64 {
    port_get_sys_free_size()
}

/// C `os_get_sys_total_size` (cached, as in C).
///
/// # Safety
/// C-ABI — no arguments.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn os_get_sys_total_size() -> u64 {
    port_get_sys_total_size()
}

/// C `os_get_proc_memory_usage` (NULL usage -> false; the C would
/// dereference — the bridge stays total).
///
/// # Safety
/// `usage` is NULL or valid storage for the `repr(C)` mirror.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn os_get_proc_memory_usage(usage: *mut OsProcMemoryUsage) -> bool {
    if usage.is_null() {
        return false;
    }
    // SAFETY: non-NULL (guarded above); valid `repr(C)` mirror storage
    // (the caller's contract).
    let usage = unsafe { &mut *usage };
    match port_get_proc_memory_usage() {
        Some(u) => {
            // SAFETY: `usage` is live storage (guarded above); the two
            // u64 fields are the whole mirror.
            unsafe {
                std::ptr::write(usage, u);
            }
            true
        }
        None => false,
    }
}

/// C `os_get_proc_resident_size`.
///
/// # Safety
/// C-ABI — no arguments.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn os_get_proc_resident_size() -> u64 {
    port_get_proc_resident_size()
}

/// C `os_get_proc_virtual_size` (the C page-count quirk — see `os_sys`).
///
/// # Safety
/// C-ABI — no arguments.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn os_get_proc_virtual_size() -> u64 {
    port_get_proc_virtual_size()
}

/// C `os_get_physical_cores`.
///
/// # Safety
/// C-ABI — no arguments.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn os_get_physical_cores() -> c_int {
    port_get_physical_cores()
}

/// C `os_get_logical_cores`.
///
/// # Safety
/// C-ABI — no arguments.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn os_get_logical_cores() -> c_int {
    port_get_logical_cores()
}

/// C `os_get_emulation_status` — false on Linux.
///
/// # Safety
/// C-ABI — no arguments.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn os_get_emulation_status() -> bool {
    port_get_emulation_status()
}

/// C `os_generate_uuid` — a bmalloc'd 36-char lowercase v4 UUID (+NUL).
///
/// # Safety
/// C-ABI — no arguments; the result is freed with `bfree`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn os_generate_uuid() -> *mut c_char {
    let s = port_generate_uuid();
    // SAFETY: C-ABI — S-001 allocation for the C-owned string.
    unsafe { bstrdup_bytes(s.as_bytes()) }
}

/// C `os_breakpoint` — `raise(SIGTRAP)`.
///
/// # Safety
/// C-ABI — no arguments.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_ffi_platnix_breakpoint() {
    obs_util::os_sys::os_breakpoint()
}

/// C `os_oom` — `raise(SIGTRAP)`.
///
/// # Safety
/// C-ABI — no arguments.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_ffi_platnix_oom() {
    obs_util::os_sys::os_breakpoint()
}

// ------------------------------------------------------------- cwd

/// C `os_getcwd` (getcwd's buffer pointer, NULL on failure).
///
/// # Safety
/// `path` is NULL or C storage of `size` bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn os_getcwd(path: *mut c_char, size: usize) -> *mut c_char {
    // SAFETY: `path` is NULL or C storage of `size` bytes (the C
    // contract — the port's documented precondition).
    unsafe { port_getcwd(path, size) }.unwrap_or(std::ptr::null_mut())
}

/// C `os_chdir` (NULL path -> -1 + errno EFAULT, the C's result).
///
/// # Safety
/// `path` is NULL or a valid NUL-terminated C string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn os_chdir(path: *const c_char) -> c_int {
    match arg_cstr(path) {
        Some(c) => port_chdir(c),
        None => {
            // C's chdir(NULL) fails with EFAULT (the kernel's
            // copy_from_user(NULL)); mirror the errno contract.
            // SAFETY: thread-local errno; writing it is the ABI contract.
            unsafe { *libc::__errno_location() = libc::EFAULT };
            -1
        }
    }
}

// --------------------------------------------------------------- paths

/// C `os_get_config_path` (snprintf semantics, the `os_paths` port).
///
/// # Safety
/// `dst` is NULL or C storage of `size` bytes; `name` is NULL or a valid
/// NUL-terminated C string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn os_get_config_path(
    dst: *mut c_char,
    size: usize,
    name: *const c_char,
) -> c_int {
    let dst = if dst.is_null() || size == 0 {
        None
    } else {
        // SAFETY: `dst` is C storage of `size` bytes (guarded above);
        // the slice borrows it for the call.
        Some(unsafe { std::slice::from_raw_parts_mut(dst, size) })
    };
    os_paths::os_get_config_path(dst, size, arg_cstr(name))
}

/// C `os_get_config_path_ptr` (bmalloc'd).
///
/// # Safety
/// `name` is NULL or a valid NUL-terminated C string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn os_get_config_path_ptr(name: *const c_char) -> *mut c_char {
    let v = os_paths::os_get_config_path_ptr(arg_cstr(name));
    // SAFETY: C-ABI — S-001 allocation for the C-owned string.
    unsafe { bstrdup_bytes(&v) }
}

/// C `os_get_program_data_path` (snprintf semantics).
///
/// # Safety
/// `dst` is NULL or C storage of `size` bytes; `name` is NULL or a valid
/// NUL-terminated C string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn os_get_program_data_path(
    dst: *mut c_char,
    size: usize,
    name: *const c_char,
) -> c_int {
    let dst = if dst.is_null() || size == 0 {
        None
    } else {
        // SAFETY: `dst` is C storage of `size` bytes (guarded above).
        Some(unsafe { std::slice::from_raw_parts_mut(dst, size) })
    };
    os_paths::os_get_program_data_path(dst, size, arg_cstr(name))
}

/// C `os_get_program_data_path_ptr` (bmalloc'd).
///
/// # Safety
/// `name` is NULL or a valid NUL-terminated C string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn os_get_program_data_path_ptr(name: *const c_char) -> *mut c_char {
    let v = os_paths::os_get_program_data_path_ptr(arg_cstr(name));
    // SAFETY: C-ABI — S-001 allocation for the C-owned string.
    unsafe { bstrdup_bytes(&v) }
}

/// C `os_get_executable_path_ptr` (bmalloc'd; the `os_proc` port).
///
/// # Safety
/// `name` is NULL or a valid NUL-terminated C string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn os_get_executable_path_ptr(name: *const c_char) -> *mut c_char {
    // The port takes `&str` — a non-UTF-8 exe path or `name` is lossy
    // (U+FFFD), the same documented deviation as the `os_dlopen` bridge
    // above (kernel exe paths are overwhelmingly UTF-8; the conformance
    // names are ASCII).
    let name = arg_cstr(name).map(|c| c.to_string_lossy().into_owned());
    match port_executable_path(name.as_deref()) {
        Some(p) => {
            // SAFETY: C-ABI — S-001 allocation for the C-owned string.
            unsafe { bstrdup_bytes(p.as_bytes()) }
        }
        None => std::ptr::null_mut(),
    }
}

/// C `os_file_exists` (NULL path -> false: the C's `access(NULL)` fails).
///
/// # Safety
/// `path` is NULL or a valid NUL-terminated C string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn os_file_exists(path: *const c_char) -> bool {
    match arg_cstr(path) {
        Some(c) => os_fs::os_file_exists(std::path::Path::new(
            // SAFETY: the CStr's bytes are a valid encoded OsStr (a C
            // path carries no interior NUL).
            unsafe { std::ffi::OsStr::from_encoded_bytes_unchecked(c.to_bytes()) },
        )),
        None => false,
    }
}

/// C `os_get_abs_path` (realpath + snprintf semantics; the `os_paths`
/// port).
///
/// # Safety
/// `path`/`abspath` are NULL or valid C strings/buffers.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn os_get_abs_path(
    path: *const c_char,
    abspath: *mut c_char,
    size: usize,
) -> usize {
    let abspath = if abspath.is_null() {
        None
    } else {
        // SAFETY: `abspath` is C storage of `size` bytes (the C contract).
        Some(unsafe { std::slice::from_raw_parts_mut(abspath, size) })
    };
    os_paths::os_get_abs_path(arg_cstr(path), abspath, size)
}

/// C `os_get_abs_path_ptr` (bmalloc'd 512-byte buffer form, NULL on
/// failure).
///
/// # Safety
/// `path` is NULL or a valid NUL-terminated C string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn os_get_abs_path_ptr(path: *const c_char) -> *mut c_char {
    match os_paths::os_get_abs_path_ptr(arg_cstr(path)) {
        Some(v) => {
            // SAFETY: C-ABI — S-001 allocation for the C-owned string.
            unsafe { bstrdup_bytes(&v) }
        }
        None => std::ptr::null_mut(),
    }
}

// ----------------------------------------------------------------- dir

/// C `os_opendir` (the handle is an opaque `Box<OsDir>` — the D-5 path
/// copy lives in the port).
///
/// # Safety
/// `path` is NULL or a valid NUL-terminated C string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn os_opendir(path: *const c_char) -> *mut c_void {
    ensure_wired();
    match port_opendir(path_arg(path)) {
        Some(dir) => {
            // SAFETY: fresh Box — the raw handle is C-owned until the
            // matching `os_closedir`.
            Box::into_raw(Box::new(dir)) as *mut c_void
        }
        None => std::ptr::null_mut(),
    }
}

/// C `os_readdir` (NULL dir -> NULL; the result points into the handle,
/// valid until the next call, as in C).
///
/// # Safety
/// `dir` is NULL or a handle from this bridge's `os_opendir`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn os_readdir(dir: *mut c_void) -> *mut c_void {
    if dir.is_null() {
        return std::ptr::null_mut();
    }
    ensure_wired();
    // SAFETY: `dir` came from `os_opendir` (Box'd `OsDir`) and is alive;
    // reborrowed, not consumed.
    let dir = unsafe { &mut *(dir as *mut OsDir) };
    match port_readdir(dir) {
        Some(ent) => ent as *const _ as *mut c_void,
        None => std::ptr::null_mut(),
    }
}

/// C `os_closedir` (NULL is a no-op).
///
/// # Safety
/// `dir` is NULL or a handle from `os_opendir`, not closed twice.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn os_closedir(dir: *mut c_void) {
    if dir.is_null() {
        return;
    }
    // SAFETY: `dir` is the Box'd `OsDir` from `os_opendir`; one close.
    let dir = unsafe { Box::from_raw(dir as *mut OsDir) };
    port_closedir(*dir);
}

/// C `os_glob` (flags ignored, as in C; on error `*pglob` stays NULL and
/// the glob error code is returned).
///
/// # Safety
/// `pattern` is a valid NUL-terminated C string; `pglob` is valid out
/// storage.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn os_glob(
    pattern: *const c_char,
    flags: c_int,
    pglob: *mut *mut c_void,
) -> c_int {
    ensure_wired();
    let pattern = path_arg(pattern);
    match port_glob(pattern, flags) {
        Ok(g) => {
            if !pglob.is_null() {
                // SAFETY: `pglob` is valid out storage (guarded above).
                unsafe { *pglob = Box::into_raw(g) as *mut c_void };
            }
            0
        }
        Err(code) => {
            if !pglob.is_null() {
                // SAFETY: `pglob` is valid out storage (guarded above).
                unsafe { *pglob = std::ptr::null_mut() };
            }
            code
        }
    }
}

/// C `os_globfree` (NULL is a no-op).
///
/// # Safety
/// `pglob` is NULL or a handle from this bridge's `os_glob`, not freed
/// twice.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn os_globfree(pglob: *mut c_void) {
    if pglob.is_null() {
        return;
    }
    // SAFETY: `pglob` is the Box'd `OsGlob` from `os_glob`; one free.
    let g = unsafe { Box::from_raw(pglob as *mut OsGlob) };
    port_globfree(g);
}

// ---------------------------------------------------------- file family

/// C `os_mkdir` (the `os_fs` port; the MKDIR_* codes).
///
/// # Safety
/// `path` is NULL or a valid NUL-terminated C string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_ffi_platnix_mkdir(path: *const c_char) -> c_int {
    os_fs::os_mkdir(path_arg(path))
}

/// C `os_rmdir`.
///
/// # Safety
/// `path` is NULL or a valid NUL-terminated C string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_ffi_platnix_rmdir(path: *const c_char) -> c_int {
    // SAFETY: `path_arg` is a live NUL-terminated C string (the caller's
    // contract).
    unsafe { libc::rmdir(path_arg(path).as_ptr()) }
}

/// C `os_unlink`.
///
/// # Safety
/// `path` is NULL or a valid NUL-terminated C string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_ffi_platnix_unlink(path: *const c_char) -> c_int {
    os_fs::os_unlink(path_arg(path))
}

/// C `os_rename`.
///
/// # Safety
/// Both paths are NULL or valid NUL-terminated C strings.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_ffi_platnix_rename(
    old_path: *const c_char,
    new_path: *const c_char,
) -> c_int {
    os_fs::os_rename(path_arg(old_path), path_arg(new_path))
}

/// C `os_copyfile`.
///
/// # Safety
/// Both paths are NULL or valid NUL-terminated C strings.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_ffi_platnix_copyfile(
    file_in: *const c_char,
    file_out: *const c_char,
) -> c_int {
    os_fs::os_copyfile(path_arg(file_in), path_arg(file_out))
}

/// C `os_safe_replace` (the `os_fs` port; NULL backup -> none).
///
/// # Safety
/// All three paths are NULL or valid NUL-terminated C strings.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn os_safe_replace(
    target_path: *const c_char,
    from_path: *const c_char,
    backup_path: *const c_char,
) -> c_int {
    // The same CStr-bytes guarantee as `os_file_exists` above.
    fn to_path(c: &CStr) -> &std::path::Path {
        // SAFETY: the CStr's bytes are a valid encoded OsStr (a C path
        // carries no interior NUL).
        std::path::Path::new(unsafe { std::ffi::OsStr::from_encoded_bytes_unchecked(c.to_bytes()) })
    }
    let backup = arg_cstr(backup_path).map(to_path);
    os_fs::os_safe_replace(
        to_path(path_arg(target_path)),
        to_path(path_arg(from_path)),
        backup,
    )
}
