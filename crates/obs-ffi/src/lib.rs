//! obs-ffi: C ABI surface.
//!
//! P1-13.1 (S-001 §4.2, R20-R25): the logging shim. The variadic `blog`/
//! `bcrash` and the `va_list` handler callbacks stay in `c/base-logging.c`
//! (stable Rust cannot define or consume variadics — primer §5.5). Rust
//! code logs through [`blog`], which routes via `obs_ffi_log(level, msg)`
//! = `blog(level, "%s", msg)` into the installed C handler.
//!
//! P1-08.5 (recipe step 2): the `extern "C"` bridges for the ported leaf
//! modules (feature `c-swap`) live in `abi_*` modules ([`abi_text_lookup`] first, then
//! [`abi_lexer`], then [`abi_cf_lexer`]); P1-05.4 adds the threading
//! primitives ([`abi_threading`], unix-only — the Windows HANDLE port is
//! P1-05.3); P1-07.3 adds the Flatpak sleep-inhibition exports
//! ([`abi_platform`], unix-only).

// The bridges reference C symbols (`bmalloc`, `bfree`, `os_fopen`, ...) that
// only exist in the swap build (libobs/util/*.c linked next to this
// staticlib) or are provided by the bridges themselves (the bmem swap of
// P1-01.3: `bmalloc`/`bfree`/`brealloc` come from `abi_bmem` in the staticlib;
// `os_fopen`/`os_fread_utf8`/`fclose` are test stand-ins until the platform
// fs functions land). They are compiled only for that build (`--features
// c-swap`, what `OBS_ENABLE_RUST=ON` passes) and for this crate's unit
// tests. Without the gate, linkers that do not garbage-collect
// unreferenced sections (MSVC) fail with LNK2019 on the integration tests.
#[cfg(any(test, feature = "c-swap"))]
pub mod abi_bitstream;
// P1-20.3 (WP-43): the three exported calldata functions (S-002).
#[cfg(any(test, feature = "c-swap"))]
pub mod abi_calldata;
// P1-10.4 (WP-43): the crc32 export (S-055 U1).
#[cfg(any(test, feature = "c-swap"))]
pub mod abi_bmem;
#[cfg(any(test, feature = "c-swap"))]
pub mod abi_cf_lexer;
#[cfg(any(test, feature = "c-swap"))]
pub mod abi_cf_parser;
// P1-09.5 (WP-43): the config-file exports (S-007).
#[cfg(any(test, feature = "c-swap"))]
pub mod abi_common;
#[cfg(any(test, feature = "c-swap"))]
pub mod abi_config;
#[cfg(any(test, feature = "c-swap"))]
pub mod abi_crc32;
// P1-21.3/21.4 (WP-43): the declaration parser export (S-003).
#[cfg(any(test, feature = "c-swap"))]
pub mod abi_decl;
// P1-02.4 (WP-43): the dstr exports (S-006).
#[cfg(any(test, feature = "c-swap"))]
pub mod abi_darray;
#[cfg(any(test, feature = "c-swap"))]
pub mod abi_deque;
#[cfg(any(test, feature = "c-swap"))]
pub mod abi_dstr;
#[cfg(any(test, feature = "c-swap"))]
pub mod abi_math;
// P1-33.1 (WP-34): the BPM injection bridge (S-024 M8).
#[cfg(any(test, feature = "c-swap"))]
pub mod abi_bpm;
// P1-33.2 (WP-34): the file-updater bridge (S-024 M10).
#[cfg(any(test, feature = "c-swap"))]
pub mod abi_file_updater;
// P1-12.3 (WP-37): the source profiler bridge (S-055 U3).
#[cfg(any(test, feature = "c-swap"))]
pub mod abi_source_profiler;
// P1-33.3 (WP-34): the happy-eyeballs address-list bridge (S-024 M9).
#[cfg(any(test, feature = "c-swap"))]
pub mod abi_happy_eyeballs;
#[cfg(any(test, feature = "c-swap"))]
pub mod abi_lexer;
// P1-33.5 (WP-34): the opts-parser bridge (S-024 M1).
#[cfg(any(test, feature = "c-swap"))]
pub mod abi_opts;
// P1-22.4 procedures (WP-43): proc handlers (S-004 §6).
#[cfg(any(test, feature = "c-swap"))]
pub mod abi_proc;
// P1-11.4 (WP-43): the process pipes (S-055 U2).
#[cfg(any(test, feature = "c-swap"))]
pub mod abi_pipe;
// P1-27.6 (WP-43): the obs-properties exports (S-015, 109 C symbols).
#[cfg(any(test, feature = "c-swap"))]
pub mod abi_properties;
// P1-25.6 (WP-43): the obs-data exports (S-014, 156 C symbols — the last
// WP-43 full-bridge wall item).
#[cfg(any(test, feature = "c-swap"))]
pub mod abi_data;
// P1-28.4 (WP-43): the hotkey key<->name map (S-024 M4).
#[cfg(any(test, feature = "c-swap"))]
pub mod abi_hotkey_name_map;
// The Flatpak sleep-inhibition files are unix-only (os_inhibit is
// `#[cfg(unix)]` in obs-util); the bridge follows the same gate.
#[cfg(unix)]
#[cfg(any(test, feature = "c-swap"))]
pub mod abi_platform;
// P1-07.4 (WP-43): the platform.c exports (the swap set's last full-bridge
// wall item; os_stat is the Windows-only half, cfg-gated in the module;
// the nstime capture is the cfg(unix) os_time on unix and the bridge-local
// win_nstime on Windows until P1-06.3).
#[cfg(any(test, feature = "c-swap"))]
pub mod abi_platform_c;
// P1-06.2/.3 (the last Phase-1 wall item): the platform-nix.c exports —
// the sleep family over the os_time ports + the machine-query/file/dir/
// path surface over the os_sys/os_fs/os_dir/os_paths/os_proc/dl ports
// (the conformance swap set; the OBS-build exclusion is the follow-up).
// Linux-only (P1-06 CI fix): the ports use the Linux `platform-nix.c`
// surface (the `os_sys` libc `sysinfo`/`getrandom` + `/proc` reads have
// no macOS equivalents); the Windows half is the P1-07.2 platform phase.
// `obs-rust-swap` (P1-06 CI fix): the OBS rust-swap smoke build keeps
// `platform-nix.c` compiled (Stage 2 deferred) and this module shares
// its codegen unit with `abi_bmem` — the staticlib member is pulled into
// the OBS link for `bmalloc` & co, so the C-named `os_*` exports here
// would collide with `platform-nix.c.o` (the confirmed
// multiple-definition link failure). The build that passes this feature
// (test/headless/build.sh rust) gets every other bridge; the
// conformance builds (run.sh/abi-host/nightly) do not and keep the
// bridge exactly as before.
#[cfg(target_os = "linux")]
#[cfg(any(test, feature = "c-swap"))]
#[cfg(not(feature = "obs-rust-swap"))]
pub mod abi_platform_nix;
#[cfg(any(test, feature = "c-swap"))]
pub mod abi_serializer;
#[cfg(any(test, feature = "c-swap"))]
pub mod abi_text_lookup;
// P1-22.4 (WP-43): signal handlers (S-004).
#[cfg(any(test, feature = "c-swap"))]
pub mod abi_signal;
// P1-14.5 (WP-43): the task queue (S-024 M6; platform-neutral in
// obs-util-small, so no unix gate).
#[cfg(any(test, feature = "c-swap"))]
pub mod abi_task;
// The threading primitives are unix in obs-util (`#[cfg(unix)]` — the
// Windows HANDLE port is P1-05.3); the bridge follows the same gate.
#[cfg(unix)]
#[cfg(any(test, feature = "c-swap"))]
pub mod abi_threading;

use std::os::raw::{c_int, c_void};

/// P1-13.3 (WP-37): the `log`-crate facade (records forwarded to `blog`).
pub mod log_facade;

/// S-001 §3 (R20): log level constants; lower numbers are more severe.
pub const LOG_ERROR: c_int = 100;
/// S-001 §3 (R20).
pub const LOG_WARNING: c_int = 200;
/// S-001 §3 (R20).
pub const LOG_INFO: c_int = 300;
/// S-001 §3 (R20).
pub const LOG_DEBUG: c_int = 400;

/// Opaque C `va_list`; handler callbacks receive it, Rust never builds one.
pub type VaList = *mut c_void;
/// C `log_handler_t` (R21): receives the **unformatted** format string.
pub type LogHandler = unsafe extern "C" fn(
    level: c_int,
    format: *const std::ffi::c_char,
    args: VaList,
    param: *mut c_void,
);
/// C crash handler type (R24).
pub type CrashHandler =
    unsafe extern "C" fn(format: *const std::ffi::c_char, args: VaList, param: *mut c_void);

mod ffi {
    use super::{CrashHandler, LogHandler};
    use std::ffi::c_char;
    use std::os::raw::{c_int, c_void};

    unsafe extern "C" {
        pub fn obs_ffi_log(level: c_int, msg: *const c_char);
        pub fn base_get_log_handler(handler: *mut Option<LogHandler>, param: *mut *mut c_void);
        pub fn base_set_log_handler(handler: Option<LogHandler>, param: *mut c_void);
        pub fn base_set_crash_handler(handler: CrashHandler, param: *mut c_void);
    }
}

/// `blog(level, "%s", msg)` (primer §5.5): log an already-formatted message
/// through the installed C handler. The C handler reads `msg` until a NUL
/// byte (`vfprintf`), so the str — which is not NUL-terminated — is copied
/// into a NUL-terminated buffer for the call (an embedded NUL still
/// terminates the visible message).
pub fn blog(level: c_int, msg: &str) {
    let mut buf: Vec<u8> = Vec::with_capacity(msg.len() + 1);
    buf.extend_from_slice(msg.as_bytes());
    buf.push(0);
    // SAFETY: `buf` is valid for its whole length, NUL-terminated, and lives for the call; the C sink (installed through the `base_set_log_handler` bridge) reads it only synchronously.
    unsafe {
        ffi::obs_ffi_log(level, buf.as_ptr().cast());
    }
}

/// Install a log handler (R22). `None` reinstalls the default handler
/// (and stores `param`).
///
/// # Safety
/// The C shim stores `param` and the handler is called with C data; the
/// handler must follow the C `log_handler_t` contract.
pub unsafe fn base_set_log_handler(handler: Option<LogHandler>, param: *mut c_void) {
    unsafe {
        // SAFETY: the C log-handler setter; `handler`/`param` follow the documented C contract.
        ffi::base_set_log_handler(handler, param);
    }
}

/// The current log handler and parameter (R22). `Some` unless a NULL
/// handler was installed from C (the default handler is a real function).
///
/// # Safety
/// Reads handler state owned by the C shim; the returned `param` is only
/// valid while the handler remains installed.
pub unsafe fn base_get_log_handler() -> (Option<LogHandler>, *mut c_void) {
    let mut h: Option<LogHandler> = None;
    let mut p: *mut c_void = std::ptr::null_mut();
    // SAFETY: `h` and `p` are valid storage for the C out params.
    unsafe {
        ffi::base_get_log_handler(&mut h, &mut p);
    }
    (h, p)
}

/// Install the crash handler — succeeds at most once per process (R25);
/// later calls are ignored (with a `LOG_WARNING` from the C shim).
///
/// # Safety
/// The C shim stores `param`; the handler must follow the C crash-handler
/// contract (R24).
pub unsafe fn base_set_crash_handler(handler: CrashHandler, param: *mut c_void) {
    unsafe {
        // SAFETY: the C crash-handler setter; `handler`/`param` follow the documented C contract.
        ffi::base_set_crash_handler(handler, param);
    }
}

/// The C log handler is process-global (installed through the C
/// `base_set_log_handler`); every test module that installs, captures,
/// or restores it serializes on this one crate-wide lock (W9 fence —
/// the fence must cover the whole install/capture/restore window
/// across modules, so the lock lives here, not in each module's test
/// scope).
#[cfg(test)]
pub(crate) static LOG_HANDLER_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::CStr;
    use std::sync::Mutex;

    static CAP: Mutex<Option<(c_int, String, usize)>> = Mutex::new(None);

    unsafe extern "C" fn capture(
        level: c_int,
        format: *const std::ffi::c_char,
        _args: VaList,
        param: *mut c_void,
    ) {
        // SAFETY: a live NUL-terminated C string (checked above).
        let s = unsafe { CStr::from_ptr(format) }
            .to_string_lossy()
            .into_owned();
        *CAP.lock().unwrap() = Some((level, s, param as usize));
    }

    // R20: the constants the Rust side exposes
    #[test]
    fn r20_level_constants() {
        assert_eq!(LOG_ERROR, 100);
        assert_eq!(LOG_WARNING, 200);
        assert_eq!(LOG_INFO, 300);
        assert_eq!(LOG_DEBUG, 400);
    }

    // R21/R22 in-process: the handler gets the unformatted format ("%s"
    // for the Rust path), the param round-trips, NULL reinstalls the default
    #[test]
    fn r21_r22_handler_roundtrip() {
        let _lock = crate::LOG_HANDLER_LOCK.lock().unwrap();
        let mut sentinel = 0u8;
        // SAFETY: the C log-handler setter; `capture` is a valid C function pointer for the process lifetime (test).
        unsafe { base_set_log_handler(Some(capture), &mut sentinel as *mut _ as *mut c_void) };
        blog(LOG_INFO, "hello");
        let (lvl, fmt, p) = CAP.lock().unwrap().take().expect("handler ran");
        assert_eq!(lvl, LOG_INFO);
        assert_eq!(fmt, "%s");
        assert_eq!(p, &mut sentinel as *mut _ as usize);

        // SAFETY: `h` and `p` are valid storage for the C out params.
        let (h, p) = unsafe { base_get_log_handler() };
        assert!(h.is_some());
        assert_eq!(p as usize, &mut sentinel as *mut _ as usize);

        // NULL reinstalls the default (R22): the capture stops receiving
        // SAFETY: the C log-handler reset (the documented NULL no-op case).
        unsafe { base_set_log_handler(None, std::ptr::null_mut()) };
        // SAFETY: `h` and `p` are valid storage for the C out params.
        let (h, p) = unsafe { base_get_log_handler() };
        assert!(h.is_some());
        assert!(p.is_null());
        *CAP.lock().unwrap() = None;
        blog(LOG_INFO, "to the default handler");
        assert!(CAP.lock().unwrap().is_none());
    }

    // the Rust wrapper passes the message through as "%s" (embedded-NUL
    // caveat is C behaviour, not asserted)
    #[test]
    fn blog_wrapper_formats() {
        let _lock = crate::LOG_HANDLER_LOCK.lock().unwrap();
        let mut sentinel = 0u8;
        // SAFETY: the C log-handler setter; `capture` is a valid C function pointer for the process lifetime (test).
        unsafe { base_set_log_handler(Some(capture), &mut sentinel as *mut _ as *mut c_void) };
        blog(LOG_ERROR, "plain message");
        let (lvl, fmt, _) = CAP.lock().unwrap().take().expect("handler ran");
        assert_eq!(lvl, LOG_ERROR);
        assert_eq!(fmt, "%s");
        // SAFETY: the C log-handler reset (the documented NULL no-op case).
        unsafe { base_set_log_handler(None, std::ptr::null_mut()) };
    }
}
